use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowPos,
    TrackPopupMenu, CS_HREDRAW, CS_VREDRAW, HWND_BOTTOM, IDC_ARROW, MF_POPUP, MF_SEPARATOR,
    MF_STRING, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_PAINT,
    WM_RBUTTONUP, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    WS_VISIBLE,
};

use crate::finder;
use crate::gdiplus_util;
use crate::launchpad;
use crate::shell_mode;
use crate::trash;

const CMD_REFRESH: u32 = 1;
const CMD_OPEN_FINDER: u32 = 2;
const CMD_OPEN_LAUNCHPAD: u32 = 3;
const CMD_OPEN_TERMINAL: u32 = 4;
const CMD_NEW_FOLDER: u32 = 5;
const CMD_NEW_TXT: u32 = 6;
const CMD_DISPLAY_SETTINGS: u32 = 7;
const CMD_PERSONALIZE: u32 = 8;
const CMD_OPEN_SETTINGS: u32 = 9;
const CMD_OPEN_CP: u32 = 10;
const CMD_TASKMGR: u32 = 11;
const CMD_EMPTY_TRASH: u32 = 12;
const CMD_RESTORE_EXPLORER: u32 = 13;
const CMD_EXIT_SHELL: u32 = 14;

static WALLPAPER_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

pub fn create_desktop_canvas(hinstance: HINSTANCE) -> windows::core::Result<HWND> {
    let _ = WALLPAPER_PATH.get_or_init(gdiplus_util::read_current_wallpaper_path);

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(desktop_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteDesktopClass"),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("WinDockLiteDesktopClass"),
            w!("WinDockLite Desktop"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            screen_w,
            screen_h,
            None,
            None,
            hinstance,
            None,
        )?;

        let _ = SetWindowPos(
            hwnd,
            HWND_BOTTOM,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        Ok(hwnd)
    }
}

fn desktop_dir() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Desktop"))
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

fn create_desktop_item(is_dir: bool) {
    let dir = desktop_dir();
    for i in 1..=99 {
        let name = if is_dir {
            if i == 1 {
                String::from("New folder")
            } else {
                format!("New folder ({})", i)
            }
        } else if i == 1 {
            String::from("New Text Document.txt")
        } else {
            format!("New Text Document ({}).txt", i)
        };
        let p = dir.join(name);
        if !p.exists() {
            if is_dir {
                let _ = fs::create_dir(&p);
            } else {
                let _ = fs::write(&p, "");
            }
            break;
        }
    }
}

unsafe extern "system" fn desktop_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING => {
            let wp = &mut *(lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::WINDOWPOS);
            wp.hwndInsertAfter = HWND_BOTTOM;
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_LBUTTONDOWN => {
            launchpad::hide();
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);

            let mut drew_wallpaper = false;
            if let Some(Some(path)) = WALLPAPER_PATH.get() {
                let g = gdiplus_util::create_graphics(hdc);
                drew_wallpaper = gdiplus_util::draw_wallpaper_cover(g, path, w, h);
                gdiplus_util::delete_graphics(g);
            }

            if !drew_wallpaper {
                let bands = 32;
                for i in 0..bands {
                    let top = (h * i) / bands;
                    let bottom = (h * (i + 1)) / bands;
                    let t = i as f32 / bands as f32;
                    let r = (18.0 + t * 28.0) as u32;
                    let g = (24.0 + t * 22.0) as u32;
                    let b = (42.0 + t * 30.0) as u32;
                    let brush = CreateSolidBrush(COLORREF(r | (g << 8) | (b << 16)));
                    let band_rc = RECT {
                        left: rc.left,
                        top,
                        right: rc.right,
                        bottom,
                    };
                    FillRect(hdc, &band_rc, brush);
                    let _ = DeleteObject(brush);
                }
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Ok(menu) = CreatePopupMenu() {
                let _ = AppendMenuW(menu, MF_STRING, CMD_REFRESH as usize, w!("Refresh"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                if let Ok(new_sub) = CreatePopupMenu() {
                    let _ = AppendMenuW(new_sub, MF_STRING, CMD_NEW_FOLDER as usize, w!("Folder"));
                    let _ = AppendMenuW(new_sub, MF_STRING, CMD_NEW_TXT as usize, w!("Text Document"));
                    let _ = AppendMenuW(menu, MF_POPUP, new_sub.0 as usize, w!("New"));
                }
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_FINDER as usize, w!("Open Finder"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_LAUNCHPAD as usize, w!("Open Launchpad"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_TERMINAL as usize, w!("Open in Terminal"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(menu, MF_STRING, CMD_DISPLAY_SETTINGS as usize, w!("Display settings"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_PERSONALIZE as usize, w!("Personalize"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS as usize, w!("Windows Settings"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CP as usize, w!("Control Panel"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_TASKMGR as usize, w!("Task Manager"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(menu, MF_STRING, CMD_EMPTY_TRASH as usize, w!("Empty Trash"));
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_RESTORE_EXPLORER as usize,
                    w!("Start Windows Explorer"),
                );
                let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT_SHELL as usize, w!("Exit WinDockLite"));

                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                    pt.x,
                    pt.y,
                    0,
                    hwnd,
                    None,
                )
                .0 as u32;
                let _ = DestroyMenu(menu);

                match cmd {
                    CMD_REFRESH => {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    CMD_NEW_FOLDER => {
                        create_desktop_item(true);
                        finder::open_directory(desktop_dir());
                    }
                    CMD_NEW_TXT => {
                        create_desktop_item(false);
                        finder::open_directory(desktop_dir());
                    }
                    CMD_OPEN_FINDER => finder::open_or_focus(),
                    CMD_OPEN_LAUNCHPAD => launchpad::toggle(),
                    CMD_OPEN_TERMINAL => {
                        ShellExecuteW(None, w!("open"), w!("wt.exe"), None, None, SW_SHOW);
                    }
                    CMD_DISPLAY_SETTINGS => {
                        shell_mode::open_windows_settings_page("ms-settings:display");
                    }
                    CMD_PERSONALIZE => {
                        shell_mode::open_windows_settings_page("ms-settings:personalization");
                    }
                    CMD_OPEN_SETTINGS => shell_mode::open_windows_settings(),
                    CMD_OPEN_CP => shell_mode::open_control_panel_full(),
                    CMD_TASKMGR => {
                        ShellExecuteW(None, w!("open"), w!("taskmgr.exe"), None, None, SW_SHOW);
                    }
                    CMD_EMPTY_TRASH => {
                        let _ = trash::empty_trash(Some(hwnd));
                    }
                    CMD_RESTORE_EXPLORER => shell_mode::start_explorer_process(),
                    CMD_EXIT_SHELL => PostQuitMessage(0),
                    _ => {}
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
