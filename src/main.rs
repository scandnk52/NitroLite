#![windows_subsystem = "windows"]

mod config;
mod hardware;
mod hotkeys;
mod nvml;
mod power;
mod sysinfo;
mod tray;

use config::{load_config, save_config, SavedConfig};
use hardware::{AcerHardware, FanMode, HwEvent, ThermalProfile};
use nvml::NvmlMonitor;
use power::{
    apply_bluelight_shield, apply_ultra_low_power_os, get_display_info, reboot_system_now,
    set_refresh_rate, UltraPowerController,
};
use slint::{CloseRequestResponse, Color, ComponentHandle, SharedString, Timer, TimerMode};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{
    detect_device_model, is_autostart_enabled, is_elevated, is_legacy_nitrosense_disabled,
    relaunch_elevated, set_autostart, set_legacy_nitrosense_disabled, trim_working_set, SysMonitor,
};
use tray::{
    apply_window_icon, notify_existing_instance, remove_tray_icon, set_tray_language, spawn_tray,
    update_tray_tooltip, TrayAction,
};
use windows::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE,
    SWP_NOSIZE, SW_RESTORE,
};

slint::include_modules!();

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (u8, u8, u8) {
    let h = ((h % 360.0) + 360.0) % 360.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - (((h / 60.0) % 2.0) - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    (
        ((r1 + m) * 255.0).round() as u8,
        ((g1 + m) * 255.0).round() as u8,
        ((b1 + m) * 255.0).round() as u8,
    )
}

fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f32, f32, f32) {
    let rf = r as f32 / 255.0;
    let gf = g as f32 / 255.0;
    let bf = b as f32 / 255.0;
    let max = rf.max(gf).max(bf);
    let min = rf.min(gf).min(bf);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == rf {
        60.0 * (((gf - bf) / d).rem_euclid(6.0))
    } else if max == gf {
        60.0 * (((bf - rf) / d) + 2.0)
    } else {
        60.0 * (((rf - gf) / d) + 4.0)
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

struct AppState {
    is_tr: bool,
    device_model: String,
    hw: AcerHardware,
    nvml: NvmlMonitor,
    sys: SysMonitor,
    ultra: UltraPowerController,
    active_profile: ThermalProfile,
    active_fan_mode: i32,
    custom_cpu_fan: f32,
    custom_gpu_fan: f32,
    active_tab: i32,
    gpu_mode: i32,
    usb_charge_on: bool,
    usb_charge_threshold: i32,
    bluelight_on: bool,
    bluelight_level: i32,
    bat_limit_80: bool,
    lcd_overdrive: bool,
    winkey_lock: bool,
    kb_timeout: bool,
    autostart_enabled: bool,
    legacy_nitro_disabled: bool,
    rgb_subtab: i32,
    rgb_zone_mask: u8,
    rgb_effect: i32,
    rgb_direction: i32,
    hsv_h: f32,
    hsv_s: f32,
    hsv_v: f32,
    rgb_brightness: f32,
    rgb_speed: f32,
    zone_colors: [(u8, u8, u8); 4],
    last_profile_change: Instant,
    logs: Arc<Mutex<Vec<String>>>,
}

impl AppState {
    fn push_log(&self, msg: impl Into<String>) {
        if let Ok(mut g) = self.logs.lock() {
            g.push(msg.into());
            if g.len() > 120 {
                let n = g.len() - 120;
                g.drain(0..n);
            }
        }
    }

    fn recent_log_text(&self) -> String {
        if let Ok(g) = self.logs.lock() {
            let start = g.len().saturating_sub(18);
            g[start..].join("\n")
        } else {
            String::new()
        }
    }

    fn current_rgb(&self) -> (u8, u8, u8) {
        hsv_to_rgb(self.hsv_h, self.hsv_s, self.hsv_v)
    }

    fn save_settings(&self) {
        let cfg = SavedConfig {
            is_tr: self.is_tr,
            active_profile: self.active_profile as u8,
            active_fan_mode: self.active_fan_mode,
            custom_cpu_fan: self.custom_cpu_fan,
            custom_gpu_fan: self.custom_gpu_fan,
            ultra_auto_enabled: self.ultra.switch_enabled,
            bluelight_on: self.bluelight_on,
            bluelight_level: self.bluelight_level,
            lcd_overdrive: self.lcd_overdrive,
            winkey_lock: self.winkey_lock,
            kb_timeout: self.kb_timeout,
            rgb_subtab: self.rgb_subtab,
            rgb_zone_mask: self.rgb_zone_mask,
            rgb_effect: self.rgb_effect,
            rgb_direction: self.rgb_direction,
            hsv_h: self.hsv_h,
            hsv_s: self.hsv_s,
            hsv_v: self.hsv_v,
            rgb_brightness: self.rgb_brightness,
            rgb_speed: self.rgb_speed,
            zone_colors: self.zone_colors,
        };
        save_config(&cfg);
    }

    fn apply_rgb_hw(&mut self) {
        let (r, g, b) = self.current_rgb();
        let br = self.rgb_brightness.clamp(0.0, 100.0) as u8;
        let spd = self.rgb_speed.clamp(1.0, 9.0) as u8;
        let dir = self.rgb_direction as u8;
        self.ultra.saved_kb_brightness = br;
        self.ultra.saved_kb_rgb = (r, g, b);

        if self.rgb_subtab == 1 || self.rgb_effect == 0 {
            // IMPORTANT: Switch EC to Static mode & set brightness FIRST,
            // THEN write each of the 4 zones individually so SetGamingKBBacklight
            // does NOT overwrite the other zones!
            let (z0r, z0g, z0b) = self.zone_colors[0];
            let _ = self.hw.set_kb_effect(0, spd, br, dir, z0r, z0g, z0b);
            for i in 0..4 {
                let (zr, zg, zb) = self.zone_colors[i];
                let _ = self.hw.set_kb_zone_color(1u8 << (i as u8), zr, zg, zb);
            }
        } else {
            let _ = self
                .hw
                .set_kb_effect(self.rgb_effect as u8, spd, br, dir, r, g, b);
        }
    }

    /// Re-applies all persisted RGB/hardware settings after a reboot or service launch.
    fn restore_saved_hardware(&mut self) {
        let br = self.rgb_brightness.clamp(0.0, 100.0) as u8;
        let spd = self.rgb_speed.clamp(1.0, 9.0) as u8;
        let dir = self.rgb_direction as u8;
        let (r, g, b) = self.current_rgb();
        self.ultra.saved_kb_brightness = br;
        self.ultra.saved_kb_rgb = (r, g, b);

        // 1. Restore Keyboard RGB (Static mode + brightness FIRST, then all 4 zones!)
        if self.rgb_subtab == 1 || self.rgb_effect == 0 {
            let (zr, zg, zb) = self.zone_colors[0];
            let _ = self.hw.set_kb_effect(0, spd, br, dir, zr, zg, zb);
            for i in 0..4 {
                let (cr, cg, cb) = self.zone_colors[i];
                let _ = self.hw.set_kb_zone_color(1u8 << (i as u8), cr, cg, cb);
            }
        } else {
            let _ = self
                .hw
                .set_kb_effect(self.rgb_effect as u8, spd, br, dir, r, g, b);
        }

        // 2. Restore Bluelight, Overdrive, WinKey Lock, 30s Timeout
        if self.bluelight_on {
            let _ = apply_bluelight_shield(true, self.bluelight_level);
        }
        let _ = self.hw.set_lcd_overdrive(self.lcd_overdrive);
        let _ = self.hw.set_winkey_lock(self.winkey_lock);
        let _ = self.hw.set_kb_timeout(self.kb_timeout);

        // 3. Restore Fan Mode
        match self.active_fan_mode {
            1 => {
                let _ = self.hw.set_fan_mode(FanMode::Max);
            }
            2 => {
                let _ = self
                    .hw
                    .set_custom_fan_speed(self.custom_cpu_fan as i32, self.custom_gpu_fan as i32);
            }
            _ => {}
        }

        // 4. Restore Thermal Profile or engage Ultra Low Power if booted on battery
        let sys = self.sys.read();
        if self.ultra.switch_enabled && !sys.is_plugged_in {
            self.engage_ultra_low();
        } else {
            let mut target = self.active_profile;
            if target == ThermalProfile::Turbo && !sys.is_plugged_in {
                target = ThermalProfile::Balanced;
                self.active_profile = target;
            }
            let _ = self.hw.set_thermal_profile(target);
            self.last_profile_change = Instant::now();
        }
    }

    fn engage_ultra_low(&mut self) {
        if self.ultra.currently_engaged {
            return;
        }
        let disp = get_display_info();
        if disp.current_hz > 60 {
            self.ultra.saved_ac_hz = disp.current_hz;
        }
        self.ultra.saved_profile_byte = self.active_profile as u8;
        self.ultra.saved_lcd_overdrive = self.lcd_overdrive;

        let hz_ok = set_refresh_rate(self.ultra.target_low_hz);
        apply_ultra_low_power_os(true);
        let _ = self.hw.set_lcd_overdrive(false);
        if !self.hw.set_thermal_profile(ThermalProfile::Eco) {
            let _ = self.hw.set_thermal_profile(ThermalProfile::Quiet);
        }
        self.hw.set_fan_mode(FanMode::Auto);
        let (r, g, b) = self.ultra.saved_kb_rgb;
        self.hw.set_kb_effect(0, 5, 0, 1, r, g, b);

        self.active_profile = ThermalProfile::Quiet;
        self.last_profile_change = Instant::now();
        self.ultra.currently_engaged = true;
        self.push_log(format!(
            "ULTRA LOW POWER ON: {}Hz (ok={}), Eco, Max CPU 50%, Overdrive/RGB OFF",
            self.ultra.target_low_hz, hz_ok
        ));
    }

    fn disengage_ultra_low(&mut self) {
        if !self.ultra.currently_engaged {
            return;
        }
        let hz_ok = set_refresh_rate(self.ultra.saved_ac_hz);
        apply_ultra_low_power_os(false);
        let _ = self.hw.set_lcd_overdrive(self.ultra.saved_lcd_overdrive);
        let restore_prof = ThermalProfile::from_byte(self.ultra.saved_profile_byte)
            .unwrap_or(ThermalProfile::Balanced);
        let _ = self.hw.set_thermal_profile(restore_prof);

        // Restore exact saved 4-zone or effect lighting!
        let br = self.rgb_brightness.clamp(0.0, 100.0) as u8;
        let spd = self.rgb_speed.clamp(1.0, 9.0) as u8;
        let dir = self.rgb_direction as u8;
        if self.rgb_subtab == 1 || self.rgb_effect == 0 {
            let (zr, zg, zb) = self.zone_colors[0];
            self.hw.set_kb_effect(0, spd, br, dir, zr, zg, zb);
            for i in 0..4 {
                let (cr, cg, cb) = self.zone_colors[i];
                let _ = self.hw.set_kb_zone_color(1u8 << (i as u8), cr, cg, cb);
            }
        } else {
            let (r, g, b) = self.current_rgb();
            self.hw
                .set_kb_effect(self.rgb_effect as u8, spd, br, dir, r, g, b);
        }

        self.active_profile = restore_prof;
        self.last_profile_change = Instant::now();
        self.ultra.currently_engaged = false;
        self.push_log(format!(
            "AC RESTORED: {}Hz (ok={}), {}, Overdrive/RGB Restored",
            self.ultra.saved_ac_hz,
            hz_ok,
            restore_prof.label(self.is_tr)
        ));
    }
}

fn sync_rgb_to_ui(ui: &MainWindow, st: &AppState) {
    let (pr, pg, pb) = hsv_to_rgb(st.hsv_h, 1.0, 1.0);
    let (r, g, b) = st.current_rgb();
    ui.set_hsv_h(st.hsv_h);
    ui.set_hsv_s(st.hsv_s);
    ui.set_hsv_v(st.hsv_v);
    ui.set_hue_pure_color(Color::from_rgb_u8(pr, pg, pb));
    ui.set_picked_color(Color::from_rgb_u8(r, g, b));
    ui.set_picked_hex(SharedString::from(format!("#{:02X}{:02X}{:02X}", r, g, b)));
    ui.set_rgb_r(r as i32);
    ui.set_rgb_g(g as i32);
    ui.set_rgb_b(b as i32);
    ui.set_z1_color(Color::from_rgb_u8(
        st.zone_colors[0].0,
        st.zone_colors[0].1,
        st.zone_colors[0].2,
    ));
    ui.set_z2_color(Color::from_rgb_u8(
        st.zone_colors[1].0,
        st.zone_colors[1].1,
        st.zone_colors[1].2,
    ));
    ui.set_z3_color(Color::from_rgb_u8(
        st.zone_colors[2].0,
        st.zone_colors[2].1,
        st.zone_colors[2].2,
    ));
    ui.set_z4_color(Color::from_rgb_u8(
        st.zone_colors[3].0,
        st.zone_colors[3].1,
        st.zone_colors[3].2,
    ));
}

fn read_zone_mask_from_ui(u: &MainWindow) -> u8 {
    let mut mask = 0u8;
    if u.get_z1_selected() { mask |= 1 << 0; }
    if u.get_z2_selected() { mask |= 1 << 1; }
    if u.get_z3_selected() { mask |= 1 << 2; }
    if u.get_z4_selected() { mask |= 1 << 3; }
    if mask == 0 { 0x0F } else { mask }
}

fn update_zone_color_cache(st: &mut AppState) {
    let c = st.current_rgb();
    if st.rgb_subtab == 0 {
        st.zone_colors = [c, c, c, c];
    } else {
        let mask = if st.rgb_zone_mask == 0 { 0x0F } else { st.rgb_zone_mask };
        for i in 0..4 {
            if (mask & (1 << i)) != 0 {
                st.zone_colors[i] = c;
            }
        }
    }
}

fn sync_all_to_ui(ui: &MainWindow, st: &mut AppState) {
    let sys = st.sys.read();
    let acer = st.hw.read_sensors();
    let gpu = st.nvml.read();
    let disp = get_display_info();
    let gpu_temp = if gpu.available {
        gpu.temp_c
    } else {
        acer.gpu_temp_c
    };

    ui.set_lang_index(if st.is_tr { 1 } else { 0 });
    ui.set_device_model(SharedString::from(st.device_model.as_str()));
    ui.set_active_tab(st.active_tab);
    ui.set_active_profile(st.active_profile.ui_index());
    ui.set_active_profile_name(SharedString::from(st.active_profile.label(st.is_tr)));
    ui.set_active_fan_mode(st.active_fan_mode);
    ui.set_custom_cpu_fan(st.custom_cpu_fan);
    ui.set_custom_gpu_fan(st.custom_gpu_fan);

    ui.set_ultra_auto_enabled(st.ultra.switch_enabled);
    ui.set_ultra_currently_active(st.ultra.currently_engaged);
    let status_str = format_ultra_status(
        st.is_tr,
        st.ultra.switch_enabled,
        st.ultra.currently_engaged,
        disp.current_hz,
        st.ultra.target_low_hz,
    );
    ui.set_ultra_status_text(SharedString::from(status_str));

    ui.set_rgb_subtab(st.rgb_subtab);
    ui.set_z1_selected((st.rgb_zone_mask & 1) != 0);
    ui.set_z2_selected((st.rgb_zone_mask & 2) != 0);
    ui.set_z3_selected((st.rgb_zone_mask & 4) != 0);
    ui.set_z4_selected((st.rgb_zone_mask & 8) != 0);
    ui.set_rgb_effect(st.rgb_effect);
    ui.set_rgb_direction(st.rgb_direction);
    ui.set_rgb_brightness(st.rgb_brightness);
    ui.set_rgb_speed(st.rgb_speed);
    sync_rgb_to_ui(ui, st);

    ui.set_gpu_mode(st.gpu_mode);
    ui.set_usb_charge_on(st.usb_charge_on);
    ui.set_usb_charge_threshold(st.usb_charge_threshold);
    ui.set_bluelight_on(st.bluelight_on);
    ui.set_bluelight_level(st.bluelight_level);
    ui.set_bat_limit_80(st.bat_limit_80);
    ui.set_lcd_overdrive(st.lcd_overdrive);
    ui.set_winkey_lock(st.winkey_lock);
    ui.set_kb_timeout(st.kb_timeout);
    ui.set_autostart_enabled(st.autostart_enabled);
    ui.set_legacy_nitro_disabled(st.legacy_nitro_disabled);

    ui.set_cpu_temp(acer.cpu_temp_c);
    ui.set_cpu_load(sys.cpu_load_pct);
    ui.set_cpu_mhz(sys.cpu_mhz);
    ui.set_gpu_temp(gpu_temp);
    ui.set_sys_temp(acer.sys_temp_c);
    ui.set_gpu_load(gpu.util_pct);
    ui.set_gpu_mhz(gpu.clock_mhz);
    ui.set_gpu_watt_text(SharedString::from(if gpu.available {
        format!("{:.0}W", gpu.power_watts)
    } else {
        "0W".to_string()
    }));
    ui.set_cpu_rpm(acer.cpu_fan_rpm);
    ui.set_gpu_rpm(acer.gpu_fan_rpm);
    ui.set_ram_pct(sys.ram_pct);
    ui.set_ram_text(SharedString::from(format!(
        "{:.1} / {:.1} GB",
        sys.ram_used_gb, sys.ram_total_gb
    )));
    ui.set_battery_pct(sys.battery_pct);
    ui.set_is_plugged_in(sys.is_plugged_in);
    ui.set_display_hz(disp.current_hz as i32);
    ui.set_min_hz(st.ultra.target_low_hz as i32);
    ui.set_max_hz(st.ultra.saved_ac_hz as i32);
    ui.set_self_ram_text(SharedString::from(format!("{:.1} MB", sys.self_ram_mb)));
    ui.set_log_text(SharedString::from(st.recent_log_text()));
}

/// Finds the visible Slint UI HWND belonging to this process.
fn find_own_visible_hwnd() -> Option<HWND> {
    struct SearchCtx {
        pid: u32,
        found: Option<HWND>,
    }
    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut SearchCtx);
        let mut wnd_pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut wnd_pid));
        if wnd_pid == ctx.pid && IsWindowVisible(hwnd).as_bool() {
            ctx.found = Some(hwnd);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut ctx = SearchCtx {
        pid: std::process::id(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut SearchCtx as isize));
    }
    ctx.found
}

fn is_nitrolite_foreground() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        pid == std::process::id() && IsWindowVisible(fg).as_bool()
    }
}

fn format_ultra_status(
    is_tr: bool,
    switch_enabled: bool,
    engaged: bool,
    cur_hz: u32,
    low_hz: u32,
) -> String {
    if is_tr {
        if !switch_enabled {
            "Devre dışı — pil/priz geçişinde işlem yapılmaz".to_string()
        } else if engaged {
            format!("Pilde aktif • {} Hz • Eco • Overdrive & RGB kapalı", cur_hz)
        } else {
            format!("Prizde ({} Hz) • Pilde {} Hz + Eco otomatik açılır", cur_hz, low_hz)
        }
    } else if !switch_enabled {
        "Disabled — no automatic battery switching".to_string()
    } else if engaged {
        format!("Active on battery • {} Hz • Eco • Overdrive & RGB off", cur_hz)
    } else {
        format!("On AC ({} Hz) • Auto-switches to {} Hz + Eco on battery", cur_hz, low_hz)
    }
}

fn focus_nitrolite_window() {
    if let Some(hwnd) = find_own_visible_hwnd() {
        apply_window_icon(hwnd);
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

fn show_main_window(ui: &MainWindow, state: &Rc<RefCell<AppState>>, win_visible: &Rc<Cell<bool>>) {
    {
        let mut st = state.borrow_mut();
        sync_all_to_ui(ui, &mut st);
    }
    let _ = ui.show();
    win_visible.set(true);
    focus_nitrolite_window();
    Timer::single_shot(Duration::from_millis(40), move || {
        focus_nitrolite_window();
    });
}

fn hide_main_window(ui: &MainWindow, state: &Rc<RefCell<AppState>>, win_visible: &Rc<Cell<bool>>) {
    state.borrow_mut().active_tab = ui.get_active_tab();
    let _ = ui.hide();
    win_visible.set(false);
    trim_working_set();
}

fn main() -> Result<(), slint::PlatformError> {
    std::panic::set_hook(Box::new(|info| {
        if let Ok(mut exe) = std::env::current_exe() {
            exe.set_file_name("nitrolite-crash.log");
            let _ = std::fs::write(exe, format!("NitroLite panic: {}\n", info));
        }
    }));

    let start_minimized = std::env::args().any(|a| a.eq_ignore_ascii_case("--tray"));

    // 1. Single-instance check (ZERO UAC prompt when service is already running!)
    if notify_existing_instance(!start_minimized) {
        return Ok(());
    }

    // 2. If service is NOT running yet and we are not elevated, request elevation once
    //    (When launched via Scheduled Task at Windows logon, we are already elevated -> zero UAC!)
    if !is_elevated() {
        let arg = if start_minimized { "--tray" } else { "" };
        if relaunch_elevated(arg) {
            return Ok(());
        }
    }

    // Create ONE Slint window upfront (hidden in --tray mode so zero drawing happens,
    // and never dropped so winit's event loop & timers stay 100% alive forever!).
    let ui = MainWindow::new()?;
    let win_visible = Rc::new(Cell::new(!start_minimized));

    let logs = Arc::new(Mutex::new(vec![
        "NitroLite servisi baslatildi.".to_string(),
    ]));

    let hw = AcerHardware::new(Arc::clone(&logs));
    let fw_profile = hw.get_thermal_profile().unwrap_or(ThermalProfile::Balanced);
    let initial_bat80 = hw.get_battery_limit_80().unwrap_or(false);
    let initial_kb_timeout = hw.get_kb_timeout().unwrap_or(false);
    let initial_usb = hw.get_usb_charging().unwrap_or(0);
    let initial_gpu_mode = hw.get_gpu_mode().unwrap_or(1);
    let initial_autostart = is_autostart_enabled();
    let initial_legacy_off = is_legacy_nitrosense_disabled();

    let saved = load_config();
    let has_saved = saved.is_some();
    let cfg = saved.unwrap_or_default();

    let mut ultra = UltraPowerController::new();
    ultra.switch_enabled = cfg.ultra_auto_enabled;

    let initial_profile = if has_saved {
        ThermalProfile::from_byte(cfg.active_profile).unwrap_or(fw_profile)
    } else {
        fw_profile
    };

    let state = Rc::new(RefCell::new(AppState {
        is_tr: cfg.is_tr,
        device_model: detect_device_model(),
        hw,
        nvml: NvmlMonitor::new(),
        sys: SysMonitor::new(),
        ultra,
        active_profile: initial_profile,
        active_fan_mode: cfg.active_fan_mode,
        custom_cpu_fan: cfg.custom_cpu_fan,
        custom_gpu_fan: cfg.custom_gpu_fan,
        active_tab: 0,
        gpu_mode: initial_gpu_mode,
        usb_charge_on: initial_usb > 0,
        usb_charge_threshold: if initial_usb > 0 { initial_usb } else { 10 },
        bluelight_on: cfg.bluelight_on,
        bluelight_level: cfg.bluelight_level,
        bat_limit_80: initial_bat80,
        lcd_overdrive: cfg.lcd_overdrive,
        winkey_lock: cfg.winkey_lock,
        kb_timeout: if has_saved {
            cfg.kb_timeout
        } else {
            initial_kb_timeout
        },
        autostart_enabled: initial_autostart,
        legacy_nitro_disabled: initial_legacy_off,
        rgb_subtab: cfg.rgb_subtab,
        rgb_zone_mask: cfg.rgb_zone_mask,
        rgb_effect: cfg.rgb_effect,
        rgb_direction: cfg.rgb_direction,
        hsv_h: cfg.hsv_h,
        hsv_s: cfg.hsv_s,
        hsv_v: cfg.hsv_v,
        rgb_brightness: cfg.rgb_brightness,
        rgb_speed: cfg.rgb_speed,
        zone_colors: cfg.zone_colors,
        last_profile_change: Instant::now() - Duration::from_secs(10),
        logs,
    }));

    set_tray_language(cfg.is_tr);

    // Restore persisted keyboard colors, lighting effect, and settings to hardware on boot!
    if has_saved {
        state.borrow_mut().restore_saved_hardware();
    }

    // Bind Window Close / Hide -> Hide cleanly (never exit service!)
    {
        let st_rc = Rc::clone(&state);
        let vis_rc = Rc::clone(&win_visible);
        let ui_weak = ui.as_weak();
        ui.window().on_close_requested(move || {
            if let Some(u) = ui_weak.upgrade() {
                st_rc.borrow_mut().active_tab = u.get_active_tab();
            }
            vis_rc.set(false);
            trim_working_set();
            CloseRequestResponse::HideWindow
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let vis_rc = Rc::clone(&win_visible);
        let ui_weak = ui.as_weak();
        ui.on_hide_to_tray(move || {
            if let Some(u) = ui_weak.upgrade() {
                hide_main_window(&u, &st_rc, &vis_rc);
            }
        });
    }

    // --- Hardware Callbacks (all persist to settings.ini!) ---
    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_select_profile(move |idx| {
            let prof = ThermalProfile::from_ui_index(idx);
            let mut st = st_rc.borrow_mut();
            st.active_profile = prof;
            st.last_profile_change = Instant::now();
            if !st.ultra.currently_engaged {
                st.ultra.saved_profile_byte = prof as u8;
            }
            let _ = st.hw.set_thermal_profile(prof);
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                u.set_active_profile_name(SharedString::from(prof.label(st.is_tr)));
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_set_gpu_mode(move |mode| {
            let mut st = st_rc.borrow_mut();
            st.gpu_mode = mode;
            let ok = st.hw.set_gpu_mode(mode);
            let lbl = match mode {
                0 => "Optimus (Hibrit)",
                1 => "Yalnizca NVIDIA GPU",
                _ => "Otomatik Secim",
            };
            st.push_log(format!(
                "GPU Calisma Modu -> {} (ok={}, yeniden baslatma sonrasi aktif)",
                lbl, ok
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_set_usb_charge(move |on, threshold| {
            let mut st = st_rc.borrow_mut();
            st.usb_charge_on = on;
            st.usb_charge_threshold = threshold;
            let val = if on { threshold } else { 0 };
            let ok = st.hw.set_usb_charging(val);
            st.push_log(format!(
                "Kapatma USB Sarj -> {} (ok={})",
                if on {
                    format!("%{}", threshold)
                } else {
                    "Kapali".into()
                },
                ok
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_set_bluelight(move |on, level| {
            let mut st = st_rc.borrow_mut();
            st.bluelight_on = on;
            st.bluelight_level = level;
            let ok = apply_bluelight_shield(on, level);
            st.save_settings();
            st.push_log(format!(
                "Bluelight Shield -> {} (seviye={}, ok={})",
                if on { "Acik" } else { "Kapali" },
                level,
                ok
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_select_fan_mode(move |idx| {
            let mut st = st_rc.borrow_mut();
            st.active_fan_mode = idx;
            let mode = match idx {
                1 => FanMode::Max,
                2 => FanMode::Custom,
                _ => FanMode::Auto,
            };
            let _ = st.hw.set_fan_mode(mode);
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_apply_custom_fan(move |cpu, gpu| {
            let mut st = st_rc.borrow_mut();
            st.active_fan_mode = 2;
            st.custom_cpu_fan = cpu as f32;
            st.custom_gpu_fan = gpu as f32;
            let _ = st.hw.set_custom_fan_speed(cpu, gpu);
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_toggle_ultra_auto(move |enabled| {
            let mut st = st_rc.borrow_mut();
            st.ultra.switch_enabled = enabled;
            let sys = st.sys.read();
            if enabled {
                st.push_log("Ultra Dusuk Pil Modu: ACIK.");
                if !sys.is_plugged_in {
                    st.engage_ultra_low();
                }
            } else {
                st.push_log("Ultra Dusuk Pil Modu: KAPALI.");
                if st.ultra.currently_engaged {
                    st.disengage_ultra_low();
                }
            }
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                sync_all_to_ui(&u, &mut st);
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_set_manual_hz(move |hz| {
            let ok = set_refresh_rate(hz as u32);
            let mut st = st_rc.borrow_mut();
            if hz > 60 {
                st.ultra.saved_ac_hz = hz as u32;
            }
            st.push_log(format!(
                "Ekran yenileme hizi {}Hz -> {}",
                hz,
                if ok { "OK" } else { "HATA" }
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_display_hz(get_display_info().current_hz as i32);
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    // Modern HSV Color Picker callback
    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_hsv_changed(move |h, s, v, apply_now| {
            let mut st = st_rc.borrow_mut();
            if let Some(u) = ui_weak.upgrade() {
                st.rgb_subtab = u.get_rgb_subtab();
                st.rgb_zone_mask = read_zone_mask_from_ui(&u);
                st.rgb_effect = u.get_rgb_effect();
                st.rgb_direction = u.get_rgb_direction();
                st.rgb_brightness = u.get_rgb_brightness();
                st.rgb_speed = u.get_rgb_speed();
            }
            st.hsv_h = h;
            st.hsv_s = s;
            st.hsv_v = v;
            update_zone_color_cache(&mut st);
            if apply_now {
                st.apply_rgb_hw();
                st.save_settings();
            }
            if let Some(u) = ui_weak.upgrade() {
                sync_rgb_to_ui(&u, &st);
                if apply_now {
                    u.set_log_text(SharedString::from(st.recent_log_text()));
                }
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_preset_rgb_selected(move |r, g, b| {
            let mut st = st_rc.borrow_mut();
            if let Some(u) = ui_weak.upgrade() {
                st.rgb_subtab = u.get_rgb_subtab();
                st.rgb_zone_mask = read_zone_mask_from_ui(&u);
                st.rgb_effect = u.get_rgb_effect();
                st.rgb_direction = u.get_rgb_direction();
                st.rgb_brightness = u.get_rgb_brightness();
                st.rgb_speed = u.get_rgb_speed();
            }
            let (h, s, v) = rgb_to_hsv(r as u8, g as u8, b as u8);
            st.hsv_h = h;
            st.hsv_s = s;
            st.hsv_v = v;
            update_zone_color_cache(&mut st);
            st.apply_rgb_hw();
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                sync_rgb_to_ui(&u, &st);
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_apply_rgb_now(move || {
            let mut st = st_rc.borrow_mut();
            if let Some(u) = ui_weak.upgrade() {
                st.rgb_subtab = u.get_rgb_subtab();
                st.rgb_zone_mask = read_zone_mask_from_ui(&u);
                st.rgb_effect = u.get_rgb_effect();
                st.rgb_direction = u.get_rgb_direction();
                st.rgb_brightness = u.get_rgb_brightness();
                st.rgb_speed = u.get_rgb_speed();
            }
            update_zone_color_cache(&mut st);
            st.apply_rgb_hw();
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                sync_rgb_to_ui(&u, &st);
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_toggle_bat_80(move |on| {
            let mut st = st_rc.borrow_mut();
            st.bat_limit_80 = on;
            let _ = st.hw.set_battery_limit_80(on);
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        ui.on_toggle_overdrive(move |on| {
            let mut st = st_rc.borrow_mut();
            st.lcd_overdrive = on;
            let _ = st.hw.set_lcd_overdrive(on);
            st.save_settings();
        });
    }

    {
        let st_rc = Rc::clone(&state);
        ui.on_toggle_winkey(move |on| {
            let mut st = st_rc.borrow_mut();
            st.winkey_lock = on;
            let _ = st.hw.set_winkey_lock(on);
            st.save_settings();
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_toggle_kb_timeout(move |on| {
            let mut st = st_rc.borrow_mut();
            st.kb_timeout = on;
            let ok = st.hw.set_kb_timeout(on);
            st.save_settings();
            st.push_log(format!(
                "30sn klavye aydinlatma -> {} (ok={})",
                if on { "Acik" } else { "Kapali" },
                ok
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_toggle_autostart(move |on| {
            let mut st = st_rc.borrow_mut();
            st.autostart_enabled = on;
            let ok = set_autostart(on);
            st.push_log(format!(
                "Otomatik servis baslatma ({}) -> {}",
                on,
                if ok { "OK" } else { "HATA" }
            ));
            if let Some(u) = ui_weak.upgrade() {
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_toggle_legacy_nitro(move |disable| {
            let mut st = st_rc.borrow_mut();
            let _ = set_legacy_nitrosense_disabled(disable);
            st.legacy_nitro_disabled = is_legacy_nitrosense_disabled();
            st.push_log(if disable {
                "Eski NitroSense servisleri kapatildi — Nitro ve Mod tuslari artik NitroLite kontrolunde!"
            } else {
                "Eski NitroSense servisleri yeniden etkinlestirildi."
            });
            if let Some(u) = ui_weak.upgrade() {
                u.set_legacy_nitro_disabled(st.legacy_nitro_disabled);
                u.set_log_text(SharedString::from(st.recent_log_text()));
            }
        });
    }

    {
        let st_rc = Rc::clone(&state);
        let ui_weak = ui.as_weak();
        ui.on_set_language(move |idx| {
            let is_tr = idx == 1;
            let mut st = st_rc.borrow_mut();
            st.is_tr = is_tr;
            set_tray_language(is_tr);
            st.save_settings();
            if let Some(u) = ui_weak.upgrade() {
                sync_all_to_ui(&u, &mut st);
            }
        });
    }

    {
        ui.on_reboot_now(move || {
            reboot_system_now();
        });
    }

    // Show immediately if not launched with --tray
    if !start_minimized {
        show_main_window(&ui, &state, &win_visible);
    } else {
        trim_working_set();
    }

    // Spawn WMI APGeEvent listener & Raw Input hotkey listener
    let (hw_tx, hw_rx) = mpsc::channel::<HwEvent>();
    hardware::spawn_acer_event_listener(hw_tx.clone());
    hotkeys::spawn_keyboard_hook(hw_tx);

    // Spawn Native Win32 System Tray
    let (tray_tx, tray_rx) = mpsc::channel::<TrayAction>();
    spawn_tray(tray_tx);

    // --- Fast Event Timer (50ms): Physical Keys + Tray (always active even when hidden!) ---
    let event_timer = Timer::default();
    {
        let st_rc = Rc::clone(&state);
        let vis_rc = Rc::clone(&win_visible);
        let ui_weak = ui.as_weak();
        let mut last_mode_press = Instant::now() - Duration::from_secs(5);
        let mut last_nitro_press = Instant::now() - Duration::from_secs(5);

        event_timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let Some(u) = ui_weak.upgrade() else { return };

            while let Ok(ev) = hw_rx.try_recv() {
                match ev {
                    HwEvent::Log(msg) => {
                        let st = st_rc.borrow();
                        st.push_log(msg);
                        if vis_rc.get() {
                            u.set_log_text(SharedString::from(st.recent_log_text()));
                        }
                    }
                    HwEvent::ModeButtonPressed => {
                        if last_mode_press.elapsed() < Duration::from_millis(220) {
                            continue;
                        }
                        last_mode_press = Instant::now();

                        let mut st = st_rc.borrow_mut();
                        let fw_before = st.hw.get_thermal_profile_silent();
                        if let Some(fw_p) = fw_before {
                            if fw_p != st.active_profile
                                && st.last_profile_change.elapsed() > Duration::from_millis(900)
                            {
                                st.active_profile = fw_p;
                                st.last_profile_change = Instant::now();
                                st.push_log(format!("Mode Key -> {}", fw_p.label(st.is_tr)));
                            } else {
                                let mut next = st.active_profile.next_cycle();
                                if next == ThermalProfile::Turbo && !st.sys.read().is_plugged_in {
                                    next = ThermalProfile::Quiet;
                                }
                                let ok = st.hw.set_thermal_profile(next);
                                if next == ThermalProfile::Turbo && !ok {
                                    next = ThermalProfile::Quiet;
                                    let _ = st.hw.set_thermal_profile(next);
                                }
                                st.active_profile = next;
                                st.last_profile_change = Instant::now();
                                if !st.ultra.currently_engaged {
                                    st.ultra.saved_profile_byte = next as u8;
                                }
                                st.push_log(format!("Mode Key -> {}", next.label(st.is_tr)));
                            }
                        } else {
                            let next = st.active_profile.next_cycle();
                            let _ = st.hw.set_thermal_profile(next);
                            st.active_profile = next;
                            st.last_profile_change = Instant::now();
                            st.push_log(format!("Mode Key -> {}", next.label(st.is_tr)));
                        }
                        st.save_settings();

                        if vis_rc.get() {
                            u.set_active_profile(st.active_profile.ui_index());
                            u.set_active_profile_name(SharedString::from(
                                st.active_profile.label(st.is_tr),
                            ));
                            u.set_log_text(SharedString::from(st.recent_log_text()));
                        }
                    }
                    HwEvent::NitroSenseButtonPressed => {
                        if last_nitro_press.elapsed() < Duration::from_millis(250) {
                            continue;
                        }
                        last_nitro_press = Instant::now();

                        if vis_rc.get() {
                            if is_nitrolite_foreground() {
                                hide_main_window(&u, &st_rc, &vis_rc);
                            } else {
                                focus_nitrolite_window();
                            }
                        } else {
                            show_main_window(&u, &st_rc, &vis_rc);
                        }
                    }
                }
            }

            while let Ok(act) = tray_rx.try_recv() {
                match act {
                    TrayAction::ShowWindow => {
                        show_main_window(&u, &st_rc, &vis_rc);
                    }
                    TrayAction::ToggleWindow => {
                        if vis_rc.get() {
                            hide_main_window(&u, &st_rc, &vis_rc);
                        } else {
                            show_main_window(&u, &st_rc, &vis_rc);
                        }
                    }
                    TrayAction::SetProfile(p) => {
                        let mut st = st_rc.borrow_mut();
                        st.active_profile = p;
                        st.last_profile_change = Instant::now();
                        let _ = st.hw.set_thermal_profile(p);
                        st.save_settings();
                        if vis_rc.get() {
                            u.set_active_profile(p.ui_index());
                            u.set_active_profile_name(SharedString::from(p.label(st.is_tr)));
                        }
                    }
                    TrayAction::SetFan(m) => {
                        let mut st = st_rc.borrow_mut();
                        st.active_fan_mode = m as i32;
                        let _ = st.hw.set_fan_mode(m);
                        st.save_settings();
                        if vis_rc.get() {
                            u.set_active_fan_mode(m as i32);
                        }
                    }
                    TrayAction::ToggleUltraSwitch => {
                        let mut st = st_rc.borrow_mut();
                        let next = !st.ultra.switch_enabled;
                        st.ultra.switch_enabled = next;
                        let sys = st.sys.read();
                        if next && !sys.is_plugged_in {
                            st.engage_ultra_low();
                        } else if !next && st.ultra.currently_engaged {
                            st.disengage_ultra_low();
                        }
                        st.save_settings();
                        if vis_rc.get() {
                            sync_all_to_ui(&u, &mut st);
                        }
                    }
                    TrayAction::Exit => {
                        remove_tray_icon();
                        let _ = slint::quit_event_loop();
                    }
                }
            }
        });
    }

    // --- Telemetry, Firmware Profile Sync & Auto-Battery Timer (2s) ---
    let telemetry_timer = Timer::default();
    {
        let st_rc = Rc::clone(&state);
        let vis_rc = Rc::clone(&win_visible);
        let ui_weak = ui.as_weak();
        telemetry_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
            let mut st = st_rc.borrow_mut();
            let sys = st.sys.read();

            // 1. Auto-Battery Ultra Low Power Engine (works even when hidden!)
            if st.ultra.switch_enabled {
                if !sys.is_plugged_in && !st.ultra.currently_engaged {
                    st.engage_ultra_low();
                } else if sys.is_plugged_in && st.ultra.currently_engaged {
                    st.disengage_ultra_low();
                }
            }

            // 2. Sync active thermal profile from BIOS/WMI (with grace window after manual/button switch)
            if st.last_profile_change.elapsed() > Duration::from_millis(1800) {
                if let Some(fw_prof) = st.hw.get_thermal_profile_silent() {
                    if fw_prof != st.active_profile {
                        st.active_profile = fw_prof;
                    }
                }
            }

            let acer = st.hw.read_sensors();
            let gpu = st.nvml.read();
            let disp = get_display_info();
            let gpu_temp = if gpu.available {
                gpu.temp_c
            } else {
                acer.gpu_temp_c
            };

            // 3. Only draw/update UI when the window is actually visible!
            if vis_rc.get() {
                if let Some(u) = ui_weak.upgrade() {
                    u.set_active_profile(st.active_profile.ui_index());
                    u.set_active_profile_name(SharedString::from(st.active_profile.label(st.is_tr)));
                    u.set_cpu_temp(acer.cpu_temp_c);
                    u.set_cpu_load(sys.cpu_load_pct);
                    u.set_cpu_mhz(sys.cpu_mhz);
                    u.set_gpu_temp(gpu_temp);
                    u.set_sys_temp(acer.sys_temp_c);
                    u.set_gpu_load(gpu.util_pct);
                    u.set_gpu_mhz(gpu.clock_mhz);
                    u.set_gpu_watt_text(SharedString::from(if gpu.available {
                        format!("{:.0}W", gpu.power_watts)
                    } else {
                        "0W".to_string()
                    }));
                    u.set_cpu_rpm(acer.cpu_fan_rpm);
                    u.set_gpu_rpm(acer.gpu_fan_rpm);
                    u.set_ram_pct(sys.ram_pct);
                    u.set_ram_text(SharedString::from(format!(
                        "{:.1} / {:.1} GB",
                        sys.ram_used_gb, sys.ram_total_gb
                    )));
                    u.set_battery_pct(sys.battery_pct);
                    u.set_is_plugged_in(sys.is_plugged_in);
                    u.set_display_hz(disp.current_hz as i32);
                    u.set_min_hz(st.ultra.target_low_hz as i32);
                    u.set_max_hz(st.ultra.saved_ac_hz as i32);
                    u.set_self_ram_text(SharedString::from(format!("{:.1} MB", sys.self_ram_mb)));
                    u.set_ultra_currently_active(st.ultra.currently_engaged);

                    let status_str = format_ultra_status(
                        st.is_tr,
                        st.ultra.switch_enabled,
                        st.ultra.currently_engaged,
                        disp.current_hz,
                        st.ultra.target_low_hz,
                    );
                    u.set_ultra_status_text(SharedString::from(status_str));
                    u.set_log_text(SharedString::from(st.recent_log_text()));
                }
            }

            let tip = format!(
                "NitroLite • CPU {}°C | GPU {}°C | {}Hz | {}",
                acer.cpu_temp_c,
                gpu_temp,
                disp.current_hz,
                if st.ultra.currently_engaged {
                    "Ultra Eco"
                } else {
                    st.active_profile.label(st.is_tr)
                }
            );
            update_tray_tooltip(&tip);
        });
    }

    slint::run_event_loop_until_quit()?;
    remove_tray_icon();
    Ok(())
}
