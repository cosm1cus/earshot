#!/usr/bin/env bash
# Downloads the speech models into ./models (about 700 MB). Safe to re-run.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
models="$root/models"
asr_dir="$models/nemotron-streaming-en-0.6b-560ms"
speaker_dir="$models/speaker"
asr_name="sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25"
base="https://github.com/k2-fsa/sherpa-onnx/releases/download"

mkdir -p "$models" "$speaker_dir"

if [ ! -f "$asr_dir/encoder.int8.onnx" ]; then
  echo "Downloading speech recognition model (~470 MB)..."
  curl -fL --progress-bar "$base/asr-models/$asr_name.tar.bz2" | tar -xjf - -C "$models"
  rm -rf "$asr_dir"
  mv "$models/$asr_name" "$asr_dir"
else
  echo "Speech recognition model already present."
fi

if [ ! -f "$speaker_dir/nemo_en_titanet_small.onnx" ]; then
  echo "Downloading speaker model (~40 MB)..."
  curl -fL --progress-bar -o "$speaker_dir/nemo_en_titanet_small.onnx" \
    "$base/speaker-recongition-models/nemo_en_titanet_small.onnx"
else
  echo "Speaker model already present."
fi
echo "Models ready in $models"
