# Downloads the speech models into .\models (about 700 MB). Safe to re-run.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$models = Join-Path $root 'models'
$asrDir = Join-Path $models 'nemotron-streaming-en-0.6b-560ms'
$speakerDir = Join-Path $models 'speaker'
$asrName = 'sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25'
$base = 'https://github.com/k2-fsa/sherpa-onnx/releases/download'

New-Item -ItemType Directory -Force $models, $speakerDir | Out-Null

if (-not (Test-Path (Join-Path $asrDir 'encoder.int8.onnx'))) {
    Write-Host 'Downloading speech recognition model (~470 MB)...'
    $archive = Join-Path $models "$asrName.tar.bz2"
    Invoke-WebRequest "$base/asr-models/$asrName.tar.bz2" -OutFile $archive
    tar -xjf $archive -C $models
    if (Test-Path $asrDir) { Remove-Item -Recurse -Force $asrDir }
    Rename-Item (Join-Path $models $asrName) $asrDir
    Remove-Item $archive
} else {
    Write-Host 'Speech recognition model already present.'
}

$speaker = Join-Path $speakerDir 'nemo_en_titanet_small.onnx'
if (-not (Test-Path $speaker)) {
    Write-Host 'Downloading speaker model (~40 MB)...'
    Invoke-WebRequest "$base/speaker-recongition-models/nemo_en_titanet_small.onnx" -OutFile $speaker
} else {
    Write-Host 'Speaker model already present.'
}
Write-Host "Models ready in $models"
