# Installs or updates the native Ortu on Windows (x86_64) for the current user.
#   irm https://raw.githubusercontent.com/rafaelameijeiras/ortu/main/install.ps1 | iex
# Run it again to update. The binary comes from the rolling "native" release.
$ErrorActionPreference = 'Stop'
# The progress bar makes Invoke-WebRequest many times slower.
$ProgressPreference = 'SilentlyContinue'

$repo = 'rafaelameijeiras/ortu'
$asset = 'ortu-native-windows-x86_64.exe'
$url = if ($env:ORTU_URL) { $env:ORTU_URL } else { "https://github.com/$repo/releases/download/native/$asset" }
$dir = if ($env:ORTU_INSTALL_DIR) { $env:ORTU_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\Ortu' }
$exe = Join-Path $dir 'ortu.exe'

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'Ortu: this installer supports 64-bit Windows only.'
}

New-Item -ItemType Directory -Force $dir | Out-Null
$tmp = Join-Path $dir 'ortu.exe.download'
Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $tmp

# A running copy cannot be replaced: stop it, swap the file, start it again.
$running = Get-Process -Name ortu -ErrorAction SilentlyContinue |
    Where-Object { $_.Path -eq $exe }
if ($running) { $running | Stop-Process -Force; Start-Sleep -Milliseconds 500 }
Move-Item -Force $tmp $exe

# Start menu entry (opens the main window) and start at login (no window).
$shell = New-Object -ComObject WScript.Shell
function New-OrtuShortcut($path, $arguments) {
    $link = $shell.CreateShortcut($path)
    $link.TargetPath = $exe
    $link.Arguments = $arguments
    $link.WorkingDirectory = $dir
    $link.Save()
}
$programs = Join-Path ([Environment]::GetFolderPath('Programs')) 'Ortu.lnk'
$startup = Join-Path ([Environment]::GetFolderPath('Startup')) 'Ortu.lnk'
New-OrtuShortcut $programs '--main'
if (-not $env:ORTU_NO_AUTOSTART) { New-OrtuShortcut $startup '--hidden' }

Write-Host "Installed $exe"
if ($running -or $env:ORTU_START) {
    Start-Process -FilePath $exe -ArgumentList '--hidden'
    Write-Host 'Ortu is running in the tray.'
} else {
    Write-Host "Start it from the Start menu, or run: & '$exe' --hidden"
}
