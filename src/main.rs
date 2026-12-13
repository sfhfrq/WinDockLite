#![windows_subsystem = "windows"]

mod audio;
mod desktop;
mod dock;
mod dwm_glass;
mod finder;
mod shell_mode;
mod sys_metrics;
mod topbar;
mod trash;
mod tray_host;

use windows::Win32::Foundation::HINSTANCE;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, TranslateMessage, MSG,
};

use shell_mode::ShellGuard;

fn main() -> windows::core::Result<()> {
    let replace_explorer = std::env::args().any(|a| a == "--replace-explorer");

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let result = run(replace_explorer);

    unsafe {
        CoUninitialize();
    }

    result
}

fn run(replace_explorer: bool) -> windows::core::Result<()> {
    let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();

    // RAII guard: hides native taskbar (or stops explorer.exe in --replace-explorer mode)
    // and guarantees restoration when WinDockLite exits. Never modifies Windows Services.
    let _shell_guard = ShellGuard::enter(replace_explorer);

    // Register custom lightweight Finder window class.
    finder::register_class(hinstance)?;

    // When explorer.exe is stopped, spawn our lightweight Desktop Canvas + 3rd-party Tray listener.
    let desktop_hwnd = if _shell_guard.is_explorer_replaced() {
        let _tray_hwnd = tray_host::start_if_explorer_absent(hinstance);
        desktop::create_desktop_canvas(hinstance).ok()
    } else {
        None
    };

    let topbar_hwnd = topbar::create(hinstance)?;
    let _dock_hwnd = dock::create(hinstance, topbar_hwnd, desktop_hwnd)?;

    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}
