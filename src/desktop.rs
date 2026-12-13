use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassExW, SetWindowPos,
    TrackPopupMenu, CS_HREDRAW, CS_VREDRAW, HWND_BOTTOM, IDC_ARROW, MF_SEPARATOR, MF_STRING,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, TPM_LEFTALIGN,
    TPM_RETURNCMD, TPM_TOPALIGN, WM_ERASEBKGND, WM_PAINT, WM_RBUTTONUP, WM_WINDOWPOSCHANGING,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

use crate::finder;
use crate::shell_mode;
use crate::trash;

const CMD_OPEN_FINDER: u32 = 1;
const CMD_OPEN_TERMINAL: u32 = 2;
const CMD_EMPTY_TRASH: u32 = 3;
const CMD_RESTORE_EXPLORER: u32 = 4;
const CMD_EXIT_SHELL: u32 = 5;

/// Creates a lightweight bottom-most desktop canvas when `explorer.exe` is disabled,
/// providing a clean backdrop and a fast custom right-click menu.
pub fn create_desktop_canvas(hinstance: HINSTANCE) -> windows::core::Result<HWND> {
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

unsafe extern "system" fn desktop_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING => {
            // Keep the desktop canvas pinned at the bottom of the Z-order.
            let wp = &mut *(lparam.0 as *mut windows::Win32::UI::WindowsAndMessaging::WINDOWPOS);
            wp.hwndInsertAfter = HWND_BOTTOM;
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);

            // Clean macOS-inspired midnight slate vertical gradient (32 smooth bands, zero bitmap RAM).
            let bands = 32;
            let height = (rc.bottom - rc.top).max(1);
            for i in 0..bands {
                let top = (height * i) / bands;
                let bottom = (height * (i + 1)) / bands;
                let t = i as f32 / bands as f32;
                let r = (18.0 + t * 14.0) as u32;
                let g = (22.0 + t * 18.0) as u32;
                let b = (36.0 + t * 28.0) as u32;
                let color = COLORREF(r | (g << 8) | (b << 16));
                let brush = CreateSolidBrush(color);
                let band_rc = RECT {
                    left: rc.left,
                    top,
                    right: rc.right,
                    bottom,
                };
                FillRect(hdc, &band_rc, brush);
                let _ = DeleteObject(brush);
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Ok(menu) = CreatePopupMenu() {
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_FINDER as usize, w!("Open Finder"));
                let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_TERMINAL as usize, w!("Open Terminal"));
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                let _ = AppendMenuW(menu, MF_STRING, CMD_EMPTY_TRASH as usize, w!("Empty Trash"));
                let _ = AppendMenuW(
                    menu,
                    MF_STRING,
                    CMD_RESTORE_EXPLORER as usize,
                    w!("Start Windows Explorer"),
                );
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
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
                    CMD_OPEN_FINDER => finder::open_or_focus(),
                    CMD_OPEN_TERMINAL => {
                        ShellExecuteW(None, w!("open"), w!("wt.exe"), None, None, SW_SHOW);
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
