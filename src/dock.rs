use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{
    BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, HFONT, PAINTSTRUCT,
    SRCCOPY, TRANSPARENT,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DrawIconEx,
    EnumWindows, GetClassLongPtrW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsIconic,
    IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SendMessageTimeoutW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, CS_HREDRAW,
    CS_VREDRAW, DI_NORMAL, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, HICON, HWND_TOPMOST, ICON_BIG,
    ICON_SMALL, IDC_ARROW, MF_STRING, SMTO_ABORTIFHUNG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_MINIMIZE, SW_RESTORE, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
    WM_CLOSE, WM_CREATE, WM_ERASEBKGND, WM_GETICON, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

use crate::dwm_glass;
use crate::finder;
use crate::gdiplus_util;
use crate::launchpad;
use crate::trash::{self, TrashInfo};

/// Total dock window height (includes 22px headroom above frosted tray for hover tooltip + bounce).
pub const DOCK_HEIGHT: i32 = 86;
const TRAY_TOP: i32 = 24;
const DOCK_MARGIN_BOTTOM: i32 = 4;
const ICON_SLOT_W: i32 = 54;
const ICON_BASE_SIZE: i32 = 42;
const ICON_HOVER_SIZE: i32 = 50;
const TIMER_DOCK_ID: usize = 2;

const CMD_CLOSE_WIN: u32 = 1;
const CMD_EMPTY_TRASH: u32 = 2;

#[derive(Clone)]
enum DockItemKind {
    Finder,
    Launchpad,
    Terminal,
    Window {
        hwnd: HWND,
        is_fg: bool,
        icon: HICON,
    },
    Separator,
    Downloads,
    Trash(TrashInfo),
}

#[derive(Clone)]
struct DockItem {
    label: String,
    kind: DockItemKind,
    rect: RECT,
}

struct DockState {
    self_hwnd: Option<HWND>,
    topbar_hwnd: Option<HWND>,
    desktop_hwnd: Option<HWND>,
    items: Vec<DockItem>,
    hover_index: Option<usize>,
    tracking_mouse: bool,
}

unsafe impl Send for DockState {}

static STATE: OnceLock<Mutex<DockState>> = OnceLock::new();

fn state() -> &'static Mutex<DockState> {
    STATE.get_or_init(|| {
        Mutex::new(DockState {
            self_hwnd: None,
            topbar_hwnd: None,
            desktop_hwnd: None,
            items: Vec::new(),
            hover_index: None,
            tracking_mouse: false,
        })
    })
}

pub fn create(
    hinstance: HINSTANCE,
    topbar_hwnd: HWND,
    desktop_hwnd: Option<HWND>,
) -> windows::core::Result<HWND> {
    if let Ok(mut s) = state().lock() {
        s.topbar_hwnd = Some(topbar_hwnd);
        s.desktop_hwnd = desktop_hwnd;
    }

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(dock_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteDockClass"),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let initial_w = 420;
        let x = (screen_w - initial_w) / 2;
        let y = screen_h - DOCK_HEIGHT - DOCK_MARGIN_BOTTOM;

        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("WinDockLiteDockClass"),
            w!("WinDockLite Dock"),
            WS_POPUP | WS_VISIBLE,
            x,
            y,
            initial_w,
            DOCK_HEIGHT,
            None,
            None,
            hinstance,
            None,
        )?;

        // Floating frosted glass: pixels painted with RGB(1,0,1) are 100% transparent.
        dwm_glass::apply_floating_glass(hwnd, COLORREF(0x0001_0001), 232);

        if let Ok(mut s) = state().lock() {
            s.self_hwnd = Some(hwnd);
        }
        Ok(hwnd)
    }
}

unsafe fn fetch_window_icon(hwnd: HWND) -> HICON {
    let mut res: usize = 0;
    if SendMessageTimeoutW(
        hwnd,
        WM_GETICON,
        WPARAM(ICON_BIG as usize),
        LPARAM(0),
        SMTO_ABORTIFHUNG,
        50,
        Some(&mut res),
    )
    .0 != 0
        && res != 0
    {
        return HICON(res as *mut _);
    }

    if SendMessageTimeoutW(
        hwnd,
        WM_GETICON,
        WPARAM(ICON_SMALL as usize),
        LPARAM(0),
        SMTO_ABORTIFHUNG,
        50,
        Some(&mut res),
    )
    .0 != 0
        && res != 0
    {
        return HICON(res as *mut _);
    }

    let class_icon = GetClassLongPtrW(hwnd, GCLP_HICON);
    if class_icon != 0 {
        return HICON(class_icon as *mut _);
    }
    let class_sm = GetClassLongPtrW(hwnd, GCLP_HICONSM);
    if class_sm != 0 {
        return HICON(class_sm as *mut _);
    }
    HICON::default()
}

struct EnumCtx {
    self_hwnd: HWND,
    topbar_hwnd: HWND,
    desktop_hwnd: Option<HWND>,
    fg_hwnd: HWND,
    windows: Vec<(HWND, String, bool, HICON)>,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumCtx);
    if hwnd == ctx.self_hwnd || hwnd == ctx.topbar_hwnd {
        return TRUE;
    }
    if ctx.desktop_hwnd == Some(hwnd) {
        return TRUE;
    }
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
        return TRUE;
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return TRUE;
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = GetWindowTextW(hwnd, &mut buf);
    if read <= 0 {
        return TRUE;
    }
    let title = String::from_utf16_lossy(&buf[..read as usize]);
    if title == "Program Manager"
        || title == "Windows Input Experience"
        || title.starts_with("WinDockLite")
    {
        return TRUE;
    }
    let icon = fetch_window_icon(hwnd);
    ctx.windows.push((hwnd, title, hwnd == ctx.fg_hwnd, icon));
    TRUE
}

fn rebuild_items(dock_hwnd: HWND) {
    let (topbar_hwnd, desktop_hwnd) = state()
        .lock()
        .ok()
        .map(|s| (s.topbar_hwnd.unwrap_or_default(), s.desktop_hwnd))
        .unwrap_or_default();

    let mut ctx = unsafe {
        EnumCtx {
            self_hwnd: dock_hwnd,
            topbar_hwnd,
            desktop_hwnd,
            fg_hwnd: GetForegroundWindow(),
            windows: Vec::new(),
        }
    };

    unsafe {
        let _ = EnumWindows(Some(enum_windows_cb), LPARAM(&mut ctx as *mut _ as isize));
    }

    let mut items = vec![
        DockItem {
            label: String::from("Finder"),
            kind: DockItemKind::Finder,
            rect: RECT::default(),
        },
        DockItem {
            label: String::from("Launchpad"),
            kind: DockItemKind::Launchpad,
            rect: RECT::default(),
        },
        DockItem {
            label: String::from("Terminal"),
            kind: DockItemKind::Terminal,
            rect: RECT::default(),
        },
    ];

    for (hwnd, title, is_fg, icon) in ctx.windows.into_iter().take(12) {
        let short = title.chars().take(24).collect::<String>();
        items.push(DockItem {
            label: short,
            kind: DockItemKind::Window { hwnd, is_fg, icon },
            rect: RECT::default(),
        });
    }

    // macOS vertical divider before Folders & Trash
    items.push(DockItem {
        label: String::new(),
        kind: DockItemKind::Separator,
        rect: RECT::default(),
    });

    items.push(DockItem {
        label: String::from("Downloads"),
        kind: DockItemKind::Downloads,
        rect: RECT::default(),
    });

    let tinfo = trash::query_trash();
    let trash_label = if tinfo.item_count > 0 {
        format!("Trash ({})", tinfo.item_count)
    } else {
        String::from("Trash")
    };
    items.push(DockItem {
        label: trash_label,
        kind: DockItemKind::Trash(tinfo),
        rect: RECT::default(),
    });

    let pad_x = 14;
    let mut cur_x = pad_x;
    for item in items.iter_mut() {
        let slot_w = match item.kind {
            DockItemKind::Separator => 14,
            _ => ICON_SLOT_W,
        };
        item.rect = RECT {
            left: cur_x,
            top: TRAY_TOP + 6,
            right: cur_x + slot_w,
            bottom: DOCK_HEIGHT - 8,
        };
        cur_x += slot_w;
    }
    let total_w = cur_x + pad_x;

    unsafe {
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let clamped_w = total_w.min(screen_w - 24);
        let x = (screen_w - clamped_w) / 2;
        let y = screen_h - DOCK_HEIGHT - DOCK_MARGIN_BOTTOM;
        let _ = SetWindowPos(
            dock_hwnd,
            HWND_TOPMOST,
            x,
            y,
            clamped_w,
            DOCK_HEIGHT,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }

    if let Ok(mut s) = state().lock() {
        s.items = items;
    }
}

fn hit_item_index(lparam: LPARAM) -> Option<usize> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let pt = POINT { x, y };

    state().lock().ok().and_then(|s| {
        s.items.iter().enumerate().find_map(|(idx, it)| {
            if matches!(it.kind, DockItemKind::Separator) {
                return None;
            }
            if pt.x >= it.rect.left
                && pt.x <= it.rect.right
                && pt.y >= it.rect.top - 10
                && pt.y <= it.rect.bottom + 6
            {
                Some(idx)
            } else {
                None
            }
        })
    })
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            rebuild_items(hwnd);
            SetTimer(hwnd, TIMER_DOCK_ID, 1200, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_DOCK_ID {
                rebuild_items(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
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
                if let Ok(mut s) = state().lock() {
                    s.tracking_mouse = true;
                }
            }
            let hovered = hit_item_index(lparam);
            let mut changed = false;
            if let Ok(mut s) = state().lock() {
                if s.hover_index != hovered {
                    s.hover_index = hovered;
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
                s.hover_index = None;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let item = hit_item_index(lparam)
                .and_then(|idx| state().lock().ok().and_then(|s| s.items.get(idx).cloned()));
            if let Some(item) = item {
                match item.kind {
                    DockItemKind::Finder => {
                        launchpad::hide();
                        finder::open_or_focus();
                    }
                    DockItemKind::Launchpad => launchpad::toggle(),
                    DockItemKind::Terminal => {
                        launchpad::hide();
                        ShellExecuteW(None, w!("open"), w!("wt.exe"), None, None, SW_SHOW);
                    }
                    DockItemKind::Downloads => {
                        launchpad::hide();
                        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
                            finder::open_directory(home.join("Downloads"));
                        } else {
                            finder::open_or_focus();
                        }
                    }
                    DockItemKind::Window { hwnd: target, is_fg, .. } => {
                        launchpad::hide();
                        if IsIconic(target).as_bool() {
                            let _ = ShowWindow(target, SW_RESTORE);
                            let _ = SetForegroundWindow(target);
                        } else if is_fg {
                            let _ = ShowWindow(target, SW_MINIMIZE);
                        } else {
                            let _ = SetForegroundWindow(target);
                        }
                    }
                    DockItemKind::Trash(info) => {
                        if let Ok(menu) = CreatePopupMenu() {
                            let mb = info.total_bytes as f64 / (1024.0 * 1024.0);
                            let label = HSTRING::from(format!(
                                "Empty Trash ({} items, {:.1} MB)",
                                info.item_count, mb
                            ));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_EMPTY_TRASH as usize, &label);
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let cmd = TrackPopupMenu(
                                menu,
                                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                                pt.x,
                                pt.y - 30,
                                0,
                                hwnd,
                                None,
                            )
                            .0 as u32;
                            let _ = DestroyMenu(menu);
                            if cmd == CMD_EMPTY_TRASH {
                                let _ = trash::empty_trash(Some(hwnd));
                                rebuild_items(hwnd);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                    DockItemKind::Separator => {}
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let item = hit_item_index(lparam)
                .and_then(|idx| state().lock().ok().and_then(|s| s.items.get(idx).cloned()));
            if let Some(item) = item {
                match item.kind {
                    DockItemKind::Window { hwnd: target, .. } => {
                        if let Ok(menu) = CreatePopupMenu() {
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                CMD_CLOSE_WIN as usize,
                                w!("Quit / Close Window"),
                            );
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let cmd = TrackPopupMenu(
                                menu,
                                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                                pt.x,
                                pt.y - 30,
                                0,
                                hwnd,
                                None,
                            )
                            .0 as u32;
                            let _ = DestroyMenu(menu);
                            if cmd == CMD_CLOSE_WIN {
                                let _ = PostMessageW(target, WM_CLOSE, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                    DockItemKind::Trash(_) => {
                        let _ = trash::empty_trash(Some(hwnd));
                        rebuild_items(hwnd);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    _ => {}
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

            // Clear outside margin with transparent chroma key RGB(1,0,1)
            let clear_brush = CreateSolidBrush(COLORREF(0x0001_0001));
            FillRect(mem_dc, &rc, clear_brush);
            let _ = DeleteObject(clear_brush);

            let g = gdiplus_util::create_graphics(mem_dc);

            // Frosted macOS Sierra/High Sierra light glass dock shelf
            gdiplus_util::fill_round_rect(
                g,
                1.0,
                TRAY_TOP as f32,
                (w - 2) as f32,
                (h - TRAY_TOP - 1) as f32,
                14.0,
                0xFFDC_E2EC,
            );
            gdiplus_util::stroke_round_rect(
                g,
                1.0,
                TRAY_TOP as f32,
                (w - 2) as f32,
                (h - TRAY_TOP - 1) as f32,
                14.0,
                0xEEFF_FFFF,
                1.3,
            );

            let tip_font: HFONT =
                CreateFontW(13, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let old_font = SelectObject(mem_dc, tip_font);
            SetBkMode(mem_dc, TRANSPARENT);

            if let Ok(s) = state().lock() {
                for (idx, item) in s.items.iter().enumerate() {
                    let is_hover = s.hover_index == Some(idx);
                    let icon_sz = if is_hover { ICON_HOVER_SIZE } else { ICON_BASE_SIZE };
                    let cx = (item.rect.left + item.rect.right) / 2;
                    let ix = cx - icon_sz / 2;
                    let iy = if is_hover {
                        TRAY_TOP + 2
                    } else {
                        TRAY_TOP + 8
                    };

                    match &item.kind {
                        DockItemKind::Finder => {
                            gdiplus_util::draw_finder_icon(g, ix as f32, iy as f32, icon_sz as f32);
                        }
                        DockItemKind::Launchpad => {
                            gdiplus_util::draw_launchpad_icon(g, ix as f32, iy as f32, icon_sz as f32);
                        }
                        DockItemKind::Terminal => {
                            gdiplus_util::draw_terminal_icon(g, ix as f32, iy as f32, icon_sz as f32);
                        }
                        DockItemKind::Downloads => {
                            gdiplus_util::draw_folder_icon(g, ix as f32, iy as f32, icon_sz as f32);
                        }
                        DockItemKind::Trash(info) => {
                            gdiplus_util::draw_trash_icon(
                                g,
                                ix as f32,
                                iy as f32,
                                icon_sz as f32,
                                info.item_count > 0,
                            );
                        }
                        DockItemKind::Separator => {
                            let sx = cx as f32;
                            gdiplus_util::draw_line(
                                g,
                                sx,
                                (TRAY_TOP + 10) as f32,
                                sx,
                                (h - 12) as f32,
                                0x8868_707E,
                                1.2,
                            );
                        }
                        DockItemKind::Window { icon, is_fg, .. } => {
                            if !icon.0.is_null() {
                                let _ = DrawIconEx(
                                    mem_dc,
                                    ix,
                                    iy,
                                    *icon,
                                    icon_sz,
                                    icon_sz,
                                    0,
                                    None,
                                    DI_NORMAL,
                                );
                            } else {
                                gdiplus_util::fill_round_rect(
                                    g,
                                    ix as f32,
                                    iy as f32,
                                    icon_sz as f32,
                                    icon_sz as f32,
                                    10.0,
                                    0xFF4A_80F0,
                                );
                            }
                            // Classic macOS running-app indicator dot directly under icon
                            let dot_color = if *is_fg { 0xFF14_1418 } else { 0x9942_4854 };
                            gdiplus_util::fill_circle(g, cx as f32, (h - 5) as f32, 2.3, dot_color);
                        }
                    }

                    // macOS hover tooltip bubble directly above hovered icon
                    if is_hover && !item.label.is_empty() {
                        let tip_w = (item.label.len() as i32 * 7 + 18).clamp(64, 150);
                        let tip_x = (cx - tip_w / 2).clamp(4, w - tip_w - 4);
                        let tip_rc = RECT {
                            left: tip_x,
                            top: 2,
                            right: tip_x + tip_w,
                            bottom: 20,
                        };
                        gdiplus_util::fill_round_rect(
                            g,
                            tip_rc.left as f32,
                            tip_rc.top as f32,
                            tip_w as f32,
                            18.0,
                            6.0,
                            0xE824_262E,
                        );
                        SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
                        let wide = HSTRING::from(item.label.as_str());
                        let mut buf: Vec<u16> = wide.as_wide().to_vec();
                        let mut trc = tip_rc;
                        DrawTextW(
                            mem_dc,
                            &mut buf,
                            &mut trc,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                    }
                }
            }

            SelectObject(mem_dc, old_font);
            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(tip_font);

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
