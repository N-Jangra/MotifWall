# Builds dist\motifwall-windows.zip. Needs Rust (https://rustup.rs) and the
# Visual Studio C++ build tools.
$ErrorActionPreference = 'Stop'
Set-Location "$PSScriptRoot\..\.."
cargo build --release -p motifd -p motifwall-cli
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$out = 'dist\motifwall-windows'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item target\release\motifd.exe, target\release\motifwall.exe $out
Copy-Item packaging\windows\install.ps1, packaging\windows\start.ps1, packaging\windows\uninstall.ps1 $out
Compress-Archive -Force "$out\*" dist\motifwall-windows.zip
Write-Host 'Built dist\motifwall-windows.zip'
