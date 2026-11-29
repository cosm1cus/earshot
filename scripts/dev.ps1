# Runs the app in dev mode. Reloads PATH from the registry first, so tools
# installed after this shell was opened (Rust, Node) are found.
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
$env:Path = $cargoBin + ';' +
            [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' +
            [Environment]::GetEnvironmentVariable('Path', 'User')

$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) {
    Write-Error "cargo not found. Install Rust from https://rustup.rs and reopen the terminal."
    exit 1
}
Write-Host "Using $($cargo.Source)"

Set-Location (Join-Path $PSScriptRoot '..')
npm run tauri dev
