use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::core::HSTRING;
use windows::Win32::Graphics::GdiPlus::{
    GdipDrawImageRectI, GdipLoadImageFromFile, GpGraphics, GpImage,
};

struct IconCache {
    base_dir: PathBuf,
    images: HashMap<String, usize>,
}

static CACHE: OnceLock<Mutex<IconCache>> = OnceLock::new();

fn resolve_assets_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p1 = dir.join("assets").join("icons");
            if p1.exists() {
                return p1;
            }
            if let Some(p2) = dir.parent().and_then(|p| p.parent()) {
                let candidate = p2.join("assets").join("icons");
                if candidate.exists() {
                    return candidate;
                }
            }
        }
    }
    PathBuf::from(r"D:\WinDockLite\assets\icons")
}

fn cache() -> &'static Mutex<IconCache> {
    CACHE.get_or_init(|| {
        Mutex::new(IconCache {
            base_dir: resolve_assets_dir(),
            images: HashMap::new(),
        })
    })
}

/// Maps ONLY built-in system apps to macOS PNG icons.
/// Third-party apps (Discord, Brave, Chrome, Antigravity, VS Code, Spotify, etc.)
/// return `None` so they always keep their real native application icons!
pub fn map_app_to_macos_icon(name_or_title: &str) -> Option<&'static str> {
    let lower = name_or_title.to_lowercase();

    if lower == "finder" || lower.starts_with("finder —") || lower == "file explorer" {
        return Some("finder");
    }
    if lower == "launchpad" {
        return Some("launchpad");
    }
    if lower == "terminal"
        || lower == "windows terminal"
        || lower == "windows powershell"
        || lower == "powershell"
        || lower == "command prompt"
    {
        return Some("terminal");
    }
    if lower == "settings"
        || lower == "system preferences"
        || lower == "control panel"
    {
        return Some("preferences");
    }
    if lower == "notepad" || lower == "notes" {
        return Some("notes");
    }
    if lower == "calculator" {
        return Some("calculator");
    }
    if lower == "calendar" {
        return Some("calendar");
    }
    if lower == "photos" {
        return Some("photos");
    }
    if lower == "mail" {
        return Some("mail");
    }
    if lower == "microsoft store" {
        return Some("appstore");
    }
    if lower == "trash" || lower == "recycle bin" {
        return Some("bin");
    }
    None
}

fn get_or_load_image(key: &str) -> *mut GpImage {
    let Ok(mut guard) = cache().lock() else {
        return std::ptr::null_mut();
    };
    if let Some(&ptr) = guard.images.get(key) {
        return ptr as *mut GpImage;
    }

    let path = guard.base_dir.join(format!("{}.png", key));
    if !path.exists() {
        guard.images.insert(key.to_string(), 0);
        return std::ptr::null_mut();
    }

    let wide = HSTRING::from(path.to_string_lossy().as_ref());
    let mut img: *mut GpImage = std::ptr::null_mut();
    unsafe {
        if GdipLoadImageFromFile(&wide, &mut img).0 == 0 && !img.is_null() {
            guard.images.insert(key.to_string(), img as usize);
            return img;
        }
    }
    guard.images.insert(key.to_string(), 0);
    std::ptr::null_mut()
}

pub unsafe fn draw_named_icon(g: *mut GpGraphics, key: &str, x: i32, y: i32, size: i32) -> bool {
    let img = get_or_load_image(key);
    if img.is_null() {
        return false;
    }
    GdipDrawImageRectI(g, img, x, y, size, size).0 == 0
}
