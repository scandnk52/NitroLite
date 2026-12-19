use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE};
use windows::Win32::Security::{
    GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetSystemTimes, OpenProcessToken, SetProcessWorkingSetSize,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const AUTOSTART_TASK: &str = "NitroLiteRustAutoStart";

#[derive(Clone, Debug, Default)]
pub struct SystemStats {
    pub cpu_load_pct: i32,
    pub cpu_mhz: i32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub ram_pct: i32,
    pub battery_pct: i32,
    pub is_plugged_in: bool,
    pub self_ram_mb: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorPowerInfo {
    number: u32,
    max_mhz: u32,
    current_mhz: u32,
    mhz_limit: u32,
    max_idle_state: u32,
    current_idle_state: u32,
}

#[link(name = "powrprof")]
extern "system" {
    fn CallNtPowerInformation(
        information_level: i32,
        input_buffer: *const std::ffi::c_void,
        input_buffer_length: u32,
        output_buffer: *mut std::ffi::c_void,
        output_buffer_length: u32,
    ) -> i32;
}

fn read_cpu_current_mhz() -> i32 {
    let mut infos = [ProcessorPowerInfo::default(); 32];
    let size = std::mem::size_of_val(&infos) as u32;
    let status = unsafe {
        CallNtPowerInformation(
            11, // ProcessorInformation
            std::ptr::null(),
            0,
            infos.as_mut_ptr() as *mut std::ffi::c_void,
            size,
        )
    };
    if status == 0 {
        let max_cur = infos.iter().map(|i| i.current_mhz).max().unwrap_or(0);
        if max_cur > 0 {
            return max_cur as i32;
        }
    }
    3800
}

pub struct SysMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    has_prev: bool,
}

impl SysMonitor {
    pub fn new() -> Self {
        Self {
            prev_idle: 0,
            prev_kernel: 0,
            prev_user: 0,
            has_prev: false,
        }
    }

    fn ft_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    pub fn read(&mut self) -> SystemStats {
        let mut s = SystemStats::default();

        unsafe {
            // 1. CPU Load via GetSystemTimes
            let mut idle = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let i = Self::ft_to_u64(idle);
                let k = Self::ft_to_u64(kernel);
                let u = Self::ft_to_u64(user);
                if self.has_prev {
                    let id = i.saturating_sub(self.prev_idle);
                    let kd = k.saturating_sub(self.prev_kernel);
                    let ud = u.saturating_sub(self.prev_user);
                    let total = kd.saturating_add(ud);
                    if total > 0 {
                        let busy = total.saturating_sub(id);
                        s.cpu_load_pct = ((busy as f64 / total as f64) * 100.0).round() as i32;
                    }
                }
                self.prev_idle = i;
                self.prev_kernel = k;
                self.prev_user = u;
                self.has_prev = true;
            }

            // 2. System RAM & CPU MHz
            s.cpu_mhz = read_cpu_current_mhz();
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                let gb = 1024.0 * 1024.0 * 1024.0;
                s.ram_total_gb = (mem.ullTotalPhys as f64 / gb) as f32;
                s.ram_used_gb = ((mem.ullTotalPhys - mem.ullAvailPhys) as f64 / gb) as f32;
                s.ram_pct = mem.dwMemoryLoad as i32;
            }

            // 3. Battery & AC
            let mut pwr = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut pwr).is_ok() {
                s.is_plugged_in = pwr.ACLineStatus == 1;
                s.battery_pct = if pwr.BatteryLifePercent <= 100 {
                    pwr.BatteryLifePercent as i32
                } else {
                    100
                };
            }

            // 4. Own Working Set RAM (MB)
            let mut pmc = PROCESS_MEMORY_COUNTERS::default();
            let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, cb).as_bool() {
                s.self_ram_mb = (pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)) as f32;
            }
        }

        s
    }
}

pub fn detect_device_model() -> String {
    let out = Command::new("reg.exe")
        .args([
            "query",
            r"HKLM\HARDWARE\DESCRIPTION\System\BIOS",
            "/v",
            "SystemProductName",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(o) = out {
        let s = String::from_utf8_lossy(&o.stdout);
        for line in s.lines() {
            if line.contains("REG_SZ") {
                if let Some(val) = line.split("REG_SZ").nth(1) {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        return trimmed.to_uppercase();
                    }
                }
            }
        }
    }
    "ACER NITRO".to_string()
}

pub fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret_len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret_len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && elev.TokenIsElevated != 0
    }
}

/// Only used when the background service is NOT running yet and the user launches
/// NitroLite manually without admin rights (e.g. after clicking Tray -> Exit).
/// In normal operation (booted via Scheduled Task with Highest privileges), this is never called.
pub fn relaunch_elevated(args: &str) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let file: Vec<u16> = exe.to_string_lossy().encode_utf16().chain(std::iter::once(0)).collect();
    let params: Vec<u16> = args.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let res = ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            if args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(params.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
        (res.0 as isize) > 32
    }
}

pub fn is_autostart_enabled() -> bool {
    Command::new("schtasks.exe")
        .args(["/Query", "/TN", AUTOSTART_TASK])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn set_autostart(enable: bool) -> bool {
    let exe = match std::env::current_exe() {
        Ok(p) => p.to_string_lossy().to_string(),
        Err(_) => return false,
    };

    let output = if enable {
        let dir = std::path::Path::new(&exe)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| "C:\\Program Files\\NitroLite".to_string());
        let ps = format!(
            "$a=New-ScheduledTaskAction -Execute '{}' -Argument '--tray' -WorkingDirectory '{}'; \
             $t=New-ScheduledTaskTrigger -AtLogOn; \
             $p=New-ScheduledTaskPrincipal -UserId ([System.Security.Principal.WindowsIdentity]::GetCurrent().Name) -LogonType Interactive -RunLevel Highest; \
             $s=New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit ([TimeSpan]::Zero) -MultipleInstances IgnoreNew; \
             Register-ScheduledTask -TaskName '{}' -Action $a -Trigger $t -Principal $p -Settings $s -Force | Out-Null",
            exe.replace('\'', "''"),
            dir.replace('\'', "''"),
            AUTOSTART_TASK
        );
        Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &ps])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    } else {
        Command::new("schtasks.exe")
            .args(["/Delete", "/F", "/TN", AUTOSTART_TASK])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
    };

    output.map(|o| o.status.success()).unwrap_or(false)
}

// Keep AcerDeviceEnablingServiceV2 enabled (only 1.6 MB) so ACPI hotkeys remain active;
// disable only the heavy Electron/Agent/Monitor/Lighting services!
const LEGACY_NITRO_SERVICES: [&str; 3] = [
    "AASSvc",
    "ASMSvc",
    "AcerLightingService",
];

/// Returns true if old Electron NitroSense services (AASSvc) are currently disabled.
pub fn is_legacy_nitrosense_disabled() -> bool {
    let out = Command::new("sc.exe")
        .args(["qc", "AASSvc"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    if let Ok(o) = out {
        let s = String::from_utf8_lossy(&o.stdout);
        return s.contains("DISABLED") || s.contains("4  DISABLED");
    }
    false
}

/// Disables or re-enables the legacy Acer NitroSense services & launcher task
/// so physical NitroSense & Mode keys belong exclusively to NitroLite.
pub fn set_legacy_nitrosense_disabled(disable: bool) -> bool {
    if disable {
        let _ = Command::new("taskkill.exe")
            .args(["/F", "/IM", "NitroSense.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        // Ensure AcerDeviceEnablingServiceV2 stays running so ACPI hotkey events keep firing
        let _ = Command::new("sc.exe")
            .args(["config", "AcerDeviceEnablingServiceV2", "start=", "auto"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let _ = Command::new("sc.exe")
            .args(["start", "AcerDeviceEnablingServiceV2"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        for svc in LEGACY_NITRO_SERVICES {
            let _ = Command::new("sc.exe")
                .args(["stop", svc])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            let _ = Command::new("sc.exe")
                .args(["config", svc, "start=", "disabled"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        let _ = Command::new("schtasks.exe")
            .args(["/Change", "/TN", "\\NitroSenseLauncher", "/DISABLE"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    } else {
        for svc in LEGACY_NITRO_SERVICES {
            let _ = Command::new("sc.exe")
                .args(["config", svc, "start=", "auto"])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
            let _ = Command::new("sc.exe")
                .args(["start", svc])
                .creation_flags(CREATE_NO_WINDOW)
                .output();
        }
        let _ = Command::new("schtasks.exe")
            .args(["/Change", "/TN", "\\NitroSenseLauncher", "/ENABLE"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
    }
    true
}
