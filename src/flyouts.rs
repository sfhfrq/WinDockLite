use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{
    BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HFONT,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::Networking::NetworkListManager::{
    INetworkListManager, NetworkListManager, NLM_ENUM_NETWORK_CONNECTED,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DrawIconEx, EnumWindows, GetClassLongPtrW, GetClientRect,
    GetSystemMetrics, GetWindowLongW, GetWindowTextLengthW, GetWindowTextW, IsIconic,
    IsWindowVisible, LoadCursorW, PostMessageW, RegisterClassExW, SendMessageTimeoutW,
    SetForegroundWindow, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW, DI_NORMAL, GCLP_HICON,
    GCLP_HICONSM, GWL_EXSTYLE, HICON, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IDC_ARROW,
    SMTO_ABORTIFHUNG, SM_CXSCREEN, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WM_ACTIVATE, WM_CLOSE,
    WM_ERASEBKGND, WM_GETICON, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_PAINT, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::audio;
use crate::dwm_glass;
use crate::gdiplus_util;
use crate::shell_mode;
use crate::sys_metrics::{self, NetworkKind};
use crate::tray_host::{self, TrayIconEntry};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutKind {
    Audio,
    Wifi,
    Battery,
    TrayApps,
}

#[derive(Clone)]
enum FlyAction {
    ToggleMute,
    SetVolumeSlider,
    ToggleWifi,
    ConnectWifi(String),
    OpenCpl(&'static str),
    OpenMsSettings(&'static str),
    SetPowerPlan(&'static str),
    FocusWindow(HWND),
    CloseWindow(HWND),
    ClickTray(TrayIconEntry),
}

struct HitBtn {
    rect: RECT,
    action: FlyAction,
}

#[derive(Clone)]
struct RunningAppRow {
    hwnd: HWND,
    title: String,
    icon: HICON,
}

struct FlyoutState {
    hwnd: Option<HWND>,
    kind: FlyoutKind,
    dragging_vol: bool,
    slider_rect: RECT,
    buttons: Vec<HitBtn>,
    scroll_offset: usize,
    // Wi-Fi snapshot refreshed when Wi-Fi flyout opens
    wifi_connected_ssid: Option<String>,
    wifi_profiles: Vec<String>,
    wifi_status_msg: String,
    wifi_enabled: bool,
    // Running apps snapshot refreshed when TrayApps flyout opens
    running_apps: Vec<RunningAppRow>,
    tray_entries: Vec<TrayIconEntry>,
}

unsafe impl Send for FlyoutState {}

static STATE: OnceLock<Mutex<FlyoutState>> = OnceLock::new();

fn state() -> &'static Mutex<FlyoutState> {
    STATE.get_or_init(|| {
        Mutex::new(FlyoutState {
            hwnd: None,
            kind: FlyoutKind::Audio,
            dragging_vol: false,
            slider_rect: RECT::default(),
            buttons: Vec::new(),
            scroll_offset: 0,
            wifi_connected_ssid: None,
            wifi_profiles: Vec::new(),
            wifi_status_msg: String::new(),
            wifi_enabled: true,
            running_apps: Vec::new(),
            tray_entries: Vec::new(),
        })
    })
}

pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(flyout_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteFlyoutClass"),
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

pub fn hide() {
    if let Some(h) = state().lock().ok().and_then(|s| s.hwnd) {
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Reads the currently connected network name via Windows Network List Manager COM
/// (works without Location permission or Administrator privileges!).
fn query_connected_network_name() -> Option<String> {
    unsafe {
        let mgr: INetworkListManager =
            CoCreateInstance(&NetworkListManager, None, CLSCTX_ALL).ok()?;
        let networks = mgr.GetNetworks(NLM_ENUM_NETWORK_CONNECTED).ok()?;
        let mut net_arr = [None; 1];
        let mut fetched = 0u32;
        if networks.Next(&mut net_arr, Some(&mut fetched)).is_ok() && fetched > 0 {
            if let Some(net) = &net_arr[0] {
                if let Ok(bstr) = net.GetName() {
                    let s = bstr.to_string();
                    if !s.is_empty() {
                        return Some(s);
                    }
                }
            }
        }
    }
    None
}

/// Reads saved Known Wi-Fi profiles via `netsh wlan show profiles` (works without Location permission).
fn query_known_wifi_profiles() -> Vec<String> {
    let out = Command::new("netsh")
        .args(["wlan", "show", "profiles"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    let Ok(out) = out else { return Vec::new() };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut profiles = Vec::new();
    for line in text.lines() {
        if let Some((_, rhs)) = line.split_once(':') {
            if line.contains("Profile") {
                let name = rhs.trim();
                if !name.is_empty() && !profiles.iter().any(|p| p == name) {
                    profiles.push(name.to_string());
                }
            }
        }
    }
    profiles
}

fn refresh_wifi_data() {
    let connected = query_connected_network_name();
    let net_kind = sys_metrics::sample_network();
    let profiles = query_known_wifi_profiles();
    if let Ok(mut s) = state().lock() {
        s.wifi_connected_ssid = connected.clone();
        s.wifi_enabled = net_kind != NetworkKind::Offline || connected.is_some();
        s.wifi_profiles = profiles;
        s.wifi_status_msg.clear();
    }
}

unsafe fn fetch_small_icon(hwnd: HWND) -> HICON {
    let mut res: usize = 0;
    if SendMessageTimeoutW(
        hwnd,
        WM_GETICON,
        WPARAM(ICON_SMALL as usize),
        LPARAM(0),
        SMTO_ABORTIFHUNG,
        30,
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
        WPARAM(ICON_BIG as usize),
        LPARAM(0),
        SMTO_ABORTIFHUNG,
        30,
        Some(&mut res),
    )
    .0 != 0
        && res != 0
    {
        return HICON(res as *mut _);
    }
    let ci = GetClassLongPtrW(hwnd, GCLP_HICONSM);
    if ci != 0 {
        return HICON(ci as *mut _);
    }
    let cb = GetClassLongPtrW(hwnd, GCLP_HICON);
    if cb != 0 {
        return HICON(cb as *mut _);
    }
    HICON::default()
}

unsafe extern "system" fn enum_running_apps_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<RunningAppRow>);
    if !IsWindowVisible(hwnd).as_bool() {
        return TRUE;
    }
    let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
    if (ex & WS_EX_TOOLWINDOW.0) != 0 {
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
    let icon = fetch_small_icon(hwnd);
    list.push(RunningAppRow { hwnd, title, icon });
    TRUE
}

fn refresh_running_apps() {
    let mut apps = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_running_apps_cb),
            LPARAM(&mut apps as *mut _ as isize),
        );
    }
    let tray = tray_host::list_tray_icons();
    if let Ok(mut s) = state().lock() {
        s.running_apps = apps;
        s.tray_entries = tray;
    }
}

pub fn toggle(kind: FlyoutKind, anchor_x: i32) {
    match kind {
        FlyoutKind::Wifi => refresh_wifi_data(),
        FlyoutKind::TrayApps => refresh_running_apps(),
        _ => {}
    }

    let (w, h) = match kind {
        FlyoutKind::Audio => (284, 170),
        FlyoutKind::Wifi => (304, 344),
        FlyoutKind::Battery => (296, 224),
        FlyoutKind::TrayApps => (310, 320),
    };

    let screen_w = unsafe { GetSystemMetrics(SM_CXSCREEN) };
    let x = (anchor_x - w / 2).clamp(8, screen_w - w - 8);
    let y = crate::topbar::TOPBAR_HEIGHT + 6;

    let existing = state().lock().ok().map(|s| (s.hwnd, s.kind));
    if let Some((Some(hwnd), prev_kind)) = existing {
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && prev_kind == kind {
                let _ = ShowWindow(hwnd, SW_HIDE);
                return;
            }
            if let Ok(mut s) = state().lock() {
                s.kind = kind;
                s.dragging_vol = false;
                s.scroll_offset = 0;
            }
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        return;
    }

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        if let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("WinDockLiteFlyoutClass"),
            w!("WinDockLite Control Center"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            hinstance,
            None,
        ) {
            dwm_glass::apply_glass(hwnd, true, 246);
            if let Ok(mut s) = state().lock() {
                s.hwnd = Some(hwnd);
                s.kind = kind;
                s.scroll_offset = 0;
            }
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn set_power_plan(guid: &str) {
    let _ = Command::new("powercfg.exe")
        .args(["/setactive", guid])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

fn apply_slider_x(x: i32, slider_rect: RECT) {
    let width = (slider_rect.right - slider_rect.left).max(1) as f32;
    let ratio = ((x - slider_rect.left) as f32 / width).clamp(0.0, 1.0);
    audio::set_volume_scalar(ratio);
}

unsafe fn draw_txt(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    rect: RECT,
    text: &str,
    align: u32,
    color: u32,
) {
    SetTextColor(hdc, COLORREF(color));
    let wide = HSTRING::from(text);
    let mut buf: Vec<u16> = wide.as_wide().to_vec();
    let mut r = rect;
    DrawTextW(
        hdc,
        &mut buf,
        &mut r,
        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(
            align | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_END_ELLIPSIS.0,
        ),
    );
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0 {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            if (wparam.0 as u32) == 0x1B {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            if let Ok(mut s) = state().lock() {
                if delta < 0 {
                    s.scroll_offset = s.scroll_offset.saturating_add(1);
                } else {
                    s.scroll_offset = s.scroll_offset.saturating_sub(1);
                }
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let pt = POINT { x, y };

            let hit = state().lock().ok().and_then(|s| {
                s.buttons
                    .iter()
                    .find(|b| {
                        pt.x >= b.rect.left
                            && pt.x <= b.rect.right
                            && pt.y >= b.rect.top
                            && pt.y <= b.rect.bottom
                    })
                    .map(|b| (b.action.clone(), s.slider_rect))
            });

            if let Some((action, slider_rc)) = hit {
                match action {
                    FlyAction::SetVolumeSlider => {
                        if let Ok(mut s) = state().lock() {
                            s.dragging_vol = true;
                        }
                        apply_slider_x(x, slider_rc);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::ToggleMute => {
                        let _ = audio::toggle_mute();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::ToggleWifi => {
                        let (currently_on, first_profile) = state()
                            .lock()
                            .ok()
                            .map(|s| (s.wifi_enabled, s.wifi_profiles.first().cloned()))
                            .unwrap_or((true, None));
                        if currently_on {
                            let _ = Command::new("netsh")
                                .args(["wlan", "disconnect"])
                                .creation_flags(CREATE_NO_WINDOW)
                                .status();
                            if let Ok(mut s) = state().lock() {
                                s.wifi_enabled = false;
                                s.wifi_connected_ssid = None;
                                s.wifi_status_msg = String::from("Disconnected");
                            }
                        } else if let Some(prof) = first_profile {
                            let arg = format!("name={}", prof);
                            let _ = Command::new("netsh")
                                .args(["wlan", "connect", &arg])
                                .creation_flags(CREATE_NO_WINDOW)
                                .status();
                            if let Ok(mut s) = state().lock() {
                                s.wifi_enabled = true;
                                s.wifi_connected_ssid = Some(prof.clone());
                                s.wifi_status_msg = format!("Connecting to {}...", prof);
                            }
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::ConnectWifi(ssid) => {
                        let arg = format!("name={}", ssid);
                        let _ = Command::new("netsh")
                            .args(["wlan", "connect", &arg])
                            .creation_flags(CREATE_NO_WINDOW)
                            .status();
                        if let Ok(mut s) = state().lock() {
                            s.wifi_enabled = true;
                            s.wifi_connected_ssid = Some(ssid.clone());
                            s.wifi_status_msg = format!("Connecting to {}...", ssid);
                        }
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::OpenCpl(cpl) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        shell_mode::open_cpl_applet(cpl);
                    }
                    FlyAction::OpenMsSettings(uri) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        shell_mode::open_windows_settings_page(uri);
                    }
                    FlyAction::SetPowerPlan(guid) => {
                        set_power_plan(guid);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::FocusWindow(target) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        if IsIconic(target).as_bool() {
                            let _ = ShowWindow(target, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(target);
                    }
                    FlyAction::CloseWindow(target) => {
                        let _ = PostMessageW(target, WM_CLOSE, WPARAM(0), LPARAM(0));
                        refresh_running_apps();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    FlyAction::ClickTray(entry) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        tray_host::notify_icon_click(&entry, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let drag = state()
                .lock()
                .ok()
                .and_then(|s| if s.dragging_vol { Some(s.slider_rect) } else { None });
            if let Some(slider_rc) = drag {
                let x = (lparam.0 & 0xFFFF) as i16 as i32;
                apply_slider_x(x, slider_rc);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Ok(mut s) = state().lock() {
                s.dragging_vol = false;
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

            let kind = state().lock().map(|s| s.kind).unwrap_or(FlyoutKind::Audio);

            // Light macOS glass card for Wi-Fi (matching user's reference photo!), dark frosted card for others
            let is_light_card = kind == FlyoutKind::Wifi;
            let bg = CreateSolidBrush(COLORREF(if is_light_card { 0x00EC_E7E4 } else { 0x0024_201E }));
            FillRect(mem_dc, &rc, bg);
            let _ = DeleteObject(bg);

            let g = gdiplus_util::create_graphics(mem_dc);
            let border_argb = if is_light_card { 0xFFBC_C0C8 } else { 0x44FF_FFFF };
            gdiplus_util::stroke_round_rect(g, 0.5, 0.5, (w - 1) as f32, (h - 1) as f32, 12.0, border_argb, 1.0);

            let font_title: HFONT = CreateFontW(17, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_big: HFONT = CreateFontW(30, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_reg: HFONT = CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_sm: HFONT = CreateFontW(13, 0, 0, 0, 600, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let mut buttons = Vec::new();
            let mut slider_rc = RECT::default();
            let old_f = SelectObject(mem_dc, font_title);

            match kind {
                FlyoutKind::Wifi => {
                    // Authentic macOS Light Glass Wi-Fi Menu (matches user's uploaded reference photo!)
                    let dark_txt = 0x001E_1C1A;
                    let muted_txt = 0x0066_6460;

                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: 160, bottom: 38 }, "Wi-Fi", DT_LEFT.0, dark_txt);

                    let (enabled, connected_ssid, profiles, scroll_off, status_msg) = state()
                        .lock()
                        .map(|s| {
                            (
                                s.wifi_enabled,
                                s.wifi_connected_ssid.clone(),
                                s.wifi_profiles.clone(),
                                s.scroll_offset,
                                s.wifi_status_msg.clone(),
                            )
                        })
                        .unwrap_or((true, None, Vec::new(), 0, String::new()));

                    // macOS Blue/Gray Pill Toggle Switch
                    let sw_rc = RECT { left: w - 60, top: 14, right: w - 16, bottom: 38 };
                    let pill_col = if enabled { 0xFF00_7AFF } else { 0xFFB0_B4BC };
                    gdiplus_util::fill_round_rect(g, sw_rc.left as f32, sw_rc.top as f32, 44.0, 24.0, 12.0, pill_col);
                    let knob_x = if enabled { sw_rc.right - 12 } else { sw_rc.left + 12 };
                    gdiplus_util::fill_circle(g, knob_x as f32, (sw_rc.top + 12) as f32, 10.0, 0xFFFF_FFFF);
                    buttons.push(HitBtn { rect: sw_rc, action: FlyAction::ToggleWifi });

                    gdiplus_util::draw_line(g, 14.0, 46.0, (w - 14) as f32, 46.0, 0xFFC8_CCD4, 1.0);

                    // Known / Connected Network section
                    SelectObject(mem_dc, font_sm);
                    draw_txt(mem_dc, RECT { left: 16, top: 52, right: w - 16, bottom: 72 }, "Known Network", DT_LEFT.0, muted_txt);

                    let cur_name = connected_ssid
                        .clone()
                        .unwrap_or_else(|| if enabled { String::from("Connected") } else { String::from("Wi-Fi Off") });
                    let cur_row = RECT { left: 12, top: 74, right: w - 12, bottom: 108 };
                    let cur_circle_col = if enabled && connected_ssid.is_some() { 0xFF00_7AFF } else { 0xFFB8_BCC4 };
                    gdiplus_util::fill_circle(g, 28.0, 91.0, 13.0, cur_circle_col);
                    gdiplus_util::draw_wifi_icon_colored(
                        g,
                        21.0,
                        84.0,
                        14.0,
                        if enabled && connected_ssid.is_some() { 0xFFFF_FFFF } else { 0xFF28_2A30 },
                    );
                    SelectObject(mem_dc, font_reg);
                    draw_txt(mem_dc, RECT { left: 50, top: 74, right: w - 38, bottom: 108 }, &cur_name, DT_LEFT.0, dark_txt);
                    gdiplus_util::draw_lock_icon(g, (w - 32) as f32, 84.0, 13.0, 0xFF66_6A72);
                    let _ = cur_row;

                    gdiplus_util::draw_line(g, 14.0, 114.0, (w - 14) as f32, 114.0, 0xFFC8_CCD4, 1.0);

                    // Other Networks (saved profiles clickable to switch immediately!)
                    SelectObject(mem_dc, font_sm);
                    let hdr = if status_msg.is_empty() {
                        String::from("Other Networks (scroll & click to connect)")
                    } else {
                        status_msg
                    };
                    draw_txt(mem_dc, RECT { left: 16, top: 120, right: w - 16, bottom: 140 }, &hdr, DT_LEFT.0, muted_txt);

                    let others: Vec<String> = profiles
                        .into_iter()
                        .filter(|p| connected_ssid.as_deref() != Some(p.as_str()))
                        .collect();
                    let max_off = others.len().saturating_sub(4);
                    let start = scroll_off.min(max_off);

                    SelectObject(mem_dc, font_reg);
                    let mut y = 144;
                    for ssid in others.iter().skip(start).take(4) {
                        let row_rc = RECT { left: 12, top: y, right: w - 12, bottom: y + 34 };
                        gdiplus_util::fill_circle(g, 28.0, (y + 17) as f32, 13.0, 0xFFC6_CAD2);
                        gdiplus_util::draw_wifi_icon_colored(g, 21.0, (y + 10) as f32, 14.0, 0xFF24_262C);
                        draw_txt(mem_dc, RECT { left: 50, top: y, right: w - 38, bottom: y + 34 }, ssid, DT_LEFT.0, dark_txt);
                        gdiplus_util::draw_lock_icon(g, (w - 32) as f32, (y + 10) as f32, 13.0, 0xFF66_6A72);
                        buttons.push(HitBtn {
                            rect: row_rc,
                            action: FlyAction::ConnectWifi(ssid.clone()),
                        });
                        y += 38;
                    }

                    // Bottom footer: Wi-Fi Settings...
                    gdiplus_util::draw_line(g, 14.0, (h - 42) as f32, (w - 14) as f32, (h - 42) as f32, 0xFFC8_CCD4, 1.0);
                    let set_rc = RECT { left: 16, top: h - 38, right: w - 16, bottom: h - 8 };
                    draw_txt(mem_dc, set_rc, "Wi-Fi Settings...", DT_LEFT.0, dark_txt);
                    buttons.push(HitBtn {
                        rect: set_rc,
                        action: FlyAction::OpenMsSettings("ms-settings:network-wifi"),
                    });
                }
                FlyoutKind::TrayApps => {
                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: w - 16, bottom: 36 }, "Running Apps & Tray", DT_LEFT.0, 0x00FF_FFFF);
                    gdiplus_util::draw_line(g, 14.0, 42.0, (w - 14) as f32, 42.0, 0x30FF_FFFF, 1.0);

                    let (apps, trays, scroll_off) = state()
                        .lock()
                        .map(|s| (s.running_apps.clone(), s.tray_entries.clone(), s.scroll_offset))
                        .unwrap_or_default();

                    SelectObject(mem_dc, font_reg);
                    let mut y = 48;
                    let max_rows = 6;
                    let max_off = apps.len().saturating_sub(max_rows);
                    let start = scroll_off.min(max_off);

                    for app in apps.iter().skip(start).take(max_rows) {
                        let row_rc = RECT { left: 12, top: y, right: w - 44, bottom: y + 34 };
                        gdiplus_util::fill_round_rect(g, 12.0, y as f32, (w - 24) as f32, 32.0, 8.0, 0x1CFF_FFFF);
                        if !app.icon.0.is_null() {
                            let _ = DrawIconEx(mem_dc, 20, y + 7, app.icon, 18, 18, 0, None, DI_NORMAL);
                        } else {
                            gdiplus_util::fill_circle(g, 29.0, (y + 16) as f32, 6.0, 0xFF4A_80F0);
                        }
                        draw_txt(mem_dc, RECT { left: 46, top: y, right: w - 48, bottom: y + 32 }, &app.title, DT_LEFT.0, 0x00FF_FFFF);
                        buttons.push(HitBtn {
                            rect: row_rc,
                            action: FlyAction::FocusWindow(app.hwnd),
                        });

                        let close_rc = RECT { left: w - 40, top: y + 4, right: w - 16, bottom: y + 28 };
                        gdiplus_util::fill_round_rect(g, close_rc.left as f32, close_rc.top as f32, 24.0, 24.0, 6.0, 0x30FF_5F56);
                        draw_txt(mem_dc, close_rc, "×", DT_CENTER.0, 0x0080_80FF);
                        buttons.push(HitBtn {
                            rect: close_rc,
                            action: FlyAction::CloseWindow(app.hwnd),
                        });
                        y += 38;
                    }

                    if !trays.is_empty() && y < h - 34 {
                        SelectObject(mem_dc, font_sm);
                        draw_txt(mem_dc, RECT { left: 16, top: y, right: w - 16, bottom: y + 18 }, "Background Tray Icons", DT_LEFT.0, 0x00A0_A4B0);
                        y += 20;
                        let mut tx = 14;
                        for entry in trays.iter().take(4) {
                            let trc = RECT { left: tx, top: y, right: tx + 66, bottom: y + 24 };
                            gdiplus_util::fill_round_rect(g, tx as f32, y as f32, 66.0, 24.0, 6.0, 0x26FF_FFFF);
                            draw_txt(mem_dc, trc, &entry.tooltip, DT_CENTER.0, 0x00FF_FFFF);
                            buttons.push(HitBtn { rect: trc, action: FlyAction::ClickTray(entry.clone()) });
                            tx += 72;
                        }
                    }
                }
                FlyoutKind::Audio => {
                    let aud = audio::read_audio_state();
                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: 180, bottom: 36 }, "Sound", DT_LEFT.0, 0x00FF_FFFF);

                    SelectObject(mem_dc, font_reg);
                    let mute_rc = RECT { left: w - 84, top: 12, right: w - 16, bottom: 36 };
                    let mute_col = if aud.muted { 0xFFD9_3838 } else { 0xFF3A_3C46 };
                    gdiplus_util::fill_round_rect(g, mute_rc.left as f32, mute_rc.top as f32, 68.0, 24.0, 12.0, mute_col);
                    draw_txt(mem_dc, mute_rc, if aud.muted { "Muted" } else { "Mute" }, DT_CENTER.0, 0x00FF_FFFF);
                    buttons.push(HitBtn { rect: mute_rc, action: FlyAction::ToggleMute });

                    slider_rc = RECT { left: 16, top: 58, right: w - 16, bottom: 82 };
                    let sw = (slider_rc.right - slider_rc.left) as f32;
                    gdiplus_util::fill_round_rect(g, 16.0, 62.0, sw, 18.0, 9.0, 0x38FF_FFFF);
                    let fill_w = (sw * (aud.volume_percent as f32 / 100.0)).max(18.0);
                    gdiplus_util::fill_round_rect(g, 16.0, 62.0, fill_w, 18.0, 9.0, 0xEEFF_FFFF);
                    gdiplus_util::fill_circle(g, 16.0 + fill_w - 9.0, 71.0, 8.5, 0xFFFF_FFFF);
                    buttons.push(HitBtn { rect: slider_rc, action: FlyAction::SetVolumeSlider });

                    draw_txt(
                        mem_dc,
                        RECT { left: 16, top: 88, right: w - 16, bottom: 108 },
                        &format!("Output Volume: {}%  (drag slider)", aud.volume_percent),
                        DT_LEFT.0,
                        0x00B8_BCC8,
                    );

                    let btn_rc = RECT { left: 16, top: 120, right: w - 16, bottom: 152 };
                    gdiplus_util::fill_round_rect(g, 16.0, 120.0, (w - 32) as f32, 32.0, 8.0, 0x26FF_FFFF);
                    draw_txt(mem_dc, btn_rc, "Open Sound Settings (mmsys.cpl)", DT_CENTER.0, 0x00FF_FFFF);
                    buttons.push(HitBtn { rect: btn_rc, action: FlyAction::OpenCpl("mmsys.cpl") });
                }
                FlyoutKind::Battery => {
                    let (pct_opt, charging, mins_opt) = sys_metrics::sample_battery();
                    let pct = pct_opt.unwrap_or(100);
                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: 160, bottom: 36 }, "Battery", DT_LEFT.0, 0x00FF_FFFF);

                    SelectObject(mem_dc, font_reg);
                    let pill_col = if charging { 0xFF1F_7A3E } else if pct <= 20 { 0xFF8A_3028 } else { 0xFF3A_3C46 };
                    gdiplus_util::fill_round_rect(g, (w - 92) as f32, 13.0, 76.0, 22.0, 11.0, pill_col);
                    draw_txt(
                        mem_dc,
                        RECT { left: w - 92, top: 13, right: w - 16, bottom: 35 },
                        if charging { "Charging" } else { "Battery" },
                        DT_CENTER.0,
                        0x00FF_FFFF,
                    );

                    SelectObject(mem_dc, font_big);
                    draw_txt(mem_dc, RECT { left: 16, top: 44, right: 130, bottom: 82 }, &format!("{}%", pct), DT_LEFT.0, 0x00FF_FFFF);

                    SelectObject(mem_dc, font_reg);
                    let rem_txt = if charging {
                        String::from("Plugged in · AC Power")
                    } else if let Some(m) = mins_opt {
                        format!("{}h {}m remaining", m / 60, m % 60)
                    } else {
                        String::from("Estimating time...")
                    };
                    draw_txt(mem_dc, RECT { left: 112, top: 52, right: w - 16, bottom: 76 }, &rem_txt, DT_LEFT.0, 0x00B8_BCC8);

                    let bw = (w - 32) as f32;
                    gdiplus_util::fill_round_rect(g, 16.0, 90.0, bw, 10.0, 5.0, 0x30FF_FFFF);
                    let bar_col = if charging { 0xFF30_D158 } else if pct <= 20 { 0xFFFF_453A } else { 0xFF0A_84FF };
                    gdiplus_util::fill_round_rect(g, 16.0, 90.0, (bw * pct as f32 / 100.0).max(10.0), 10.0, 5.0, bar_col);

                    draw_txt(mem_dc, RECT { left: 16, top: 108, right: w - 16, bottom: 126 }, "Power Mode:", DT_LEFT.0, 0x00B8_BCC8);

                    let plans: [(&str, &'static str); 3] = [
                        ("Saver", "a1841308-3541-4fab-bc81-f71556f20b4a"),
                        ("Balanced", "381b4222-f694-41f0-9685-ff5bb260df2e"),
                        ("High Perf", "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c"),
                    ];
                    let pw = (w - 32 - 12) / 3;
                    for (i, (lbl, guid)) in plans.iter().enumerate() {
                        let px = 16 + i as i32 * (pw + 6);
                        let prc = RECT { left: px, top: 132, right: px + pw, bottom: 164 };
                        gdiplus_util::fill_round_rect(g, px as f32, 132.0, pw as f32, 32.0, 8.0, 0x26FF_FFFF);
                        draw_txt(mem_dc, prc, lbl, DT_CENTER.0, 0x00FF_FFFF);
                        buttons.push(HitBtn { rect: prc, action: FlyAction::SetPowerPlan(guid) });
                    }

                    let cpl_rc = RECT { left: 16, top: 176, right: w - 16, bottom: 208 };
                    gdiplus_util::fill_round_rect(g, 16.0, 176.0, (w - 32) as f32, 32.0, 8.0, 0x1CFF_FFFF);
                    draw_txt(mem_dc, cpl_rc, "Power Options (powercfg.cpl)", DT_CENTER.0, 0x00D8_DCE6);
                    buttons.push(HitBtn { rect: cpl_rc, action: FlyAction::OpenCpl("powercfg.cpl") });
                }
            }

            if let Ok(mut s) = state().lock() {
                s.buttons = buttons;
                s.slider_rect = slider_rc;
            }

            SelectObject(mem_dc, old_f);
            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(font_title);
            let _ = DeleteObject(font_big);
            let _ = DeleteObject(font_reg);
            let _ = DeleteObject(font_sm);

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
