use crate::hardware::{FanMode, ThermalProfile};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, ChangeWindowMessageFilterEx, CreateIconIndirect, CreatePopupMenu, CreateWindowExW,
    DefWindowProcW, DestroyIcon, DestroyMenu, DispatchMessageW, FindWindowW, GetCursorPos,
    GetMessageW, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, ICONINFO, ICON_BIG, ICON_SMALL, MF_SEPARATOR, MF_STRING, MSG,
    MSGFLT_ALLOW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP,
    WM_COMMAND, WM_LBUTTONUP, WM_RBUTTONUP, WM_SETICON, WNDCLASSW,
};

const WM_TRAYICON: u32 = WM_APP + 1;
pub const WM_SHOW_NITROLITE: u32 = WM_APP + 2;
const ID_SHOW: usize = 1001;
const ID_QUIET: usize = 1002;
const ID_BALANCED: usize = 1003;
const ID_PERF: usize = 1004;
const ID_TURBO: usize = 1005;
const ID_FAN_AUTO: usize = 1006;
const ID_FAN_MAX: usize = 1007;
const ID_ULTRA_TOGGLE: usize = 1008;
const ID_EXIT: usize = 1099;

#[derive(Clone, Debug)]
pub enum TrayAction {
    ShowWindow,
    ToggleWindow,
    SetProfile(ThermalProfile),
    SetFan(FanMode),
    ToggleUltraSwitch,
    Exit,
}

static TRAY_TX: OnceLock<Sender<TrayAction>> = OnceLock::new();
static TRAY_HWND: OnceLock<isize> = OnceLock::new();
static TRAY_IS_TR: AtomicBool = AtomicBool::new(false);

pub fn set_tray_language(is_tr: bool) {
    TRAY_IS_TR.store(is_tr, Ordering::Relaxed);
}

/// Sets the crimson 'N' icon on a Win32 window's titlebar and taskbar entry.
pub fn apply_window_icon(hwnd: HWND) {
    unsafe {
        let hicon = create_nitro_icon();
        if !hicon.is_invalid() {
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(hicon.0 as isize));
            let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(hicon.0 as isize));
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Generates a crisp 32x32 Nitro crimson badge icon with white 'N' in pure Rust (zero external files!).
unsafe fn create_nitro_icon() -> HICON {
    const W: i32 = 32;
    const H: i32 = 32;
    let mut pixels = vec![0u32; (W * H) as usize];

    for y in 0..H {
        for x in 0..W {
            let dx = x as f32 - 15.5;
            let dy = y as f32 - 15.5;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= 15.0 {
                // Smooth crimson circle with subtle gradient
                let t = y as f32 / 31.0;
                let r = (255.0 - 55.0 * t) as u32;
                let g = (42.0 - 18.0 * t) as u32;
                let b = (75.0 - 20.0 * t) as u32;
                let a = if dist > 14.0 {
                    ((15.0 - dist).clamp(0.0, 1.0) * 255.0) as u32
                } else {
                    255
                };
                pixels[(y * W + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    // Crisp bold 'N' glyph inside the circle
    for y in 8..24 {
        for x in 9..23 {
            let left_bar = x >= 9 && x <= 12;
            let right_bar = x >= 19 && x <= 22;
            let diag_x = 10.5 + (y - 8) as f32 * (9.5 / 15.0);
            let diag = (x as f32 - diag_x).abs() <= 1.75;
            if left_bar || right_bar || diag {
                pixels[(y * W + x) as usize] = 0xFFFF_FFFF;
            }
        }
    }

    let hbm_color = CreateBitmap(W, H, 1, 32, Some(pixels.as_ptr() as *const _));
    let mask = vec![0u8; ((W * H) / 8) as usize];
    let hbm_mask = CreateBitmap(W, H, 1, 1, Some(mask.as_ptr() as *const _));

    let ii = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: hbm_mask,
        hbmColor: hbm_color,
    };
    let hicon = CreateIconIndirect(&ii).unwrap_or_default();
    let _ = DeleteObject(hbm_color);
    let _ = DeleteObject(hbm_mask);
    let _ = DeleteDC(CreateCompatibleDC(None));
    hicon
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAYICON => {
            let ev = lparam.0 as u32;
            if ev == WM_LBUTTONUP {
                if let Some(tx) = TRAY_TX.get() {
                    let _ = tx.send(TrayAction::ToggleWindow);
                }
            } else if ev == WM_RBUTTONUP {
                if let Ok(menu) = CreatePopupMenu() {
                    let tr = TRAY_IS_TR.load(Ordering::Relaxed);
                    let _ = AppendMenuW(menu, MF_STRING, ID_SHOW, PCWSTR(wide(if tr { "NitroLite'ı Aç / Gizle" } else { "Show / Hide NitroLite" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, ID_QUIET, PCWSTR(wide(if tr { "Mod: Sessiz" } else { "Mode: Quiet" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, ID_BALANCED, PCWSTR(wide(if tr { "Mod: Dengeli" } else { "Mode: Balanced" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, ID_PERF, PCWSTR(wide(if tr { "Mod: Performans" } else { "Mode: Performance" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, ID_TURBO, PCWSTR(wide(if tr { "Mod: Turbo" } else { "Mode: Turbo" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, ID_FAN_AUTO, PCWSTR(wide(if tr { "Fan: Otomatik" } else { "Fan: Auto" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, ID_FAN_MAX, PCWSTR(wide(if tr { "Fan: Maksimum (CoolBoost)" } else { "Fan: Max (CoolBoost)" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_STRING, ID_ULTRA_TOGGLE, PCWSTR(wide(if tr { "Ultra Düşük Pil Modu (Aç/Kapat)" } else { "Ultra Low Power Mode (Toggle)" }).as_ptr()));
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                    let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, PCWSTR(wide(if tr { "Çıkış" } else { "Exit" }).as_ptr()));

                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    let _ = SetForegroundWindow(hwnd);
                    let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
                    let _ = DestroyMenu(menu);
                }
            }
            LRESULT(0)
        }
        WM_SHOW_NITROLITE => {
            if let Some(tx) = TRAY_TX.get() {
                let _ = tx.send(TrayAction::ShowWindow);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            if let Some(tx) = TRAY_TX.get() {
                match id {
                    ID_SHOW => { let _ = tx.send(TrayAction::ToggleWindow); }
                    ID_QUIET => { let _ = tx.send(TrayAction::SetProfile(ThermalProfile::Quiet)); }
                    ID_BALANCED => { let _ = tx.send(TrayAction::SetProfile(ThermalProfile::Balanced)); }
                    ID_PERF => { let _ = tx.send(TrayAction::SetProfile(ThermalProfile::Performance)); }
                    ID_TURBO => { let _ = tx.send(TrayAction::SetProfile(ThermalProfile::Turbo)); }
                    ID_FAN_AUTO => { let _ = tx.send(TrayAction::SetFan(FanMode::Auto)); }
                    ID_FAN_MAX => { let _ = tx.send(TrayAction::SetFan(FanMode::Max)); }
                    ID_ULTRA_TOGGLE => { let _ = tx.send(TrayAction::ToggleUltraSwitch); }
                    ID_EXIT => { let _ = tx.send(TrayAction::Exit); }
                    _ => {}
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn spawn_tray(tx: Sender<TrayAction>) {
    let _ = TRAY_TX.set(tx);
    std::thread::spawn(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class_name = wide("NitroLiteTrayClass");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(wide("NitroLiteTray").as_ptr()),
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

        let _ = TRAY_HWND.set(hwnd.0 as isize);
        // Allow non-elevated shortcut launches (AsInvoker) to wake up the elevated background service!
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_SHOW_NITROLITE, MSGFLT_ALLOW, None);

        let hicon = create_nitro_icon();
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAYICON,
            hIcon: hicon,
            ..Default::default()
        };
        let tip = wide("NitroLite • AN16-41");
        let len = tip.len().min(nid.szTip.len());
        nid.szTip[..len].copy_from_slice(&tip[..len]);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        let _ = DestroyIcon(hicon);
    });
}

pub fn update_tray_tooltip(text: &str) {
    let Some(&raw_hwnd) = TRAY_HWND.get() else { return };
    unsafe {
        let mut nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(raw_hwnd as *mut _),
            uID: 1,
            uFlags: NIF_TIP,
            ..Default::default()
        };
        let tip = wide(text);
        let len = tip.len().min(nid.szTip.len() - 1);
        nid.szTip[..len].copy_from_slice(&tip[..len]);
        nid.szTip[len] = 0;
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn remove_tray_icon() {
    let Some(&raw_hwnd) = TRAY_HWND.get() else { return };
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: HWND(raw_hwnd as *mut _),
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Checks if a NitroLite background service instance is already running.
/// If found, optionally signals it to open its UI window immediately and returns `true`.
pub fn notify_existing_instance(show_ui: bool) -> bool {
    unsafe {
        let cls = wide("NitroLiteTrayClass");
        if let Ok(hwnd) = FindWindowW(PCWSTR(cls.as_ptr()), PCWSTR::null()) {
            if !hwnd.0.is_null() {
                if show_ui {
                    let _ = PostMessageW(hwnd, WM_SHOW_NITROLITE, WPARAM(0), LPARAM(0));
                }
                return true;
            }
        }
    }
    false
}
