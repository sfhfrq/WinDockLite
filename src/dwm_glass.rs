use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{s, w};
use windows::Win32::Foundation::{BOOL, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32, // AABBGGRR
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

const WCA_ACCENT_POLICY: u32 = 19;
const ACCENT_ENABLE_ACRYLICBLURBEHIND: u32 = 4;
const ACCENT_ENABLE_BLURBEHIND: u32 = 3;

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> BOOL;

/// Applies native Windows DWM glass (Acrylic blur + dark mode + optional rounded corners).
/// Delegates compositing directly to `dwm.exe` with zero continuous GPU render loop overhead.
pub fn apply_glass(hwnd: HWND, rounded_corners: bool, tint_aabbggrr: u32) {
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

        if let Ok(user32) = GetModuleHandleW(w!("user32.dll")) {
            if let Some(proc) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) {
                let set_wca: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
                let mut policy = AccentPolicy {
                    accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
                    accent_flags: 2,
                    gradient_color: tint_aabbggrr,
                    animation_id: 0,
                };
                let mut data = WindowCompositionAttribData {
                    attrib: WCA_ACCENT_POLICY,
                    pv_data: &mut policy as *mut _ as *mut c_void,
                    cb_data: size_of::<AccentPolicy>(),
                };
                if !set_wca(hwnd, &mut data).as_bool() {
                    // Fallback to standard DWM blur if Acrylic isn't supported.
                    let mut fallback_policy = AccentPolicy {
                        accent_state: ACCENT_ENABLE_BLURBEHIND,
                        accent_flags: 2,
                        gradient_color: tint_aabbggrr,
                        animation_id: 0,
                    };
                    let mut fallback_data = WindowCompositionAttribData {
                        attrib: WCA_ACCENT_POLICY,
                        pv_data: &mut fallback_policy as *mut _ as *mut c_void,
                        cb_data: size_of::<AccentPolicy>(),
                    };
                    let _ = set_wca(hwnd, &mut fallback_data);
                }
            }
        }
    }
}
