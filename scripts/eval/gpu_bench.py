"""Streams eval cases through a sherpa-onnx model on CPU or CUDA and scores WER,
real-time factor and caption delay — the same loop as src-tauri/src/asr.rs.

Runs in the isolated GPU venv (testdata/venv-gpu) that has the sherpa-onnx CUDA
wheel plus NVIDIA runtime wheels:
  testdata/venv-gpu/Scripts/python.exe scripts/eval/gpu_bench.py --model DIR --provider cuda --only ami_IS1009a
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
import wave
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "testdata" / "cases"
sys.path.insert(0, str(Path(__file__).parent))
import run  # noqa: E402  (normalize / wer)

# Make the pip-installed NVIDIA DLLs visible before sherpa_onnx loads onnxruntime.
site = Path(sys.prefix) / "Lib" / "site-packages" / "nvidia"
for bin_dir in site.glob("*/bin"):
    os.add_dll_directory(str(bin_dir))
    os.environ["PATH"] = str(bin_dir) + os.pathsep + os.environ["PATH"]
import sherpa_onnx  # noqa: E402

SR = 16_000
CHUNK = SR // 50  # 20 ms, like the live capture


def find(dir_: Path, prefix: str) -> str:
    files = sorted(dir_.glob(f"{prefix}*.onnx"), key=lambda p: "int8" not in p.name)
    return str(files[0])


def load(model: Path, provider: str, threads: int):
    return sherpa_onnx.OnlineRecognizer.from_transducer(
        tokens=str(model / "tokens.txt"),
        encoder=find(model, "encoder"),
        decoder=find(model, "decoder"),
        joiner=find(model, "joiner"),
        num_threads=threads,
        provider=provider,
        enable_endpoint_detection=True,
        rule1_min_trailing_silence=2.4,
        rule2_min_trailing_silence=0.8,
        rule3_min_utterance_length=15.0,
        decoding_method="greedy_search",
    )


def read_wav(path: Path) -> np.ndarray:
    with wave.open(str(path)) as w:
        assert w.getframerate() == SR and w.getnchannels() == 1
        return np.frombuffer(w.readframes(w.getnframes()), dtype="<i2").astype(np.float32) / 32768.0


def stream_case(rec, samples: np.ndarray, limit_s: float | None):
    if limit_s:
        samples = samples[: int(limit_s * SR)]
    samples = np.concatenate([samples, np.zeros(3 * SR, dtype=np.float32)])
    s = rec.create_stream()
    finals, delays, history = [], [], []
    fed = 0
    t0 = time.perf_counter()
    chunk_times = []
    for i in range(0, len(samples), CHUNK):
        c = samples[i : i + CHUNK]
        tc = time.perf_counter()
        s.accept_waveform(SR, c)
        fed += len(c)
        while rec.is_ready(s):
            rec.decode_stream(s)
        chunk_times.append(time.perf_counter() - tc)
        now = fed / SR
        text = rec.get_result(s).strip()
        if rec.is_endpoint(s):
            if text:
                r = rec.get_result_all(s)
                line_start = r.start_time
                starts = [line_start + t for tok, t in zip(r.tokens, r.timestamps)
                          if tok.startswith(" ") and any(ch.isalnum() for ch in tok)]
                for k, spoken in enumerate(starts):
                    shown = next((t for t, n in history if n > k), now)
                    delays.append(max(0.0, shown - spoken))
                finals.append(text)
            history.clear()
            rec.reset(s)
        elif text:
            history.append((now, len(text.split())))
    elapsed = time.perf_counter() - t0
    return finals, delays, elapsed, len(samples) / SR, chunk_times


def pct(xs, p):
    xs = sorted(xs)
    return xs[int((len(xs) - 1) * p)] if xs else 0.0


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--model", required=True)
    ap.add_argument("--provider", default="cuda")
    ap.add_argument("--threads", type=int, default=2)
    ap.add_argument("--only", default="")
    ap.add_argument("--limit", type=float, default=None, help="only the first N seconds (WER then not comparable)")
    args = ap.parse_args()

    model = Path(args.model)
    t = time.perf_counter()
    rec = load(model, args.provider, args.threads)
    print(f"# {model.name} on {args.provider}: loaded in {time.perf_counter() - t:.1f}s", flush=True)
    only = {x for x in args.only.split(",") if x}
    for case_path in sorted(CASES.glob("*.json")):
        case = json.loads(case_path.read_text(encoding="utf-8"))
        if only and case["name"] not in only:
            continue
        finals, delays, elapsed, secs, chunk_times = stream_case(rec, read_wav(case_path.with_suffix(".wav")), args.limit)
        w = run.wer(run.normalize(case["reference"]), run.normalize(" ".join(finals)))[0] if not args.limit else float("nan")
        # Worst-case work per 20 ms of audio: if this exceeds the audio time, live captions fall behind.
        print(f"{case['name']:16} {secs / 60:5.1f} min  WER {w * 100:5.1f}%  RTF {elapsed / secs:.3f}  "
              f"delay p50/p90 {pct(delays, .5):.2f}/{pct(delays, .9):.2f}s  "
              f"max step {max(chunk_times) * 1000:.0f} ms", flush=True)


if __name__ == "__main__":
    main()
