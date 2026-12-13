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

- **Smart Auto-Hide Top Bar & Dock (`topbar.rs`, `dock.rs`)**: Automatically hides when working in application windows and reveals smoothly when your cursor touches the top or bottom screen edges; stays visible on Desktop and Launchpad.
- **Authentic macOS Icon Pack (`icon_pack.rs`, `assets/icons/`)**: Uses bundled macOS PNG icons across Dock and Launchpad (Finder, Launchpad, Terminal, Safari/Browsers, Messages/Chat, Notes, Settings, Music, Photos, Trash, etc.) with native `HICON` fallback.
- **Stable Dock Order + Hover Zoom (`dock.rs`)**: Running app icons stay fixed in insertion order when switching apps (never jumping around), with hover magnification, floating tooltips, active-app dot indicators, and Trash.
- **Windows Settings & Control Panel Access (`shell_mode.rs`, `dock.rs`, `topbar.rs`)**:
  - Dedicated macOS **Settings** icon on the Dock + Top Bar System Menu (`Windows Settings` via `ms-settings:` works without `explorer.exe`; right-click Settings or open Top Bar menu for `Control Panel (Full)` with auto taskbar suppression, plus zero-Explorer `.cpl` applets like `appwiz.cpl`, `mmsys.cpl`, `ncpa.cpl`, `powercfg.cpl`, `sysdm.cpl`, `timedate.cpl`).
- **Interactive Top Bar Control Center Flyouts (`flyouts.rs`)**: Click **Audio** (draggable Volume slider + Mute + `mmsys.cpl`), **Wi-Fi** (connection status + `ms-settings:network-wifi` + `ncpa.cpl`), or **Battery** (charge level, remaining time, 1-click Power Saver / Balanced / High Performance switcher + `powercfg.cpl`).
- **Modern macOS Finder (`finder.rs`)**: Custom GDI+ borderless window with built-in traffic lights, Back/Forward, breadcrumb path, Favorites & Locations sidebar, Grid (large sky-blue folder icons + dates) & List view toggle, click-to-search filter, and custom right-click context menu.
- **Fullscreen macOS Launchpad (`launchpad.rs`)**: 7×5 frosted glass app grid with `<` / `>` page navigation arrows, click-to-activate Search bar, and instant app launching.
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
