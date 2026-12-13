use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DT_CENTER, DT_LEFT, DT_SINGLELINE, DT_VCENTER, HFONT, PAINTSTRUCT, SRCCOPY,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, GetSystemMetrics, IsWindowVisible, LoadCursorW,
    RegisterClassExW, SetForegroundWindow, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    HWND_TOPMOST, IDC_ARROW, SM_CXSCREEN, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW, WM_ACTIVATE,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::audio;
use crate::dwm_glass;
use crate::gdiplus_util;
use crate::sys_metrics::{self, NetworkKind};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlyoutKind {
    Audio,
    Wifi,
    Battery,
}

#[derive(Clone, Copy)]
enum FlyAction {
    ToggleMute,
    SetVolumeSlider,
    OpenCpl(&'static str),
    OpenMsSettings(&'static str),
    SetPowerPlan(&'static str),
}

struct HitBtn {
    rect: RECT,
    action: FlyAction,
}

struct FlyoutState {
    hwnd: Option<HWND>,
    kind: FlyoutKind,
    dragging_vol: bool,
    slider_rect: RECT,
    buttons: Vec<HitBtn>,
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

/// Opens (or toggles closed) an interactive macOS Control Center flyout card
/// directly below the Top Bar icon at `anchor_x`.
pub fn toggle(kind: FlyoutKind, anchor_x: i32) {
    let (w, h) = match kind {
        FlyoutKind::Audio => (280, 168),
        FlyoutKind::Wifi => (280, 178),
        FlyoutKind::Battery => (296, 224),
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
            dwm_glass::apply_glass(hwnd, true, 244);
            if let Ok(mut s) = state().lock() {
                s.hwnd = Some(hwnd);
                s.kind = kind;
            }
            let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn run_cpl(cpl: &str) {
    let _ = Command::new("rundll32.exe")
        .args(["shell32.dll,Control_RunDLL", cpl])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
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
        windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT(align | DT_VCENTER.0 | DT_SINGLELINE.0),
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
            // Auto-dismiss when clicking outside the flyout card (macOS behavior).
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
                    .map(|b| (b.action, s.slider_rect))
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
                    FlyAction::OpenCpl(cpl) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        run_cpl(cpl);
                    }
                    FlyAction::OpenMsSettings(uri) => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                        let wide = HSTRING::from(uri);
                        ShellExecuteW(None, w!("open"), &wide, None, None, SW_SHOW);
                    }
                    FlyAction::SetPowerPlan(guid) => {
                        set_power_plan(guid);
                        let _ = InvalidateRect(hwnd, None, false);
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

            // Sleek dark macOS Control Center card (inspired by MacDock flyouts)
            let bg = CreateSolidBrush(COLORREF(0x0024_201E));
            FillRect(mem_dc, &rc, bg);
            let _ = DeleteObject(bg);

            let g = gdiplus_util::create_graphics(mem_dc);
            gdiplus_util::stroke_round_rect(g, 0.5, 0.5, (w - 1) as f32, (h - 1) as f32, 12.0, 0x44FF_FFFF, 1.0);

            let font_title: HFONT = CreateFontW(17, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_big: HFONT = CreateFontW(30, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_reg: HFONT = CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let kind = state().lock().map(|s| s.kind).unwrap_or(FlyoutKind::Audio);
            let mut buttons = Vec::new();
            let mut slider_rc = RECT::default();

            let old_f = SelectObject(mem_dc, font_title);

            match kind {
                FlyoutKind::Audio => {
                    let aud = audio::read_audio_state();
                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: 180, bottom: 36 }, "Sound", DT_LEFT.0, 0x00FF_FFFF);

                    SelectObject(mem_dc, font_reg);
                    let mute_rc = RECT { left: w - 84, top: 12, right: w - 16, bottom: 36 };
                    let mute_col = if aud.muted { 0xFFD9_3838 } else { 0xFF3A_3C46 };
                    gdiplus_util::fill_round_rect(g, mute_rc.left as f32, mute_rc.top as f32, 68.0, 24.0, 12.0, mute_col);
                    draw_txt(mem_dc, mute_rc, if aud.muted { "Muted" } else { "Mute" }, DT_CENTER.0, 0x00FF_FFFF);
                    buttons.push(HitBtn { rect: mute_rc, action: FlyAction::ToggleMute });

                    // Interactive draggable volume slider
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
                FlyoutKind::Wifi => {
                    let net = sys_metrics::sample_network();
                    draw_txt(mem_dc, RECT { left: 16, top: 12, right: w - 16, bottom: 36 }, "Wi-Fi & Network", DT_LEFT.0, 0x00FF_FFFF);

                    SelectObject(mem_dc, font_reg);
                    let (badge_col, status_txt) = match net {
                        NetworkKind::Wifi => (0xFF0A_84FF, "Connected via Wi-Fi"),
                        NetworkKind::Ethernet => (0xFF30_D158, "Connected via Ethernet (LAN)"),
                        NetworkKind::Offline => (0xFF55_5862, "Offline / No Active Adapter"),
                    };
                    gdiplus_util::fill_round_rect(g, 16.0, 46.0, (w - 32) as f32, 36.0, 10.0, 0x22FF_FFFF);
                    gdiplus_util::fill_circle(g, 34.0, 64.0, 6.0, badge_col);
                    draw_txt(mem_dc, RECT { left: 50, top: 46, right: w - 20, bottom: 82 }, status_txt, DT_LEFT.0, 0x00FF_FFFF);

                    let b1 = RECT { left: 16, top: 94, right: w - 16, bottom: 126 };
                    gdiplus_util::fill_round_rect(g, 16.0, 94.0, (w - 32) as f32, 32.0, 8.0, 0x26FF_FFFF);
                    draw_txt(mem_dc, b1, "Windows Wi-Fi Settings", DT_CENTER.0, 0x00FF_FFFF);
                    buttons.push(HitBtn { rect: b1, action: FlyAction::OpenMsSettings("ms-settings:network-wifi") });

                    let b2 = RECT { left: 16, top: 134, right: w - 16, bottom: 166 };
                    gdiplus_util::fill_round_rect(g, 16.0, 134.0, (w - 32) as f32, 32.0, 8.0, 0x1CFF_FFFF);
                    draw_txt(mem_dc, b2, "Network Adapters (ncpa.cpl)", DT_CENTER.0, 0x00D8_DCE6);
                    buttons.push(HitBtn { rect: b2, action: FlyAction::OpenCpl("ncpa.cpl") });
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

                    // Visual charge bar
                    let bw = (w - 32) as f32;
                    gdiplus_util::fill_round_rect(g, 16.0, 90.0, bw, 10.0, 5.0, 0x30FF_FFFF);
                    let bar_col = if charging { 0xFF30_D158 } else if pct <= 20 { 0xFFFF_453A } else { 0xFF0A_84FF };
                    gdiplus_util::fill_round_rect(g, 16.0, 90.0, (bw * pct as f32 / 100.0).max(10.0), 10.0, 5.0, bar_col);

                    draw_txt(mem_dc, RECT { left: 16, top: 108, right: w - 16, bottom: 126 }, "Power Mode:", DT_LEFT.0, 0x00B8_BCC8);

                    // 3 Power Plan buttons (Saver / Balanced / Performance)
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
