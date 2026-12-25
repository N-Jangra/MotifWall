# Removes the program and its shortcuts. Settings and the cache are kept.
Get-Process motifd, motifwall -ErrorAction SilentlyContinue | Stop-Process
foreach ($folder in 'Programs', 'Startup') {
    Remove-Item "$([Environment]::GetFolderPath($folder))\MotifWall.lnk" -ErrorAction SilentlyContinue
}
Set-Location $env:TEMP
Remove-Item "$env:LOCALAPPDATA\Programs\MotifWall" -Recurse -Force
