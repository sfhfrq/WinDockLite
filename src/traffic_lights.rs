use std::sync::{Mutex, OnceLock};

use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC,
    DeleteObject, EndPaint, FillRect, InvalidateRect, SelectObject, PAINTSTRUCT, SRCCOPY,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetForegroundWindow, GetWindowLongW,
    GetWindowRect, GetWindowTextW, IsIconic, IsWindowVisible, IsZoomed, LoadCursorW, PostMessageW,
    RegisterClassExW, SetTimer, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE,
    HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, SW_MAXIMIZE, SW_MINIMIZE,
    SW_RESTORE, WM_CLOSE, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
    WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::dwm_glass;
use crate::gdiplus_util;

const PILL_W: i32 = 66;
const PILL_H: i32 = 22;
const TIMER_TRACK_ID: usize = 3;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

struct TrafficState {
    self_hwnd: Option<HWND>,
    target_hwnd: Option<HWND>,
    last_pos: (i32, i32),
    visible: bool,
    hovered: bool,
    tracking_mouse: bool,
}

unsafe impl Send for TrafficState {}

static STATE: OnceLock<Mutex<TrafficState>> = OnceLock::new();

fn state() -> &'static Mutex<TrafficState> {
    STATE.get_or_init(|| {
        Mutex::new(TrafficState {
            self_hwnd: None,
            target_hwnd: None,
            last_pos: (-9999, -9999),
            visible: false,
            hovered: false,
            tracking_mouse: false,
        })
    })
}

/// Creates a lightweight floating macOS traffic-light overlay (Red=Close, Yellow=Minimize,
/// Green=Maximize/Restore) that follows the top-left corner of the active application window.
pub fn create(hinstance: HINSTANCE) -> windows::core::Result<HWND> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(traffic_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteTrafficClass"),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("WinDockLiteTrafficClass"),
            w!("WinDockLite Controls"),
            WS_POPUP,
            0,
            0,
            PILL_W,
            PILL_H,
            None,
            None,
            hinstance,
            None,
        )?;
        dwm_glass::apply_floating_glass(hwnd, COLORREF(0x0001_0001), 238);
        if let Ok(mut s) = state().lock() {
            s.self_hwnd = Some(hwnd);
        }
        Ok(hwnd)
    }
}

fn is_controllable_app(hwnd: HWND, self_hwnd: HWND) -> bool {
    if hwnd.0.is_null() || hwnd == self_hwnd {
        return false;
    }
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }
        let mut buf = [0u16; 64];
        let len = GetWindowTextW(hwnd, &mut buf);
        if len <= 0 {
            return false;
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title == "Program Manager"
            || title.starts_with("WinDockLite")
            || title.starts_with("Finder — WinDockLite")
        {
            return false;
        }
        let mut r = RECT::default();
        if GetWindowRect(hwnd, &mut r).is_err() {
            return false;
        }
        (r.right - r.left) >= 240 && (r.bottom - r.top) >= 140
    }
}

fn sync_to_foreground(self_hwnd: HWND) {
    let fg = unsafe { GetForegroundWindow() };
    if !is_controllable_app(fg, self_hwnd) {
        if let Ok(mut s) = state().lock() {
            if s.visible {
                s.visible = false;
                s.target_hwnd = None;
                unsafe {
                    let _ = ShowWindow(self_hwnd, SW_HIDE);
                }
            }
        }
        return;
    }

    let mut r = RECT::default();
    if unsafe { GetWindowRect(fg, &mut r) }.is_err() {
        return;
    }

    // Offset slightly inward from the top-left corner of the active app window.
    let x = r.left.max(0) + 10;
    let y = r.top.max(0) + 8;

    if let Ok(mut s) = state().lock() {
        let moved = s.last_pos != (x, y) || !s.visible || s.target_hwnd != Some(fg);
        s.target_hwnd = Some(fg);
        if moved {
            s.last_pos = (x, y);
            s.visible = true;
            unsafe {
                let _ = SetWindowPos(
                    self_hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    PILL_W,
                    PILL_H,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }
}

unsafe extern "system" fn traffic_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            SetTimer(hwnd, TIMER_TRACK_ID, 140, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TRACK_ID {
                sync_to_foreground(hwnd);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let need_track = state().lock().map(|s| !s.tracking_mouse).unwrap_or(false);
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
            }
            let mut changed = false;
            if let Ok(mut s) = state().lock() {
                s.tracking_mouse = true;
                if !s.hovered {
                    s.hovered = true;
                    changed = true;
                }
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            if let Ok(mut s) = state().lock() {
                s.tracking_mouse = false;
                s.hovered = false;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let target = state().lock().ok().and_then(|s| s.target_hwnd);
            if let Some(t) = target {
                if x < 23 {
                    // Red dot -> Close active app
                    let _ = PostMessageW(t, WM_CLOSE, WPARAM(0), LPARAM(0));
                } else if x < 44 {
                    // Yellow dot -> Minimize active app
                    let _ = ShowWindow(t, SW_MINIMIZE);
                } else {
                    // Green dot -> Toggle Fullscreen / Maximize
                    if IsZoomed(t).as_bool() {
                        let _ = ShowWindow(t, SW_RESTORE);
                    } else {
                        let _ = ShowWindow(t, SW_MAXIMIZE);
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(1);
            let h = (rc.bottom - rc.top).max(1);

            let mem_dc = CreateCompatibleDC(hdc);
            let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem_dc, mem_bmp);

            let clear = CreateSolidBrush(COLORREF(0x0001_0001));
            FillRect(mem_dc, &rc, clear);
            let _ = DeleteObject(clear);

            let g = gdiplus_util::create_graphics(mem_dc);
            let hovered = state().lock().map(|s| s.hovered).unwrap_or(false);

            // Subtle frosted capsule behind the 3 macOS dots
            gdiplus_util::fill_round_rect(g, 0.0, 0.0, (w - 1) as f32, (h - 1) as f32, 11.0, 0xEE22_242C);
            gdiplus_util::stroke_round_rect(g, 0.0, 0.0, (w - 1) as f32, (h - 1) as f32, 11.0, 0x66FF_FFFF, 1.0);

            let cy = (h as f32) * 0.5;
            // Red (Close), Yellow (Minimize), Green (Maximize/Fullscreen)
            gdiplus_util::fill_circle(g, 13.0, cy, 6.0, 0xFFFF_5F56);
            gdiplus_util::fill_circle(g, 33.0, cy, 6.0, 0xFFFF_BD2E);
            gdiplus_util::fill_circle(g, 53.0, cy, 6.0, 0xFF27_C93F);

            if hovered {
                // Crisp hover glyphs inside each dot
                gdiplus_util::draw_line(g, 10.5, cy - 2.5, 15.5, cy + 2.5, 0xFF5A_0000, 1.4);
                gdiplus_util::draw_line(g, 15.5, cy - 2.5, 10.5, cy + 2.5, 0xFF5A_0000, 1.4);
                gdiplus_util::draw_line(g, 30.0, cy, 36.0, cy, 0xFF6B_4400, 1.5);
                gdiplus_util::draw_line(g, 50.5, cy + 2.2, 55.5, cy - 2.2, 0xFF00_4D00, 1.4);
                gdiplus_util::draw_line(g, 50.5, cy - 2.2, 55.5, cy + 2.2, 0xFF00_4D00, 1.4);
            }

            gdiplus_util::delete_graphics(g);
            let _ = BitBlt(hdc, 0, 0, w, h, mem_dc, 0, 0, SRCCOPY);
            SelectObject(mem_dc, old_bmp);
            let _ = DeleteObject(mem_bmp);
            let _ = DeleteDC(mem_dc);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
