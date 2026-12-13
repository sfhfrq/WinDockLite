# WinDockLite

An ultra-lightweight, macOS-inspired glass desktop shell replacement for Windows built in **pure Rust + Win32 API** (`windows-rs`).

Designed to replace `explorer.exe` and its companion shell hosts with a cohesive, native, *event-driven* desktop shell — **without Electron, WebView2, .NET, or heavy 60 FPS Direct3D shader loops**, and **without touching or re-enabling any Windows Services**.

## Architecture

```mermaid
flowchart TB
    Main["main.rs (Win32 Event Loop + DPI + COM)"]
    Guard["shell_mode.rs (RAII ShellGuard: Safe Taskbar Hide / Explorer Replacement)"]
    Glass["dwm_glass.rs (Native Windows DWM Acrylic Glass + Rounded Corners)"]
    Desktop["desktop.rs (Lightweight Desktop Canvas + Custom Context Menu)"]
    TopBar["topbar.rs (macOS Glass Top Bar + Control Center + System Menu)"]
    Dock["dock.rs (macOS Glass Dock + Window Icons + Trash)"]
    Finder["finder.rs (Minimalist File Manager + Custom Right-Click Menu)"]
    Tray["tray_host.rs (Shell_TrayWnd WM_COPYDATA 3rd-Party Tray Listener)"]
    Metrics["sys_metrics.rs (CPU, RAM, Battery, Network, Clock)"]
    Audio["audio.rs (Windows Core Audio Volume & Mute)"]
    Trash["trash.rs (Recycle Bin Query, Move-to-Trash, Empty Trash)"]

    Main --> Guard
    Main --> Desktop
    Main --> TopBar
    Main --> Dock
    Main --> Tray
    TopBar --> Glass
    TopBar --> Metrics
    TopBar --> Audio
    TopBar --> Tray
    TopBar --> Finder
    Dock --> Glass
    Dock --> Finder
    Dock --> Trash
    Finder --> Trash
    Desktop --> Finder
    Desktop --> Trash
```

## Features

- **Native DWM Glass UI (`dwm_glass.rs`)**: Uses Windows DWM Acrylic translucency + rounded corners (`DWMWA_WINDOW_CORNER_PREFERENCE`) with zero continuous GPU render loop.
- **macOS Top Menu Bar & Control Center (`topbar.rs`)**:
  - `WinDockLite` system menu (Finder, Terminal, Task Manager, Empty Trash, Stop/Restore `explorer.exe`, Exit)
  - Active foreground window title
  - Live **Network/Wi-Fi**, **Master Volume** (left-click to mute, scroll wheel to adjust ±5%), **Battery % / Charging**, **CPU %**, **RAM (MB)**, and **Clock**
  - Minimalist **3rd-party System Tray** listener (`tray_host.rs`) when `explorer.exe` is replaced
- **macOS Glass Bottom Dock + Trash (`dock.rs`, `trash.rs`)**:
  - Pinned launchers (`Finder`, `Term`, `Notes`)
  - Live running top-level windows with extracted native window icons (`WM_GETICON`) and active dot indicator
  - Right-click any running window tile to close it
  - Built-in **Trash** button at the far right with live Recycle Bin item count and one-click `Empty Trash`
- **Lightweight Finder (`finder.rs`)**:
  - Pure `std::fs` directory browser with sidebar shortcuts (`Home`, `Desktop`, `Documents`, `Downloads`, Drives)
  - Custom fast right-click context menu (`Open`, `Open Folder in Terminal`, `Copy`, `Cut`, `Paste Here`, `Move to Trash`, `Delete Permanently`) — zero third-party Explorer shell extension lag
- **Lightweight Desktop Canvas (`desktop.rs`)**:
  - Clean midnight-gradient desktop backdrop with custom right-click menu when running in `--replace-explorer` mode
- **Safe Restoration Guarantee (`shell_mode.rs`)**:
  - Uses Rust RAII (`Drop`) so exiting `WinDockLite` automatically restores the Windows taskbar or relaunches `explorer.exe`
  - **Zero Windows Services or Registry keys are modified**

## Build & Run

### Prerequisites
- Windows 10 / 11
- Rust (`rustup`) with either `x86_64-pc-windows-gnu` (lightweight, zero Visual Studio required) or `x86_64-pc-windows-msvc`

```powershell
cargo build --release
```

### Usage Modes

1. **Safe Side-by-Side Mode (hides native taskbar, keeps `explorer.exe` intact):**
   ```powershell
   .\target\release\WinDockLite.exe
   ```
2. **Full Lite Shell Mode (stops `explorer.exe` for maximum RAM savings, restores it on exit):**
   ```powershell
   .\target\release\WinDockLite.exe --replace-explorer
   # or:
   .\scripts\run-lite-mode.ps1
   ```
3. **Emergency Explorer Restore:**
   ```powershell
   .\scripts\restore-explorer.ps1
   ```

## License

[MIT](LICENSE)
