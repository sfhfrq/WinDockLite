use std::ffi::c_void;
use std::mem::size_of;

use windows::Win32::Foundation::{BOOL, COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongW, SetLayeredWindowAttributes, SetWindowLongW, GWL_EXSTYLE, LWA_ALPHA,
    LWA_COLORKEY, WS_EX_LAYERED,
};

/// Applies a crisp, 100%-visible macOS-style translucent glass appearance using
/// native Windows DWM + Win32 layered alpha transparency.
pub fn apply_glass(hwnd: HWND, rounded_corners: bool, alpha: u8) {
    unsafe {
        let dark_mode: BOOL = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_mode as *const _ as *const c_void,
            size_of::<BOOL>() as u32,
        );

        if rounded_corners {
            let corner: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as i32);
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), alpha, LWA_ALPHA);
    }
}

/// Applies layered translucency + chroma transparency (`LWA_COLORKEY | LWA_ALPHA`)
/// so floating shapes (like the macOS dock shelf and hover tooltips) have 100% transparent
/// margins without needing a heavy Direct3D swapchain.
pub fn apply_floating_glass(hwnd: HWND, transparent_key: COLORREF, alpha: u8) {
    unsafe {
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, ex_style | WS_EX_LAYERED.0 as i32);
        let _ = SetLayeredWindowAttributes(hwnd, transparent_key, alpha, LWA_COLORKEY | LWA_ALPHA);
    }
}
