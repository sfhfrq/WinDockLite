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
use crate::icon_pack;

const COLS: usize = 7;
const ROWS: usize = 5;
const PER_PAGE: usize = COLS * ROWS;

#[derive(Clone)]
struct AppShortcut {
    name: String,
    path: PathBuf,
    icon: HICON,
    macos_key: Option<&'static str>,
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
    search_active: bool,
    page: usize,
    hover_app_index: Option<usize>,
    tile_hits: Vec<TileHit>,
    search_rect: RECT,
    prev_btn_rect: RECT,
    next_btn_rect: RECT,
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
            search_active: false,
            page: 0,
            hover_app_index: None,
            tile_hits: Vec::new(),
            search_rect: RECT::default(),
            prev_btn_rect: RECT::default(),
            next_btn_rect: RECT::default(),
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

pub fn is_open() -> bool {
    state()
        .lock()
        .ok()
        .and_then(|s| s.hwnd)
        .map(|h| unsafe { IsWindowVisible(h).as_bool() })
        .unwrap_or(false)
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
        let macos_key = icon_pack::map_app_to_macos_icon(&name);
        let icon = if macos_key.is_some() {
            HICON::default()
        } else {
            extract_shortcut_icon(&path)
        };
        apps.push(AppShortcut {
            name,
            path,
            icon,
            macos_key,
        });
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
                    s.search_active = false;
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
                    (screen_h - crate::topbar::TOPBAR_HEIGHT - crate::dock::DOCK_HEIGHT + 12)
                        .max(300),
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
        let height = (screen_h - top - crate::dock::DOCK_HEIGHT + 12).max(300);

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
                s.search_active = false;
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

fn rect_contains(r: RECT, pt: POINT) -> bool {
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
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
                0x1B /* ESC */ => {
                    let was_search = state().lock().map(|s| s.search_active).unwrap_or(false);
                    if was_search {
                        if let Ok(mut s) = state().lock() {
                            s.search_active = false;
                            s.query.clear();
                            s.page = 0;
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    } else {
                        hide();
                    }
                }
                0x0D /* ENTER */ => {
                    let first = state()
                        .lock()
                        .ok()
                        .and_then(|s| filtered_indices(&s).first().copied());
                    if let Some(idx) = first {
                        launch_app_index(idx);
                    }
                }
                0x08 /* BACKSPACE */ => {
                    let mut changed = false;
                    if let Ok(mut s) = state().lock() {
                        if s.search_active && !s.query.is_empty() {
                            s.query.pop();
                            s.page = 0;
                            changed = true;
                        }
                    }
                    if changed {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                0x25 /* LEFT */ => {
                    if let Ok(mut s) = state().lock() {
                        if s.page > 0 {
                            s.page -= 1;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                0x27 /* RIGHT */ => {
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
            // Only type into Search after the user explicitly clicks the Search bar!
            let search_on = state().lock().map(|s| s.search_active).unwrap_or(false);
            if search_on {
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
            let pt = POINT { x, y };
            let mut changed = false;
            if let Ok(mut s) = state().lock() {
                let hovered = s
                    .tile_hits
                    .iter()
                    .find(|t| rect_contains(t.rect, pt))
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

            enum ClickOutcome {
                SearchToggle,
                PrevPage,
                NextPage,
                LaunchApp(usize),
                Dismiss,
            }

            let outcome = state()
                .lock()
                .ok()
                .map(|s| {
                    if rect_contains(s.search_rect, pt) {
                        ClickOutcome::SearchToggle
                    } else if rect_contains(s.prev_btn_rect, pt) {
                        ClickOutcome::PrevPage
                    } else if rect_contains(s.next_btn_rect, pt) {
                        ClickOutcome::NextPage
                    } else if let Some(hit) = s.tile_hits.iter().find(|t| rect_contains(t.rect, pt)) {
                        ClickOutcome::LaunchApp(hit.app_index)
                    } else {
                        ClickOutcome::Dismiss
                    }
                })
                .unwrap_or(ClickOutcome::Dismiss);

            match outcome {
                ClickOutcome::SearchToggle => {
                    if let Ok(mut s) = state().lock() {
                        s.search_active = true;
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                ClickOutcome::PrevPage => {
                    if let Ok(mut s) = state().lock() {
                        if s.page > 0 {
                            s.page -= 1;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                ClickOutcome::NextPage => {
                    if let Ok(mut s) = state().lock() {
                        let total = filtered_indices(&s).len();
                        let max_page = total.saturating_sub(1) / PER_PAGE;
                        if s.page < max_page {
                            s.page += 1;
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                ClickOutcome::LaunchApp(idx) => launch_app_index(idx),
                ClickOutcome::Dismiss => hide(),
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

            let bg = CreateSolidBrush(COLORREF(0x0046_3C36));
            FillRect(mem_dc, &rc, bg);
            let _ = DeleteObject(bg);

            let g = gdiplus_util::create_graphics(mem_dc);

            let search_w = 270;
            let search_h = 30;
            let search_x = (w - search_w) / 2;
            let search_y = 20;
            let search_rect = RECT {
                left: search_x,
                top: search_y,
                right: search_x + search_w,
                bottom: search_y + search_h,
            };

            let search_font: HFONT =
                CreateFontW(16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let arrow_font: HFONT =
                CreateFontW(24, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let label_font: HFONT =
                CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let mut hits = Vec::new();
            let mut prev_rect = RECT::default();
            let mut next_rect = RECT::default();

            if let Ok(s) = state().lock() {
                // Search pill (only active after clicking it!)
                gdiplus_util::fill_round_rect(
                    g,
                    search_x as f32,
                    search_y as f32,
                    search_w as f32,
                    search_h as f32,
                    8.0,
                    if s.search_active { 0x4EFF_FFFF } else { 0x2EFF_FFFF },
                );
                gdiplus_util::stroke_round_rect(
                    g,
                    search_x as f32,
                    search_y as f32,
                    search_w as f32,
                    search_h as f32,
                    8.0,
                    if s.search_active { 0xFF4A_A0FF } else { 0x66FF_FFFF },
                    if s.search_active { 1.6 } else { 1.0 },
                );
                gdiplus_util::draw_search_icon(
                    g,
                    (search_x + 12) as f32,
                    (search_y + 8) as f32,
                    14.0,
                    0xDDFF_FFFF,
                );

                let old_f = SelectObject(mem_dc, search_font);
                let search_text = if s.query.is_empty() && !s.search_active {
                    SetTextColor(mem_dc, COLORREF(0x00C8_CCD4));
                    String::from("Click to Search")
                } else if s.search_active {
                    SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
                    format!("{}|", s.query)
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

                let filtered = filtered_indices(&s);
                let total_pages = (filtered.len().max(1) + PER_PAGE - 1) / PER_PAGE;
                let cur_page = s.page.min(total_pages.saturating_sub(1));
                let start = cur_page * PER_PAGE;
                let page_slice = &filtered[start..(start + PER_PAGE).min(filtered.len())];

                // Left / Right page navigation circular buttons (< and >)
                let btn_sz = 46;
                let btn_y = (h - btn_sz) / 2;
                let old_af = SelectObject(mem_dc, arrow_font);
                SetTextColor(mem_dc, COLORREF(0x00FF_FFFF));
                if cur_page > 0 {
                    prev_rect = RECT { left: 18, top: btn_y, right: 18 + btn_sz, bottom: btn_y + btn_sz };
                    gdiplus_util::fill_circle(g, (18 + btn_sz / 2) as f32, (btn_y + btn_sz / 2) as f32, 22.0, 0x44FF_FFFF);
                    let mut lt = [b'<' as u16];
                    let mut r = prev_rect;
                    DrawTextW(mem_dc, &mut lt, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                if cur_page + 1 < total_pages {
                    next_rect = RECT { left: w - 18 - btn_sz, top: btn_y, right: w - 18, bottom: btn_y + btn_sz };
                    gdiplus_util::fill_circle(g, (w - 18 - btn_sz / 2) as f32, (btn_y + btn_sz / 2) as f32, 22.0, 0x44FF_FFFF);
                    let mut gt = [b'>' as u16];
                    let mut r = next_rect;
                    DrawTextW(mem_dc, &mut gt, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                }
                SelectObject(mem_dc, old_af);

                // Grid layout (7x5)
                let margin_x = 84;
                let top_y = search_y + search_h + 24;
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
                        left: cx + 6,
                        top: cy + 4,
                        right: cx + cell_w - 6,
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
                    let icon_sz = 50;
                    let icon_x = (tile_rc.left + tile_rc.right - icon_sz) / 2;
                    let icon_y = tile_rc.top + 8;

                    let drew_macos = app
                        .macos_key
                        .map(|k| icon_pack::draw_named_icon(g, k, icon_x, icon_y, icon_sz))
                        .unwrap_or(false);

                    if !drew_macos {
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
                s.search_rect = search_rect;
                s.prev_btn_rect = prev_rect;
                s.next_btn_rect = next_rect;
            }

            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(search_font);
            let _ = DeleteObject(arrow_font);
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
