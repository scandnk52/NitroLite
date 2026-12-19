use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use windows::core::{BSTR, PCWSTR, VARIANT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoInitializeSecurity, CoSetProxyBlanket, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED, COINIT_MULTITHREADED, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayGetElemsize, SafeArrayGetLBound,
    SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Variant::{VT_ARRAY, VT_UI1};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThermalProfile {
    Quiet = 0x00,
    Balanced = 0x01,
    Performance = 0x04,
    Turbo = 0x05,
    Eco = 0x06,
}

impl ThermalProfile {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            0x00 => Some(Self::Quiet),
            0x01 => Some(Self::Balanced),
            0x04 => Some(Self::Performance),
            0x05 => Some(Self::Turbo),
            0x06 => Some(Self::Eco),
            _ => None,
        }
    }

    pub fn next_cycle(self) -> Self {
        match self {
            Self::Quiet | Self::Eco => Self::Balanced,
            Self::Balanced => Self::Performance,
            Self::Performance => Self::Turbo,
            Self::Turbo => Self::Quiet,
        }
    }

    pub fn label(self, is_tr: bool) -> &'static str {
        if is_tr {
            match self {
                Self::Quiet => "Sessiz",
                Self::Balanced => "Dengeli",
                Self::Performance => "Performans",
                Self::Turbo => "Turbo",
                Self::Eco => "Eco",
            }
        } else {
            match self {
                Self::Quiet => "Quiet",
                Self::Balanced => "Balanced",
                Self::Performance => "Performance",
                Self::Turbo => "Turbo",
                Self::Eco => "Eco",
            }
        }
    }

    pub fn ui_index(self) -> i32 {
        match self {
            Self::Quiet | Self::Eco => 0,
            Self::Balanced => 1,
            Self::Performance => 2,
            Self::Turbo => 3,
        }
    }

    pub fn from_ui_index(idx: i32) -> Self {
        match idx {
            0 => Self::Quiet,
            1 => Self::Balanced,
            2 => Self::Performance,
            3 => Self::Turbo,
            _ => Self::Balanced,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FanMode {
    Auto = 0,
    Max = 1,
    Custom = 2,
}

#[derive(Clone, Debug, Default)]
pub struct AcerSensors {
    pub cpu_temp_c: i32,
    pub gpu_temp_c: i32,
    pub sys_temp_c: i32,
    pub cpu_fan_rpm: i32,
    pub gpu_fan_rpm: i32,
    pub wmi_ok: bool,
}

#[derive(Clone, Debug)]
pub enum HwEvent {
    ModeButtonPressed,
    NitroSenseButtonPressed,
    Log(String),
}

// --- WMI COM Helpers ---

fn connect_root_wmi(multithreaded: bool) -> windows::core::Result<IWbemServices> {
    unsafe {
        let coinit = if multithreaded {
            COINIT_MULTITHREADED
        } else {
            COINIT_APARTMENTTHREADED
        };
        let _ = CoInitializeEx(None, coinit);
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );

        let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let ns = BSTR::from(r"root\WMI");
        let services = locator.ConnectServer(
            &ns,
            &BSTR::new(),
            &BSTR::new(),
            &BSTR::new(),
            0,
            &BSTR::new(),
            None,
        )?;

        let _ = CoSetProxyBlanket(
            &services,
            10, // RPC_C_AUTHN_WINNT
            0,  // RPC_C_AUTHZ_NONE
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        );

        Ok(services)
    }
}

fn find_first_instance_path(services: &IWbemServices, class_name: &str) -> Option<BSTR> {
    unsafe {
        let wql = BSTR::from("WQL");
        let query = BSTR::from(format!("SELECT * FROM {}", class_name));
        let enumerator = services
            .ExecQuery(
                &wql,
                &query,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
            .ok()?;

        let mut objs = [None];
        let mut returned = 0u32;
        if enumerator.Next(3000, &mut objs, &mut returned).is_ok() && returned > 0 {
            if let Some(obj) = objs[0].take() {
                let mut val = VARIANT::default();
                let prop: Vec<u16> = "__RELPATH\0".encode_utf16().collect();
                if obj.Get(PCWSTR(prop.as_ptr()), 0, &mut val, None, None).is_ok() {
                    if let Ok(s) = BSTR::try_from(&val) {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

#[repr(C)]
struct RawVariant64 {
    vt: u16,
    w1: u16,
    w2: u16,
    w3: u16,
    ptr: *mut windows::Win32::System::Com::SAFEARRAY,
    pad: usize,
}

fn make_u8_safearray_variant(bytes: &[u8]) -> Option<VARIANT> {
    unsafe {
        let psa = SafeArrayCreateVector(VT_UI1, 0, bytes.len() as u32);
        if psa.is_null() {
            return None;
        }
        let mut ptr = std::ptr::null_mut();
        if SafeArrayAccessData(psa, &mut ptr).is_ok() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
            let _ = SafeArrayUnaccessData(psa);
        }

        let mut v = VARIANT::default();
        let raw = &mut *(&mut v as *mut VARIANT as *mut RawVariant64);
        raw.vt = VT_ARRAY.0 | VT_UI1.0;
        raw.ptr = psa;
        Some(v)
    }
}

fn extract_u8_safearray(v: &VARIANT) -> Option<Vec<u8>> {
    unsafe {
        let raw = &*(v as *const VARIANT as *const RawVariant64);
        if (raw.vt & VT_ARRAY.0) == 0 {
            return None;
        }
        let psa = raw.ptr;
        if psa.is_null() {
            return None;
        }
        let lb = SafeArrayGetLBound(psa, 1).ok()?;
        let ub = SafeArrayGetUBound(psa, 1).ok()?;
        if ub < lb {
            return Some(Vec::new());
        }
        let len = (ub - lb + 1) as usize;
        let elem_size = SafeArrayGetElemsize(psa);
        let mut ptr = std::ptr::null_mut();
        if SafeArrayAccessData(psa, &mut ptr).is_err() {
            return None;
        }
        let out = match elem_size {
            1 => std::slice::from_raw_parts(ptr as *const u8, len).to_vec(),
            2 => std::slice::from_raw_parts(ptr as *const u16, len)
                .iter()
                .map(|&x| (x & 0xFF) as u8)
                .collect(),
            4 => std::slice::from_raw_parts(ptr as *const u32, len)
                .iter()
                .map(|&x| (x & 0xFF) as u8)
                .collect(),
            _ => std::slice::from_raw_parts(ptr as *const u8, len).to_vec(),
        };
        let _ = SafeArrayUnaccessData(psa);
        Some(out)
    }
}

fn variant_to_u64(v: &VARIANT) -> Option<u64> {
    if let Ok(bstr) = BSTR::try_from(v) {
        if let Ok(n) = bstr.to_string().parse::<u64>() {
            return Some(n);
        }
    }
    if let Ok(n) = u64::try_from(v) {
        return Some(n);
    }
    if let Ok(n) = u32::try_from(v) {
        return Some(n as u64);
    }
    if let Ok(n) = i32::try_from(v) {
        return Some(n as u32 as u64);
    }
    None
}

fn put_prop(obj: &IWbemClassObject, name: &str, val: &VARIANT) -> windows::core::Result<()> {
    unsafe {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        obj.Put(PCWSTR(wide.as_ptr()), 0, val, 0)
    }
}

fn get_prop(obj: &IWbemClassObject, name: &str) -> windows::core::Result<VARIANT> {
    unsafe {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let mut val = VARIANT::default();
        obj.Get(PCWSTR(wide.as_ptr()), 0, &mut val, None, None)?;
        Ok(val)
    }
}

// --- AcerHardware ---

pub struct AcerHardware {
    services: Option<IWbemServices>,
    gaming_path: Option<BSTR>,
    battery_path: Option<BSTR>,
    generic_path: Option<BSTR>,
    generic_class: &'static str,
    logs: Arc<Mutex<Vec<String>>>,
}

unsafe impl Send for AcerHardware {}

impl AcerHardware {
    pub fn new(logs: Arc<Mutex<Vec<String>>>) -> Self {
        let mut hw = Self {
            services: None,
            gaming_path: None,
            battery_path: None,
            generic_path: None,
            generic_class: "APGeAction",
            logs,
        };
        hw.init();
        hw
    }

    fn log(&self, msg: impl Into<String>) {
        let line = msg.into();
        if let Ok(mut guard) = self.logs.lock() {
            guard.push(line);
            if guard.len() > 120 {
                let excess = guard.len() - 120;
                guard.drain(0..excess);
            }
        }
    }

    fn init(&mut self) {
        match connect_root_wmi(false) {
            Ok(svc) => {
                self.gaming_path = find_first_instance_path(&svc, "AcerGamingFunction");
                self.battery_path = find_first_instance_path(&svc, "BatteryControl");
                if let Some(p) = find_first_instance_path(&svc, "APGeAction") {
                    self.generic_path = Some(p);
                    self.generic_class = "APGeAction";
                } else if let Some(p) = find_first_instance_path(&svc, "AcerGenericMethod") {
                    self.generic_path = Some(p);
                    self.generic_class = "AcerGenericMethod";
                }
                self.log(if self.gaming_path.is_some() {
                    "WMI: AcerGamingFunction baglandi."
                } else {
                    "UYARI: AcerGamingFunction bulunamadi."
                });
                self.log(if self.generic_path.is_some() {
                    format!("WMI: {} baglandi.", self.generic_class)
                } else {
                    "BILGI: APGeAction bulunamadi.".to_string()
                });
                self.log(if self.battery_path.is_some() {
                    "WMI: BatteryControl baglandi."
                } else {
                    "BILGI: BatteryControl bulunamadi."
                });
                self.services = Some(svc);
            }
            Err(e) => {
                self.log(format!("WMI baglanti hatasi: {:?}", e));
            }
        }
    }

    pub fn is_wmi_ready(&self) -> bool {
        self.services.is_some() && self.gaming_path.is_some()
    }

    fn exec_gaming_get(&self, method: &str, input: u32) -> Option<u64> {
        let svc = self.services.as_ref()?;
        let inst_path = self.gaming_path.as_ref()?;
        unsafe {
            let mut cls = None;
            svc.GetObject(&BSTR::from("AcerGamingFunction"), Default::default(), None, Some(&mut cls), None).ok()?;
            let cls = cls?;
            let method_w: Vec<u16> = method.encode_utf16().chain(std::iter::once(0)).collect();
            let mut in_def = None;
            cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).ok()?;
            let in_inst = in_def?.SpawnInstance(0).ok()?;
            put_prop(&in_inst, "gmInput", &VARIANT::from(input as i32)).ok()?;

            let mut out_params = None;
            svc.ExecMethod(inst_path, &BSTR::from(method), Default::default(), None, &in_inst, Some(&mut out_params), None).ok()?;
            let out_obj = out_params?;
            let out_val = get_prop(&out_obj, "gmOutput").ok()?;
            variant_to_u64(&out_val)
        }
    }

    fn exec_gaming_set_u64(&self, method: &str, input: u64) -> bool {
        let Some(svc) = self.services.as_ref() else { return false };
        let Some(inst_path) = self.gaming_path.as_ref() else { return false };
        unsafe {
            let mut cls = None;
            if svc.GetObject(&BSTR::from("AcerGamingFunction"), Default::default(), None, Some(&mut cls), None).is_err() {
                return false;
            }
            let Some(cls) = cls else { return false };
            let method_w: Vec<u16> = method.encode_utf16().chain(std::iter::once(0)).collect();
            let mut in_def = None;
            if cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).is_err() {
                return false;
            }
            let Some(in_def) = in_def else { return false };
            let Ok(in_inst) = in_def.SpawnInstance(0) else { return false };
            // WMI CIM_UINT64 MUST be passed as VT_BSTR decimal string!
            let bstr_val = VARIANT::from(BSTR::from(input.to_string()));
            if put_prop(&in_inst, "gmInput", &bstr_val).is_err() {
                return false;
            }

            let mut out_params = None;
            if let Err(e) = svc.ExecMethod(inst_path, &BSTR::from(method), Default::default(), None, &in_inst, Some(&mut out_params), None) {
                self.log(format!("{}(0x{:X}) hata: {:?}", method, input, e));
                return false;
            }
            let ret = out_params
                .and_then(|o| get_prop(&o, "gmOutput").ok())
                .and_then(|v| variant_to_u64(&v))
                .unwrap_or(0xFF);
            self.log(format!("{}(0x{:X}) -> 0x{:X}", method, input, ret));
            (ret & 0xFF) == 0
        }
    }

    // --- SENSORS ---
    pub fn read_sensors(&self) -> AcerSensors {
        let mut s = AcerSensors::default();
        if !self.is_wmi_ready() {
            return s;
        }
        if let Some(v) = self.exec_gaming_get("GetGamingSysInfo", 0x0101) {
            let t = ((v >> 8) & 0xFF) as i32;
            if t > 0 && t < 125 { s.cpu_temp_c = t; s.wmi_ok = true; }
        }
        if let Some(v) = self.exec_gaming_get("GetGamingSysInfo", 0x0A01) {
            let t = ((v >> 8) & 0xFF) as i32;
            if t > 0 && t < 125 { s.gpu_temp_c = t; s.wmi_ok = true; }
        }
        // System / Chassis Temperature (Acer WMI GetGamingSysInfo: 0x0301 primary, 0x0401/0x0501 fallback)
        for &cmd in &[0x0301u32, 0x0401u32, 0x0501u32] {
            if let Some(v) = self.exec_gaming_get("GetGamingSysInfo", cmd) {
                let status = (v & 0xFF) as u8;
                let t = ((v >> 8) & 0xFF) as i32;
                if status == 0 && t > 10 && t < 115 {
                    s.sys_temp_c = t;
                    s.wmi_ok = true;
                    break;
                }
            }
        }
        if let Some(v) = self.exec_gaming_get("GetGamingSysInfo", 0x0201) {
            let rpm = ((v >> 8) & 0xFFFF) as i32;
            if (0..12000).contains(&rpm) { s.cpu_fan_rpm = rpm; s.wmi_ok = true; }
        }
        if let Some(v) = self.exec_gaming_get("GetGamingSysInfo", 0x0601) {
            let rpm = ((v >> 8) & 0xFFFF) as i32;
            if (0..12000).contains(&rpm) { s.gpu_fan_rpm = rpm; s.wmi_ok = true; }
        }
        s
    }

    // --- THERMAL PROFILE ---
    pub fn get_thermal_profile(&self) -> Option<ThermalProfile> {
        let val = self.exec_gaming_get("GetGamingMiscSetting", 0x0B)?;
        let status = (val & 0xFF) as u8;
        let prof = ((val >> 8) & 0xFF) as u8;
        self.log(format!("GetThermalProfile raw=0x{:X} -> prof=0x{:02X}", val, prof));
        if status == 0 {
            ThermalProfile::from_byte(prof)
        } else {
            None
        }
    }

    pub fn get_thermal_profile_silent(&self) -> Option<ThermalProfile> {
        let val = self.exec_gaming_get("GetGamingMiscSetting", 0x0B)?;
        let status = (val & 0xFF) as u8;
        let prof = ((val >> 8) & 0xFF) as u8;
        if status == 0 {
            ThermalProfile::from_byte(prof)
        } else {
            None
        }
    }

    pub fn set_thermal_profile(&self, profile: ThermalProfile) -> bool {
        let payload = ((profile as u8 as u64) << 8) | 0x0B;
        self.exec_gaming_set_u64("SetGamingMiscSetting", payload)
    }

    // --- FANS ---
    pub fn set_fan_mode(&self, mode: FanMode) -> bool {
        let payload = match mode {
            FanMode::Auto => 0x410009u64,
            FanMode::Max => 0x820009u64,
            FanMode::Custom => 0xC30009u64,
        };
        self.exec_gaming_set_u64("SetGamingFanBehavior", payload)
    }

    pub fn set_custom_fan_speed(&self, cpu_pct: i32, gpu_pct: i32) -> bool {
        let c = cpu_pct.clamp(0, 100) as u64;
        let g = gpu_pct.clamp(0, 100) as u64;
        self.set_fan_mode(FanMode::Custom);
        let ok1 = self.exec_gaming_set_u64("SetGamingFanSpeed", (c << 8) | 0x01);
        let ok2 = self.exec_gaming_set_u64("SetGamingFanSpeed", (g << 8) | 0x04);
        ok1 || ok2
    }

    // --- RGB KEYBOARD ---
    pub fn set_kb_zone_color(&self, zone_mask: u8, r: u8, g: u8, b: u8) -> bool {
        let payload = (zone_mask as u64 & 0x0F)
            | ((r as u64) << 8)
            | ((g as u64) << 16)
            | ((b as u64) << 24);
        self.exec_gaming_set_u64("SetGamingRgbKb", payload)
    }

    pub fn set_kb_effect(&self, effect: u8, speed: u8, brightness: u8, direction: u8, r: u8, g: u8, b: u8) -> bool {
        let Some(svc) = self.services.as_ref() else { return false };
        let Some(inst_path) = self.gaming_path.as_ref() else { return false };
        let mut payload = [0u8; 16];
        payload[0] = effect;
        payload[1] = speed.clamp(1, 9);
        payload[2] = brightness.clamp(0, 100);
        payload[3] = if effect == 3 { 0x08 } else { 0x00 };
        payload[4] = direction;
        payload[5] = r;
        payload[6] = g;
        payload[7] = b;
        payload[9] = 0x01;

        let Some(var_arr) = make_u8_safearray_variant(&payload) else { return false };

        unsafe {
            let mut cls = None;
            if svc.GetObject(&BSTR::from("AcerGamingFunction"), Default::default(), None, Some(&mut cls), None).is_err() {
                return false;
            }
            let Some(cls) = cls else { return false };
            let method_w: Vec<u16> = "SetGamingKBBacklight\0".encode_utf16().collect();
            let mut in_def = None;
            if cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).is_err() {
                return false;
            }
            let Some(in_def) = in_def else { return false };
            let Ok(in_inst) = in_def.SpawnInstance(0) else { return false };
            if put_prop(&in_inst, "gmInput", &var_arr).is_err() {
                return false;
            }
            let mut out_params = None;
            if let Err(e) = svc.ExecMethod(inst_path, &BSTR::from("SetGamingKBBacklight"), Default::default(), None, &in_inst, Some(&mut out_params), None) {
                self.log(format!("SetGamingKBBacklight hata: {:?}", e));
                return false;
            }
            let ret = out_params
                .and_then(|o| get_prop(&o, "gmOutput").ok())
                .and_then(|v| variant_to_u64(&v))
                .unwrap_or(0xFF);
            self.log(format!("SetGamingKBBacklight(eff={}, br={}, rgb={},{},{}) -> 0x{:X}", effect, brightness, r, g, b, ret));
            (ret & 0xFF) == 0
        }
    }

    fn exec_generic_get(&self, input: u32) -> Option<u64> {
        let svc = self.services.as_ref()?;
        let inst_path = self.generic_path.as_ref()?;
        unsafe {
            let mut cls = None;
            svc.GetObject(&BSTR::from(self.generic_class), Default::default(), None, Some(&mut cls), None).ok()?;
            let cls = cls?;
            let method_w: Vec<u16> = "GetFunction\0".encode_utf16().collect();
            let mut in_def = None;
            cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).ok()?;
            let in_inst = in_def?.SpawnInstance(0).ok()?;
            put_prop(&in_inst, "uiInput", &VARIANT::from(input as i32)).ok()?;

            let mut out_params = None;
            svc.ExecMethod(inst_path, &BSTR::from("GetFunction"), Default::default(), None, &in_inst, Some(&mut out_params), None).ok()?;
            let out_obj = out_params?;
            let out_val = get_prop(&out_obj, "uiOutput").ok()?;
            variant_to_u64(&out_val)
        }
    }

    fn exec_generic_set(&self, input: u64) -> bool {
        let Some(svc) = self.services.as_ref() else { return false };
        let Some(inst_path) = self.generic_path.as_ref() else { return false };
        unsafe {
            let mut cls = None;
            if svc.GetObject(&BSTR::from(self.generic_class), Default::default(), None, Some(&mut cls), None).is_err() {
                return false;
            }
            let Some(cls) = cls else { return false };
            let method_w: Vec<u16> = "SetFunction\0".encode_utf16().collect();
            let mut in_def = None;
            if cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).is_err() {
                return false;
            }
            let Some(in_def) = in_def else { return false };
            let Ok(in_inst) = in_def.SpawnInstance(0) else { return false };
            let bstr_val = VARIANT::from(BSTR::from(input.to_string()));
            if put_prop(&in_inst, "uiInput", &bstr_val).is_err() {
                return false;
            }

            let mut out_params = None;
            if let Err(e) = svc.ExecMethod(inst_path, &BSTR::from("SetFunction"), Default::default(), None, &in_inst, Some(&mut out_params), None) {
                self.log(format!("SetFunction(0x{:X}) hata: {:?}", input, e));
                return false;
            }
            let ret = out_params
                .and_then(|o| get_prop(&o, "uiOutput").ok())
                .and_then(|v| variant_to_u64(&v))
                .unwrap_or(0xFF);
            self.log(format!("SetFunction(0x{:X}) -> 0x{:X}", input, ret));
            (ret & 0xFF) == 0
        }
    }

    // --- TOGGLES ---
    // Note: Acer WMI bit 24 for WinKey is 1 = WinKey ENABLED (unlocked), 0 = WinKey DISABLED (locked)
    pub fn set_winkey_lock(&self, locked: bool) -> bool {
        let enable_winkey = if locked { 0u64 } else { 1u64 };
        self.exec_gaming_set_u64("SetGamingProfile", 0x02 | (enable_winkey << 24))
    }

    pub fn set_lcd_overdrive(&self, enabled: bool) -> bool {
        self.exec_gaming_set_u64("SetGamingProfile", 0x10 | ((enabled as u64) << 48))
    }

    // --- 30s BACKLIGHT TIMEOUT (Verified via AcerGenericMethod: 0x88401 / 0x1E0000088402 / 0x88402) ---
    pub fn get_kb_timeout(&self) -> Option<bool> {
        let res = self.exec_generic_get(0x88401)?;
        self.log(format!("GetKBTimeout30s raw=0x{:X}", res));
        if res == 0x1E00_0008_0000 {
            Some(true)
        } else if res == 0x80000 {
            Some(false)
        } else {
            Some((res >> 40) == 0x1E)
        }
    }

    pub fn set_kb_timeout(&self, enabled: bool) -> bool {
        // Exact formula from AcerAgentService.exe (0x14003e0d3..0x14003e11e):
        // Preserve current brightness byte in bits 32..39 (default 0x64 = 100%)
        let cur_br = self
            .exec_generic_get(0x88401)
            .map(|v| (v >> 32) & 0xFF)
            .filter(|&b| b > 0 && b <= 100)
            .unwrap_or(0x64);
        let base = if enabled { 0x1E00_0008_8402u64 } else { 0x0008_8402u64 };
        self.exec_generic_set(base | (cur_br << 32))
    }

    // --- POWER-OFF USB CHARGING (Verified via AcerGenericMethod: 0x04) ---
    // threshold: 0 = Off, 10 = 10%, 20 = 20%, 30 = 30%
    pub fn get_usb_charging(&self) -> Option<i32> {
        let res = self.exec_generic_get(0x04)?;
        self.log(format!("GetUSBCharging raw={} (0x{:X})", res, res));
        match res {
            663296 => Some(0),
            659200 => Some(10),
            1314560 => Some(20),
            1969920 => Some(30),
            _ => None,
        }
    }

    pub fn set_usb_charging(&self, threshold: i32) -> bool {
        let payload = match threshold {
            10 => 659204u64,
            20 => 1314564u64,
            30 => 1969924u64,
            _ => 663300u64, // 0 = Off
        };
        self.exec_generic_set(payload)
    }

    // --- GPU OPERATING MODE / MUX SWITCH (Verified: MiscSetting 0x02, value = mode + 1) ---
    // 0 = Optimus (Hibrit), 1 = Yalnizca NVIDIA GPU, 2 = Otomatik Secim
    pub fn get_gpu_mode(&self) -> Option<i32> {
        let val = self.exec_gaming_get("GetGamingMiscSetting", 0x02)?;
        let status = (val & 0xFF) as u8;
        let mode_raw = ((val >> 8) & 0xFF) as i32;
        self.log(format!("GetGPUMode raw=0x{:X} -> mode={}", val, mode_raw));
        if status == 0 && (1..=3).contains(&mode_raw) {
            Some(mode_raw - 1)
        } else {
            None
        }
    }

    pub fn set_gpu_mode(&self, mode: i32) -> bool {
        let clamped = mode.clamp(0, 2) as u64;
        let payload = ((clamped + 1) << 8) | 0x02;
        self.exec_gaming_set_u64("SetGamingMiscSetting", payload)
    }

    // --- BATTERY 80% LIMIT ---
    pub fn get_battery_limit_80(&self) -> Option<bool> {
        let svc = self.services.as_ref()?;
        let inst_path = self.battery_path.as_ref()?;
        unsafe {
            let mut cls = None;
            svc.GetObject(&BSTR::from("BatteryControl"), Default::default(), None, Some(&mut cls), None).ok()?;
            let cls = cls?;
            let method_w: Vec<u16> = "GetBatteryHealthControlStatus\0".encode_utf16().collect();
            let mut in_def = None;
            cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).ok()?;
            let in_inst = in_def?.SpawnInstance(0).ok()?;
            put_prop(&in_inst, "uBatteryNo", &VARIANT::from(1u8)).ok()?;
            put_prop(&in_inst, "uFunctionQuery", &VARIANT::from(1u8)).ok()?;
            let res_arr = make_u8_safearray_variant(&[0u8, 0u8])?;
            put_prop(&in_inst, "uReserved", &res_arr).ok()?;

            let mut out_params = None;
            svc.ExecMethod(inst_path, &BSTR::from("GetBatteryHealthControlStatus"), Default::default(), None, &in_inst, Some(&mut out_params), None).ok()?;
            let out_obj = out_params?;
            let st_var = get_prop(&out_obj, "uFunctionStatus").ok()?;
            let bytes = extract_u8_safearray(&st_var)?;
            let on = bytes.first().copied().unwrap_or(0) == 1;
            self.log(format!("Pil %80 Siniri okundu: {}", if on { "ACIK" } else { "KAPALI" }));
            Some(on)
        }
    }

    pub fn set_battery_limit_80(&self, enable: bool) -> bool {
        let Some(svc) = self.services.as_ref() else { return false };
        let Some(inst_path) = self.battery_path.as_ref() else { return false };
        unsafe {
            let mut cls = None;
            if svc.GetObject(&BSTR::from("BatteryControl"), Default::default(), None, Some(&mut cls), None).is_err() {
                return false;
            }
            let Some(cls) = cls else { return false };
            let method_w: Vec<u16> = "SetBatteryHealthControl\0".encode_utf16().collect();
            let mut in_def = None;
            if cls.GetMethod(PCWSTR(method_w.as_ptr()), 0, &mut in_def, std::ptr::null_mut()).is_err() {
                return false;
            }
            let Some(in_def) = in_def else { return false };
            let Ok(in_inst) = in_def.SpawnInstance(0) else { return false };
            let _ = put_prop(&in_inst, "uBatteryNo", &VARIANT::from(1u8));
            let _ = put_prop(&in_inst, "uFunctionMask", &VARIANT::from(1u8));
            let _ = put_prop(&in_inst, "uFunctionStatus", &VARIANT::from(if enable { 1u8 } else { 0u8 }));
            if let Some(arr) = make_u8_safearray_variant(&[0u8; 5]) {
                let _ = put_prop(&in_inst, "uReservedIn", &arr);
            }

            let mut out_params = None;
            if let Err(e) = svc.ExecMethod(inst_path, &BSTR::from("SetBatteryHealthControl"), Default::default(), None, &in_inst, Some(&mut out_params), None) {
                self.log(format!("SetBatteryHealthControl hata: {:?}", e));
                return false;
            }
            let ret = out_params
                .and_then(|o| get_prop(&o, "uReturn").ok())
                .and_then(|v| variant_to_u64(&v))
                .unwrap_or(0xFFFF);
            self.log(format!("SetBatteryHealthControl(80%={}) -> 0x{:X}", enable, ret));
            ret == 0
        }
    }
}

/// Spawns a lightweight background thread subscribed to `root\WMI:APGeEvent`
/// (exact WMI event class verified from `AcerHardwareService.exe` disassembly)
/// to capture physical Mode Switch (`EventDetail = [0x07, 0x04/0x05, ...]`) & hotkey events from BIOS.
pub fn spawn_acer_event_listener(tx: Sender<HwEvent>) {
    std::thread::spawn(move || {
        let Ok(svc) = connect_root_wmi(true) else {
            let _ = tx.send(HwEvent::Log("APGeEvent WMI baglantisi kurulamadi.".into()));
            return;
        };

        unsafe {
            let wql = BSTR::from("WQL");
            let query_apge = BSTR::from("SELECT * FROM APGeEvent");
            let enumerator = match svc.ExecNotificationQuery(
                &wql,
                &query_apge,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            ) {
                Ok(e) => {
                    let _ = tx.send(HwEvent::Log("Fiziksel tus dinleyici aktif (APGeEvent).".into()));
                    e
                }
                Err(_) => {
                    let query_fallback = BSTR::from("SELECT * FROM AcerGenericEvent");
                    let Ok(e) = svc.ExecNotificationQuery(
                        &wql,
                        &query_fallback,
                        WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                        None,
                    ) else {
                        let _ = tx.send(HwEvent::Log("WMI olay aboneligi baslatilamadi.".into()));
                        return;
                    };
                    let _ = tx.send(HwEvent::Log("Fiziksel tus dinleyici aktif (AcerGenericEvent).".into()));
                    e
                }
            };

            loop {
                let mut objs = [None];
                let mut returned = 0u32;
                let hr = enumerator.Next(500, &mut objs, &mut returned);
                if hr.is_err() {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
                if returned > 0 {
                    if let Some(obj) = objs[0].take() {
                        if let Ok(var) = get_prop(&obj, "EventDetail") {
                            if let Some(bytes) = extract_u8_safearray(&var) {
                                let hex_str: Vec<String> = bytes.iter().map(|b| format!("{:02X}", b)).collect();
                                let _ = tx.send(HwEvent::Log(format!("APGeEvent: [{}]", hex_str.join(" "))));

                                let func = bytes.first().copied().unwrap_or(0);
                                let key_num = bytes.get(1).copied().unwrap_or(0);

                                // 1. Physical Mode / Turbo Switch Key (`TsWmiEventSink::Indicate` 0x1400172a1):
                                //    EventDetail[0] == 0x07 && (EventDetail[1] == 0x04 || EventDetail[1] == 0x05)
                                if func == 0x07 && (key_num == 0x04 || key_num == 0x05) {
                                    let _ = tx.send(HwEvent::ModeButtonPressed);
                                }
                                // 2. Physical NitroSense / Hotkey WMI fallback:
                                else if (func == 0x01
                                    && matches!(key_num, 0x23 | 0x29 | 0x84 | 0x85 | 0x05 | 0x06))
                                    || (func == 0x07 && key_num == 0x06)
                                {
                                    let _ = tx.send(HwEvent::NitroSenseButtonPressed);
                                }
                            }
                        }
                    }
                }
            }
        }
    });
}
