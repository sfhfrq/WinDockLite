use std::collections::HashMap;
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
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DrawIconEx,
    EnumWindows, GetClassLongPtrW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsIconic,
    IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SendMessageTimeoutW,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TrackPopupMenu, CS_HREDRAW,
    CS_VREDRAW, DI_NORMAL, GCLP_HICON, GCLP_HICONSM, GWL_EXSTYLE, HICON, HWND_TOPMOST, ICON_BIG,
    ICON_SMALL, IDC_ARROW, MF_STRING, SMTO_ABORTIFHUNG, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, WM_CLOSE, WM_CREATE, WM_ERASEBKGND, WM_GETICON, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    WS_VISIBLE,
};

use crate::dwm_glass;
use crate::finder;
use crate::gdiplus_util;
use crate::icon_pack;
use crate::launchpad;
use crate::shell_mode;
use crate::trash::{self, TrashInfo};

pub const DOCK_HEIGHT: i32 = 86;
const TRAY_TOP: i32 = 24;
const DOCK_MARGIN_BOTTOM: i32 = 4;
const ICON_SLOT_W: i32 = 54;
const ICON_BASE_SIZE: i32 = 40;
const ICON_NEIGHBOR_SIZE: i32 = 47;
const ICON_HOVER_SIZE: i32 = 54;
const TIMER_EDGE_ID: usize = 20;
const TIMER_SYNC_ID: usize = 21;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

const CMD_CLOSE_WIN: u32 = 1;
const CMD_EMPTY_TRASH: u32 = 2;
const CMD_OPEN_SETTINGS: u32 = 3;
const CMD_OPEN_CP_FULL: u32 = 4;
const CMD_OPEN_CPL_PROGRAMS: u32 = 5;
const CMD_OPEN_CPL_SOUND: u32 = 6;
const CMD_OPEN_CPL_NETWORK: u32 = 7;
const CMD_OPEN_CPL_POWER: u32 = 8;
const CMD_OPEN_CPL_SYSTEM: u32 = 9;

#[derive(Clone)]
enum DockItemKind {
    Finder,
    Launchpad,
    Terminal,
    Settings,
    Window {
        hwnd: HWND,
        is_fg: bool,
        icon: HICON,
        macos_key: Option<&'static str>,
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
    /// Stable insertion-ordered window list so icons NEVER jump around on Alt+Tab.
    tracked_order: Vec<isize>,
    items: Vec<DockItem>,
    hover_index: Option<usize>,
    tracking_mouse: bool,
    visible: bool,
    menu_open: bool,
    last_width: i32,
    last_signature: String,
    trash_tick: u32,
    cached_trash: TrashInfo,
}

unsafe impl Send for DockState {}

static STATE: OnceLock<Mutex<DockState>> = OnceLock::new();

fn state() -> &'static Mutex<DockState> {
    STATE.get_or_init(|| {
        Mutex::new(DockState {
            self_hwnd: None,
            topbar_hwnd: None,
            desktop_hwnd: None,
            tracked_order: Vec::new(),
            items: Vec::new(),
            hover_index: None,
            tracking_mouse: false,
            visible: true,
            menu_open: false,
            last_width: 0,
            last_signature: String::new(),
            trash_tick: 0,
            cached_trash: TrashInfo::default(),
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
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | windows::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE,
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

        dwm_glass::apply_floating_glass(hwnd, COLORREF(0x0001_0001), 234);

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
        40,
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
        40,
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
    found: HashMap<isize, (HWND, String, bool)>,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = &mut *(lparam.0 as *mut EnumCtx);
    if hwnd == ctx.self_hwnd || hwnd == ctx.topbar_hwnd || ctx.desktop_hwnd == Some(hwnd) {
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
    ctx.found
        .insert(hwnd.0 as isize, (hwnd, title, hwnd == ctx.fg_hwnd));
    TRUE
}

fn is_normal_app_focused(self_hwnd: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == self_hwnd {
            return false;
        }
        if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let ex = GetWindowLongW(fg, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }
        let mut buf = [0u16; 64];
        let len = GetWindowTextW(fg, &mut buf);
        if len <= 0 {
            return false;
        }
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        !(title == "Program Manager" || title.starts_with("WinDockLite"))
    }
}

fn update_autohide(dock_hwnd: HWND) {
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };
    let screen_h = unsafe { GetSystemMetrics(SM_CYSCREEN) };

    let keep_shown = launchpad::is_open()
        || state().lock().map(|s| s.menu_open).unwrap_or(false)
        || !is_normal_app_focused(dock_hwnd);

    let currently_vis = state().lock().map(|s| s.visible).unwrap_or(true);
    let should_show = if keep_shown {
        true
    } else if currently_vis {
        pt.y >= screen_h - DOCK_HEIGHT - 14
    } else {
        pt.y >= screen_h - 3
    };

    if should_show != currently_vis {
        if let Ok(mut s) = state().lock() {
            s.visible = should_show;
            if !should_show {
                s.hover_index = None;
            }
        }
        unsafe {
            if should_show {
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let w = state().lock().map(|s| s.last_width).unwrap_or(420).max(200);
                let x = (screen_w - w) / 2;
                let y = screen_h - DOCK_HEIGHT - DOCK_MARGIN_BOTTOM;
                let _ = SetWindowPos(
                    dock_hwnd,
                    HWND_TOPMOST,
                    x,
                    y,
                    w,
                    DOCK_HEIGHT,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = InvalidateRect(dock_hwnd, None, false);
            } else {
                let _ = ShowWindow(dock_hwnd, SW_HIDE);
            }
        }
    }
}

fn sync_items_if_changed(dock_hwnd: HWND, force: bool) {
    let (topbar_hwnd, desktop_hwnd, visible) = state()
        .lock()
        .ok()
        .map(|s| (s.topbar_hwnd.unwrap_or_default(), s.desktop_hwnd, s.visible))
        .unwrap_or_default();
    if !visible && !force {
        return;
    }

    let mut ctx = unsafe {
        EnumCtx {
            self_hwnd: dock_hwnd,
            topbar_hwnd,
            desktop_hwnd,
            fg_hwnd: GetForegroundWindow(),
            found: HashMap::new(),
        }
    };

    unsafe {
        let _ = EnumWindows(Some(enum_windows_cb), LPARAM(&mut ctx as *mut _ as isize));
    }

    let (ordered_windows, tinfo) = {
        let mut s = match state().lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        // Remove closed windows while preserving exact order of existing windows!
        s.tracked_order.retain(|id| ctx.found.contains_key(id));
        // Append newly opened windows at the end (stable order, never jumps to center).
        let mut new_ids: Vec<isize> = ctx
            .found
            .keys()
            .copied()
            .filter(|id| !s.tracked_order.contains(id))
            .collect();
        new_ids.sort_unstable();
        s.tracked_order.extend(new_ids);

        // Poll Recycle Bin only every 4 ticks (~6s) or when forced to keep idle CPU ~0%.
        if force || s.trash_tick % 4 == 0 {
            s.cached_trash = trash::query_trash();
        }
        s.trash_tick = s.trash_tick.wrapping_add(1);

        let list: Vec<(HWND, String, bool)> = s
            .tracked_order
            .iter()
            .filter_map(|id| ctx.found.get(id).cloned())
            .take(12)
            .collect();
        (list, s.cached_trash)
    };

    let mut sig = format!("T:{}|", tinfo.item_count);
    for (h, _, is_fg) in &ordered_windows {
        sig.push_str(&format!("{}:{},", h.0 as isize, *is_fg as u8));
    }

    if !force {
        if let Ok(s) = state().lock() {
            if s.last_signature == sig {
                return;
            }
        }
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
        DockItem {
            label: String::from("Settings"),
            kind: DockItemKind::Settings,
            rect: RECT::default(),
        },
    ];

    for (hwnd, title, is_fg) in ordered_windows {
        let short = title.chars().take(24).collect::<String>();
        let macos_key = icon_pack::map_app_to_macos_icon(&title);
        let icon = if macos_key.is_some() {
            HICON::default()
        } else {
            unsafe { fetch_window_icon(hwnd) }
        };
        items.push(DockItem {
            label: short,
            kind: DockItemKind::Window {
                hwnd,
                is_fg,
                icon,
                macos_key,
            },
            rect: RECT::default(),
        });
    }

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

    let (need_resize, is_vis) = {
        let mut s = match state().lock() {
            Ok(s) => s,
            Err(_) => return,
        };
        let resized = s.last_width != total_w;
        s.last_width = total_w;
        s.last_signature = sig;
        s.items = items;
        (resized, s.visible)
    };

    unsafe {
        if need_resize && is_vis {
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
        if is_vis {
            let _ = InvalidateRect(dock_hwnd, None, false);
        }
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
            sync_items_if_changed(hwnd, true);
            SetTimer(hwnd, TIMER_EDGE_ID, 120, None);
            SetTimer(hwnd, TIMER_SYNC_ID, 1500, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_EDGE_ID {
                update_autohide(hwnd);
            } else if wparam.0 == TIMER_SYNC_ID {
                sync_items_if_changed(hwnd, false);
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
                    DockItemKind::Settings => {
                        launchpad::hide();
                        shell_mode::open_windows_settings();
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
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = true;
                        }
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
                                sync_items_if_changed(hwnd, true);
                            }
                        }
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = false;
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
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = true;
                        }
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
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = false;
                        }
                    }
                    DockItemKind::Settings => {
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = true;
                        }
                        if let Ok(menu) = CreatePopupMenu() {
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_SETTINGS as usize, w!("Windows Settings"));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CP_FULL as usize, w!("Control Panel (Full)"));
                            let _ = AppendMenuW(menu, windows::Win32::UI::WindowsAndMessaging::MF_SEPARATOR, 0, None);
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CPL_PROGRAMS as usize, w!("Programs & Features (appwiz.cpl)"));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CPL_SOUND as usize, w!("Sound (mmsys.cpl)"));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CPL_NETWORK as usize, w!("Network (ncpa.cpl)"));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CPL_POWER as usize, w!("Power Options (powercfg.cpl)"));
                            let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN_CPL_SYSTEM as usize, w!("System Properties (sysdm.cpl)"));
                            let mut pt = POINT::default();
                            let _ = GetCursorPos(&mut pt);
                            let cmd = TrackPopupMenu(
                                menu,
                                TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
                                pt.x,
                                pt.y - 180,
                                0,
                                hwnd,
                                None,
                            )
                            .0 as u32;
                            let _ = DestroyMenu(menu);
                            match cmd {
                                CMD_OPEN_SETTINGS => shell_mode::open_windows_settings(),
                                CMD_OPEN_CP_FULL => shell_mode::open_control_panel_full(),
                                CMD_OPEN_CPL_PROGRAMS => shell_mode::open_cpl_applet("appwiz.cpl"),
                                CMD_OPEN_CPL_SOUND => shell_mode::open_cpl_applet("mmsys.cpl"),
                                CMD_OPEN_CPL_NETWORK => shell_mode::open_cpl_applet("ncpa.cpl"),
                                CMD_OPEN_CPL_POWER => shell_mode::open_cpl_applet("powercfg.cpl"),
                                CMD_OPEN_CPL_SYSTEM => shell_mode::open_cpl_applet("sysdm.cpl"),
                                _ => {}
                            }
                        }
                        if let Ok(mut s) = state().lock() {
                            s.menu_open = false;
                        }
                    }
                    DockItemKind::Trash(_) => {
                        let _ = trash::empty_trash(Some(hwnd));
                        sync_items_if_changed(hwnd, true);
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

            let clear_brush = CreateSolidBrush(COLORREF(0x0001_0001));
            FillRect(mem_dc, &rc, clear_brush);
            let _ = DeleteObject(clear_brush);

            let g = gdiplus_util::create_graphics(mem_dc);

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
                    let is_neighbor = s
                        .hover_index
                        .map(|hi| hi.abs_diff(idx) == 1 && !matches!(item.kind, DockItemKind::Separator))
                        .unwrap_or(false);
                    let icon_sz = if is_hover {
                        ICON_HOVER_SIZE
                    } else if is_neighbor {
                        ICON_NEIGHBOR_SIZE
                    } else {
                        ICON_BASE_SIZE
                    };
                    let cx = (item.rect.left + item.rect.right) / 2;
                    let ix = cx - icon_sz / 2;
                    let iy = if is_hover {
                        TRAY_TOP - 4
                    } else if is_neighbor {
                        TRAY_TOP + 3
                    } else {
                        TRAY_TOP + 9
                    };

                    match &item.kind {
                        DockItemKind::Finder => {
                            if !icon_pack::draw_named_icon(g, "finder", ix, iy, icon_sz) {
                                gdiplus_util::draw_finder_icon(g, ix as f32, iy as f32, icon_sz as f32);
                            }
                        }
                        DockItemKind::Launchpad => {
                            if !icon_pack::draw_named_icon(g, "launchpad", ix, iy, icon_sz) {
                                gdiplus_util::draw_launchpad_icon(g, ix as f32, iy as f32, icon_sz as f32);
                            }
                        }
                        DockItemKind::Terminal => {
                            if !icon_pack::draw_named_icon(g, "terminal", ix, iy, icon_sz) {
                                gdiplus_util::draw_terminal_icon(g, ix as f32, iy as f32, icon_sz as f32);
                            }
                        }
                        DockItemKind::Settings => {
                            if !icon_pack::draw_named_icon(g, "preferences", ix, iy, icon_sz) {
                                gdiplus_util::fill_round_rect(g, ix as f32, iy as f32, icon_sz as f32, icon_sz as f32, 10.0, 0xFF70_7886);
                            }
                        }
                        DockItemKind::Downloads => {
                            gdiplus_util::draw_folder_icon(g, ix as f32, iy as f32, icon_sz as f32);
                        }
                        DockItemKind::Trash(info) => {
                            if !icon_pack::draw_named_icon(g, "bin", ix, iy, icon_sz) {
                                gdiplus_util::draw_trash_icon(
                                    g,
                                    ix as f32,
                                    iy as f32,
                                    icon_sz as f32,
                                    info.item_count > 0,
                                );
                            }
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
                        DockItemKind::Window {
                            icon,
                            is_fg,
                            macos_key,
                            ..
                        } => {
                            let drew_macos = macos_key
                                .map(|k| icon_pack::draw_named_icon(g, k, ix, iy, icon_sz))
                                .unwrap_or(false);
                            if !drew_macos {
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
                            }
                            let dot_color = if *is_fg { 0xFF14_1418 } else { 0x9942_4854 };
                            gdiplus_util::fill_circle(g, cx as f32, (h - 5) as f32, 2.3, dot_color);
                        }
                    }

                    if is_hover && !item.label.is_empty() {
                        let tip_w = (item.label.len() as i32 * 7 + 18).clamp(64, 160);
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
