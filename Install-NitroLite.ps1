# NitroLite Permanent Installer & Zero-UAC Background Service Setup
$ErrorActionPreference = 'Stop'

# Self-elevate via UAC once for installation
$currentPrincipal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
if (-not $currentPrincipal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Start-Process powershell.exe -Verb RunAs -ArgumentList "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    exit
}

Write-Host "====================================================" -ForegroundColor DarkRed
Write-Host "        NITROLITE INSTALLER & SERVICE SETUP         " -ForegroundColor White
Write-Host "====================================================" -ForegroundColor DarkRed
Write-Host ""

$ScriptDir  = Split-Path -Parent $MyInvocation.MyCommand.Definition
$SourceExe  = Join-Path $ScriptDir "NitroLite.exe"
if (-not (Test-Path $SourceExe)) {
    $SourceExe = Join-Path $ScriptDir "target\release\nitrolite.exe"
}
$InstallDir = "C:\Program Files\NitroLite"
$TargetExe  = Join-Path $InstallDir "NitroLite.exe"
$TaskName   = "NitroLiteRustAutoStart"

if (-not (Test-Path $SourceExe)) {
    Write-Host "[ERROR] NitroLite.exe not found next to installer or in target\release\." -ForegroundColor Red
    Read-Host "Press Enter to exit"
    exit 1
}

# 1. Stop running old NitroLite / legacy NitroSense processes
Write-Host "[1/5] Stopping existing NitroLite / NitroSense processes..." -ForegroundColor Cyan
Get-Process -ErrorAction SilentlyContinue | Where-Object {
    $_.ProcessName -like "NitroLite*" -or $_.ProcessName -eq "nitrolite" -or $_.ProcessName -eq "NitroSense"
} | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 500

# 2. Disable heavy legacy Electron NitroSense services (keep AcerDeviceEnablingServiceV2 for ACPI keys)
Write-Host "[2/5] Disabling legacy NitroSense services..." -ForegroundColor Cyan
& sc.exe config AcerDeviceEnablingServiceV2 start= auto 2>$null | Out-Null
& sc.exe start AcerDeviceEnablingServiceV2 2>$null | Out-Null

foreach ($svc in @("AASSvc", "ASMSvc", "AcerLightingService")) {
    & sc.exe stop $svc 2>$null | Out-Null
    & sc.exe config $svc start= disabled 2>$null | Out-Null
}
& schtasks.exe /Change /TN "\NitroSenseLauncher" /DISABLE 2>$null | Out-Null

# 3. Copy binary to C:\Program Files\NitroLite\NitroLite.exe + Start Menu shortcut
Write-Host "[3/5] Installing to $TargetExe..." -ForegroundColor Cyan
if (-not (Test-Path $InstallDir)) {
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
}
Copy-Item -Path $SourceExe -Destination $TargetExe -Force

$StartMenuLnk = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\NitroLite.lnk"
$WshShell = New-Object -ComObject WScript.Shell
$Shortcut = $WshShell.CreateShortcut($StartMenuLnk)
$Shortcut.TargetPath = $TargetExe
$Shortcut.IconLocation = "$TargetExe,0"
$Shortcut.WorkingDirectory = $InstallDir
$Shortcut.Description = "NitroLite Hardware & Power Control Center"
$Shortcut.Save()

# 4. Register battery-safe zero-UAC Logon Scheduled Task (--tray)
Write-Host "[4/5] Registering auto-start background service ($TaskName)..." -ForegroundColor Cyan
Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction SilentlyContinue

$Action    = New-ScheduledTaskAction -Execute $TargetExe -Argument "--tray" -WorkingDirectory $InstallDir
$Trigger   = New-ScheduledTaskTrigger -AtLogOn
$Principal = New-ScheduledTaskPrincipal -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Highest
$Settings  = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries `
    -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit ([TimeSpan]::Zero) `
    -MultipleInstances IgnoreNew `
    -Priority 6

Register-ScheduledTask -TaskName $TaskName -Action $Action -Trigger $Trigger -Principal $Principal -Settings $Settings -Force | Out-Null

# 5. Launch NitroLite immediately
Write-Host "[5/5] Launching NitroLite..." -ForegroundColor Cyan
Start-Process -FilePath $TargetExe -WorkingDirectory $InstallDir

Write-Host ""
Write-Host "[DONE] NitroLite installed successfully!" -ForegroundColor Green
Write-Host " - Location   : $TargetExe" -ForegroundColor Gray
Write-Host " - Start Menu : NitroLite" -ForegroundColor Gray
Write-Host " - Auto-Start : Runs silently in system tray at logon (zero UAC, AC & Battery)." -ForegroundColor Gray
Start-Sleep -Seconds 3
