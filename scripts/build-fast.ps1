# Quick optimized build for testing (no LTO, incremental): src-tauri\target\fast\live-captions.exe
# Rebuilds in seconds after the first run. The installer still uses build-windows.ps1 (full LTO).
#   scripts\build-fast.ps1          build
#   scripts\build-fast.ps1 -Run     build and start it with the repo's models
param([switch]$Run)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:Path = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' + $env:Path
if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '4' }  # leave CPU for other work

npm run build
if ($LASTEXITCODE) { throw 'frontend build failed' }
Push-Location src-tauri
# custom-protocol embeds the built frontend instead of loading the dev server.
cargo build --profile fast --features tauri/custom-protocol
$code = $LASTEXITCODE
Pop-Location
if ($code) { throw 'cargo build failed' }

$exe = Join-Path $root 'src-tauri\target\fast\live-captions.exe'
Write-Host "Built: $exe"
if ($Run) {
    $env:LIVE_CAPTIONS_MODEL_DIR = Join-Path $root 'models'
    Get-Process live-captions -ErrorAction SilentlyContinue | Stop-Process -Force
    Start-Process $exe
}
