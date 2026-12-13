use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::core::HSTRING;
use windows::Win32::Graphics::GdiPlus::{
    GdipDrawImageRectI, GdipLoadImageFromFile, GpGraphics, GpImage,
};

struct IconCache {
    base_dir: PathBuf,
    // Raw GpImage pointers owned for process lifetime (freed on exit).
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

/// Maps a Windows app name or window title to a macOS icon key from `assets/icons/*.png`.
pub fn map_app_to_macos_icon(name_or_title: &str) -> Option<&'static str> {
    let lower = name_or_title.to_lowercase();

    if lower.contains("finder") || lower.contains("explorer") {
        return Some("finder");
    }
    if lower.contains("launchpad") {
        return Some("launchpad");
    }
    if lower.contains("terminal")
        || lower.contains("powershell")
        || lower.contains("command prompt")
        || lower.contains("cmd.exe")
        || lower.contains("git bash")
        || lower.contains("wsl")
    {
        return Some("terminal");
    }
    if lower.contains("chrome")
        || lower.contains("brave")
        || lower.contains("edge")
        || lower.contains("firefox")
        || lower.contains("opera")
        || lower.contains("safari")
        || lower.contains("vivaldi")
    {
        return Some("safari");
    }
    if lower.contains("discord")
        || lower.contains("whatsapp")
        || lower.contains("telegram")
        || lower.contains("slack")
        || lower.contains("teams")
        || lower.contains("messenger")
        || lower.contains("messages")
    {
        return Some("messages");
    }
    if lower.contains("notepad")
        || lower.contains("notes")
        || lower.contains("obsidian")
        || lower.contains("onenote")
        || lower.contains("wordpad")
    {
        return Some("notes");
    }
    if lower.contains("settings")
        || lower.contains("control panel")
        || lower.contains("preferences")
        || lower.contains("task manager")
    {
        return Some("preferences");
    }
    if lower.contains("calculator") || lower.contains("calc") {
        return Some("calculator");
    }
    if lower.contains("calendar") {
        return Some("calendar");
    }
    if lower.contains("spotify")
        || lower.contains("music")
        || lower.contains("vlc")
        || lower.contains("media player")
        || lower.contains("itunes")
    {
        return Some("music");
    }
    if lower.contains("photo")
        || lower.contains("paint")
        || lower.contains("snipping")
        || lower.contains("gallery")
    {
        return Some("photos");
    }
    if lower.contains("mail") || lower.contains("outlook") || lower.contains("thunderbird") {
        return Some("mail");
    }
    if lower.contains("word") || lower.contains("writer") || lower.contains("pages") {
        return Some("pages");
    }
    if lower.contains("excel") || lower.contains("sheets") || lower.contains("numbers") {
        return Some("numbers");
    }
    if lower.contains("store") {
        return Some("appstore");
    }
    if lower.contains("zoom") {
        return Some("zoom");
    }
    if lower.contains("maps") {
        return Some("maps");
    }
    if lower.contains("contacts") || lower.contains("people") {
        return Some("contacts");
    }
    if lower.contains("trash") || lower.contains("recycle") || lower.contains("bin") {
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

/// Draws a cached macOS PNG icon by key (`"finder"`, `"safari"`, `"messages"`, etc.).
/// Returns `true` if the PNG icon was found and drawn.
pub unsafe fn draw_named_icon(g: *mut GpGraphics, key: &str, x: i32, y: i32, size: i32) -> bool {
    let img = get_or_load_image(key);
    if img.is_null() {
        return false;
    }
    GdipDrawImageRectI(g, img, x, y, size, size).0 == 0
}
