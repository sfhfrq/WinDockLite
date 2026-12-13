use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HFONT,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::{
    SHGetFileInfoW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyIcon, DrawIconEx, GetClientRect, GetSystemMetrics,
    IsWindowVisible, LoadCursorW, RegisterClassExW, SetForegroundWindow, SetWindowPos, ShowWindow,
    CS_HREDRAW, CS_VREDRAW, DI_NORMAL, HICON, HWND_TOPMOST, IDC_ARROW, SM_CXSCREEN, SM_CYSCREEN,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::dwm_glass;
use crate::gdiplus_util;

const COLS: usize = 7;
const ROWS: usize = 5;
const PER_PAGE: usize = COLS * ROWS;

#[derive(Clone)]
struct AppShortcut {
    name: String,
    path: PathBuf,
    icon: HICON,
}

struct TileHit {
    rect: RECT,
    app_index: usize,
}

struct LaunchpadState {
    hwnd: Option<HWND>,
    apps: Vec<AppShortcut>,
    loaded: bool,
    query: String,
    page: usize,
    hover_app_index: Option<usize>,
    tile_hits: Vec<TileHit>,
}

unsafe impl Send for LaunchpadState {}

static STATE: OnceLock<Mutex<LaunchpadState>> = OnceLock::new();

fn state() -> &'static Mutex<LaunchpadState> {
    STATE.get_or_init(|| {
        Mutex::new(LaunchpadState {
            hwnd: None,
            apps: Vec::new(),
            loaded: false,
            query: String::new(),
            page: 0,
            hover_app_index: None,
            tile_hits: Vec::new(),
        })
    })
}

pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(launchpad_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteLaunchpadClass"),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    Ok(())
}

fn scan_shortcuts_dir(dir: &Path, map: &mut BTreeMap<String, PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_shortcuts_dir(&path, map);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("lnk") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let lower = stem.to_lowercase();
                    if lower.contains("uninstall")
                        || lower.contains("readme")
                        || lower.contains("help")
                        || lower.contains("manual")
                        || lower.contains("website")
                    {
                        continue;
                    }
                    map.entry(stem.to_string()).or_insert(path);
                }
            }
        }
    }
}

fn extract_shortcut_icon(path: &Path) -> HICON {
    let wide = HSTRING::from(path.to_string_lossy().as_ref());
    let mut shfi = SHFILEINFOW::default();
    unsafe {
        let ok = SHGetFileInfoW(
            &wide,
            Default::default(),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if ok != 0 {
            shfi.hIcon
        } else {
            HICON::default()
        }
    }
}

fn ensure_apps_loaded() {
    let already = state().lock().map(|s| s.loaded).unwrap_or(true);
    if already {
        return;
    }

    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    if let Some(pd) = std::env::var_os("PROGRAMDATA") {
        let p = PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs");
        scan_shortcuts_dir(&p, &mut found);
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        let p = PathBuf::from(ad).join("Microsoft\\Windows\\Start Menu\\Programs");
        scan_shortcuts_dir(&p, &mut found);
    }

    let mut apps = Vec::with_capacity(found.len());
    for (name, path) in found {
        let icon = extract_shortcut_icon(&path);
        apps.push(AppShortcut { name, path, icon });
    }

    if let Ok(mut s) = state().lock() {
        for old in s.apps.drain(..) {
            if !old.icon.0.is_null() {
                unsafe {
                    let _ = DestroyIcon(old.icon);
                }
            }
        }
        s.apps = apps;
        s.loaded = true;
    }
}

/// Toggles the fullscreen macOS Launchpad app drawer.
pub fn toggle() {
    ensure_apps_loaded();

    let existing = state().lock().ok().and_then(|s| s.hwnd);
    if let Some(hwnd) = existing {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_HIDE);
            } else {
                if let Ok(mut s) = state().lock() {
                    s.query.clear();
                    s.page = 0;
                    s.hover_app_index = None;
                }
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let screen_h = GetSystemMetrics(SM_CYSCREEN);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    crate::topbar::TOPBAR_HEIGHT,
                    screen_w,
                    (screen_h - crate::topbar::TOPBAR_HEIGHT - crate::dock::DOCK_HEIGHT - 14).max(300),
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        return;
    }

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let top = crate::topbar::TOPBAR_HEIGHT;
        let height = (screen_h - top - crate::dock::DOCK_HEIGHT - 14).max(300);

        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("WinDockLiteLaunchpadClass"),
            w!("WinDockLite Launchpad"),
            WS_POPUP,
            0,
            top,
            screen_w,
            height,
            None,
            None,
            hinstance,
            None,
        ) {
            dwm_glass::apply_glass(hwnd, false, 236);
            if let Ok(mut s) = state().lock() {
                s.hwnd = Some(hwnd);
                s.query.clear();
                s.page = 0;
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

pub fn hide() {
    if let Some(hwnd) = state().lock().ok().and_then(|s| s.hwnd) {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

fn filtered_indices(s: &LaunchpadState) -> Vec<usize> {
    let q = s.query.trim().to_lowercase();
    s.apps
        .iter()
        .enumerate()
        .filter(|(_, app)| q.is_empty() || app.name.to_lowercase().contains(&q))
        .map(|(i, _)| i)
        .collect()
}

fn launch_app_index(idx: usize) {
    let path = state()
        .lock()
        .ok()
        .and_then(|s| s.apps.get(idx).map(|a| a.path.clone()));
    if let Some(p) = path {
        hide();
        let wide = HSTRING::from(p.to_string_lossy().as_ref());
        unsafe {
            ShellExecuteW(None, w!("open"), &wide, None, None, SW_SHOW);
        }
    }
}

unsafe extern "system" fn launchpad_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            match vk {
                0x1B /* VK_ESCAPE */ => hide(),
                0x0D /* VK_RETURN */ => {
                    let first = state()
                        .lock()
                        .ok()
                        .and_then(|s| filtered_indices(&s).first().copied());
                    if let Some(idx) = first {
                        launch_app_index(idx);
                    }
                }
                0x08 /* VK_BACK */ => {
                    if let Ok(mut s) = state().lock() {
                        s.query.pop();
                        s.page = 0;
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                0x25 /* VK_LEFT */ => {
                    if let Ok(mut s) = state().lock() {
                        if s.page > 0 {
                            s.page -= 1;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                0x27 /* VK_RIGHT */ => {
                    if let Ok(mut s) = state().lock() {
                        let total = filtered_indices(&s).len();
                        let max_page = total.saturating_sub(1) / PER_PAGE;
                        if s.page < max_page {
                            s.page += 1;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    if let Ok(mut s) = state().lock() {
                        if s.query.len() < 40 {
                            s.query.push(ch);
                            s.page = 0;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            if let Ok(mut s) = state().lock() {
                let total = filtered_indices(&s).len();
                let max_page = total.saturating_sub(1) / PER_PAGE;
                if delta < 0 && s.page < max_page {
                    s.page += 1;
                } else if delta > 0 && s.page > 0 {
                    s.page -= 1;
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut changed = false;
            if let Ok(mut s) = state().lock() {
                let hovered = s
                    .tile_hits
                    .iter()
                    .find(|t| x >= t.rect.left && x <= t.rect.right && y >= t.rect.top && y <= t.rect.bottom)
                    .map(|t| t.app_index);
                if s.hover_app_index != hovered {
                    s.hover_app_index = hovered;
                    changed = true;
                }
            }
            if changed {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let pt = POINT { x, y };
            let clicked = state().lock().ok().and_then(|s| {
                s.tile_hits
                    .iter()
                    .find(|t| {
                        pt.x >= t.rect.left
                            && pt.x <= t.rect.right
                            && pt.y >= t.rect.top
                            && pt.y <= t.rect.bottom
                    })
                    .map(|t| t.app_index)
            });

            if let Some(idx) = clicked {
                launch_app_index(idx);
            } else {
                hide();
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

            // Double-buffered flicker-free offscreen render.
            let mem_dc = CreateCompatibleDC(hdc);
            let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem_dc, mem_bmp);

            // Frosted macOS Launchpad muted slate backdrop
            let bg = CreateSolidBrush(COLORREF(0x0046_3C36)); // #363C46
            FillRect(mem_dc, &rc, bg);
            let _ = DeleteObject(bg);

            let g = gdiplus_util::create_graphics(mem_dc);

            // Top centered Search pill (matches macOS Launchpad)
            let search_w = 270;
            let search_h = 30;
            let search_x = (w - search_w) / 2;
            let search_y = 22;
            gdiplus_util::fill_round_rect(
                g,
                search_x as f32,
                search_y as f32,
                search_w as f32,
                search_h as f32,
                8.0,
                0x38FF_FFFF,
            );
            gdiplus_util::stroke_round_rect(
                g,
                search_x as f32,
                search_y as f32,
                search_w as f32,
                search_h as f32,
                8.0,
                0x66FF_FFFF,
                1.0,
            );
            gdiplus_util::draw_search_icon(
                g,
                (search_x + 12) as f32,
                (search_y + 8) as f32,
                14.0,
                0xDDFF_FFFF,
            );

            let search_font: HFONT =
                CreateFontW(16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let label_font: HFONT =
                CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let mut hits = Vec::new();

            if let Ok(s) = state().lock() {
                let old_f = SelectObject(mem_dc, search_font);
                let search_text = if s.query.is_empty() {
                    SetTextColor(mem_dc, COLORREF(0x00C8_CCD4));
                    String::from("Search")
                } else {
                    SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
                    s.query.clone()
                };
                let wide_q = HSTRING::from(search_text.as_str());
                let mut qbuf: Vec<u16> = wide_q.as_wide().to_vec();
                let mut qrc = RECT {
                    left: search_x + 34,
                    top: search_y,
                    right: search_x + search_w - 10,
                    bottom: search_y + search_h,
                };
                DrawTextW(
                    mem_dc,
                    &mut qbuf,
                    &mut qrc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
                SelectObject(mem_dc, old_f);

                // Grid layout (7x5 like macOS Launchpad)
                let filtered = filtered_indices(&s);
                let total_pages = (filtered.len().max(1) + PER_PAGE - 1) / PER_PAGE;
                let cur_page = s.page.min(total_pages.saturating_sub(1));
                let start = cur_page * PER_PAGE;
                let page_slice = &filtered[start..(start + PER_PAGE).min(filtered.len())];

                let margin_x = (w as f32 * 0.08) as i32;
                let top_y = search_y + search_h + 26;
                let bottom_margin = 44;
                let grid_w = (w - margin_x * 2).max(400);
                let grid_h = (h - top_y - bottom_margin).max(200);
                let cell_w = grid_w / COLS as i32;
                let cell_h = grid_h / ROWS as i32;

                let old_lf = SelectObject(mem_dc, label_font);
                SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));

                for (slot, &app_idx) in page_slice.iter().enumerate() {
                    let row = (slot / COLS) as i32;
                    let col = (slot % COLS) as i32;
                    let cx = margin_x + col * cell_w;
                    let cy = top_y + row * cell_h;
                    let tile_rc = RECT {
                        left: cx + 8,
                        top: cy + 4,
                        right: cx + cell_w - 8,
                        bottom: cy + cell_h - 6,
                    };

                    if s.hover_app_index == Some(app_idx) {
                        gdiplus_util::fill_round_rect(
                            g,
                            tile_rc.left as f32,
                            tile_rc.top as f32,
                            (tile_rc.right - tile_rc.left) as f32,
                            (tile_rc.bottom - tile_rc.top) as f32,
                            14.0,
                            0x30FF_FFFF,
                        );
                    }

                    let app = &s.apps[app_idx];
                    let icon_sz = 48;
                    let icon_x = (tile_rc.left + tile_rc.right - icon_sz) / 2;
                    let icon_y = tile_rc.top + 8;

                    if !app.icon.0.is_null() {
                        let _ = DrawIconEx(
                            mem_dc,
                            icon_x,
                            icon_y,
                            app.icon,
                            icon_sz,
                            icon_sz,
                            0,
                            None,
                            DI_NORMAL,
                        );
                    } else {
                        gdiplus_util::fill_round_rect(
                            g,
                            icon_x as f32,
                            icon_y as f32,
                            icon_sz as f32,
                            icon_sz as f32,
                            12.0,
                            0xFF4A_90E2,
                        );
                    }

                    let mut text_rc = RECT {
                        left: tile_rc.left + 4,
                        top: icon_y + icon_sz + 6,
                        right: tile_rc.right - 4,
                        bottom: tile_rc.bottom - 2,
                    };
                    let wide_name = HSTRING::from(app.name.as_str());
                    let mut nbuf: Vec<u16> = wide_name.as_wide().to_vec();
                    DrawTextW(
                        mem_dc,
                        &mut nbuf,
                        &mut text_rc,
                        DT_CENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );

                    hits.push(TileHit {
                        rect: tile_rc,
                        app_index: app_idx,
                    });
                }

                SelectObject(mem_dc, old_lf);

                // Page indicator dots at bottom center
                if total_pages > 1 {
                    let dot_gap = 16;
                    let total_dot_w = (total_pages as i32 - 1) * dot_gap;
                    let start_x = (w - total_dot_w) / 2;
                    let dot_y = h - 20;
                    for p in 0..total_pages {
                        let color = if p == cur_page { 0xFFFF_FFFF } else { 0x55FF_FFFF };
                        gdiplus_util::fill_circle(
                            g,
                            (start_x + p as i32 * dot_gap) as f32,
                            dot_y as f32,
                            4.0,
                            color,
                        );
                    }
                }
            }

            if let Ok(mut s) = state().lock() {
                s.tile_hits = hits;
            }

            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(search_font);
            let _ = DeleteObject(label_font);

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
