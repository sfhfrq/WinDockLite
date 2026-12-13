use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush,
    DeleteDC, DeleteObject, DrawTextW, EndPaint, FillRect, InvalidateRect, SelectObject, SetBkMode,
    SetTextColor, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HFONT,
    PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
use windows::Win32::UI::Shell::{
    ShellExecuteExW, ShellExecuteW, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, IsZoomed, LoadCursorW, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetWindowPos, ShowWindow, TrackPopupMenu, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
    HTCAPTION, HWND_TOP, IDC_ARROW, MF_POPUP, MF_SEPARATOR, MF_STRING, SWP_SHOWWINDOW, SW_HIDE,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MOUSEWHEEL, WM_NCLBUTTONDOWN, WM_PAINT, WM_RBUTTONUP, WM_SIZE, WNDCLASSEXW, WS_POPUP,
    WS_THICKFRAME, WS_VISIBLE,
};

use crate::dwm_glass;
use crate::gdiplus_util;
use crate::trash;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CF_UNICODETEXT: u32 = 13;

const TITLE_H: i32 = 34;
const TOOLBAR_H: i32 = 34;
const HEADER_H: i32 = TITLE_H + TOOLBAR_H;
const SIDEBAR_W: i32 = 178;
const STATUS_H: i32 = 26;

const CTX_OPEN: u32 = 1;
const CTX_OPEN_WITH: u32 = 2;
const CTX_OPEN_TERM: u32 = 3;
const CTX_NEW_FOLDER: u32 = 4;
const CTX_NEW_TXT: u32 = 5;
const CTX_COPY: u32 = 6;
const CTX_CUT: u32 = 7;
const CTX_PASTE: u32 = 8;
const CTX_COPY_PATH: u32 = 9;
const CTX_TRASH: u32 = 10;
const CTX_DELETE_PERM: u32 = 11;
const CTX_PROPERTIES: u32 = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Name,
    Date,
    Size,
}

#[derive(Clone)]
struct EntryItem {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
    date_str: String,
    mtime_secs: u64,
}

#[derive(Clone)]
enum ClipboardOp {
    Copy(PathBuf),
    Cut(PathBuf),
}

#[derive(Clone)]
enum FinderAction {
    Close,
    Minimize,
    Maximize,
    Back,
    Forward,
    NewFolder,
    OpenTerminal,
    CycleSort,
    Refresh,
    FocusSearch,
    SetView(ViewMode),
    NavigateDir(PathBuf),
    SelectItem(usize),
}

struct HitRect {
    rect: RECT,
    action: FinderAction,
}

struct FinderState {
    hwnd: Option<HWND>,
    current_dir: PathBuf,
    back_stack: Vec<PathBuf>,
    forward_stack: Vec<PathBuf>,
    entries: Vec<EntryItem>,
    selected_idx: Option<usize>,
    scroll_y: i32,
    view_mode: ViewMode,
    sort_mode: SortMode,
    search_query: String,
    search_active: bool,
    sidebar_favorites: Vec<(String, PathBuf)>,
    sidebar_locations: Vec<(String, PathBuf)>,
    clipboard: Option<ClipboardOp>,
    hits: Vec<HitRect>,
    content_rect: RECT,
}

unsafe impl Send for FinderState {}

static STATE: OnceLock<Mutex<FinderState>> = OnceLock::new();

fn build_sidebar() -> (Vec<(String, PathBuf)>, Vec<(String, PathBuf)>) {
    let mut favs = Vec::new();
    let mut locs = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        favs.push((String::from("Home"), home.clone()));
        for sub in ["Desktop", "Downloads", "Documents", "Pictures"] {
            let p = home.join(sub);
            if p.exists() {
                favs.push((String::from(sub), p));
            }
        }
    }
    for (label, drv) in [
        ("Local Disk (C:)", "C:\\"),
        ("Local Disk (D:)", "D:\\"),
        ("Local Disk (E:)", "E:\\"),
    ] {
        let p = PathBuf::from(drv);
        if p.exists() {
            locs.push((String::from(label), p));
        }
    }
    (favs, locs)
}

fn state() -> &'static Mutex<FinderState> {
    STATE.get_or_init(|| {
        let (favs, locs) = build_sidebar();
        let initial_dir = favs
            .first()
            .map(|(_, p)| p.clone())
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        Mutex::new(FinderState {
            hwnd: None,
            current_dir: initial_dir,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            entries: Vec::new(),
            selected_idx: None,
            scroll_y: 0,
            view_mode: ViewMode::Grid,
            sort_mode: SortMode::Name,
            search_query: String::new(),
            search_active: false,
            sidebar_favorites: favs,
            sidebar_locations: locs,
            clipboard: None,
            hits: Vec::new(),
            content_rect: RECT::default(),
        })
    })
}

pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: Some(finder_wnd_proc),
        hInstance: hinstance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        lpszClassName: w!("WinDockLiteFinderClass"),
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    Ok(())
}

pub fn open_directory(dir: PathBuf) {
    if dir.exists() {
        if let Ok(mut s) = state().lock() {
            if s.current_dir != dir {
                let prev = s.current_dir.clone();
                s.back_stack.push(prev);
                s.forward_stack.clear();
                s.current_dir = dir;
                s.scroll_y = 0;
                s.selected_idx = None;
                s.search_query.clear();
            }
        }
    }
    open_or_focus();
}

pub fn open_or_focus() {
    let existing = state().lock().ok().and_then(|s| s.hwnd);
    if let Some(hwnd) = existing {
        refresh_entries();
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        return;
    }

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        if let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            w!("WinDockLiteFinderClass"),
            w!("Finder — WinDockLite"),
            WS_POPUP | WS_THICKFRAME | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            960,
            620,
            None,
            None,
            hinstance,
            None,
        ) {
            dwm_glass::apply_glass(hwnd, true, 250);
            if let Ok(mut s) = state().lock() {
                s.hwnd = Some(hwnd);
            }
            refresh_entries();
            let _ = SetWindowPos(hwnd, HWND_TOP, 160, 72, 960, 620, SWP_SHOWWINDOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
    }
}

fn format_unix_date(secs: u64) -> String {
    // Simple civil date conversion from UNIX days (Howard Hinnant's algorithm)
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{:04}/{:02}/{:02}", year, m, d)
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}

fn refresh_entries() {
    let (dir, sort_mode, query) = match state().lock() {
        Ok(s) => (s.current_dir.clone(), s.sort_mode, s.search_query.trim().to_lowercase()),
        Err(_) => return,
    };

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    if let Ok(read_dir) = fs::read_dir(&dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !query.is_empty() && !name.to_lowercase().contains(&query) {
                continue;
            }
            let meta = fs::metadata(&path).ok();
            let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let mtime_secs = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or_else(|| {
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                });
            let date_str = format_unix_date(mtime_secs);
            let item = EntryItem {
                name,
                path,
                is_dir,
                size,
                date_str,
                mtime_secs,
            };
            if is_dir {
                dirs.push(item);
            } else {
                files.push(item);
            }
        }
    }

    let cmp = |a: &EntryItem, b: &EntryItem| match sort_mode {
        SortMode::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortMode::Date => b.mtime_secs.cmp(&a.mtime_secs),
        SortMode::Size => b.size.cmp(&a.size),
    };
    dirs.sort_by(cmp);
    files.sort_by(cmp);
    dirs.extend(files);

    if let Ok(mut s) = state().lock() {
        s.entries = dirs;
        if let Some(sel) = s.selected_idx {
            if sel >= s.entries.len() {
                s.selected_idx = None;
            }
        }
    }
}

fn navigate_to(target: PathBuf) {
    if !target.exists() {
        return;
    }
    if let Ok(mut s) = state().lock() {
        if s.current_dir != target {
            let prev = s.current_dir.clone();
            s.back_stack.push(prev);
            s.forward_stack.clear();
            s.current_dir = target;
            s.scroll_y = 0;
            s.selected_idx = None;
            s.search_query.clear();
            s.search_active = false;
        }
    }
    refresh_entries();
}

fn go_back() {
    let moved = state().lock().ok().map(|mut s| {
        if let Some(prev) = s.back_stack.pop() {
            let cur = s.current_dir.clone();
            s.forward_stack.push(cur);
            s.current_dir = prev;
            s.scroll_y = 0;
            s.selected_idx = None;
            true
        } else {
            false
        }
    });
    if moved == Some(true) {
        refresh_entries();
    }
}

fn go_forward() {
    let moved = state().lock().ok().map(|mut s| {
        if let Some(next) = s.forward_stack.pop() {
            let cur = s.current_dir.clone();
            s.back_stack.push(cur);
            s.current_dir = next;
            s.scroll_y = 0;
            s.selected_idx = None;
            true
        } else {
            false
        }
    });
    if moved == Some(true) {
        refresh_entries();
    }
}

fn create_new_folder() {
    let dir = match state().lock() {
        Ok(s) => s.current_dir.clone(),
        Err(_) => return,
    };
    for i in 1..=99 {
        let candidate = if i == 1 {
            dir.join("New Folder")
        } else {
            dir.join(format!("New Folder ({})", i))
        };
        if !candidate.exists() {
            let _ = fs::create_dir(&candidate);
            break;
        }
    }
    refresh_entries();
}

fn open_entry(idx: usize) {
    let item = state().lock().ok().and_then(|s| s.entries.get(idx).cloned());
    let Some(item) = item else { return };
    if item.is_dir {
        navigate_to(item.path);
    } else {
        let path_w = HSTRING::from(item.path.to_string_lossy().as_ref());
        unsafe {
            ShellExecuteW(None, w!("open"), &path_w, None, None, SW_SHOW);
        }
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn perform_paste() {
    let (dir, clip) = match state().lock() {
        Ok(s) => (s.current_dir.clone(), s.clipboard.clone()),
        Err(_) => return,
    };
    let Some(op) = clip else { return };
    match op {
        ClipboardOp::Copy(src) => {
            if let Some(name) = src.file_name() {
                let dst = dir.join(name);
                if src.is_dir() {
                    let _ = copy_dir_recursive(&src, &dst);
                } else {
                    let _ = fs::copy(&src, &dst);
                }
            }
        }
        ClipboardOp::Cut(src) => {
            if let Some(name) = src.file_name() {
                let dst = dir.join(name);
                if fs::rename(&src, &dst).is_err() {
                    if src.is_dir() {
                        if copy_dir_recursive(&src, &dst).is_ok() {
                            let _ = fs::remove_dir_all(&src);
                        }
                    } else if fs::copy(&src, &dst).is_ok() {
                        let _ = fs::remove_file(&src);
                    }
                }
            }
            if let Ok(mut s) = state().lock() {
                s.clipboard = None;
            }
        }
    }
    refresh_entries();
}

fn create_new_text_file() {
    let dir = match state().lock() {
        Ok(s) => s.current_dir.clone(),
        Err(_) => return,
    };
    for i in 1..=99 {
        let candidate = if i == 1 {
            dir.join("New Text Document.txt")
        } else {
            dir.join(format!("New Text Document ({}).txt", i))
        };
        if !candidate.exists() {
            let _ = fs::write(&candidate, "");
            break;
        }
    }
    refresh_entries();
}

unsafe fn copy_text_to_clipboard(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * 2;
    if OpenClipboard(hwnd).is_err() {
        return;
    }
    let _ = EmptyClipboard();
    if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
        let ptr = GlobalLock(hmem) as *mut u16;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0));
        }
    }
    let _ = CloseClipboard();
}

unsafe fn show_file_properties(hwnd: HWND, path: &Path) {
    let file_w = HSTRING::from(path.to_string_lossy().as_ref());
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpVerb: w!("properties"),
        lpFile: PCWSTR::from_raw(file_w.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    let _ = ShellExecuteExW(&mut sei);
}

unsafe fn show_context_menu(hwnd: HWND) {
    let (sel_item, has_clip) = match state().lock() {
        Ok(s) => (
            s.selected_idx.and_then(|i| s.entries.get(i).cloned()),
            s.clipboard.is_some(),
        ),
        Err(_) => return,
    };

    let Ok(menu) = CreatePopupMenu() else { return };
    if let Some(ref item) = sel_item {
        let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN as usize, w!("Open"));
        if !item.is_dir {
            let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN_WITH as usize, w!("Open with..."));
        }
    }
    let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN_TERM as usize, w!("Open in Terminal"));
    if let Ok(new_sub) = CreatePopupMenu() {
        let _ = AppendMenuW(new_sub, MF_STRING, CTX_NEW_FOLDER as usize, w!("Folder"));
        let _ = AppendMenuW(new_sub, MF_STRING, CTX_NEW_TXT as usize, w!("Text Document"));
        let _ = AppendMenuW(menu, MF_POPUP, new_sub.0 as usize, w!("New"));
    }
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    if sel_item.is_some() {
        let _ = AppendMenuW(menu, MF_STRING, CTX_CUT as usize, w!("Cut"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_COPY as usize, w!("Copy"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_COPY_PATH as usize, w!("Copy as path"));
    }
    if has_clip {
        let _ = AppendMenuW(menu, MF_STRING, CTX_PASTE as usize, w!("Paste"));
    }
    if sel_item.is_some() {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CTX_TRASH as usize, w!("Move to Trash"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_DELETE_PERM as usize, w!("Delete Permanently"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CTX_PROPERTIES as usize, w!("Properties"));
    }

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let cmd = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    )
    .0 as u32;
    let _ = DestroyMenu(menu);

    match cmd {
        CTX_OPEN => {
            if let Some(idx) = state().lock().ok().and_then(|s| s.selected_idx) {
                open_entry(idx);
            }
        }
        CTX_OPEN_WITH => {
            if let Some(item) = sel_item {
                let _ = Command::new("rundll32.exe")
                    .args([
                        "shell32.dll,OpenAs_RunDLL",
                        &item.path.to_string_lossy(),
                    ])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn();
            }
        }
        CTX_NEW_FOLDER => create_new_folder(),
        CTX_NEW_TXT => create_new_text_file(),
        CTX_OPEN_TERM => {
            if let Ok(s) = state().lock() {
                let dir_w = HSTRING::from(s.current_dir.to_string_lossy().as_ref());
                ShellExecuteW(None, w!("open"), w!("wt.exe"), None, &dir_w, SW_SHOW);
            }
        }
        CTX_COPY => {
            if let Some(item) = sel_item {
                if let Ok(mut s) = state().lock() {
                    s.clipboard = Some(ClipboardOp::Copy(item.path));
                }
            }
        }
        CTX_CUT => {
            if let Some(item) = sel_item {
                if let Ok(mut s) = state().lock() {
                    s.clipboard = Some(ClipboardOp::Cut(item.path));
                }
            }
        }
        CTX_COPY_PATH => {
            if let Some(item) = sel_item {
                copy_text_to_clipboard(hwnd, &item.path.to_string_lossy());
            }
        }
        CTX_PASTE => perform_paste(),
        CTX_TRASH => {
            if let Some(item) = sel_item {
                let _ = trash::move_to_trash(&item.path);
                refresh_entries();
            }
        }
        CTX_DELETE_PERM => {
            if let Some(item) = sel_item {
                if item.is_dir {
                    let _ = fs::remove_dir_all(&item.path);
                } else {
                    let _ = fs::remove_file(&item.path);
                }
                refresh_entries();
            }
        }
        CTX_PROPERTIES => {
            if let Some(item) = sel_item {
                show_file_properties(hwnd, &item.path);
            }
        }
        _ => {}
    }
    let _ = InvalidateRect(hwnd, None, false);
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

/// Draws a sleek macOS file/document icon with subtle extension badge.
unsafe fn draw_file_doc_icon(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    g: *mut windows::Win32::Graphics::GdiPlus::GpGraphics,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    name: &str,
) {
    gdiplus_util::fill_round_rect(g, x as f32, y as f32, w as f32, h as f32, 6.0, 0xFFF8_F9FB);
    gdiplus_util::stroke_round_rect(g, x as f32, y as f32, w as f32, h as f32, 6.0, 0xFFCC_D0D8, 1.2);
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("FILE")
        .to_uppercase();
    let short_ext: String = ext.chars().take(4).collect();
    let badge_col = match short_ext.as_str() {
        "PDF" => 0xFFE5_3935,
        "ZIP" | "RAR" | "7Z" => 0xFFFB_8C00,
        "PNG" | "JPG" | "JPEG" | "WEBP" => 0xFF8E_24AA,
        "RS" | "PY" | "JS" | "TS" => 0xFF1E_88E5,
        "DOC" | "DOCX" => 0xFF2B_579A,
        "EXE" | "MSI" => 0xFF43_A047,
        _ => 0xFF60_7D8B,
    };
    gdiplus_util::fill_round_rect(
        g,
        (x + 4) as f32,
        (y + h - 22) as f32,
        (w - 8) as f32,
        16.0,
        4.0,
        badge_col,
    );
    draw_txt(
        hdc,
        RECT {
            left: x + 4,
            top: y + h - 22,
            right: x + w - 4,
            bottom: y + h - 6,
        },
        &short_ext,
        DT_CENTER.0,
        0x00FF_FFFF,
    );
}

fn find_hit(lparam: LPARAM) -> Option<FinderAction> {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let pt = POINT { x, y };
    state().lock().ok().and_then(|s| {
        s.hits
            .iter()
            .rev()
            .find(|h| {
                pt.x >= h.rect.left
                    && pt.x <= h.rect.right
                    && pt.y >= h.rect.top
                    && pt.y <= h.rect.bottom
            })
            .map(|h| h.action.clone())
    })
}

unsafe extern "system" fn finder_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SIZE => {
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            if let Ok(mut s) = state().lock() {
                s.scroll_y = (s.scroll_y - (delta as i32 / 3)).max(0);
            }
            let _ = InvalidateRect(hwnd, None, false);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let search_on = state().lock().map(|s| s.search_active).unwrap_or(false);
            match vk {
                0x1B /* ESC */ => {
                    if let Ok(mut s) = state().lock() {
                        s.search_active = false;
                        s.search_query.clear();
                    }
                    refresh_entries();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                0x08 /* BACKSPACE */ => {
                    if search_on {
                        if let Ok(mut s) = state().lock() {
                            s.search_query.pop();
                        }
                        refresh_entries();
                    } else {
                        let parent = state()
                            .lock()
                            .ok()
                            .and_then(|s| s.current_dir.parent().map(Path::to_path_buf));
                        if let Some(p) = parent {
                            navigate_to(p);
                        }
                    }
                    let _ = InvalidateRect(hwnd, None, false);
                }
                0x0D /* ENTER */ => {
                    if let Some(idx) = state().lock().ok().and_then(|s| s.selected_idx) {
                        open_entry(idx);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                0x74 /* F5 */ => {
                    refresh_entries();
                    let _ = InvalidateRect(hwnd, None, false);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let search_on = state().lock().map(|s| s.search_active).unwrap_or(false);
            if search_on {
                if let Some(ch) = char::from_u32(wparam.0 as u32) {
                    if !ch.is_control() {
                        if let Ok(mut s) = state().lock() {
                            if s.search_query.len() < 40 {
                                s.search_query.push(ch);
                                s.scroll_y = 0;
                            }
                        }
                        refresh_entries();
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(act) = find_hit(lparam) {
                match act {
                    FinderAction::Close => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    FinderAction::Minimize => {
                        let _ = ShowWindow(hwnd, SW_MINIMIZE);
                    }
                    FinderAction::Maximize => {
                        if IsZoomed(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        } else {
                            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                        }
                    }
                    FinderAction::Back => go_back(),
                    FinderAction::Forward => go_forward(),
                    FinderAction::NewFolder => create_new_folder(),
                    FinderAction::OpenTerminal => {
                        if let Ok(s) = state().lock() {
                            let dir_w = HSTRING::from(s.current_dir.to_string_lossy().as_ref());
                            ShellExecuteW(None, w!("open"), w!("wt.exe"), None, &dir_w, SW_SHOW);
                        }
                    }
                    FinderAction::CycleSort => {
                        if let Ok(mut s) = state().lock() {
                            s.sort_mode = match s.sort_mode {
                                SortMode::Name => SortMode::Date,
                                SortMode::Date => SortMode::Size,
                                SortMode::Size => SortMode::Name,
                            };
                        }
                        refresh_entries();
                    }
                    FinderAction::Refresh => refresh_entries(),
                    FinderAction::FocusSearch => {
                        if let Ok(mut s) = state().lock() {
                            s.search_active = true;
                        }
                    }
                    FinderAction::SetView(vm) => {
                        if let Ok(mut s) = state().lock() {
                            s.view_mode = vm;
                            s.scroll_y = 0;
                        }
                    }
                    FinderAction::NavigateDir(p) => navigate_to(p),
                    FinderAction::SelectItem(idx) => {
                        if let Ok(mut s) = state().lock() {
                            s.selected_idx = Some(idx);
                            s.search_active = false;
                        }
                    }
                }
                let _ = InvalidateRect(hwnd, None, false);
            } else if y <= TITLE_H {
                // Drag titlebar smoothly like native macOS window
                let _ = ReleaseCapture();
                SendMessageW(hwnd, WM_NCLBUTTONDOWN, WPARAM(HTCAPTION as usize), LPARAM(0));
            } else {
                if let Ok(mut s) = state().lock() {
                    s.selected_idx = None;
                    s.search_active = false;
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            if let Some(FinderAction::SelectItem(idx)) = find_hit(lparam) {
                open_entry(idx);
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            if let Some(FinderAction::SelectItem(idx)) = find_hit(lparam) {
                if let Ok(mut s) = state().lock() {
                    s.selected_idx = Some(idx);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
            show_context_menu(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Ok(mut s) = state().lock() {
                s.hwnd = None;
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(320);
            let h = (rc.bottom - rc.top).max(240);

            let mem_dc = CreateCompatibleDC(hdc);
            let mem_bmp = CreateCompatibleBitmap(hdc, w, h);
            let old_bmp = SelectObject(mem_dc, mem_bmp);

            // Base crisp white content background
            let white_bg = CreateSolidBrush(COLORREF(0x00FF_FFFF));
            FillRect(mem_dc, &rc, white_bg);
            let _ = DeleteObject(white_bg);

            let g = gdiplus_util::create_graphics(mem_dc);
            let font_bold: HFONT = CreateFontW(15, 0, 0, 0, 700, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_reg: HFONT = CreateFontW(14, 0, 0, 0, 500, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            let font_sm: HFONT = CreateFontW(12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));
            SetBkMode(mem_dc, TRANSPARENT);

            let mut hits = Vec::new();

            // 1. Top Titlebar + Toolbar (macOS light chrome)
            let header_bg = CreateSolidBrush(COLORREF(0x00EF_ECEA));
            FillRect(mem_dc, &RECT { left: 0, top: 0, right: w, bottom: TITLE_H }, header_bg);
            let _ = DeleteObject(header_bg);
            let tool_bg = CreateSolidBrush(COLORREF(0x00F6_F4F2));
            FillRect(mem_dc, &RECT { left: 0, top: TITLE_H, right: w, bottom: HEADER_H }, tool_bg);
            let _ = DeleteObject(tool_bg);
            gdiplus_util::draw_line(g, 0.0, TITLE_H as f32, w as f32, TITLE_H as f32, 0xFFD8_DAE0, 1.0);
            gdiplus_util::draw_line(g, 0.0, HEADER_H as f32, w as f32, HEADER_H as f32, 0xFFD0_D4DC, 1.0);

            // Traffic lights (Red Close, Yellow Minimize, Green Maximize)
            gdiplus_util::fill_circle(g, 18.0, 17.0, 6.2, 0xFFFF_5F56);
            gdiplus_util::fill_circle(g, 38.0, 17.0, 6.2, 0xFFFF_BD2E);
            gdiplus_util::fill_circle(g, 58.0, 17.0, 6.2, 0xFF27_C93F);
            hits.push(HitRect { rect: RECT { left: 10, top: 8, right: 26, bottom: 26 }, action: FinderAction::Close });
            hits.push(HitRect { rect: RECT { left: 30, top: 8, right: 46, bottom: 26 }, action: FinderAction::Minimize });
            hits.push(HitRect { rect: RECT { left: 50, top: 8, right: 66, bottom: 26 }, action: FinderAction::Maximize });

            // 2. Left macOS Sidebar (#E6E8EE)
            let sb_bg = CreateSolidBrush(COLORREF(0x00EE_E8E6));
            FillRect(
                mem_dc,
                &RECT { left: 0, top: HEADER_H, right: SIDEBAR_W, bottom: h - STATUS_H },
                sb_bg,
            );
            let _ = DeleteObject(sb_bg);
            gdiplus_util::draw_line(g, SIDEBAR_W as f32, HEADER_H as f32, SIDEBAR_W as f32, (h - STATUS_H) as f32, 0xFFD2_D6DE, 1.0);

            // 3. Bottom Status Bar (#EFEFF2)
            let st_bg = CreateSolidBrush(COLORREF(0x00F2_EFEF));
            FillRect(mem_dc, &RECT { left: 0, top: h - STATUS_H, right: w, bottom: h }, st_bg);
            let _ = DeleteObject(st_bg);
            gdiplus_util::draw_line(g, 0.0, (h - STATUS_H) as f32, w as f32, (h - STATUS_H) as f32, 0xFFD0_D4DC, 1.0);

            let content_rect = RECT {
                left: SIDEBAR_W + 1,
                top: HEADER_H + 1,
                right: w,
                bottom: h - STATUS_H,
            };

            if let Ok(mut s) = state().lock() {
                s.content_rect = content_rect;
                let old_f = SelectObject(mem_dc, font_bold);

                // Folder title centered in titlebar
                let folder_name = s
                    .current_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_else(|| s.current_dir.to_str().unwrap_or("Finder"));
                draw_txt(mem_dc, RECT { left: 80, top: 0, right: w - 80, bottom: TITLE_H }, folder_name, DT_CENTER.0, 0x0024_2428);

                // Toolbar buttons (<, >, breadcrumb path, +, >_, Sort, Refresh, Search)
                SelectObject(mem_dc, font_reg);
                let back_rc = RECT { left: 10, top: TITLE_H + 5, right: 36, bottom: HEADER_H - 5 };
                let fwd_rc = RECT { left: 40, top: TITLE_H + 5, right: 66, bottom: HEADER_H - 5 };
                for (r, lbl, act) in [
                    (back_rc, "<", FinderAction::Back),
                    (fwd_rc, ">", FinderAction::Forward),
                ] {
                    gdiplus_util::fill_round_rect(g, r.left as f32, r.top as f32, 26.0, 24.0, 5.0, 0xFFFF_FFFF);
                    gdiplus_util::stroke_round_rect(g, r.left as f32, r.top as f32, 26.0, 24.0, 5.0, 0xFFCC_D0D8, 1.0);
                    draw_txt(mem_dc, r, lbl, DT_CENTER.0, 0x0030_3038);
                    hits.push(HitRect { rect: r, action: act });
                }

                // Right toolbar controls: Search box + Refresh + Sort + Terminal + New Folder
                let search_w = 180;
                let search_rc = RECT { left: w - search_w - 10, top: TITLE_H + 5, right: w - 10, bottom: HEADER_H - 5 };
                gdiplus_util::fill_round_rect(g, search_rc.left as f32, search_rc.top as f32, search_w as f32, 24.0, 6.0, 0xFFFF_FFFF);
                let border_col = if s.search_active { 0xFF0A_84FF } else { 0xFFCC_D0D8 };
                gdiplus_util::stroke_round_rect(g, search_rc.left as f32, search_rc.top as f32, search_w as f32, 24.0, 6.0, border_col, if s.search_active { 1.6 } else { 1.0 });
                gdiplus_util::draw_search_icon(g, (search_rc.left + 8) as f32, (search_rc.top + 6) as f32, 12.0, 0xFF70_7480);
                let qtxt = if s.search_query.is_empty() && !s.search_active {
                    String::from("Search")
                } else if s.search_active {
                    format!("{}|", s.search_query)
                } else {
                    s.search_query.clone()
                };
                draw_txt(
                    mem_dc,
                    RECT { left: search_rc.left + 26, top: search_rc.top, right: search_rc.right - 6, bottom: search_rc.bottom },
                    &qtxt,
                    DT_LEFT.0,
                    if s.search_query.is_empty() && !s.search_active { 0x0090_9098 } else { 0x001E_1E24 },
                );
                hits.push(HitRect { rect: search_rc, action: FinderAction::FocusSearch });

                let sort_lbl = match s.sort_mode {
                    SortMode::Name => "Name",
                    SortMode::Date => "Date",
                    SortMode::Size => "Size",
                };
                let mut tx = search_rc.left - 8;
                for (bw, lbl, act) in [
                    (30, "↻", FinderAction::Refresh),
                    (52, sort_lbl, FinderAction::CycleSort),
                    (34, ">_", FinderAction::OpenTerminal),
                    (32, "+", FinderAction::NewFolder),
                ] {
                    let r = RECT { left: tx - bw, top: TITLE_H + 5, right: tx, bottom: HEADER_H - 5 };
                    gdiplus_util::fill_round_rect(g, r.left as f32, r.top as f32, bw as f32, 24.0, 5.0, 0xFFFF_FFFF);
                    gdiplus_util::stroke_round_rect(g, r.left as f32, r.top as f32, bw as f32, 24.0, 5.0, 0xFFCC_D0D8, 1.0);
                    draw_txt(mem_dc, r, lbl, DT_CENTER.0, 0x0030_3038);
                    hits.push(HitRect { rect: r, action: act });
                    tx -= bw + 6;
                }

                // Breadcrumb path
                let bread_rc = RECT { left: 78, top: TITLE_H, right: tx - 8, bottom: HEADER_H };
                let path_display = s.current_dir.to_string_lossy().replace('\\', "  ›  ");
                draw_txt(mem_dc, bread_rc, &path_display, DT_LEFT.0, 0x0050_5460);

                // Sidebar items (Favorites + Locations)
                let mut sy = HEADER_H + 10;
                SelectObject(mem_dc, font_sm);
                draw_txt(mem_dc, RECT { left: 14, top: sy, right: SIDEBAR_W - 8, bottom: sy + 18 }, "Favorites", DT_LEFT.0, 0x0078_7882);
                sy += 22;
                SelectObject(mem_dc, font_reg);
                for (name, path) in &s.sidebar_favorites {
                    let item_rc = RECT { left: 8, top: sy, right: SIDEBAR_W - 8, bottom: sy + 26 };
                    if *path == s.current_dir {
                        gdiplus_util::fill_round_rect(g, 8.0, sy as f32, (SIDEBAR_W - 16) as f32, 26.0, 6.0, 0xFFCE_D4E0);
                    }
                    gdiplus_util::draw_folder_icon(g, 14.0, (sy + 4) as f32, 18.0);
                    draw_txt(mem_dc, RECT { left: 38, top: sy, right: SIDEBAR_W - 10, bottom: sy + 26 }, name, DT_LEFT.0, 0x0020_2228);
                    hits.push(HitRect { rect: item_rc, action: FinderAction::NavigateDir(path.clone()) });
                    sy += 28;
                }

                sy += 12;
                SelectObject(mem_dc, font_sm);
                draw_txt(mem_dc, RECT { left: 14, top: sy, right: SIDEBAR_W - 8, bottom: sy + 18 }, "Locations", DT_LEFT.0, 0x0078_7882);
                sy += 22;
                SelectObject(mem_dc, font_reg);
                for (name, path) in &s.sidebar_locations {
                    let item_rc = RECT { left: 8, top: sy, right: SIDEBAR_W - 8, bottom: sy + 26 };
                    if *path == s.current_dir {
                        gdiplus_util::fill_round_rect(g, 8.0, sy as f32, (SIDEBAR_W - 16) as f32, 26.0, 6.0, 0xFFCE_D4E0);
                    }
                    gdiplus_util::fill_round_rect(g, 15.0, (sy + 6) as f32, 16.0, 14.0, 3.0, 0xFF30_B050);
                    draw_txt(mem_dc, RECT { left: 38, top: sy, right: SIDEBAR_W - 10, bottom: sy + 26 }, name, DT_LEFT.0, 0x0020_2228);
                    hits.push(HitRect { rect: item_rc, action: FinderAction::NavigateDir(path.clone()) });
                    sy += 28;
                }

                // Main Content Area: Grid View (default, matching uploaded screenshot!) or List View
                let cw = (content_rect.right - content_rect.left).max(200);
                match s.view_mode {
                    ViewMode::Grid => {
                        let tile_w = 128;
                        let tile_h = 114;
                        let cols = ((cw - 24) / tile_w).max(1) as usize;
                        let start_x = content_rect.left + 16;
                        let start_y = content_rect.top + 14 - s.scroll_y;

                        for (idx, item) in s.entries.iter().enumerate() {
                            let row = idx / cols;
                            let col = idx % cols;
                            let tx = start_x + col as i32 * tile_w;
                            let ty = start_y + row as i32 * tile_h;
                            if ty + tile_h < content_rect.top || ty > content_rect.bottom {
                                continue;
                            }
                            let tile_rc = RECT {
                                left: tx + 4,
                                top: ty,
                                right: tx + tile_w - 4,
                                bottom: ty + tile_h - 6,
                            };
                            let is_sel = s.selected_idx == Some(idx);
                            if is_sel {
                                gdiplus_util::fill_round_rect(
                                    g,
                                    (tx + 18) as f32,
                                    (ty + 2) as f32,
                                    (tile_w - 36) as f32,
                                    66.0,
                                    8.0,
                                    0xFFE6_E8EE,
                                );
                            }

                            if item.is_dir {
                                gdiplus_util::draw_folder_icon(g, (tx + 30) as f32, (ty + 4) as f32, 66.0);
                            } else {
                                SelectObject(mem_dc, font_sm);
                                draw_file_doc_icon(mem_dc, g, tx + 38, ty + 6, 50, 60, &item.name);
                            }

                            // Filename pill (macOS blue highlight when selected)
                            SelectObject(mem_dc, font_reg);
                            let name_rc = RECT {
                                left: tx + 6,
                                top: ty + 70,
                                right: tx + tile_w - 6,
                                bottom: ty + 90,
                            };
                            if is_sel {
                                gdiplus_util::fill_round_rect(
                                    g,
                                    name_rc.left as f32,
                                    name_rc.top as f32,
                                    (name_rc.right - name_rc.left) as f32,
                                    20.0,
                                    5.0,
                                    0xFF0A_84FF,
                                );
                                draw_txt(mem_dc, name_rc, &item.name, DT_CENTER.0, 0x00FF_FFFF);
                            } else {
                                draw_txt(mem_dc, name_rc, &item.name, DT_CENTER.0, 0x0022_2226);
                            }

                            // Subtle modified date underneath (matches reference screenshot!)
                            SelectObject(mem_dc, font_sm);
                            draw_txt(
                                mem_dc,
                                RECT {
                                    left: tx + 6,
                                    top: ty + 90,
                                    right: tx + tile_w - 6,
                                    bottom: ty + 106,
                                },
                                &item.date_str,
                                DT_CENTER.0,
                                0x008A_8C94,
                            );

                            hits.push(HitRect { rect: tile_rc, action: FinderAction::SelectItem(idx) });
                        }
                    }
                    ViewMode::List => {
                        let row_h = 28;
                        let start_y = content_rect.top + 6 - s.scroll_y;
                        for (idx, item) in s.entries.iter().enumerate() {
                            let ry = start_y + idx as i32 * row_h;
                            if ry + row_h < content_rect.top || ry > content_rect.bottom {
                                continue;
                            }
                            let row_rc = RECT {
                                left: content_rect.left + 6,
                                top: ry,
                                right: content_rect.right - 6,
                                bottom: ry + row_h,
                            };
                            let is_sel = s.selected_idx == Some(idx);
                            if is_sel {
                                gdiplus_util::fill_round_rect(
                                    g,
                                    row_rc.left as f32,
                                    ry as f32,
                                    (row_rc.right - row_rc.left) as f32,
                                    row_h as f32,
                                    5.0,
                                    0xFF0A_84FF,
                                );
                            } else if idx % 2 == 1 {
                                let alt = CreateSolidBrush(COLORREF(0x00FA_F8F7));
                                FillRect(mem_dc, &row_rc, alt);
                                let _ = DeleteObject(alt);
                            }

                            if item.is_dir {
                                gdiplus_util::draw_folder_icon(g, (row_rc.left + 8) as f32, (ry + 5) as f32, 18.0);
                            } else {
                                gdiplus_util::fill_round_rect(g, (row_rc.left + 10) as f32, (ry + 6) as f32, 14.0, 16.0, 2.0, 0xFF90_A4AE);
                            }

                            let txt_col = if is_sel { 0x00FF_FFFF } else { 0x0022_2226 };
                            let sub_col = if is_sel { 0x00E8_F2FF } else { 0x0078_7C86 };
                            SelectObject(mem_dc, font_reg);
                            draw_txt(
                                mem_dc,
                                RECT { left: row_rc.left + 34, top: ry, right: row_rc.right - 210, bottom: ry + row_h },
                                &item.name,
                                DT_LEFT.0,
                                txt_col,
                            );
                            SelectObject(mem_dc, font_sm);
                            draw_txt(
                                mem_dc,
                                RECT { left: row_rc.right - 200, top: ry, right: row_rc.right - 105, bottom: ry + row_h },
                                &item.date_str,
                                DT_RIGHT.0,
                                sub_col,
                            );
                            let sz = if item.is_dir { String::from("--") } else { format_size(item.size) };
                            draw_txt(
                                mem_dc,
                                RECT { left: row_rc.right - 100, top: ry, right: row_rc.right - 12, bottom: ry + row_h },
                                &sz,
                                DT_RIGHT.0,
                                sub_col,
                            );
                            hits.push(HitRect { rect: row_rc, action: FinderAction::SelectItem(idx) });
                        }
                    }
                }

                // Bottom Status Bar: Grid / List view toggles + item count
                SelectObject(mem_dc, font_sm);
                let grid_btn = RECT { left: 10, top: h - STATUS_H + 3, right: 44, bottom: h - 3 };
                let list_btn = RECT { left: 48, top: h - STATUS_H + 3, right: 82, bottom: h - 3 };
                for (r, lbl, vm) in [
                    (grid_btn, "Grid", ViewMode::Grid),
                    (list_btn, "List", ViewMode::List),
                ] {
                    let active = s.view_mode == vm;
                    gdiplus_util::fill_round_rect(
                        g,
                        r.left as f32,
                        r.top as f32,
                        34.0,
                        20.0,
                        4.0,
                        if active { 0xFF0A_84FF } else { 0xFFD8_DCE4 },
                    );
                    draw_txt(mem_dc, r, lbl, DT_CENTER.0, if active { 0x00FF_FFFF } else { 0x0030_3038 });
                    hits.push(HitRect { rect: r, action: FinderAction::SetView(vm) });
                }

                draw_txt(
                    mem_dc,
                    RECT { left: 96, top: h - STATUS_H, right: w - 96, bottom: h },
                    &format!("{} items", s.entries.len()),
                    DT_CENTER.0,
                    0x0058_5A64,
                );

                s.hits = hits;
                SelectObject(mem_dc, old_f);
            }

            gdiplus_util::delete_graphics(g);
            let _ = DeleteObject(font_bold);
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
