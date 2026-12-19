use crate::hardware::HwEvent;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RIDEV_INPUTSINK, RID_INPUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
    TranslateMessage, MSG, WINDOW_EX_STYLE, WINDOW_STYLE, WM_HOTKEY, WM_INPUT, WNDCLASSW,
};

static HOTKEY_TX: OnceLock<Sender<HwEvent>> = OnceLock::new();
static SENSE_KEY_DOWN: AtomicBool = AtomicBool::new(false);

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Exact Win32 Raw Input (`WM_INPUT`) handler reverse-engineered from `AcerHardwareService.exe`
/// (`WindowsMessageLoop::WindowsCreate` & `WindowsMessageLoop::WindowsInput`):
/// - Keyboard (`UsagePage 0x01, Usage 0x06`):
///   - `MakeCode == 0x75` (`Flags & 0x01 == 0`) -> Physical NitroSense Key!
/// - Acer Vendor HID (`UsagePage 0x0088, Usage 0x0001`):
///   - `bRawData` matching `0x00FF_8100` (`[_, 0x81, 0xFF, ...]`) -> Physical NitroSense Key!
///   - `bRawData` matching `0x00FF_8500` (`[_, 0x85, 0xFF, ...]`) -> Physical Operation Mode Switch Key!
unsafe extern "system" fn raw_input_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_INPUT => {
            let hraw = HRAWINPUT(lparam.0 as *mut _);
            let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            let mut size = 0u32;
            let _ = GetRawInputData(hraw, RID_INPUT, None, &mut size, header_size);
            if size >= header_size && size <= 4096 {
                let mut buf = vec![0u8; size as usize];
                let copied = GetRawInputData(
                    hraw,
                    RID_INPUT,
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut size,
                    header_size,
                );
                if copied != u32::MAX && (copied as usize) >= std::mem::size_of::<RAWINPUTHEADER>()
                {
                    let dw_type = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
                    let off = std::mem::size_of::<RAWINPUTHEADER>(); // 24 (0x18) on x64

                    // 1 == RIM_TYPEKEYBOARD
                    if dw_type == 1 && buf.len() >= off + 8 {
                        let make_code = u16::from_le_bytes([buf[off], buf[off + 1]]);
                        let flags = u16::from_le_bytes([buf[off + 2], buf[off + 3]]);
                        let vkey = u16::from_le_bytes([buf[off + 6], buf[off + 7]]);
                        let is_break = (flags & 0x01) != 0;
                        let is_e0 = (flags & 0x02) != 0;

                        if make_code == 0x75 {
                            if !is_break {
                                if !SENSE_KEY_DOWN.swap(true, Ordering::SeqCst) {
                                    if let Some(tx) = HOTKEY_TX.get() {
                                        let _ = tx.send(HwEvent::Log(format!(
                                            "RawInput Nitro tusu (make=0x75, flags=0x{:02X})",
                                            flags
                                        )));
                                        let _ = tx.send(HwEvent::NitroSenseButtonPressed);
                                    }
                                }
                            } else {
                                SENSE_KEY_DOWN.store(false, Ordering::SeqCst);
                            }
                        } else if !is_break
                            && (vkey == 0xB7
                                || (is_e0
                                    && (make_code == 0x84
                                        || make_code == 0x73
                                        || make_code == 0x74)))
                        {
                            if let Some(tx) = HOTKEY_TX.get() {
                                let _ = tx.send(HwEvent::NitroSenseButtonPressed);
                            }
                        }
                    }
                    // 2 == RIM_TYPEHID (Acer Vendor UsagePage 0x0088, Usage 0x0001)
                    // Note: support 3-byte HID packets (buf.len() >= off + 11) safely!
                    else if dw_type == 2 && buf.len() >= off + 11 {
                        let b0 = buf[off + 8];
                        let b1 = buf[off + 9];
                        let b2 = buf[off + 10];
                        let b3 = buf.get(off + 11).copied().unwrap_or(0);
                        let raw_dword = u32::from_le_bytes([b0, b1, b2, b3]);
                        let code = raw_dword & 0x00FF_FF00;

                        if code == 0x00FF_8100 || (b0 == 0x81 && b1 == 0xFF) {
                            if let Some(tx) = HOTKEY_TX.get() {
                                let _ = tx.send(HwEvent::Log(format!(
                                    "RawInput HID Nitro tusu [{:02X} {:02X} {:02X} {:02X}]",
                                    b0, b1, b2, b3
                                )));
                                let _ = tx.send(HwEvent::NitroSenseButtonPressed);
                            }
                        } else if code == 0x00FF_8500 || (b0 == 0x85 && b1 == 0xFF) {
                            if let Some(tx) = HOTKEY_TX.get() {
                                let _ = tx.send(HwEvent::Log(format!(
                                    "RawInput HID Mod tusu [{:02X} {:02X} {:02X} {:02X}]",
                                    b0, b1, b2, b3
                                )));
                                let _ = tx.send(HwEvent::ModeButtonPressed);
                            }
                        }
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_HOTKEY => {
            if wparam.0 == 1 {
                if let Some(tx) = HOTKEY_TX.get() {
                    let _ = tx.send(HwEvent::NitroSenseButtonPressed);
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn spawn_keyboard_hook(tx: Sender<HwEvent>) {
    let _ = HOTKEY_TX.set(tx);
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name = wide("NitroLiteRawInputClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(raw_input_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("NitroLiteRawInput").as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };

        // Register exact RAWINPUTDEVICEs used by AcerHardwareService.exe:
        // 1) Generic Desktop Keyboard (0x0001 : 0x0006) -> MakeCode 0x75 (NitroSense key)
        // 2) Acer Vendor HID (0x0088 : 0x0001) -> 0x00FF8100 (Nitro key) & 0x00FF8500 (Mode key)
        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: 0x0001,
                usUsage: 0x0006,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: 0x0088,
                usUsage: 0x0001,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];
        let _ = RegisterRawInputDevices(&devices[0..1], std::mem::size_of::<RAWINPUTDEVICE>() as u32);
        let _ = RegisterRawInputDevices(&devices[1..2], std::mem::size_of::<RAWINPUTDEVICE>() as u32);

        // Fallback keyboard shortcut: Ctrl + Alt + N
        let _ = RegisterHotKey(hwnd, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, 0x4E);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
}
