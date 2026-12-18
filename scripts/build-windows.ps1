# Builds the Windows installer: dist\Live Captions_<version>_x64-setup.exe
# Needs: Rust (rustup), Node.js 20+, Visual Studio Build Tools (C++), WebView2 (built into Windows 11).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Pick up tools installed after this shell was opened.
$env:Path = (Join-Path $env:USERPROFILE '.cargo\bin') + ';' +
            [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
            [Environment]::GetEnvironmentVariable('Path', 'User')
foreach ($tool in 'cargo', 'npm') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "$tool not found. Install Rust (https://rustup.rs) and Node.js (https://nodejs.org)."
    }
}

& (Join-Path $PSScriptRoot 'download-models.ps1')

if (-not $env:CARGO_BUILD_JOBS) { $env:CARGO_BUILD_JOBS = '4' }  # leave CPU for other work
# Installs only what changed (npm ci would wipe and reinstall node_modules every time).
npm install --prefer-offline --no-audit --no-fund
if ($LASTEXITCODE) { throw 'npm install failed' }
npm run tauri build -- --bundles nsis
if ($LASTEXITCODE) { throw 'tauri build failed' }

$installer = Get-ChildItem 'src-tauri\target\release\bundle\nsis\*-setup.exe' | Sort-Object LastWriteTime | Select-Object -Last 1
New-Item -ItemType Directory -Force 'dist-installers' | Out-Null
Copy-Item $installer.FullName 'dist-installers\' -Force
Write-Host ''
Write-Host "Installer: $(Join-Path (Join-Path $root 'dist-installers') $installer.Name)"
