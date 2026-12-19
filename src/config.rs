use crate::hardware::ThermalProfile;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub struct SavedConfig {
    pub is_tr: bool,
    pub active_profile: u8,
    pub active_fan_mode: i32,
    pub custom_cpu_fan: f32,
    pub custom_gpu_fan: f32,
    pub ultra_auto_enabled: bool,
    pub bluelight_on: bool,
    pub bluelight_level: i32,
    pub lcd_overdrive: bool,
    pub winkey_lock: bool,
    pub kb_timeout: bool,
    pub rgb_subtab: i32,
    pub rgb_zone_mask: u8,
    pub rgb_effect: i32,
    pub rgb_direction: i32,
    pub hsv_h: f32,
    pub hsv_s: f32,
    pub hsv_v: f32,
    pub rgb_brightness: f32,
    pub rgb_speed: f32,
    pub zone_colors: [(u8, u8, u8); 4],
}

impl Default for SavedConfig {
    fn default() -> Self {
        Self {
            is_tr: false, // English default for public release
            active_profile: ThermalProfile::Balanced as u8,
            active_fan_mode: 0,
            custom_cpu_fan: 55.0,
            custom_gpu_fan: 55.0,
            ultra_auto_enabled: true,
            bluelight_on: false,
            bluelight_level: 1,
            lcd_overdrive: false,
            winkey_lock: false,
            kb_timeout: false,
            rgb_subtab: 1,
            rgb_zone_mask: 0x0F,
            rgb_effect: 0,
            rgb_direction: 1,
            hsv_h: 18.0,
            hsv_s: 0.92,
            hsv_v: 1.0,
            rgb_brightness: 100.0,
            rgb_speed: 5.0,
            zone_colors: [(255, 94, 20); 4],
        }
    }
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))?;
    Some(base.join("NitroLite").join("settings.ini"))
}

pub fn load_config() -> Option<SavedConfig> {
    let path = config_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let mut map: HashMap<&str, &str> = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            map.insert(k.trim(), v.trim());
        }
    }

    let mut cfg = SavedConfig::default();
    if let Some(v) = map.get("language") {
        cfg.is_tr = v.eq_ignore_ascii_case("tr");
    }
    if let Some(v) = map.get("active_profile").and_then(|s| s.parse::<u8>().ok()) {
        cfg.active_profile = v;
    }
    if let Some(v) = map.get("active_fan_mode").and_then(|s| s.parse::<i32>().ok()) {
        cfg.active_fan_mode = v;
    }
    if let Some(v) = map.get("custom_cpu_fan").and_then(|s| s.parse::<f32>().ok()) {
        cfg.custom_cpu_fan = v.clamp(0.0, 100.0);
    }
    if let Some(v) = map.get("custom_gpu_fan").and_then(|s| s.parse::<f32>().ok()) {
        cfg.custom_gpu_fan = v.clamp(0.0, 100.0);
    }
    if let Some(v) = map.get("ultra_auto_enabled").and_then(|s| s.parse::<bool>().ok()) {
        cfg.ultra_auto_enabled = v;
    }
    if let Some(v) = map.get("bluelight_on").and_then(|s| s.parse::<bool>().ok()) {
        cfg.bluelight_on = v;
    }
    if let Some(v) = map.get("bluelight_level").and_then(|s| s.parse::<i32>().ok()) {
        cfg.bluelight_level = v.clamp(0, 3);
    }
    if let Some(v) = map.get("lcd_overdrive").and_then(|s| s.parse::<bool>().ok()) {
        cfg.lcd_overdrive = v;
    }
    if let Some(v) = map.get("winkey_lock").and_then(|s| s.parse::<bool>().ok()) {
        cfg.winkey_lock = v;
    }
    if let Some(v) = map.get("kb_timeout").and_then(|s| s.parse::<bool>().ok()) {
        cfg.kb_timeout = v;
    }
    if let Some(v) = map.get("rgb_subtab").and_then(|s| s.parse::<i32>().ok()) {
        cfg.rgb_subtab = v.clamp(0, 1);
    }
    if let Some(v) = map.get("rgb_zone_mask").and_then(|s| s.parse::<u8>().ok()) {
        cfg.rgb_zone_mask = (v & 0x0F).max(1);
    }
    if let Some(v) = map.get("rgb_effect").and_then(|s| s.parse::<i32>().ok()) {
        cfg.rgb_effect = v.clamp(0, 7);
    }
    if let Some(v) = map.get("rgb_direction").and_then(|s| s.parse::<i32>().ok()) {
        cfg.rgb_direction = if v == 2 { 2 } else { 1 };
    }
    if let Some(v) = map.get("hsv_h").and_then(|s| s.parse::<f32>().ok()) {
        cfg.hsv_h = v.clamp(0.0, 360.0);
    }
    if let Some(v) = map.get("hsv_s").and_then(|s| s.parse::<f32>().ok()) {
        cfg.hsv_s = v.clamp(0.0, 1.0);
    }
    if let Some(v) = map.get("hsv_v").and_then(|s| s.parse::<f32>().ok()) {
        cfg.hsv_v = v.clamp(0.0, 1.0);
    }
    if let Some(v) = map.get("rgb_brightness").and_then(|s| s.parse::<f32>().ok()) {
        cfg.rgb_brightness = v.clamp(0.0, 100.0);
    }
    if let Some(v) = map.get("rgb_speed").and_then(|s| s.parse::<f32>().ok()) {
        cfg.rgb_speed = v.clamp(1.0, 9.0);
    }

    for i in 0..4 {
        let key = match i {
            0 => "z1",
            1 => "z2",
            2 => "z3",
            _ => "z4",
        };
        if let Some(s) = map.get(key) {
            let parts: Vec<u8> = s.split(',').filter_map(|p| p.trim().parse::<u8>().ok()).collect();
            if parts.len() == 3 {
                cfg.zone_colors[i] = (parts[0], parts[1], parts[2]);
            }
        }
    }

    Some(cfg)
}

pub fn save_config(cfg: &SavedConfig) {
    let Some(path) = config_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let content = format!(
        "language={}\n\
active_profile={}\n\
active_fan_mode={}\n\
custom_cpu_fan={:.1}\n\
custom_gpu_fan={:.1}\n\
ultra_auto_enabled={}\n\
bluelight_on={}\n\
bluelight_level={}\n\
lcd_overdrive={}\n\
winkey_lock={}\n\
kb_timeout={}\n\
rgb_subtab={}\n\
rgb_zone_mask={}\n\
rgb_effect={}\n\
rgb_direction={}\n\
hsv_h={:.2}\n\
hsv_s={:.4}\n\
hsv_v={:.4}\n\
rgb_brightness={:.1}\n\
rgb_speed={:.1}\n\
z1={},{},{}\n\
z2={},{},{}\n\
z3={},{},{}\n\
z4={},{},{}\n",
        if cfg.is_tr { "tr" } else { "en" },
        cfg.active_profile,
        cfg.active_fan_mode,
        cfg.custom_cpu_fan,
        cfg.custom_gpu_fan,
        cfg.ultra_auto_enabled,
        cfg.bluelight_on,
        cfg.bluelight_level,
        cfg.lcd_overdrive,
        cfg.winkey_lock,
        cfg.kb_timeout,
        cfg.rgb_subtab,
        cfg.rgb_zone_mask,
        cfg.rgb_effect,
        cfg.rgb_direction,
        cfg.hsv_h,
        cfg.hsv_s,
        cfg.hsv_v,
        cfg.rgb_brightness,
        cfg.rgb_speed,
        cfg.zone_colors[0].0, cfg.zone_colors[0].1, cfg.zone_colors[0].2,
        cfg.zone_colors[1].0, cfg.zone_colors[1].1, cfg.zone_colors[1].2,
        cfg.zone_colors[2].0, cfg.zone_colors[2].1, cfg.zone_colors[2].2,
        cfg.zone_colors[3].0, cfg.zone_colors[3].1, cfg.zone_colors[3].2,
    );
    let _ = std::fs::write(path, content);
}
