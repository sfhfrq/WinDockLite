use std::path::PathBuf;

use windows::core::{w, HSTRING};
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipAddPathArc, GdipClosePathFigure, GdipCreateFromHDC, GdipCreatePath,
    GdipCreatePen1, GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePath,
    GdipDeletePen, GdipDisposeImage, GdipDrawArc, GdipDrawEllipse, GdipDrawImageRectI,
    GdipDrawLine, GdipDrawPath, GdipFillEllipse, GdipFillPath, GdipFillRectangle,
    GdipGetImageHeight, GdipGetImageWidth, GdipLoadImageFromFile, GdipSetInterpolationMode,
    GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush,
    GpGraphics, GpImage, GpPath, GpPen, GpSolidFill, InterpolationModeHighQualityBicubic,
    SmoothingModeAntiAlias, UnitPixel,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};

pub struct GdiplusGuard {
    token: usize,
}

impl GdiplusGuard {
    pub fn init() -> Self {
        let mut token: usize = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        unsafe {
            let _ = GdiplusStartup(&mut token, &input, std::ptr::null_mut());
        }
        Self { token }
    }
}

impl Drop for GdiplusGuard {
    fn drop(&mut self) {
        if self.token != 0 {
            unsafe {
                GdiplusShutdown(self.token);
            }
        }
    }
}

pub unsafe fn create_graphics(hdc: HDC) -> *mut GpGraphics {
    let mut g: *mut GpGraphics = std::ptr::null_mut();
    let _ = GdipCreateFromHDC(hdc, &mut g);
    if !g.is_null() {
        let _ = GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
        let _ = GdipSetInterpolationMode(g, InterpolationModeHighQualityBicubic);
    }
    g
}

pub unsafe fn delete_graphics(g: *mut GpGraphics) {
    if !g.is_null() {
        let _ = GdipDeleteGraphics(g);
    }
}

unsafe fn make_round_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> *mut GpPath {
    let mut path: *mut GpPath = std::ptr::null_mut();
    let _ = GdipCreatePath(FillModeAlternate, &mut path);
    let d = (r * 2.0).min(w).min(h);
    let _ = GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y, d, d, 270.0, 90.0);
    let _ = GdipAddPathArc(path, x + w - d, y + h - d, d, d, 0.0, 90.0);
    let _ = GdipAddPathArc(path, x, y + h - d, d, d, 90.0, 90.0);
    let _ = GdipClosePathFigure(path);
    path
}

/// ARGB format: 0xAARRGGBB
pub unsafe fn fill_round_rect(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, r: f32, argb: u32) {
    let path = make_round_rect_path(x, y, w, h, r);
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    let _ = GdipCreateSolidFill(argb, &mut brush);
    if !brush.is_null() {
        let _ = GdipFillPath(g, brush as *mut GpBrush, path);
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
    let _ = GdipDeletePath(path);
}

pub unsafe fn stroke_round_rect(
    g: *mut GpGraphics,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    argb: u32,
    width: f32,
) {
    let path = make_round_rect_path(x, y, w, h, r);
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(argb, width, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawPath(g, pen, path);
        let _ = GdipDeletePen(pen);
    }
    let _ = GdipDeletePath(path);
}

pub unsafe fn fill_circle(g: *mut GpGraphics, cx: f32, cy: f32, radius: f32, argb: u32) {
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    let _ = GdipCreateSolidFill(argb, &mut brush);
    if !brush.is_null() {
        let _ = GdipFillEllipse(
            g,
            brush as *mut GpBrush,
            cx - radius,
            cy - radius,
            radius * 2.0,
            radius * 2.0,
        );
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
}

pub unsafe fn draw_line(g: *mut GpGraphics, x1: f32, y1: f32, x2: f32, y2: f32, argb: u32, width: f32) {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(argb, width, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawLine(g, pen, x1, y1, x2, y2);
        let _ = GdipDeletePen(pen);
    }
}

// ============================================================
// Crisp macOS-inspired Vector Icons (Zero external PNG assets)
// ============================================================

/// Classic macOS two-tone blue Finder smiley icon.
pub unsafe fn draw_finder_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    let r = size * 0.22;
    // Left deep blue half + right light sky half
    fill_round_rect(g, x, y, size, size, r, 0xFF33_98FF);
    let mut brush: *mut GpSolidFill = std::ptr::null_mut();
    let _ = GdipCreateSolidFill(0xFF8C_D3FF, &mut brush);
    if !brush.is_null() {
        let _ = GdipFillRectangle(g, brush as *mut GpBrush, x + size * 0.5, y + 1.0, size * 0.48, size - 2.0);
        let _ = GdipDeleteBrush(brush as *mut GpBrush);
    }
    stroke_round_rect(g, x, y, size, size, r, 0xCCFF_FFFF, 1.2);
    // Eyes
    draw_line(g, x + size * 0.30, y + size * 0.28, x + size * 0.30, y + size * 0.44, 0xFF14_2A4F, size * 0.065);
    draw_line(g, x + size * 0.70, y + size * 0.28, x + size * 0.70, y + size * 0.44, 0xFF14_2A4F, size * 0.065);
    // Nose bridge
    draw_line(g, x + size * 0.50, y + size * 0.24, x + size * 0.46, y + size * 0.55, 0xFF14_2A4F, size * 0.055);
    draw_line(g, x + size * 0.46, y + size * 0.55, x + size * 0.54, y + size * 0.55, 0xFF14_2A4F, size * 0.055);
    // Smile arc
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(0xFF14_2A4F, size * 0.065, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawArc(g, pen, x + size * 0.24, y + size * 0.44, size * 0.52, size * 0.34, 20.0, 140.0);
        let _ = GdipDeletePen(pen);
    }
}

/// macOS Launchpad 3x3 colorful square grid icon.
pub unsafe fn draw_launchpad_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    fill_round_rect(g, x, y, size, size, size * 0.22, 0xFF2B_2E38);
    stroke_round_rect(g, x, y, size, size, size * 0.22, 0xAAFF_FFFF, 1.0);
    let colors: [u32; 9] = [
        0xFFFF_5F56, 0xFFFF_BD2E, 0xFF27_C93F,
        0xFF34_AADC, 0xFF58_56D6, 0xFFFF_2D55,
        0xFFFF_9500, 0xFF4C_D964, 0xFF5A_C8FA,
    ];
    let pad = size * 0.16;
    let gap = size * 0.07;
    let cell = (size - pad * 2.0 - gap * 2.0) / 3.0;
    for row in 0..3 {
        for col in 0..3 {
            let cx = x + pad + col as f32 * (cell + gap);
            let cy = y + pad + row as f32 * (cell + gap);
            fill_round_rect(g, cx, cy, cell, cell, cell * 0.25, colors[row * 3 + col]);
        }
    }
}

/// Crisp dark macOS Terminal icon.
pub unsafe fn draw_terminal_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    fill_round_rect(g, x, y, size, size, size * 0.22, 0xFF1E_2026);
    stroke_round_rect(g, x, y, size, size, size * 0.22, 0xBBDD_E2EC, 1.3);
    // `>_` prompt
    draw_line(g, x + size * 0.22, y + size * 0.34, x + size * 0.42, y + size * 0.48, 0xFF50_FA7B, size * 0.075);
    draw_line(g, x + size * 0.42, y + size * 0.48, x + size * 0.22, y + size * 0.62, 0xFF50_FA7B, size * 0.075);
    draw_line(g, x + size * 0.48, y + size * 0.62, x + size * 0.74, y + size * 0.62, 0xFFFF_FFFF, size * 0.075);
}

/// macOS Folder icon (for Downloads shortcut in Dock).
pub unsafe fn draw_folder_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32) {
    fill_round_rect(g, x + size * 0.06, y + size * 0.16, size * 0.40, size * 0.20, size * 0.08, 0xFF56_B2FA);
    fill_round_rect(g, x + size * 0.04, y + size * 0.26, size * 0.92, size * 0.64, size * 0.14, 0xFF69_C0FF);
    stroke_round_rect(g, x + size * 0.04, y + size * 0.26, size * 0.92, size * 0.64, size * 0.14, 0xBBFF_FFFF, 1.0);
}

/// macOS translucent basket Trash icon.
pub unsafe fn draw_trash_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32, has_items: bool) {
    fill_round_rect(g, x + size * 0.18, y + size * 0.20, size * 0.64, size * 0.72, size * 0.12, 0xFFD8_DCE4);
    stroke_round_rect(g, x + size * 0.18, y + size * 0.20, size * 0.64, size * 0.72, size * 0.12, 0xFF8C_929E, 1.2);
    // Rim
    fill_round_rect(g, x + size * 0.14, y + size * 0.14, size * 0.72, size * 0.11, size * 0.05, 0xFFEC_EFF4);
    if has_items {
        fill_circle(g, x + size * 0.42, y + size * 0.30, size * 0.10, 0xFFFF_FFFF);
        fill_circle(g, x + size * 0.58, y + size * 0.32, size * 0.09, 0xFFE8_ECF2);
    }
    // Mesh stripes
    for f in [0.36_f32, 0.50, 0.64] {
        draw_line(g, x + size * f, y + size * 0.32, x + size * f, y + size * 0.82, 0xAA78_8090, 1.3);
    }
}

/// Top Bar or Flyout crisp vector Wi-Fi arcs in any ARGB color.
pub unsafe fn draw_wifi_icon_colored(g: *mut GpGraphics, x: f32, y: f32, size: f32, color: u32) {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(color, 1.6, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawArc(g, pen, x, y + size * 0.12, size, size, 225.0, 90.0);
        let _ = GdipDrawArc(g, pen, x + size * 0.18, y + size * 0.30, size * 0.64, size * 0.64, 225.0, 90.0);
        let _ = GdipDeletePen(pen);
    }
    fill_circle(g, x + size * 0.50, y + size * 0.76, size * 0.10, color);
}

/// Top Bar crisp dark vector Wi-Fi arcs.
pub unsafe fn draw_wifi_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32, connected: bool) {
    let color = if connected { 0xFF1A_1A1E } else { 0x8870_7078 };
    draw_wifi_icon_colored(g, x, y, size, color);
}

/// Small macOS padlock icon for secured Wi-Fi rows.
pub unsafe fn draw_lock_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32, color: u32) {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(color, 1.4, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawArc(g, pen, x + size * 0.24, y + size * 0.08, size * 0.52, size * 0.52, 180.0, 180.0);
        let _ = GdipDeletePen(pen);
    }
    fill_round_rect(g, x + size * 0.14, y + size * 0.42, size * 0.72, size * 0.52, 2.0, color);
}

/// Top Bar crisp vector Speaker icon.
pub unsafe fn draw_speaker_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32, muted: bool) {
    let color = if muted { 0xFFD9_3838 } else { 0xFF1A_1A1E };
    fill_round_rect(g, x + size * 0.08, y + size * 0.34, size * 0.24, size * 0.32, 1.5, color);
    draw_line(g, x + size * 0.28, y + size * 0.36, x + size * 0.52, y + size * 0.18, color, 1.8);
    draw_line(g, x + size * 0.52, y + size * 0.18, x + size * 0.52, y + size * 0.82, color, 1.8);
    draw_line(g, x + size * 0.52, y + size * 0.82, x + size * 0.28, y + size * 0.64, color, 1.8);
    if muted {
        draw_line(g, x + size * 0.64, y + size * 0.32, x + size * 0.92, y + size * 0.68, color, 1.6);
        draw_line(g, x + size * 0.92, y + size * 0.32, x + size * 0.64, y + size * 0.68, color, 1.6);
    } else {
        let mut pen: *mut GpPen = std::ptr::null_mut();
        let _ = GdipCreatePen1(color, 1.4, UnitPixel, &mut pen);
        if !pen.is_null() {
            let _ = GdipDrawArc(g, pen, x + size * 0.44, y + size * 0.26, size * 0.40, size * 0.48, -45.0, 90.0);
            let _ = GdipDeletePen(pen);
        }
    }
}

/// Top Bar crisp vector Battery icon.
pub unsafe fn draw_battery_icon(g: *mut GpGraphics, x: f32, y: f32, w: f32, h: f32, percent: u8, charging: bool) {
    stroke_round_rect(g, x, y, w - 3.0, h, 2.5, 0xFF1A_1A1E, 1.3);
    fill_round_rect(g, x + w - 2.0, y + h * 0.28, 2.5, h * 0.44, 1.0, 0xFF1A_1A1E);
    let fill_w = ((w - 7.0) * (percent as f32 / 100.0)).max(2.0);
    let fill_color = if charging {
        0xFF1E_9E49
    } else if percent <= 20 {
        0xFFE0_3A3A
    } else {
        0xFF1A_1A1E
    };
    fill_round_rect(g, x + 2.0, y + 2.0, fill_w, h - 4.0, 1.2, fill_color);
}

/// Top Bar crisp vector Spotlight/Search magnifying glass icon.
pub unsafe fn draw_search_icon(g: *mut GpGraphics, x: f32, y: f32, size: f32, color: u32) {
    let mut pen: *mut GpPen = std::ptr::null_mut();
    let _ = GdipCreatePen1(color, 1.7, UnitPixel, &mut pen);
    if !pen.is_null() {
        let _ = GdipDrawEllipse(g, pen, x + 1.0, y + 1.0, size * 0.64, size * 0.64);
        let _ = GdipDrawLine(g, pen, x + size * 0.58, y + size * 0.58, x + size * 0.92, y + size * 0.92);
        let _ = GdipDeletePen(pen);
    }
}

/// Reads the user's existing Windows wallpaper path (read-only) from Registry.
pub fn read_current_wallpaper_path() -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop"),
            w!("WallPaper"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
    };
    if status.0 != 0 || bytes <= 2 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(0);
    let p = PathBuf::from(String::from_utf16_lossy(&buf[..len]));
    if p.exists() {
        Some(p)
    } else {
        None
    }
}

/// Draws a cover-fit wallpaper image onto `g` if available. Returns true if drawn.
pub unsafe fn draw_wallpaper_cover(g: *mut GpGraphics, path: &PathBuf, dst_w: i32, dst_h: i32) -> bool {
    let wide = HSTRING::from(path.to_string_lossy().as_ref());
    let mut img: *mut GpImage = std::ptr::null_mut();
    if GdipLoadImageFromFile(&wide, &mut img).0 != 0 || img.is_null() {
        return false;
    }
    let mut iw: u32 = 0;
    let mut ih: u32 = 0;
    let _ = GdipGetImageWidth(img, &mut iw);
    let _ = GdipGetImageHeight(img, &mut ih);
    if iw == 0 || ih == 0 {
        let _ = GdipDisposeImage(img);
        return false;
    }

    let scale = (dst_w as f32 / iw as f32).max(dst_h as f32 / ih as f32);
    let draw_w = (iw as f32 * scale).round() as i32;
    let draw_h = (ih as f32 * scale).round() as i32;
    let draw_x = (dst_w - draw_w) / 2;
    let draw_y = (dst_h - draw_h) / 2;

    let _ = GdipDrawImageRectI(g, img, draw_x, draw_y, draw_w, draw_h);
    let _ = GdipDisposeImage(img);
    true
}
