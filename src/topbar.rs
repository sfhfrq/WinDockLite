use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    InvalidateRect, SelectObject, SetBkMode, SetTextColor, DRAW_TEXT_FORMAT, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HFONT, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowTextW, LoadCursorW,
    PostQuitMessage, RegisterClassExW, SetTimer, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW,
    IDC_ARROW, MF_SEPARATOR, MF_STRING, SM_CXSCREEN, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_TOPALIGN, WM_CREATE, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::audio::{adjust_volume, read_audio_state, toggle_mute, AudioState};
use crate::dwm_glass;
use crate::finder;
use crate::shell_mode;
use crate::sys_metrics::{MetricsCollector, NetworkKind, SystemMetrics};
use crate::trash;
use crate::tray_host::{self, TrayIconEntry};

pub const TOPBAR_HEIGHT: i32 = 30;
const TIMER_REFRESH_ID: usize = 1;

const MENU_FINDER: u32 = 1;
const MENU_TERMINAL: u32 = 2;
const MENU_TASKMGR: u32 = 3;
const MENU_EMPTY_TRASH: u32 = 4;
const MENU_TOGGLE_EXPLORER: u32 = 5;
const MENU_EXIT: u32 = 6;

#[derive(Clone)]
enum TopAction {
    SystemMenu,
    OpenFinder,
    OpenNetwork,
    ToggleMute,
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
    active_title: String,
    tray_icons: Vec<TrayIconEntry>,
    hit_zones: Vec<HitZone>,
}

static STATE: OnceLock<Mutex<TopBarState>> = OnceLock::new();

fn state() -> &'static Mutex<TopBarState> {
    STATE.get_or_init(|| {
        Mutex::new(TopBarState {
            collector: MetricsCollector::new(),
            metrics: SystemMetrics::default(),
            audio: AudioState::default(),
            active_title: String::from("Desktop"),
            tray_icons: Vec::new(),
            hit_zones: Vec::new(),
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
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
        // Native DWM Acrylic glass with subtle dark macOS tint (zero GPU render loop).
        dwm_glass::apply_glass(hwnd, false, 0xCC1E_1C1A);
        Ok(hwnd)
    }
}

fn update_snapshot(self_hwnd: HWND) {
    let active_title = unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == self_hwnd {
            String::from("WinDockLite")
        } else {
            let mut buf = [0u16; 128];
            let len = GetWindowTextW(fg, &mut buf);
            if len > 0 {
                String::from_utf16_lossy(&buf[..len as usize])
            } else {
                String::from("Desktop")
            }
        }
    };

    let tray_icons = tray_host::list_tray_icons();
    if let Ok(mut s) = state().lock() {
        s.metrics = s.collector.collect();
        s.audio = read_audio_state();
        s.active_title = active_title;
        s.tray_icons = tray_icons;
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
    let Ok(menu) = CreatePopupMenu() else { return };
    let explorer_running = shell_mode::is_explorer_shell_running();
    let toggle_label = if explorer_running {
        w!("Stop Windows Explorer (Lite Shell Mode)")
    } else {
        w!("Restore Windows Explorer")
    };

    let _ = AppendMenuW(menu, MF_STRING, MENU_FINDER as usize, w!("Open Finder"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_TERMINAL as usize, w!("Open Terminal"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_TASKMGR as usize, w!("Task Manager"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_EMPTY_TRASH as usize, w!("Empty Trash"));
    let _ = AppendMenuW(menu, MF_STRING, MENU_TOGGLE_EXPLORER as usize, toggle_label);
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(menu, MF_STRING, MENU_EXIT as usize, w!("Exit WinDockLite"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        10,
        TOPBAR_HEIGHT,
        0,
        hwnd,
        None,
    )
    .0 as u32;
    let _ = DestroyMenu(menu);

    match cmd {
        MENU_FINDER => finder::open_or_focus(),
        MENU_TERMINAL => {
            ShellExecuteW(None, w!("open"), w!("wt.exe"), None, None, SW_SHOW);
        }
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

fn find_hit(lparam: LPARAM) -> Option<TopAction> {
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
            .map(|z| z.action.clone())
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
            update_snapshot(hwnd);
            SetTimer(hwnd, TIMER_REFRESH_ID, 1000, None);
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_REFRESH_ID {
                update_snapshot(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEWHEEL => {
            // Scroll wheel over the top bar adjusts master audio volume cleanly.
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
            if let Some(action) = find_hit(lparam) {
                match action {
                    TopAction::SystemMenu => show_system_menu(hwnd),
                    TopAction::OpenFinder => finder::open_or_focus(),
                    TopAction::OpenNetwork => {
                        ShellExecuteW(
                            None,
                            w!("open"),
                            w!("ms-settings:network-wifi"),
                            None,
                            None,
                            SW_SHOW,
                        );
                    }
                    TopAction::ToggleMute => {
                        let updated = toggle_mute();
                        if let Ok(mut s) = state().lock() {
                            s.audio = updated;
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    TopAction::TrayClick(entry) => tray_host::notify_icon_click(&entry, false),
                    TopAction::ExitShell => PostQuitMessage(0),
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some(TopAction::TrayClick(entry)) = find_hit(lparam) {
                tray_host::notify_icon_click(&entry, true);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);

            // Subtle dark glass base fill; DWM Acrylic provides live backdrop translucency.
            let bg_brush = CreateSolidBrush(COLORREF(0x0024_201E));
            FillRect(hdc, &rc, bg_brush);
            let _ = DeleteObject(bg_brush);

            let line_rc = RECT {
                left: 0,
                top: rc.bottom - 1,
                right: rc.right,
                bottom: rc.bottom,
            };
            let line_brush = CreateSolidBrush(COLORREF(0x0046_4240));
            FillRect(hdc, &line_rc, line_brush);
            let _ = DeleteObject(line_brush);

            let font: HFONT = CreateFontW(15, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let old_font = SelectObject(hdc, font);
            SetBkMode(hdc, TRANSPARENT);

            let mut zones = Vec::new();

            if let Ok(s) = state().lock() {
                // Left side: System Menu pill + Finder pill + Active Window Title
                let menu_rc = RECT { left: 8, top: 3, right: 112, bottom: rc.bottom - 3 };
                let pill_brush = CreateSolidBrush(COLORREF(0x003B_3634));
                FillRect(hdc, &menu_rc, pill_brush);
                draw_label(hdc, &menu_rc, "WinDockLite", DT_CENTER.0, 0x00FF_FFFF);
                zones.push(HitZone { rect: menu_rc, action: TopAction::SystemMenu });

                let finder_rc = RECT { left: 118, top: 3, right: 176, bottom: rc.bottom - 3 };
                FillRect(hdc, &finder_rc, pill_brush);
                draw_label(hdc, &finder_rc, "Finder", DT_CENTER.0, 0x00F0_F0F4);
                zones.push(HitZone { rect: finder_rc, action: TopAction::OpenFinder });
                let _ = DeleteObject(pill_brush);

                let title_rc = RECT {
                    left: 192,
                    top: 0,
                    right: (rc.right - 640).max(240),
                    bottom: rc.bottom,
                };
                draw_label(hdc, &title_rc, &s.active_title, DT_LEFT.0, 0x00C8_C8D0);

                // Right side Control Center: [Exit] | Clock | Battery | RAM | CPU | Audio | Network | 3rd-party Tray
                let mut right_x = rc.right - 8;

                let exit_rc = RECT { left: right_x - 46, top: 3, right: right_x, bottom: rc.bottom - 3 };
                let exit_brush = CreateSolidBrush(COLORREF(0x003C_345A));
                FillRect(hdc, &exit_rc, exit_brush);
                let _ = DeleteObject(exit_brush);
                draw_label(hdc, &exit_rc, "Exit", DT_CENTER.0, 0x00FF_FFFF);
                zones.push(HitZone { rect: exit_rc, action: TopAction::ExitShell });
                right_x -= 54;

                let clock_rc = RECT { left: right_x - 122, top: 0, right: right_x, bottom: rc.bottom };
                draw_label(hdc, &clock_rc, &s.metrics.time_str, DT_CENTER.0, 0x00FF_FFFF);
                right_x -= 128;

                if let Some(bat) = s.metrics.battery_percent {
                    let bat_text = if s.metrics.battery_charging {
                        format!("BAT {}%+", bat)
                    } else {
                        format!("BAT {}%", bat)
                    };
                    let bat_color = if bat <= 20 && !s.metrics.battery_charging {
                        0x0060_60FF
                    } else {
                        0x0090_F098
                    };
                    let bat_rc = RECT { left: right_x - 76, top: 0, right: right_x, bottom: rc.bottom };
                    draw_label(hdc, &bat_rc, &bat_text, DT_CENTER.0, bat_color);
                    right_x -= 82;
                }

                let ram_text = format!("RAM {}% ({}M)", s.metrics.ram_percent, s.metrics.ram_used_mb);
                let ram_rc = RECT { left: right_x - 118, top: 0, right: right_x, bottom: rc.bottom };
                draw_label(hdc, &ram_rc, &ram_text, DT_CENTER.0, 0x00DC_DCE4);
                right_x -= 124;

                let cpu_text = format!("CPU {}%", s.metrics.cpu_percent);
                let cpu_rc = RECT { left: right_x - 66, top: 0, right: right_x, bottom: rc.bottom };
                draw_label(hdc, &cpu_rc, &cpu_text, DT_CENTER.0, 0x00DC_DCE4);
                right_x -= 72;

                let ctrl_brush = CreateSolidBrush(COLORREF(0x003B_3634));
                let audio_text = if !s.audio.available {
                    String::from("VOL --")
                } else if s.audio.muted {
                    String::from("MUTED")
                } else {
                    format!("VOL {}%", s.audio.volume_percent)
                };
                let vol_rc = RECT { left: right_x - 68, top: 3, right: right_x, bottom: rc.bottom - 3 };
                FillRect(hdc, &vol_rc, ctrl_brush);
                draw_label(hdc, &vol_rc, &audio_text, DT_CENTER.0, 0x00FF_FFFF);
                zones.push(HitZone { rect: vol_rc, action: TopAction::ToggleMute });
                right_x -= 74;

                let (net_text, net_color) = match s.metrics.network {
                    NetworkKind::Wifi => ("Wi-Fi", 0x00FF_D88A),
                    NetworkKind::Ethernet => ("LAN", 0x00FF_D88A),
                    NetworkKind::Offline => ("Offline", 0x0090_9098),
                };
                let net_rc = RECT { left: right_x - 56, top: 3, right: right_x, bottom: rc.bottom - 3 };
                FillRect(hdc, &net_rc, ctrl_brush);
                draw_label(hdc, &net_rc, net_text, DT_CENTER.0, net_color);
                zones.push(HitZone { rect: net_rc, action: TopAction::OpenNetwork });
                right_x -= 64;

                // Minimalist 3rd-party tray icons (populated when explorer.exe is replaced)
                for entry in s.tray_icons.iter().take(5) {
                    let short: String = entry.tooltip.chars().take(6).collect();
                    let tray_rc = RECT { left: right_x - 58, top: 3, right: right_x, bottom: rc.bottom - 3 };
                    FillRect(hdc, &tray_rc, ctrl_brush);
                    draw_label(hdc, &tray_rc, &short, DT_CENTER.0, 0x00E8_E8F0);
                    zones.push(HitZone {
                        rect: tray_rc,
                        action: TopAction::TrayClick(entry.clone()),
                    });
                    right_x -= 64;
                }
                let _ = DeleteObject(ctrl_brush);
            }

            if let Ok(mut s) = state().lock() {
                s.hit_zones = zones;
            }

            SelectObject(hdc, old_font);
            let _ = DeleteObject(font);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
