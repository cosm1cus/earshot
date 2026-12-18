"""Quick Ukrainian ASR check on Google FLEURS (uk_ua dev): WER and speed of an
offline sherpa-onnx transducer (Parakeet TDT 0.6B v3).

  testdata/venv-gpu/Scripts/python.exe scripts/eval/uk_bench.py --limit 60
"""

from __future__ import annotations

import argparse
import re
import sys
import subprocess
import time
from pathlib import Path

import numpy as np
import sherpa_onnx

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "testdata" / "uk"
MODEL = ROOT / "testdata" / "models_alt" / "sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8"
sys.path.insert(0, str(Path(__file__).parent))
from run import wer  # noqa: E402


def norm(text: str) -> list[str]:
    t = text.lower().replace("’", "'").replace("ʼ", "'")
    t = re.sub(r"[^\w' ]+", " ", t)
    return t.split()


def read(path: Path) -> tuple[np.ndarray, int]:
    """FLEURS WAVs are float32; decode any format to 16 kHz mono with ffmpeg."""
    out = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", str(path), "-f", "f32le", "-ac", "1", "-ar", "16000", "pipe:1"],
        capture_output=True,
        check=True,
    ).stdout
    return np.frombuffer(out, dtype=np.float32), 16000


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--limit", type=int, default=60)
    ap.add_argument("--threads", type=int, default=4)
    args = ap.parse_args()

    rec = sherpa_onnx.OfflineRecognizer.from_transducer(
        encoder=str(MODEL / "encoder.int8.onnx"),
        decoder=str(MODEL / "decoder.int8.onnx"),
        joiner=str(MODEL / "joiner.int8.onnx"),
        tokens=str(MODEL / "tokens.txt"),
        model_type="nemo_transducer",
        num_threads=args.threads,
    )
    rows = [l.split("\t") for l in (DATA / "dev.tsv").read_text(encoding="utf-8").splitlines()]
    seen, refs, hyps = set(), [], []
    audio_s = decode_s = 0.0
    for row in rows:
        wav = DATA / "dev" / "dev" / row[1]
        if row[0] in seen or not wav.exists():
            continue  # one recording per sentence
        seen.add(row[0])
        samples, sr = read(wav)
        s = rec.create_stream()
        s.accept_waveform(sr, samples)
        t = time.perf_counter()
        rec.decode_stream(s)
        decode_s += time.perf_counter() - t
        audio_s += len(samples) / sr
        text = s.result.text
        refs += norm(row[2])
        hyps += norm(text)
        if len(seen) <= 4:
            print(f"REF: {row[2]}\nHYP: {text}\n")
        if len(seen) >= args.limit:
            break
    w, d = wer(refs, hyps)
    print(f"{len(seen)} clips, {audio_s / 60:.1f} min: WER {w * 100:.1f}%  {d}  RTF {decode_s / audio_s:.3f}")


if __name__ == "__main__":
    main()
