use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{
    BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint,
    FillRect, InvalidateRect, RoundRect, SelectObject, SetBkMode, SetTextColor, DT_CENTER,
    DT_END_ELLIPSIS, DT_SINGLELINE, DT_VCENTER, HFONT, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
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
    WM_CLOSE, WM_CREATE, WM_ERASEBKGND, WM_GETICON, WM_LBUTTONDOWN, WM_PAINT, WM_RBUTTONDOWN,
    WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::dwm_glass;
use crate::finder;
use crate::trash::{self, TrashInfo};

pub const DOCK_HEIGHT: i32 = 58;
const DOCK_MARGIN_BOTTOM: i32 = 10;
const TIMER_DOCK_ID: usize = 2;

const CMD_CLOSE_WIN: u32 = 1;
const CMD_EMPTY_TRASH: u32 = 2;

#[derive(Clone)]
enum DockItemKind {
    Finder,
    LaunchExe(&'static str),
    Window {
        hwnd: HWND,
        is_fg: bool,
        icon: HICON,
    },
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
}

// All HWND/HICON handles in DockState are accessed exclusively on the Win32 UI thread.
unsafe impl Send for DockState {}

static STATE: OnceLock<Mutex<DockState>> = OnceLock::new();

fn state() -> &'static Mutex<DockState> {
    STATE.get_or_init(|| {
        Mutex::new(DockState {
            self_hwnd: None,
            topbar_hwnd: None,
            desktop_hwnd: None,
            items: Vec::new(),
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
        let initial_w = 560;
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

        dwm_glass::apply_glass(hwnd, true, 232);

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
    if title == "Program Manager" || title == "Windows Input Experience" {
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
            label: String::from("Term"),
            kind: DockItemKind::LaunchExe("wt.exe"),
            rect: RECT::default(),
        },
        DockItem {
            label: String::from("Notes"),
            kind: DockItemKind::LaunchExe("notepad.exe"),
            rect: RECT::default(),
        },
    ];

    for (hwnd, title, is_fg, icon) in ctx.windows.into_iter().take(10) {
        let short = title.chars().take(10).collect::<String>();
        items.push(DockItem {
            label: short,
            kind: DockItemKind::Window { hwnd, is_fg, icon },
            rect: RECT::default(),
        });
    }

    // macOS-style Trash icon at the far right of the Dock.
    let tinfo = trash::query_trash();
    let trash_label = if tinfo.item_count > 0 {
        format!("Trash({})", tinfo.item_count)
    } else {
        String::from("Trash")
    };
    items.push(DockItem {
        label: trash_label,
        kind: DockItemKind::Trash(tinfo),
        rect: RECT::default(),
    });

    let item_w = 84;
    let gap = 6;
    let pad_x = 12;
    let total_w =
        (pad_x * 2) + (items.len() as i32 * item_w) + ((items.len() as i32 - 1).max(0) * gap);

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

    for (i, item) in items.iter_mut().enumerate() {
        let left = pad_x + (i as i32 * (item_w + gap));
        item.rect = RECT {
            left,
            top: 7,
            right: left + item_w,
            bottom: DOCK_HEIGHT - 7,
        };
    }

    if let Ok(mut s) = state().lock() {
        s.items = items;
    }
}

fn hit_item(lparam: LPARAM) -> Option<DockItem> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let pt = POINT { x, y };

    state().lock().ok().and_then(|s| {
        s.items
            .iter()
            .find(|it| {
                pt.x >= it.rect.left
                    && pt.x <= it.rect.right
                    && pt.y >= it.rect.top
                    && pt.y <= it.rect.bottom
            })
            .cloned()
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
        WM_LBUTTONDOWN => {
            if let Some(item) = hit_item(lparam) {
                match item.kind {
                    DockItemKind::Finder => finder::open_or_focus(),
                    DockItemKind::LaunchExe(exe) => {
                        let exe_w = HSTRING::from(exe);
                        ShellExecuteW(None, w!("open"), &exe_w, None, None, SW_SHOW);
                    }
                    DockItemKind::Window { hwnd: target, is_fg, .. } => {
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
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some(item) = hit_item(lparam) {
                match item.kind {
                    DockItemKind::Window { hwnd: target, .. } => {
                        if let Ok(menu) = CreatePopupMenu() {
                            let _ = AppendMenuW(
                                menu,
                                MF_STRING,
                                CMD_CLOSE_WIN as usize,
                                w!("Close Window"),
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

            let bg_brush = CreateSolidBrush(COLORREF(0x0026_2220));
            FillRect(hdc, &rc, bg_brush);
            let _ = DeleteObject(bg_brush);

            let border_pen = CreatePen(PS_SOLID, 1, COLORREF(0x0054_504D));
            let old_pen = SelectObject(hdc, border_pen);
            let dock_brush = CreateSolidBrush(COLORREF(0x0026_2220));
            let old_brush = SelectObject(hdc, dock_brush);
            let _ = RoundRect(hdc, 0, 0, rc.right, rc.bottom, 16, 16);
            SelectObject(hdc, old_brush);
            SelectObject(hdc, old_pen);
            let _ = DeleteObject(dock_brush);
            let _ = DeleteObject(border_pen);

            let font: HFONT = CreateFontW(13, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);

            if let Ok(s) = state().lock() {
                for item in &s.items {
                    let (fill_color, text_color) = match item.kind {
                        DockItemKind::Window { is_fg: true, .. } => (0x0072_543A, 0x00FF_FFFF),
                        DockItemKind::Window { is_fg: false, .. } => (0x003A_3634, 0x00E0_E0E6),
                        DockItemKind::Trash(info) if info.item_count > 0 => (0x003E_3652, 0x00FF_FFFF),
                        _ => (0x0044_403D, 0x00FF_FFFF),
                    };

                    let item_brush = CreateSolidBrush(COLORREF(fill_color));
                    let item_pen = CreatePen(PS_SOLID, 1, COLORREF(0x005C_5754));
                    let p_old = SelectObject(hdc, item_pen);
                    let b_old = SelectObject(hdc, item_brush);
                    let _ = RoundRect(
                        hdc,
                        item.rect.left,
                        item.rect.top,
                        item.rect.right,
                        item.rect.bottom,
                        12,
                        12,
                    );
                    SelectObject(hdc, b_old);
                    SelectObject(hdc, p_old);
                    let _ = DeleteObject(item_brush);
                    let _ = DeleteObject(item_pen);

                    let mut text_rc = item.rect;
                    if let DockItemKind::Window { icon, is_fg, .. } = item.kind {
                        if !icon.0.is_null() {
                            let icon_x = item.rect.left + 6;
                            let icon_y = item.rect.top + ((item.rect.bottom - item.rect.top - 18) / 2);
                            let _ = DrawIconEx(
                                hdc,
                                icon_x,
                                icon_y,
                                icon,
                                18,
                                18,
                                0,
                                None,
                                DI_NORMAL,
                            );
                            text_rc.left += 26;
                        } else {
                            text_rc.left += 4;
                        }
                        if is_fg {
                            // Subtle macOS active indicator dot at bottom of dock tile.
                            let dot_x = (item.rect.left + item.rect.right) / 2;
                            let dot_rc = RECT {
                                left: dot_x - 3,
                                top: item.rect.bottom - 3,
                                right: dot_x + 3,
                                bottom: item.rect.bottom,
                            };
                            let dot_brush = CreateSolidBrush(COLORREF(0x00FF_FFFF));
                            FillRect(hdc, &dot_rc, dot_brush);
                            let _ = DeleteObject(dot_brush);
                        }
                    } else {
                        text_rc.left += 4;
                    }
                    text_rc.right -= 4;

                    SetTextColor(hdc, COLORREF(text_color));
                    let wide = HSTRING::from(item.label.as_str());
                    let mut buf: Vec<u16> = wide.as_wide().to_vec();
                    DrawTextW(
                        hdc,
                        &mut buf,
                        &mut text_rc,
                        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }
            }

            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
