# Builds the NSIS installer and the portable executable into ./release.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Get-Content package.json -Raw | ConvertFrom-Json).version
npx tauri build
if ($LASTEXITCODE -ne 0) { throw "tauri build failed ($LASTEXITCODE)" }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'src-tauri/target' }
$exe = Join-Path $target 'release/airsafe.exe'
$setup = Get-ChildItem (Join-Path $target 'release/bundle/nsis') -Filter '*-setup.exe' |
  Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not (Test-Path $exe) -or -not $setup) { throw 'build outputs not found' }

$out = Join-Path $root 'release'
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item $setup.FullName (Join-Path $out "AirSafe-$version-Setup.exe") -Force
# The portable build is the same binary: a file name containing "portable" moves the WebView data next to it.
Copy-Item $exe (Join-Path $out "AirSafe-$version-Portable.exe") -Force

Get-ChildItem $out -Filter '*.exe' | ForEach-Object {
  '{0,-32} {1,8:N1} MiB  {2}' -f $_.Name, ($_.Length / 1MB), (Get-FileHash -Algorithm SHA256 $_.FullName).Hash.Substring(0, 16)
}
