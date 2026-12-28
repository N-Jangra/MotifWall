# Starts the wallpaper engine if it is not running. There is no settings window
# on Windows; use motifwall.exe in a terminal.
if (-not (Get-Process motifd -ErrorAction SilentlyContinue)) {
    Start-Process -FilePath "$PSScriptRoot\motifd.exe" -WindowStyle Hidden
}
