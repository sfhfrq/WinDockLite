# Launches WinDockLite in full shell replacement mode (stops explorer.exe while running
# and automatically restores explorer.exe when WinDockLite exits).
# Does NOT modify Windows Services or Registry keys.

$exe = Join-Path $PSScriptRoot "..\target\release\WinDockLite.exe"
if (-not (Test-Path $exe)) {
    Write-Error "WinDockLite.exe not found at $exe. Run 'cargo build --release' first."
    exit 1
}

Start-Process -FilePath $exe -ArgumentList "--replace-explorer"
