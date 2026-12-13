use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_HIDE, SW_SHOW};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// RAII shell guard that either hides the native Windows taskbar or temporarily
/// stops `explorer.exe` (when `--replace-explorer` is used), and ALWAYS restores
/// Windows to its previous state on drop. Never touches Windows Services or Registry.
pub struct ShellGuard {
    tray_hwnd: Option<HWND>,
    secondary_hwnd: Option<HWND>,
    stopped_explorer: bool,
    active: bool,
}

impl ShellGuard {
    pub fn enter(replace_explorer: bool) -> Self {
        let mut guard = Self {
            tray_hwnd: None,
            secondary_hwnd: None,
            stopped_explorer: false,
            active: true,
        };

        if replace_explorer {
            let _ = stop_explorer_process();
            guard.stopped_explorer = !is_explorer_shell_running();
            if guard.stopped_explorer {
                return guard;
            }
        }

        // Safe side-by-side mode: hide native taskbar windows without killing explorer.exe.
        unsafe {
            guard.tray_hwnd = FindWindowW(w!("Shell_TrayWnd"), None).ok();
            guard.secondary_hwnd = FindWindowW(w!("Shell_SecondaryTrayWnd"), None).ok();

            if let Some(hwnd) = guard.tray_hwnd {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            if let Some(hwnd) = guard.secondary_hwnd {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }

        guard
    }

    pub fn is_explorer_replaced(&self) -> bool {
        self.stopped_explorer
    }

    /// Restores the Windows taskbar or relaunches `explorer.exe`.
    pub fn restore(&mut self) {
        if !self.active {
            return;
        }
        if self.stopped_explorer {
            start_explorer_process();
        } else {
            unsafe {
                if let Some(hwnd) = self.tray_hwnd {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                if let Some(hwnd) = self.secondary_hwnd {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
            }
        }
        self.active = false;
    }
}

impl Drop for ShellGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Checks if `Shell_TrayWnd` currently exists (indicator that `explorer.exe` shell is active).
pub fn is_explorer_shell_running() -> bool {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), None).is_ok() }
}

/// Stops `explorer.exe` cleanly for maximum RAM savings.
pub fn stop_explorer_process() -> bool {
    Command::new("taskkill")
        .args(["/F", "/IM", "explorer.exe"])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Relaunches `explorer.exe` without spawning a visible console window.
pub fn start_explorer_process() {
    let _ = Command::new("explorer.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

/// Hides the native Windows taskbar (`Shell_TrayWnd`) if Windows spawned `explorer.exe`
/// (for instance after opening full classic Control Panel).
pub fn hide_native_taskbar_if_present() {
    unsafe {
        if let Ok(hwnd) = FindWindowW(w!("Shell_TrayWnd"), None) {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        if let Ok(hwnd) = FindWindowW(w!("Shell_SecondaryTrayWnd"), None) {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Opens Windows 11 Settings (`ms-settings:...`) reliably even when `explorer.exe`
/// was stopped, and automatically keeps the native Windows taskbar hidden.
pub fn open_windows_settings_page(uri: &str) {
    let _ = Command::new("explorer.exe")
        .arg(uri)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    std::thread::spawn(|| {
        for _ in 0..10 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            hide_native_taskbar_if_present();
        }
    });
}

pub fn open_windows_settings() {
    open_windows_settings_page("ms-settings:");
}

/// Opens a classic Control Panel `.cpl` applet directly via `rundll32.exe` WITHOUT starting `explorer.exe`.
pub fn open_cpl_applet(cpl: &str) {
    let _ = Command::new("rundll32.exe")
        .args(["shell32.dll,Control_RunDLL", cpl])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}

/// Opens the full classic Control Panel window (`control.exe`) and automatically keeps
/// the Windows taskbar hidden so it never overlaps WinDockLite's Dock.
pub fn open_control_panel_full() {
    let _ = Command::new("control.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
    std::thread::spawn(|| {
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            hide_native_taskbar_if_present();
        }
    });
}
