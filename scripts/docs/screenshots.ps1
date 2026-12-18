# Renders the README images from the demo UI with headless Edge.
# Start the dev server first (npm run dev), then: scripts\docs\screenshots.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$out = Join-Path $root 'docs\images'
New-Item -ItemType Directory -Force $out | Out-Null
$edge = 'C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe'
$base = 'http://localhost:1420'

$shots = @(
    @{ name = 'hero.png';        url = '/docs/showcase/hero.html';          size = '1720,940'; wait = 20000 },
    @{ name = 'overlay.png';     url = '/index.html?autostart';             size = '1028,250'; wait = 16000 },
    @{ name = 'assistant.png';   url = '/assistant.html?demo-answer';       size = '560,290';  wait = 8000 },
    @{ name = 'settings-ai.png'; url = '/settings.html';                    size = '900,820';  wait = 3000 },
    @{ name = 'scenarios.png';   url = '/settings.html?tab=scenarios';      size = '900,640';  wait = 3000 },
    @{ name = 'general.png';     url = '/settings.html?tab=general';        size = '900,640';  wait = 3000 }
)
$profile = Join-Path $env:TEMP 'lc-shots-profile'
foreach ($s in $shots) {
    $file = Join-Path $out $s.name
    & $edge --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=2 `
        --user-data-dir=$profile --window-size=$($s.size) --virtual-time-budget=$($s.wait) `
        --screenshot=$file "$base$($s.url)" 2>$null | Out-Null
    Write-Host "$($s.name): $((Get-Item $file).Length) bytes"
}
