# Emergency helper: relaunches Windows Explorer immediately if stopped.
if (-not (Get-Process -Name explorer -ErrorAction SilentlyContinue)) {
    Start-Process explorer.exe
}
