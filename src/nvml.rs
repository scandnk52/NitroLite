use std::ffi::c_void;
use std::path::PathBuf;
use windows::core::{PCSTR, PCWSTR};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

#[derive(Clone, Debug, Default)]
pub struct GpuTelemetry {
    pub available: bool,
    pub temp_c: i32,
    pub util_pct: i32,
    pub clock_mhz: i32,
    pub power_watts: f32,
    pub vram_used_mb: i32,
    pub vram_total_mb: i32,
}

#[repr(C)]
#[derive(Default)]
struct NvmlUtilization {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct NvmlMemory {
    total: u64,
    free: u64,
    used: u64,
}

type FnInit = unsafe extern "C" fn() -> i32;
type FnShutdown = unsafe extern "C" fn() -> i32;
type FnGetHandle = unsafe extern "C" fn(u32, *mut *mut c_void) -> i32;
type FnGetTemp = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;
type FnGetUtil = unsafe extern "C" fn(*mut c_void, *mut NvmlUtilization) -> i32;
type FnGetPower = unsafe extern "C" fn(*mut c_void, *mut u32) -> i32;
type FnGetMem = unsafe extern "C" fn(*mut c_void, *mut NvmlMemory) -> i32;
type FnGetClock = unsafe extern "C" fn(*mut c_void, u32, *mut u32) -> i32;

pub struct NvmlMonitor {
    _module: Option<HMODULE>,
    device: *mut c_void,
    fn_shutdown: Option<FnShutdown>,
    fn_temp: Option<FnGetTemp>,
    fn_util: Option<FnGetUtil>,
    fn_power: Option<FnGetPower>,
    fn_mem: Option<FnGetMem>,
    fn_clock: Option<FnGetClock>,
}

unsafe impl Send for NvmlMonitor {}

impl NvmlMonitor {
    pub fn new() -> Self {
        let mut s = Self {
            _module: None,
            device: std::ptr::null_mut(),
            fn_shutdown: None,
            fn_temp: None,
            fn_util: None,
            fn_power: None,
            fn_mem: None,
            fn_clock: None,
        };
        s.try_init();
        s
    }

    fn find_nvml_path() -> Option<PathBuf> {
        let sys32 = PathBuf::from(r"C:\Windows\System32\nvml.dll");
        if sys32.exists() {
            return Some(sys32);
        }
        let nvsmi = PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll");
        if nvsmi.exists() {
            return Some(nvsmi);
        }
        let repo = PathBuf::from(r"C:\Windows\System32\DriverStore\FileRepository");
        if let Ok(entries) = std::fs::read_dir(repo) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with("nv") {
                    let cand = entry.path().join("nvml.dll");
                    if cand.exists() {
                        return Some(cand);
                    }
                }
            }
        }
        None
    }

    fn try_init(&mut self) {
        let Some(path) = Self::find_nvml_path() else { return };
        let wide: Vec<u16> = path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let Ok(hmod) = LoadLibraryW(PCWSTR(wide.as_ptr())) else { return };
            let p_init = GetProcAddress(hmod, PCSTR(b"nvmlInit_v2\0".as_ptr()))
                .or_else(|| GetProcAddress(hmod, PCSTR(b"nvmlInit\0".as_ptr())));
            let p_handle = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetHandleByIndex_v2\0".as_ptr()))
                .or_else(|| GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetHandleByIndex\0".as_ptr())));

            let (Some(p_init), Some(p_handle)) = (p_init, p_handle) else { return };

            let f_init: FnInit = std::mem::transmute(p_init);
            if f_init() != 0 {
                return;
            }
            let f_handle: FnGetHandle = std::mem::transmute(p_handle);
            let mut dev: *mut c_void = std::ptr::null_mut();
            if f_handle(0, &mut dev) != 0 || dev.is_null() {
                return;
            }

            self._module = Some(hmod);
            self.device = dev;
            self.fn_shutdown = GetProcAddress(hmod, PCSTR(b"nvmlShutdown\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
            self.fn_temp = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetTemperature\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
            self.fn_util = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetUtilizationRates\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
            self.fn_power = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetPowerUsage\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
            self.fn_mem = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetMemoryInfo\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
            self.fn_clock = GetProcAddress(hmod, PCSTR(b"nvmlDeviceGetClockInfo\0".as_ptr()))
                .map(|p| std::mem::transmute(p));
        }
    }

    pub fn read(&self) -> GpuTelemetry {
        let mut out = GpuTelemetry::default();
        if self.device.is_null() {
            return out;
        }
        unsafe {
            if let Some(f) = self.fn_temp {
                let mut t = 0u32;
                if f(self.device, 0, &mut t) == 0 {
                    out.temp_c = t as i32;
                    out.available = true;
                }
            }
            if let Some(f) = self.fn_util {
                let mut u = NvmlUtilization::default();
                if f(self.device, &mut u) == 0 {
                    out.util_pct = u.gpu as i32;
                }
            }
            if let Some(f) = self.fn_power {
                let mut mw = 0u32;
                if f(self.device, &mut mw) == 0 {
                    out.power_watts = (mw as f32) / 1000.0;
                }
            }
            if let Some(f) = self.fn_mem {
                let mut m = NvmlMemory::default();
                if f(self.device, &mut m) == 0 {
                    out.vram_used_mb = (m.used / (1024 * 1024)) as i32;
                    out.vram_total_mb = (m.total / (1024 * 1024)) as i32;
                }
            }
            if let Some(f) = self.fn_clock {
                let mut mhz = 0u32;
                if f(self.device, 0, &mut mhz) == 0 {
                    out.clock_mhz = mhz as i32;
                }
            }
        }
        out
    }
}

impl Drop for NvmlMonitor {
    fn drop(&mut self) {
        if let Some(f) = self.fn_shutdown {
            unsafe {
                let _ = f();
            }
        }
    }
}
