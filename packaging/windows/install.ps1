# Installs for the current user, adds a Start menu entry and starts at sign-in.
$ErrorActionPreference = 'Stop'
foreach ($tool in 'ffmpeg', 'mpv') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        Write-Warning "$tool was not found. Install it and add it to PATH."
    }
}
$dir = "$env:LOCALAPPDATA\Programs\MotifWall"
New-Item -ItemType Directory -Force $dir | Out-Null
Get-Process motifd, motifwall -ErrorAction SilentlyContinue | Stop-Process
Copy-Item "$PSScriptRoot\*.exe", "$PSScriptRoot\start.ps1", "$PSScriptRoot\uninstall.ps1" $dir -Force

$shell = New-Object -ComObject WScript.Shell
function Shortcut($folder, $extra) {
    $link = $shell.CreateShortcut("$([Environment]::GetFolderPath($folder))\MotifWall.lnk")
    $link.TargetPath = 'powershell.exe'
    $link.Arguments = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$dir\start.ps1`" $extra"
    $link.IconLocation = "$dir\motifwall.exe"
    $link.Save()
}
Shortcut 'Programs' ''
Shortcut 'Startup' '-Background'
& "$dir\start.ps1"
