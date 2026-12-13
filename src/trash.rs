use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHFileOperationW, SHQueryRecycleBinW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_SILENT, FO_DELETE, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND,
    SHFILEOPSTRUCTW, SHQUERYRBINFO,
};

#[derive(Debug, Clone, Copy, Default)]
pub struct TrashInfo {
    pub item_count: i64,
    pub total_bytes: i64,
}

/// Queries the Windows Recycle Bin item count and size using lightweight Shell API.
pub fn query_trash() -> TrashInfo {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() {
        TrashInfo {
            item_count: info.i64NumItems,
            total_bytes: info.i64Size,
        }
    } else {
        TrashInfo::default()
    }
}

/// Empties the Recycle Bin silently without opening Explorer UI.
pub fn empty_trash(owner: Option<HWND>) -> bool {
    unsafe {
        SHEmptyRecycleBinW(
            owner.unwrap_or_default(),
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        )
        .is_ok()
    }
}

/// Moves a file or directory to the Windows Recycle Bin (undoable).
pub fn move_to_trash(path: &Path) -> bool {
    // SHFileOperationW requires a double-null-terminated UTF-16 string.
    let mut wide: Vec<u16> = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .collect();
    wide.push(0);
    wide.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR::from_raw(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT).0 as u16,
        ..Default::default()
    };

    unsafe { SHFileOperationW(&mut op) == 0 }
}
