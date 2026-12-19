# NitroLite

> **Ultra-lightweight, native Rust replacement for Acer NitroSense.**  
> **~12 MB RAM** (open) / **~6 MB RAM** (background tray service) vs. **~550 MB+** for Acer's Electron-based NitroSense.

NitroLite is a fast, zero-bloat Windows hardware control center built in **Rust + Slint** using direct Acer WMI (`root\WMI`), NVML (`nvml.dll`), and Win32 Raw Input APIs — designed for **Acer Nitro** gaming laptops (tested on **Acer Nitro AN16-41**, Ryzen 7 7840HS + RTX 4060).

<p align="center">
  <img src="assets/screenshot.png" alt="NitroLite Dashboard" width="820" />
</p>

---

## Why NitroLite?

| Metric | Official Acer NitroSense (Electron) | **NitroLite (Native Rust)** |
| :--- | :---: | :---: |
| **Memory Usage (UI Open)** | ~500 – 600 MB | **~12 – 15 MB** |
| **Memory Usage (Background Service)** | ~180 – 250 MB (4 services) | **~6 – 8 MB** (single binary) |
| **Startup Time** | 5 – 10 seconds | **< 100 ms** |
| **Physical Nitro & Mode Buttons** | Requires heavy background services | **Native Win32 Raw Input + WMI `APGeEvent`** |
| **Auto-Battery Ultra Low Power** | Not included | **Built-in (60 Hz + Eco + Boost/Overdrive/RGB off)** |
| **Binary Size** | ~400+ MB installed | **~9.5 MB single `.exe`** |

---

## Features

- **Real-Time Telemetry Dashboard:** Live CPU/GPU temperatures, core clocks (MHz), utilization (%), GPU wattage (NVML), CPU/GPU fan RPM, RAM usage, and AC/battery status.
- **Scenario / Thermal Profiles:** Switch between **Quiet**, **Balanced**, **Performance**, and **Turbo** directly via Acer WMI (`SetGamingMiscSetting`).
- **Fan Control:** **Auto**, **Max (CoolBoost)**, and **Custom (%)** independent CPU/GPU fan speed sliders.
- **Pulsar 4-Zone RGB Keyboard & Effects:**
  - Interactive 4-zone keyboard visualizer + 2D HSV/RGB color picker.
  - Hardware lighting effects: *Static, Breathing, Neon, Wave, Shifting, Zoom, Meteor, Twinkling* with speed & direction control.
- **Ultra Low Power Mode (Auto-Battery Engine):**
  - Automatically triggers when unplugged from AC and restores everything when plugged back in:
    - Drops display refresh rate (e.g., `165 Hz → 60 Hz`)
    - Switches thermal profile to **Eco / Quiet** & **Fan Auto**
    - Caps max CPU state to **50%**
    - Turns **LCD Overdrive OFF** & **Keyboard RGB OFF**
- **Hardware Settings:**
  - **GPU Operating Mode (MUX Switch):** Optimus / NVIDIA GPU Only / Auto Select
  - **80% Battery Charge Limit** (`BatteryControl`)
  - **Power-Off USB Charging** (10% / 20% / 30% threshold)
  - **Bluelight Shield™** (Hardware Gamma LUT, 4 levels)
  - **LCD Overdrive**, **Windows Key Lock**, **30s Keyboard Backlight Timeout**
- **Native Physical Hotkey Support:**
  - **Physical Nitro Key** (`RawInput MakeCode 0x75` / Acer HID `0x0088`) opens/focuses or hides NitroLite even when closed to the tray.
  - **Physical Mode Switch Key** (`WMI APGeEvent [0x07, 0x04/0x05]`) cycles thermal profiles (and safely skips Turbo on battery).
  - Fallback shortcut: `Ctrl + Alt + N`.
- **Persistent Settings & Multi-Language:**
  - All keyboard colors, effects, fan modes, and hardware toggles are automatically saved to `%LOCALAPPDATA%\NitroLite\settings.ini` and restored on every Windows boot.
  - Extensible **Language dropdown** in Settings with built-in **English** (default) and **Turkish (Türkçe)** UI + System Tray support — easy to add new community languages.
- **Zero-UAC Daily Usage:**
  - Installs a Windows Logon Scheduled Task (`Highest` privileges, battery-safe) so NitroLite runs silently in the system tray at startup and opens instantly without UAC prompts.

---

## Installation (Pre-Built Release)

1. Go to the **[Releases](https://github.com/scandnk52/NitroLite/releases)** page and download **`NitroLite-v1.0.0-win64.zip`**.
2. Extract the archive and double-click **`Install-NitroLite.bat`** (approve the one-time Administrator prompt).
3. The installer will:
   - Copy `NitroLite.exe` to `C:\Program Files\NitroLite\NitroLite.exe`
   - Create a Start Menu shortcut (`NitroLite`)
   - Disable heavy legacy NitroSense services (`AASSvc`, `ASMSvc`, `AcerLightingService`) while keeping `AcerDeviceEnablingServiceV2` active for ACPI events
   - Register the battery-safe `NitroLiteRustAutoStart` background service (`--tray`) so NitroLite starts silently with Windows with zero UAC prompts.

> **Standalone Portable Use:** You can also run `NitroLite.exe` directly without installing (requires Administrator privileges for Acer WMI access).

---

## Building from Source

### Prerequisites
- **Windows 10 / 11 (x64)**
- **Rust** (`rustup` stable toolchain, MSVC or MinGW-w64 GNU)

### Build Commands
```powershell
git clone https://github.com/scandnk52/NitroLite.git
cd NitroLite
cargo build --release
```

The compiled single executable will be located at:
```
target\release\nitrolite.exe
```

---

## Supported Hardware

NitroLite communicates directly with standard Acer Gaming WMI classes (`AcerGamingFunction`, `APGeAction`, `APGeEvent`, `BatteryControl`) in `root\WMI`.
- **Confirmed working:** Acer Nitro 16 (`AN16-41`)
- **Expected to work:** Modern Acer Nitro 5 / Nitro 16 / Nitro V / Predator Helios models that expose `AcerGamingFunction` and `APGeEvent` in `root\WMI`.

---

## License

This project is licensed under the **MIT License** — see [LICENSE](LICENSE) for details.
