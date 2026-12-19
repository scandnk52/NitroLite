use std::os::windows::process::CommandExt;
use std::process::Command;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::{
    ChangeDisplaySettingsExW, EnumDisplaySettingsW, GetDC, ReleaseDC, CDS_UPDATEREGISTRY, DEVMODEW,
    DISP_CHANGE_SUCCESSFUL, DM_DISPLAYFREQUENCY, ENUM_CURRENT_SETTINGS,
};

#[link(name = "gdi32")]
extern "system" {
    fn SetDeviceGammaRamp(hdc: windows::Win32::Graphics::Gdi::HDC, lp_ramp: *const u16) -> i32;
}

/// Applies hardware LUT Bluelight Shield (exact same technique as Acer AQAUserPS.exe).
/// level: 0 = Dusuk (%18), 1 = Orta (%30), 2 = Yuksek (%45), 3 = Uzun Sure (%60)
pub fn apply_bluelight_shield(enabled: bool, level: i32) -> bool {
    let (r_gain, g_gain, b_gain) = if !enabled {
        (1.0f32, 1.0f32, 1.0f32)
    } else {
        match level {
            0 => (1.00, 0.94, 0.82), // Dusuk (%18)
            1 => (1.00, 0.89, 0.70), // Orta (%30)
            2 => (1.00, 0.82, 0.55), // Yuksek (%45)
            _ => (1.00, 0.74, 0.40), // Uzun Sure (%60)
        }
    };

    let mut ramp = [0u16; 256 * 3];
    for i in 0..256 {
        let base = (i as f32) * 257.0; // 0..65535
        ramp[i] = (base * r_gain).clamp(0.0, 65535.0) as u16;
        ramp[256 + i] = (base * g_gain).clamp(0.0, 65535.0) as u16;
        ramp[512 + i] = (base * b_gain).clamp(0.0, 65535.0) as u16;
    }

    unsafe {
        let hdc = GetDC(None);
        if hdc.is_invalid() {
            return false;
        }
        let ok = SetDeviceGammaRamp(hdc, ramp.as_ptr()) != 0;
        let _ = ReleaseDC(None, hdc);
        ok
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug)]
#[allow(dead_code)]
pub struct DisplayInfo {
    pub width: u32,
    pub height: u32,
    pub current_hz: u32,
    pub supported_hz: Vec<u32>,
}

pub fn get_display_info() -> DisplayInfo {
    let mut cur = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let mut width = 1920u32;
    let mut height = 1200u32;
    let mut current_hz = 165u32;
    let mut freqs = Vec::new();

    unsafe {
        if EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut cur).as_bool() {
            width = cur.dmPelsWidth;
            height = cur.dmPelsHeight;
            current_hz = cur.dmDisplayFrequency;
        }

        let mut i = 0u32;
        loop {
            let mut dm = DEVMODEW {
                dmSize: std::mem::size_of::<DEVMODEW>() as u16,
                ..Default::default()
            };
            if !EnumDisplaySettingsW(PCWSTR::null(), windows::Win32::Graphics::Gdi::ENUM_DISPLAY_SETTINGS_MODE(i), &mut dm).as_bool() {
                break;
            }
            if dm.dmPelsWidth == width && dm.dmPelsHeight == height {
                let f = dm.dmDisplayFrequency;
                if f > 0 && !freqs.contains(&f) {
                    freqs.push(f);
                }
            }
            i += 1;
        }
    }

    freqs.sort_unstable();
    DisplayInfo {
        width,
        height,
        current_hz,
        supported_hz: freqs,
    }
}

pub fn set_refresh_rate(target_hz: u32) -> bool {
    unsafe {
        let mut cur = DEVMODEW {
            dmSize: std::mem::size_of::<DEVMODEW>() as u16,
            ..Default::default()
        };
        if !EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut cur).as_bool() {
            return false;
        }
        if cur.dmDisplayFrequency == target_hz {
            return true;
        }
        cur.dmDisplayFrequency = target_hz;
        cur.dmFields = DM_DISPLAYFREQUENCY;
        let res = ChangeDisplaySettingsExW(
            PCWSTR::null(),
            Some(&cur),
            None,
            CDS_UPDATEREGISTRY,
            None,
        );
        res == DISP_CHANGE_SUCCESSFUL
    }
}

fn run_powercfg(args: &[&str]) {
    let _ = Command::new("powercfg.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output();
}

/// Applies Ultra Low Power CPU max state on Battery (DC):
/// Caps max processor state to 50% on battery and restores 100% on AC.
pub fn apply_ultra_low_power_os(enable: bool) {
    if enable {
        run_powercfg(&["/setdcvalueindex", "scheme_current", "sub_processor", "PROCTHROTTLEMAX", "50"]);
        run_powercfg(&["/setactive", "scheme_current"]);
    } else {
        run_powercfg(&["/setdcvalueindex", "scheme_current", "sub_processor", "PROCTHROTTLEMAX", "100"]);
        run_powercfg(&["/setactive", "scheme_current"]);
    }
}

pub fn reboot_system_now() {
    let _ = Command::new("shutdown.exe")
        .args(["/r", "/t", "0"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

pub struct UltraPowerController {
    pub switch_enabled: bool,
    pub currently_engaged: bool,
    pub saved_ac_hz: u32,
    pub target_low_hz: u32,
    pub saved_profile_byte: u8,
    pub saved_kb_brightness: u8,
    pub saved_kb_rgb: (u8, u8, u8),
    pub saved_lcd_overdrive: bool,
}

impl UltraPowerController {
    pub fn new() -> Self {
        let info = get_display_info();
        let ac_hz = info.supported_hz.iter().copied().max().unwrap_or(165);
        let low_hz = if info.supported_hz.contains(&60) {
            60
        } else {
            info.supported_hz.iter().copied().min().unwrap_or(60)
        };
        Self {
            switch_enabled: true,
            currently_engaged: false,
            saved_ac_hz: ac_hz,
            target_low_hz: low_hz,
            saved_profile_byte: 0x01, // Balanced
            saved_kb_brightness: 100,
            saved_kb_rgb: (255, 42, 75),
            saved_lcd_overdrive: false,
        }
    }
}
