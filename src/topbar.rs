use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DRAW_TEXT_FORMAT, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER,
    HFONT, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongW, GetWindowTextW,
    IsIconic, IsWindowVisible, LoadCursorW, PostQuitMessage, RegisterClassExW, SetTimer,
    SetWindowPos, ShowWindow, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW, GWL_EXSTYLE, HWND_TOPMOST,
    IDC_ARROW, MF_SEPARATOR, MF_STRING, SM_CXSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::audio::{adjust_volume, read_audio_state, AudioState};
use crate::dwm_glass;
use crate::finder;
use crate::flyouts::{self, FlyoutKind};
use crate::gdiplus_util;
use crate::launchpad;
use crate::shell_mode;
use crate::sys_metrics::{MetricsCollector, NetworkKind, SystemMetrics};
use crate::trash;
use crate::tray_host::{self, TrayIconEntry};

pub const TOPBAR_HEIGHT: i32 = 26;
const TIMER_EDGE_ID: usize = 10;
const TIMER_METRICS_ID: usize = 11;

const MENU_FINDER: u32 = 1;
const MENU_LAUNCHPAD: u32 = 2;
const MENU_TERMINAL: u32 = 3;
const MENU_TASKMGR: u32 = 4;
const MENU_SETTINGS: u32 = 5;
const MENU_CONTROL_PANEL: u32 = 6;
const MENU_CPL_PROGRAMS: u32 = 7;
const MENU_CPL_SOUND: u32 = 8;
const MENU_CPL_NETWORK: u32 = 9;
const MENU_CPL_POWER: u32 = 10;
const MENU_CPL_SYSTEM: u32 = 11;
const MENU_CPL_DATETIME: u32 = 12;
const MENU_EMPTY_TRASH: u32 = 13;
const MENU_TOGGLE_EXPLORER: u32 = 14;
const MENU_EXIT: u32 = 15;

const GO_HOME: u32 = 20;
const GO_DESKTOP: u32 = 21;
const GO_DOCUMENTS: u32 = 22;
const GO_DOWNLOADS: u32 = 23;
const GO_DRIVE_C: u32 = 24;
const GO_DRIVE_D: u32 = 25;

#[derive(Clone)]
enum TopAction {
    SystemMenu,
    OpenFinder,
    GoMenu,
    OpenLaunchpad,
    OpenWifiFlyout,
    OpenAudioFlyout,
    OpenBatteryFlyout,
    OpenTrayAppsFlyout,
    TrayClick(TrayIconEntry),
    ExitShell,
}

struct HitZone {
    rect: RECT,
    action: TopAction,
}

struct TopBarState {
    collector: MetricsCollector,
    metrics: SystemMetrics,
    audio: AudioState,
    active_app: String,
    tray_icons: Vec<TrayIconEntry>,
    hit_zones: Vec<HitZone>,
    visible: bool,
    menu_open: bool,
    last_render_key: String,
}

static STATE: OnceLock<Mutex<TopBarState>> = OnceLock::new();

fn state() -> &'static Mutex<TopBarState> {
    STATE.get_or_init(|| {
        Mutex::new(TopBarState {
            collector: MetricsCollector::new(),
            metrics: SystemMetrics::default(),
            audio: AudioState::default(),
            active_app: String::from("Finder"),
            tray_icons: Vec::new(),
            hit_zones: Vec::new(),
            visible: true,
            menu_open: false,
            last_render_key: String::new(),
        })
    })
}

pub fn create(hinstance: HINSTANCE) -> windows::core::Result<HWND> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(topbar_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteTopBarClass"),
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | windows::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE,
            w!("WinDockLiteTopBarClass"),
            w!("WinDockLite TopBar"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            screen_w,
            TOPBAR_HEIGHT,
            None,
            None,
            hinstance,
            None,
        )?;
        dwm_glass::apply_glass(hwnd, false, 232);
        Ok(hwnd)
    }
}

/// Returns true if a regular user application window is currently focused (so TopBar auto-hides).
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

fn update_autohide(hwnd: HWND) {
    let mut pt = POINT::default();
    let _ = unsafe { GetCursorPos(&mut pt) };

    let keep_shown = launchpad::is_open()
        || flyouts::is_open()
        || state().lock().map(|s| s.menu_open).unwrap_or(false)
        || !is_normal_app_focused(hwnd);

    let currently_vis = state().lock().map(|s| s.visible).unwrap_or(true);
    let should_show = if keep_shown {
        true
    } else if currently_vis {
        pt.y <= TOPBAR_HEIGHT + 8
    } else {
        pt.y <= 2
    };

    if should_show != currently_vis {
        if let Ok(mut s) = state().lock() {
            s.visible = should_show;
        }
        unsafe {
            if should_show {
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    0,
                    0,
                    screen_w,
                    TOPBAR_HEIGHT,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = InvalidateRect(hwnd, None, false);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

fn update_snapshot_if_changed(self_hwnd: HWND) {
    let visible = state().lock().map(|s| s.visible).unwrap_or(true);
    if !visible {
        return;
    }

    let active_app = unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == self_hwnd {
            String::from("Finder")
        } else {
            let mut buf = [0u16; 96];
            let len = GetWindowTextW(fg, &mut buf);
            if len > 0 {
                let raw = String::from_utf16_lossy(&buf[..len as usize]);
                if raw.starts_with("WinDockLite") {
                    String::from("Finder")
                } else {
                    raw.chars().take(24).collect()
                }
            } else {
                String::from("Finder")
            }
        }
    };

    let tray_icons = tray_host::list_tray_icons();
    let mut need_repaint = false;
    if let Ok(mut s) = state().lock() {
        s.metrics = s.collector.collect();
        s.audio = read_audio_state();
        s.active_app = active_app;
        s.tray_icons = tray_icons;

        let key = format!(
            "{}|{}|{}|{:?}|{}|{:?}|{}|{}|{}",
            s.active_app,
            s.metrics.cpu_percent,
            s.metrics.ram_percent,
            s.metrics.battery_percent,
            s.metrics.battery_charging,
            s.metrics.network,
            s.metrics.time_str,
            s.audio.volume_percent,
            s.audio.muted
        );
        if key != s.last_render_key {
            s.last_render_key = key;
            need_repaint = true;
        }
    }
    if need_repaint {
        unsafe {
            let _ = InvalidateRect(self_hwnd, None, false);
        }
    }
}

unsafe fn draw_label(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: &RECT,
    text: &str,
    align: u32,
    color: u32,
) {
    SetTextColor(hdc, COLORREF(color));
    let wide = HSTRING::from(text);
    let mut r = *rect;
    let mut buf: Vec<u16> = wide.as_wide().to_vec();
    DrawTextW(
        hdc,
        &mut buf,
        &mut r,
        DRAW_TEXT_FORMAT(align | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0),
    );
}

unsafe fn show_system_menu(hwnd: HWND) {
    if let Ok(mut s) = state().lock() {
        s.menu_open = true;
    }
    let Ok(menu) = CreatePopupMenu() else { return };
    let explorer_running = shell_mode::is_explorer_shell_running();
    let toggle_label = if explorer_running {
        w!("Stop Windows Explorer (Lite Shell Mode)")
    } else {
        w!("Restore Windows Explorer")
    };

    let _ = AppendMenuW(menu, MF_STRING, MENU_FINDER as usize, w!("Open Finder"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_LAUNCHPAD as usize, w!("Launchpad (All Apps)"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_TERMINAL as usize, w!("Open Terminal"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_SETTINGS as usize, w!("Windows Settings"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_CONTROL_PANEL as usize, w!("Control Panel (Full)"));
    if let Ok(cpl_sub) = CreatePopupMenu() {
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_PROGRAMS as usize, w!("Programs & Features (appwiz.cpl)"));
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_SOUND as usize, w!("Sound Settings (mmsys.cpl)"));
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_NETWORK as usize, w!("Network Connections (ncpa.cpl)"));
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_POWER as usize, w!("Power Options (powercfg.cpl)"));
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_SYSTEM as usize, w!("System Properties (sysdm.cpl)"));
        let _ = AppendMenuW(cpl_sub, MF_STRING, MENU_CPL_DATETIME as usize, w!("Date & Time (timedate.cpl)"));
        let _ = AppendMenuW(
            menu,
            windows::Win32::UI::WindowsAndMessaging::MF_POPUP,
            cpl_sub.0 as usize,
            w!("Control Panel Applets (No Explorer)"),
        );
    }
    let _ = AppendMenuW(menu, MF_STRING, MENU_TASKMGR as usize, w!("Task Manager"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_EMPTY_TRASH as usize, w!("Empty Trash"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_EXPLORER as usize, toggle_label);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, w!("Exit WinDockLite"));

    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        8,
        TOPBAR_HEIGHT,
        0,
        hwnd,
        None,
    )
    .0 as u32;
    let _ = DestroyMenu(menu);
    if let Ok(mut s) = state().lock() {
        s.menu_open = false;
    }

    match cmd {
        MENU_FINDER => finder::open_or_focus(),
        MENU_LAUNCHPAD => launchpad::toggle(),
        MENU_TERMINAL => {
            ShellExecuteW(None, w!("open"), w!("wt.exe"), None, None, SW_SHOW);
        }
        MENU_SETTINGS => shell_mode::open_windows_settings(),
        MENU_CONTROL_PANEL => shell_mode::open_control_panel_full(),
        MENU_CPL_PROGRAMS => shell_mode::open_cpl_applet("appwiz.cpl"),
        MENU_CPL_SOUND => shell_mode::open_cpl_applet("mmsys.cpl"),
        MENU_CPL_NETWORK => shell_mode::open_cpl_applet("ncpa.cpl"),
        MENU_CPL_POWER => shell_mode::open_cpl_applet("powercfg.cpl"),
        MENU_CPL_SYSTEM => shell_mode::open_cpl_applet("sysdm.cpl"),
        MENU_CPL_DATETIME => shell_mode::open_cpl_applet("timedate.cpl"),
        MENU_TASKMGR => {
            ShellExecuteW(None, w!("open"), w!("taskmgr.exe"), None, None, SW_SHOW);
        }
        MENU_EMPTY_TRASH => {
            let _ = trash::empty_trash(Some(hwnd));
        }
        MENU_TOGGLE_EXPLORER => {
            if explorer_running {
                let _ = shell_mode::stop_explorer_process();
            } else {
                shell_mode::start_explorer_process();
            }
        }
        MENU_EXIT => PostQuitMessage(0),
        _ => {}
    }
}

unsafe fn show_go_menu(hwnd: HWND, x: i32) {
    if let Ok(mut s) = state().lock() {
        s.menu_open = true;
    }
    let Ok(menu) = CreatePopupMenu() else { return };
    let _ = AppendMenuW(menu, MF_STRING, GO_HOME as usize, w!("Home"));
    let _ = AppendMenuW(menu, MF_STRING, GO_DESKTOP as usize, w!("Desktop"));
    let _ = AppendMenuW(menu, MF_STRING, GO_DOCUMENTS as usize, w!("Documents"));
    let _ = AppendMenuW(menu, MF_STRING, GO_DOWNLOADS as usize, w!("Downloads"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, GO_DRIVE_C as usize, w!("Local Disk (C:)"));
    let _ = AppendMenuW(menu, MF_STRING, GO_DRIVE_D as usize, w!("Local Disk (D:)"));

    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        x,
        TOPBAR_HEIGHT,
        0,
        hwnd,
        None,
    )
    .0 as u32;
    let _ = DestroyMenu(menu);
    if let Ok(mut s) = state().lock() {
        s.menu_open = false;
    }

    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    match cmd {
        GO_HOME => {
            if let Some(h) = home {
                finder::open_directory(h);
            }
        }
        GO_DESKTOP => {
            if let Some(h) = home {
                finder::open_directory(h.join("Desktop"));
            }
        }
        GO_DOCUMENTS => {
            if let Some(h) = home {
                finder::open_directory(h.join("Documents"));
            }
        }
        GO_DOWNLOADS => {
            if let Some(h) = home {
                finder::open_directory(h.join("Downloads"));
            }
        }
        GO_DRIVE_C => finder::open_directory(PathBuf::from("C:\\")),
        GO_DRIVE_D => finder::open_directory(PathBuf::from("D:\\")),
        _ => {}
    }
}

fn find_hit(lparam: LPARAM) -> Option<(TopAction, RECT)> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let pt = POINT { x, y };

    state().lock().ok().and_then(|s| {
        s.hit_zones
            .iter()
            .find(|z| {
                pt.x >= z.rect.left
                    && pt.x <= z.rect.right
                    && pt.y >= z.rect.top
                    && pt.y <= z.rect.bottom
            })
            .map(|z| (z.action.clone(), z.rect))
    })
}

unsafe extern "system" fn topbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            update_snapshot_if_changed(hwnd);
            SetTimer(hwnd, TIMER_EDGE_ID, 120, None);
            SetTimer(hwnd, TIMER_METRICS_ID, 2000, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_EDGE_ID {
                update_autohide(hwnd);
            } else if wparam.0 == TIMER_METRICS_ID {
                update_snapshot_if_changed(hwnd);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEWHEEL => {
            let delta_raw = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let step = if delta_raw > 0 { 0.05 } else { -0.05 };
            let updated = adjust_volume(step);
            if let Ok(mut s) = state().lock() {
                s.audio = updated;
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some((action, rect)) = find_hit(lparam) {
                let anchor_x = (rect.left + rect.right) / 2;
                match action {
                    TopAction::SystemMenu => show_system_menu(hwnd),
                    TopAction::OpenFinder => finder::open_or_focus(),
                    TopAction::GoMenu => show_go_menu(hwnd, rect.left),
                    TopAction::OpenLaunchpad => {
                        flyouts::hide();
                        launchpad::toggle();
                    }
                    TopAction::OpenWifiFlyout => flyouts::toggle(FlyoutKind::Wifi, anchor_x),
                    TopAction::OpenAudioFlyout => flyouts::toggle(FlyoutKind::Audio, anchor_x),
                    TopAction::OpenBatteryFlyout => flyouts::toggle(FlyoutKind::Battery, anchor_x),
                    TopAction::OpenTrayAppsFlyout => flyouts::toggle(FlyoutKind::TrayApps, anchor_x),
                    TopAction::TrayClick(entry) => tray_host::notify_icon_click(&entry, false),
                    TopAction::ExitShell => PostQuitMessage(0),
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some((TopAction::TrayClick(entry), _)) = find_hit(lparam) {
                tray_host::notify_icon_click(&entry, true);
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

            let bg_brush = CreateSolidBrush(COLORREF(0x00F5_F0EE));
            FillRect(mem_dc, &rc, bg_brush);
            let _ = DeleteObject(bg_brush);

            let line_rc = RECT {
                left: 0,
                top: h - 1,
                right: w,
                bottom: h,
            };
            let line_brush = CreateSolidBrush(COLORREF(0x00CE_C8C4));
            FillRect(mem_dc, &line_rc, line_brush);
            let _ = DeleteObject(line_brush);

            let g = gdiplus_util::create_graphics(mem_dc);
            let font_bold: HFONT =
                CreateFontW(15, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_reg: HFONT =
                CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let mut zones = Vec::new();
            let dark_text = 0x001E_1A18;

            if let Ok(s) = state().lock() {
                let sys_rc = RECT { left: 8, top: 0, right: 34, bottom: h };
                gdiplus_util::fill_circle(g, 20.0, (h as f32) * 0.50, 6.0, 0xFF1E_1E24);
                gdiplus_util::fill_circle(g, 24.0, (h as f32) * 0.42, 2.4, 0xFFEE_F0F5);
                zones.push(HitZone { rect: sys_rc, action: TopAction::SystemMenu });

                let old_f = SelectObject(mem_dc, font_bold);
                let app_rc = RECT { left: 38, top: 0, right: 158, bottom: h };
                draw_label(mem_dc, &app_rc, &s.active_app, DT_LEFT.0, dark_text);
                zones.push(HitZone { rect: app_rc, action: TopAction::OpenFinder });

                SelectObject(mem_dc, font_reg);
                let file_rc = RECT { left: 162, top: 0, right: 200, bottom: h };
                draw_label(mem_dc, &file_rc, "File", DT_CENTER.0, dark_text);
                zones.push(HitZone { rect: file_rc, action: TopAction::OpenFinder });

                let apps_rc = RECT { left: 204, top: 0, right: 256, bottom: h };
                draw_label(mem_dc, &apps_rc, "Apps", DT_CENTER.0, dark_text);
                zones.push(HitZone { rect: apps_rc, action: TopAction::OpenLaunchpad });

                let go_rc = RECT { left: 260, top: 0, right: 294, bottom: h };
                draw_label(mem_dc, &go_rc, "Go", DT_CENTER.0, dark_text);
                zones.push(HitZone { rect: go_rc, action: TopAction::GoMenu });

                let sys_menu_rc = RECT { left: 298, top: 0, right: 356, bottom: h };
                draw_label(mem_dc, &sys_menu_rc, "System", DT_CENTER.0, dark_text);
                zones.push(HitZone { rect: sys_menu_rc, action: TopAction::SystemMenu });

                let mut rx = w - 8;

                let exit_rc = RECT { left: rx - 40, top: 3, right: rx, bottom: h - 3 };
                gdiplus_util::fill_round_rect(
                    g,
                    exit_rc.left as f32,
                    exit_rc.top as f32,
                    40.0,
                    (h - 6) as f32,
                    5.0,
                    0x2200_0000,
                );
                draw_label(mem_dc, &exit_rc, "Exit", DT_CENTER.0, 0x0030_28C0);
                zones.push(HitZone { rect: exit_rc, action: TopAction::ExitShell });
                rx -= 48;

                let search_rc = RECT { left: rx - 24, top: 0, right: rx, bottom: h };
                gdiplus_util::draw_search_icon(
                    g,
                    (search_rc.left + 5) as f32,
                    6.0,
                    13.0,
                    0xFF1A_1A1E,
                );
                zones.push(HitZone { rect: search_rc, action: TopAction::OpenLaunchpad });
                rx -= 30;

                let clock_rc = RECT { left: rx - 118, top: 0, right: rx, bottom: h };
                draw_label(mem_dc, &clock_rc, &s.metrics.time_str, DT_CENTER.0, dark_text);
                rx -= 124;

                // Interactive Battery icon + % -> opens Battery & Power Plan flyout
                if let Some(bat) = s.metrics.battery_percent {
                    let bat_rc = RECT { left: rx - 64, top: 0, right: rx, bottom: h };
                    gdiplus_util::draw_battery_icon(
                        g,
                        (bat_rc.left + 2) as f32,
                        7.0,
                        23.0,
                        12.0,
                        bat,
                        s.metrics.battery_charging,
                    );
                    let pct_rc = RECT { left: bat_rc.left + 28, top: 0, right: bat_rc.right, bottom: h };
                    draw_label(mem_dc, &pct_rc, &format!("{}%", bat), DT_LEFT.0, dark_text);
                    zones.push(HitZone { rect: bat_rc, action: TopAction::OpenBatteryFlyout });
                    rx -= 70;
                }

                // Interactive Audio speaker + % -> opens draggable Volume Slider flyout
                let vol_rc = RECT { left: rx - 56, top: 0, right: rx, bottom: h };
                gdiplus_util::draw_speaker_icon(
                    g,
                    (vol_rc.left + 2) as f32,
                    6.0,
                    14.0,
                    s.audio.muted || !s.audio.available,
                );
                let vol_lbl_rc = RECT { left: vol_rc.left + 18, top: 0, right: vol_rc.right, bottom: h };
                let vol_txt = if !s.audio.available {
                    String::from("--")
                } else if s.audio.muted {
                    String::from("0%")
                } else {
                    format!("{}%", s.audio.volume_percent)
                };
                draw_label(mem_dc, &vol_lbl_rc, &vol_txt, DT_LEFT.0, dark_text);
                zones.push(HitZone { rect: vol_rc, action: TopAction::OpenAudioFlyout });
                rx -= 62;

                // Interactive Wi-Fi icon -> opens Wi-Fi & Network flyout
                let net_rc = RECT { left: rx - 28, top: 0, right: rx, bottom: h };
                gdiplus_util::draw_wifi_icon(
                    g,
                    (net_rc.left + 6) as f32,
                    6.0,
                    15.0,
                    s.metrics.network != NetworkKind::Offline,
                );
                zones.push(HitZone { rect: net_rc, action: TopAction::OpenWifiFlyout });
                rx -= 34;

                // System Tray & Running Apps button (^ chevron, inspired by MacDock)
                let tray_btn_rc = RECT { left: rx - 28, top: 3, right: rx, bottom: h - 3 };
                gdiplus_util::fill_round_rect(
                    g,
                    tray_btn_rc.left as f32,
                    tray_btn_rc.top as f32,
                    28.0,
                    (h - 6) as f32,
                    5.0,
                    0x1A00_0000,
                );
                draw_label(mem_dc, &tray_btn_rc, "^", DT_CENTER.0, dark_text);
                zones.push(HitZone {
                    rect: tray_btn_rc,
                    action: TopAction::OpenTrayAppsFlyout,
                });
                rx -= 34;

                let stat_txt = format!("CPU {}%  RAM {}%", s.metrics.cpu_percent, s.metrics.ram_percent);
                let stat_rc = RECT { left: rx - 122, top: 0, right: rx, bottom: h };
                draw_label(mem_dc, &stat_rc, &stat_txt, DT_CENTER.0, 0x0058_5450);
                rx -= 128;

                for entry in s.tray_icons.iter().take(5) {
                    let short: String = entry.tooltip.chars().take(6).collect();
                    let tray_rc = RECT { left: rx - 54, top: 3, right: rx, bottom: h - 3 };
                    gdiplus_util::fill_round_rect(
                        g,
                        tray_rc.left as f32,
                        tray_rc.top as f32,
                        54.0,
                        (h - 6) as f32,
                        5.0,
                        0x1A00_0000,
                    );
                    draw_label(mem_dc, &tray_rc, &short, DT_CENTER.0, dark_text);
                    zones.push(HitZone {
                        rect: tray_rc,
                        action: TopAction::TrayClick(entry.clone()),
                    });
                    rx -= 60;
                }

                SelectObject(mem_dc, old_f);
            }

            if let Ok(mut s) = state().lock() {
                s.hit_zones = zones;
            }

            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(font_bold);
            let _ = DeleteObject(font_reg);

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
