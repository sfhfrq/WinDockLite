use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CreateFontW, HFONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, GetClientRect,
    GetCursorPos, LoadCursorW, MoveWindow, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetWindowPos, SetWindowTextW, ShowWindow, TrackPopupMenu, CS_HREDRAW, CS_VREDRAW,
    CW_USEDEFAULT, HMENU, HWND_TOP, IDC_ARROW, LBN_DBLCLK, LBS_NOTIFY, LB_ADDSTRING,
    LB_GETCURSEL, LB_RESETCONTENT, MF_SEPARATOR, MF_STRING, SWP_SHOWWINDOW, SW_HIDE, SW_SHOW,
    TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WM_CLOSE, WM_COMMAND, WM_CONTEXTMENU, WM_CREATE,
    WM_DESTROY, WM_SETFONT, WM_SIZE, WINDOW_STYLE, WNDCLASSEXW, WS_BORDER, WS_CHILD,
    WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

use crate::dwm_glass;
use crate::trash;

const ID_BTN_UP: usize = 201;
const ID_BTN_REFRESH: usize = 202;
const ID_BTN_NEW_FOLDER: usize = 203;
const ID_PATH_EDIT: usize = 204;
const ID_SIDEBAR: usize = 205;
const ID_FILE_LIST: usize = 206;

const CTX_OPEN: u32 = 1;
const CTX_OPEN_TERM: u32 = 2;
const CTX_COPY: u32 = 3;
const CTX_CUT: u32 = 4;
const CTX_PASTE: u32 = 5;
const CTX_TRASH: u32 = 6;
const CTX_DELETE_PERM: u32 = 7;

#[derive(Clone)]
struct EntryItem {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

#[derive(Clone)]
enum ClipboardOp {
    Copy(PathBuf),
    Cut(PathBuf),
}

struct FinderState {
    hwnd: Option<HWND>,
    path_edit: Option<HWND>,
    sidebar: Option<HWND>,
    list_box: Option<HWND>,
    current_dir: PathBuf,
    entries: Vec<EntryItem>,
    sidebar_paths: Vec<(String, PathBuf)>,
    clipboard: Option<ClipboardOp>,
}

// All HWND handles in FinderState are accessed exclusively on the Win32 UI thread.
unsafe impl Send for FinderState {}

static STATE: OnceLock<Mutex<FinderState>> = OnceLock::new();

fn build_sidebar_paths() -> Vec<(String, PathBuf)> {
    let mut items = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        items.push((String::from("Home"), home.clone()));
        for sub in ["Desktop", "Documents", "Downloads", "Pictures"] {
            let p = home.join(sub);
            if p.exists() {
                items.push((String::from(sub), p));
            }
        }
    }
    for drive in ["C:\\", "D:\\", "E:\\"] {
        let p = PathBuf::from(drive);
        if p.exists() {
            items.push((format!("Drive {}", &drive[..2]), p));
        }
    }
    items
}

fn state() -> &'static Mutex<FinderState> {
    STATE.get_or_init(|| {
        let sidebar_paths = build_sidebar_paths();
        let initial_dir = sidebar_paths
            .first()
            .map(|(_, p)| p.clone())
            .unwrap_or_else(|| PathBuf::from("C:\\"));
        Mutex::new(FinderState {
            hwnd: None,
            path_edit: None,
            sidebar: None,
            list_box: None,
            current_dir: initial_dir,
            entries: Vec::new(),
            sidebar_paths,
            clipboard: None,
        })
    })
}

pub fn register_class(hinstance: HINSTANCE) -> windows::core::Result<()> {
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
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
            s.current_dir = dir;
        }
    }
    open_or_focus();
}

pub fn open_or_focus() {
    let existing = state().lock().ok().and_then(|s| s.hwnd);
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        refresh_listing();
        return;
    }

    unsafe {
        let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        if let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            w!("WinDockLiteFinderClass"),
            w!("Finder — WinDockLite"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            880,
            540,
            None,
            None,
            hinstance,
            None,
        ) {
            dwm_glass::apply_glass(hwnd, true, 245);
            if let Ok(mut s) = state().lock() {
                s.hwnd = Some(hwnd);
            }
            let _ = SetWindowPos(hwnd, HWND_TOP, 140, 80, 880, 540, SWP_SHOWWINDOW);
            populate_sidebar();
            refresh_listing();
        }
    }
}

fn populate_sidebar() {
    let (sb, items) = match state().lock() {
        Ok(s) => (s.sidebar, s.sidebar_paths.clone()),
        Err(_) => return,
    };
    let Some(sb) = sb else { return };
    unsafe {
        SendMessageW(sb, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
        for (name, _) in &items {
            let wide = HSTRING::from(name.as_str());
            SendMessageW(sb, LB_ADDSTRING, WPARAM(0), LPARAM(wide.as_ptr() as isize));
        }
    }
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

fn refresh_listing() {
    let (dir, list_box, path_edit) = match state().lock() {
        Ok(s) => (s.current_dir.clone(), s.list_box, s.path_edit),
        Err(_) => return,
    };

    if let Some(edit) = path_edit {
        let text = HSTRING::from(dir.to_string_lossy().as_ref());
        unsafe {
            let _ = SetWindowTextW(edit, &text);
        }
    }

    let mut dirs = Vec::new();
    let mut files = Vec::new();

    if let Ok(read_dir) = fs::read_dir(&dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let is_dir = path.is_dir();
            let item = EntryItem { name, path, is_dir };
            if is_dir {
                dirs.push(item);
            } else {
                files.push(item);
            }
        }
    }

    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    dirs.extend(files);

    if let Some(lb) = list_box {
        unsafe {
            SendMessageW(lb, LB_RESETCONTENT, WPARAM(0), LPARAM(0));
            for item in &dirs {
                let label = if item.is_dir {
                    format!("[DIR]   {}", item.name)
                } else {
                    let size = fs::metadata(&item.path).map(|m| m.len()).unwrap_or(0);
                    format!("        {}   ({})", item.name, format_size(size))
                };
                let wide = HSTRING::from(label.as_str());
                SendMessageW(lb, LB_ADDSTRING, WPARAM(0), LPARAM(wide.as_ptr() as isize));
            }
        }
    }

    if let Ok(mut s) = state().lock() {
        s.entries = dirs;
    }
}

fn navigate_up() {
    let parent = state()
        .lock()
        .ok()
        .and_then(|s| s.current_dir.parent().map(Path::to_path_buf));
    if let Some(p) = parent {
        if let Ok(mut s) = state().lock() {
            s.current_dir = p;
        }
        refresh_listing();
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
    refresh_listing();
}

fn selected_entry() -> Option<EntryItem> {
    let (lb, entries) = state().lock().ok().map(|s| (s.list_box, s.entries.clone()))?;
    let lb = lb?;
    let idx = unsafe { SendMessageW(lb, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0 };
    if idx < 0 || (idx as usize) >= entries.len() {
        None
    } else {
        Some(entries[idx as usize].clone())
    }
}

fn activate_selected() {
    let Some(item) = selected_entry() else { return };
    if item.is_dir {
        if let Ok(mut s) = state().lock() {
            s.current_dir = item.path;
        }
        refresh_listing();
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
    refresh_listing();
}

unsafe fn show_custom_context_menu(hwnd: HWND) {
    let has_sel = selected_entry().is_some();
    let has_clip = state().lock().ok().and_then(|s| s.clipboard.clone()).is_some();

    let Ok(menu) = CreatePopupMenu() else { return };
    if has_sel {
        let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN as usize, w!("Open"));
    }
    let _ = AppendMenuW(menu, MF_STRING, CTX_OPEN_TERM as usize, w!("Open Folder in Terminal"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    if has_sel {
        let _ = AppendMenuW(menu, MF_STRING, CTX_COPY as usize, w!("Copy"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_CUT as usize, w!("Cut"));
    }
    if has_clip {
        let _ = AppendMenuW(menu, MF_STRING, CTX_PASTE as usize, w!("Paste Here"));
    }
    if has_sel {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CTX_TRASH as usize, w!("Move to Trash"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_DELETE_PERM as usize, w!("Delete Permanently"));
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
        CTX_OPEN => activate_selected(),
        CTX_OPEN_TERM => {
            if let Ok(s) = state().lock() {
                let dir_w = HSTRING::from(s.current_dir.to_string_lossy().as_ref());
                ShellExecuteW(None, w!("open"), w!("wt.exe"), None, &dir_w, SW_SHOW);
            }
        }
        CTX_COPY => {
            if let Some(item) = selected_entry() {
                if let Ok(mut s) = state().lock() {
                    s.clipboard = Some(ClipboardOp::Copy(item.path));
                }
            }
        }
        CTX_CUT => {
            if let Some(item) = selected_entry() {
                if let Ok(mut s) = state().lock() {
                    s.clipboard = Some(ClipboardOp::Cut(item.path));
                }
            }
        }
        CTX_PASTE => perform_paste(),
        CTX_TRASH => {
            if let Some(item) = selected_entry() {
                let _ = trash::move_to_trash(&item.path);
                refresh_listing();
            }
        }
        CTX_DELETE_PERM => {
            if let Some(item) = selected_entry() {
                if item.is_dir {
                    let _ = fs::remove_dir_all(&item.path);
                } else {
                    let _ = fs::remove_file(&item.path);
                }
                refresh_listing();
            }
        }
        _ => {}
    }
}

unsafe extern "system" fn finder_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            let hinstance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let font: HFONT = CreateFontW(16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 5, 0, w!("Segoe UI"));

            let btn_up = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("Up"),
                WS_CHILD | WS_VISIBLE,
                10,
                10,
                54,
                28,
                hwnd,
                HMENU(ID_BTN_UP as *mut _),
                hinstance,
                None,
            )
            .ok();

            let btn_refresh = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("Refresh"),
                WS_CHILD | WS_VISIBLE,
                70,
                10,
                70,
                28,
                hwnd,
                HMENU(ID_BTN_REFRESH as *mut _),
                hinstance,
                None,
            )
            .ok();

            let btn_new = CreateWindowExW(
                Default::default(),
                w!("BUTTON"),
                w!("+ Folder"),
                WS_CHILD | WS_VISIBLE,
                146,
                10,
                76,
                28,
                hwnd,
                HMENU(ID_BTN_NEW_FOLDER as *mut _),
                hinstance,
                None,
            )
            .ok();

            let path_edit = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER,
                228,
                10,
                620,
                28,
                hwnd,
                HMENU(ID_PATH_EDIT as *mut _),
                hinstance,
                None,
            )
            .ok();

            let sidebar = CreateWindowExW(
                Default::default(),
                w!("LISTBOX"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WINDOW_STYLE(LBS_NOTIFY as u32),
                10,
                46,
                156,
                440,
                hwnd,
                HMENU(ID_SIDEBAR as *mut _),
                hinstance,
                None,
            )
            .ok();

            let list_box = CreateWindowExW(
                Default::default(),
                w!("LISTBOX"),
                w!(""),
                WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
                174,
                46,
                674,
                440,
                hwnd,
                HMENU(ID_FILE_LIST as *mut _),
                hinstance,
                None,
            )
            .ok();

            for ctrl in [btn_up, btn_refresh, btn_new, path_edit, sidebar, list_box]
                .into_iter()
                .flatten()
            {
                SendMessageW(ctrl, WM_SETFONT, WPARAM(font.0 as usize), LPARAM(1));
            }

            if let Ok(mut s) = state().lock() {
                s.path_edit = path_edit;
                s.sidebar = sidebar;
                s.list_box = list_box;
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let w = (rc.right - rc.left).max(320);
            let h = (rc.bottom - rc.top).max(200);

            if let Ok(s) = state().lock() {
                if let Some(edit) = s.path_edit {
                    let _ = MoveWindow(edit, 228, 10, (w - 238).max(100), 28, true);
                }
                if let Some(sb) = s.sidebar {
                    let _ = MoveWindow(sb, 10, 46, 156, (h - 56).max(80), true);
                }
                if let Some(lb) = s.list_box {
                    let _ = MoveWindow(lb, 174, 46, (w - 184).max(120), (h - 56).max(80), true);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
            match id {
                ID_BTN_UP => navigate_up(),
                ID_BTN_REFRESH => refresh_listing(),
                ID_BTN_NEW_FOLDER => create_new_folder(),
                ID_SIDEBAR if code == 1 /* LBN_SELCHANGE */ => {
                    let target = state().lock().ok().and_then(|s| {
                        let sb = s.sidebar?;
                        let idx = SendMessageW(sb, LB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
                        s.sidebar_paths.get(idx as usize).map(|(_, p)| p.clone())
                    });
                    if let Some(p) = target {
                        if let Ok(mut s) = state().lock() {
                            s.current_dir = p;
                        }
                        refresh_listing();
                    }
                }
                ID_FILE_LIST if code == LBN_DBLCLK => activate_selected(),
                _ => {}
            }
            LRESULT(0)
        }
        WM_CONTEXTMENU => {
            show_custom_context_menu(hwnd);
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
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
