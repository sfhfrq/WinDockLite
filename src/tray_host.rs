use std::sync::{Mutex, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::UI::Shell::{NIM_ADD, NIM_DELETE, NIM_MODIFY};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, FindWindowW, PostMessageW, RegisterClassExW,
    RegisterWindowMessageW, SendNotifyMessageW, HWND_BROADCAST, WM_COPYDATA, WM_LBUTTONUP,
    WM_RBUTTONUP, WNDCLASSEXW, WS_POPUP,
};

#[derive(Debug, Clone)]
pub struct TrayIconEntry {
    pub owner_hwnd: isize,
    pub uid: u32,
    pub callback_msg: u32,
    pub tooltip: String,
}

static TRAY_ICONS: OnceLock<Mutex<Vec<TrayIconEntry>>> = OnceLock::new();

fn icons() -> &'static Mutex<Vec<TrayIconEntry>> {
    TRAY_ICONS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn list_tray_icons() -> Vec<TrayIconEntry> {
    icons().lock().map(|v| v.clone()).unwrap_or_default()
}

pub fn notify_icon_click(entry: &TrayIconEntry, right_click: bool) {
    if entry.callback_msg == 0 || entry.owner_hwnd == 0 {
        return;
    }
    let target = HWND(entry.owner_hwnd as *mut _);
    let mouse_msg = if right_click { WM_RBUTTONUP } else { WM_LBUTTONUP };
    unsafe {
        let _ = PostMessageW(
            target,
            entry.callback_msg,
            WPARAM(entry.uid as usize),
            LPARAM(mouse_msg as isize),
        );
    }
}

/// Starts a minimalist `Shell_TrayWnd` listener ONLY when `explorer.exe` is NOT running,
/// allowing background apps to register tray icons directly into WinDockLite's Top Bar.
pub fn start_if_explorer_absent(hinstance: HINSTANCE) -> Option<HWND> {
    unsafe {
        if FindWindowW(w!("Shell_TrayWnd"), None).is_ok() {
            return None;
        }

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(tray_wnd_proc),
            hInstance: hinstance,
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            Default::default(),
            w!("Shell_TrayWnd"),
            w!("WinDockLiteTrayHost"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        )
        .ok()?;

        // Broadcast TaskbarCreated so running apps re-register their tray icons.
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if taskbar_created != 0 {
            let _ = SendNotifyMessageW(HWND_BROADCAST, taskbar_created, WPARAM(0), LPARAM(0));
        }

        Some(hwnd)
    }
}

/// Minimal header layout of `SHELLTRAYDATA` sent by Windows `Shell_NotifyIconW`.
#[repr(C)]
struct ShellTrayDataHeader {
    dw_signature: u32, // 0x34753423
    dw_message: u32,   // NIM_ADD = 0, NIM_MODIFY = 1, NIM_DELETE = 2
}

#[repr(C)]
struct NotifyIconData32Header {
    cb_size: u32,
    hwnd: u32,
    uid: u32,
    u_flags: u32,
    u_callback_message: u32,
    h_icon: u32,
    sz_tip: [u16; 64],
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA {
        let cds = &*(lparam.0 as *const COPYDATASTRUCT);
        // dwData == 1 corresponds to Shell_NotifyIcon payload.
        if cds.dwData == 1
            && !cds.lpData.is_null()
            && (cds.cbData as usize)
                >= std::mem::size_of::<ShellTrayDataHeader>()
                    + std::mem::size_of::<NotifyIconData32Header>()
        {
            let base = cds.lpData as *const u8;
            let hdr = &*(base as *const ShellTrayDataHeader);
            if hdr.dw_signature == 0x3475_3423 {
                let nid = &*(base.add(std::mem::size_of::<ShellTrayDataHeader>())
                    as *const NotifyIconData32Header);
                let owner_hwnd = nid.hwnd as isize;
                let uid = nid.uid;
                let tip_end = nid.sz_tip.iter().position(|&c| c == 0).unwrap_or(nid.sz_tip.len());
                let tooltip = String::from_utf16_lossy(&nid.sz_tip[..tip_end])
                    .trim()
                    .to_string();

                if let Ok(mut list) = icons().lock() {
                    match hdr.dw_message {
                        m if m == NIM_ADD.0 || m == NIM_MODIFY.0 => {
                            if let Some(existing) =
                                list.iter_mut().find(|e| e.owner_hwnd == owner_hwnd && e.uid == uid)
                            {
                                if nid.u_callback_message != 0 {
                                    existing.callback_msg = nid.u_callback_message;
                                }
                                if !tooltip.is_empty() {
                                    existing.tooltip = tooltip;
                                }
                            } else {
                                list.push(TrayIconEntry {
                                    owner_hwnd,
                                    uid,
                                    callback_msg: nid.u_callback_message,
                                    tooltip: if tooltip.is_empty() {
                                        format!("App#{:X}", uid)
                                    } else {
                                        tooltip
                                    },
                                });
                            }
                        }
                        m if m == NIM_DELETE.0 => {
                            list.retain(|e| !(e.owner_hwnd == owner_hwnd && e.uid == uid));
                        }
                        _ => {}
                    }
                }
                return LRESULT(1);
            }
        }
        return LRESULT(0);
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
