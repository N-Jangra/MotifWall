# Starts whatever is not running yet, then opens the control page.
param([switch]$Background)
foreach ($app in @(@('motifd', $null), @('motifwall', 'web'))) {
    $name, $arg = $app
    if (-not (Get-Process $name -ErrorAction SilentlyContinue)) {
        $options = @{ FilePath = "$PSScriptRoot\$name.exe"; WindowStyle = 'Hidden' }
        if ($arg) { $options.ArgumentList = $arg }
        Start-Process @options
    }
}
if (-not $Background) {
    Start-Sleep 1
    Start-Process 'http://127.0.0.1:7878'
}
