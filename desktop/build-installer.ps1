# Builds the one-click Windows installer: dist\AVPN-Setup.exe
# Needs Rust (windows-gnu), MinGW-w64 and Node.js.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
# Keep the builder's folder names out of the program.
$h = $env:USERPROFILE
$env:RUSTFLAGS = "--remap-path-prefix=$PSScriptRoot=avpn --remap-path-prefix=$h=~"
$env:CFLAGS = "-ffile-prefix-map=$($h -replace '\\','/')=~ -ffile-prefix-map=$h=~"
npx --yes "@tauri-apps/cli@2" build
if ($LASTEXITCODE) { exit $LASTEXITCODE }
$out = New-Item -ItemType Directory -Force (Join-Path $PSScriptRoot '..\dist')
Copy-Item 'target\release\bundle\nsis\AVPN_*_x64-setup.exe' (Join-Path $out 'AVPN-Setup.exe')
Get-FileHash (Join-Path $out 'AVPN-Setup.exe') | Format-List
