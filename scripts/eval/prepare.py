"""Builds evaluation cases (16 kHz mono WAV + reference JSON) from public corpora.

Inputs (downloaded into testdata/raw and testdata/ami, see README in this folder):
  - AMI Meeting Corpus: Mix-Headset WAVs + manual word annotations (4 speakers, real meetings)
  - EdAcc: accented dyadic conversations (segments concatenated back into a conversation)
  - Earnings-22: long earnings calls from non-US companies

Output: testdata/cases/<name>.wav and <name>.json with
  {"name", "kind", "duration", "reference", "segments": [{"start","end","speaker","text"}] | null, "meta"}

Run with Python 3.10+ that has pyarrow + numpy:  py -3.12 scripts/eval/prepare.py
"""

from __future__ import annotations

import itertools
import json
import subprocess
import wave
import xml.etree.ElementTree as ET
from pathlib import Path

import numpy as np
import pyarrow.parquet as pq

ROOT = Path(__file__).resolve().parents[2]
RAW = ROOT / "testdata" / "raw"
AMI = ROOT / "testdata" / "ami"
OUT = ROOT / "testdata" / "cases"
SR = 16_000

AMI_MEETINGS = ["ES2004a", "IS1009a"]
# (parquet shard, conversation id, max seconds)
EDACC = [
    ("edacc_test_01.parquet", "EDACC-C05", 600),  # Romanian + Indian English
    ("edacc_test_05.parquet", "EDACC-C36", 600),  # Indian (Hindi L1) + Ghanaian English
    ("edacc_test_01.parquet", "EDACC-C29", 600),  # Nigerian English x2
    ("edacc_test_01.parquet", "EDACC-C26", 600),  # Latin American Spanish x2 (same accent)
]
EDACC_GAP_S = 0.35  # pause inserted between concatenated turns
EARNINGS = [("earnings22_full_00.parquet", "QD"), ("earnings22_full_00.parquet", "LOMA")]


def decode(data: bytes) -> np.ndarray:
    """Any audio container -> 16 kHz mono float32 via ffmpeg."""
    proc = subprocess.run(
        ["ffmpeg", "-v", "error", "-i", "pipe:0", "-f", "f32le", "-ac", "1", "-ar", str(SR), "pipe:1"],
        input=data,
        capture_output=True,
        check=True,
    )
    return np.frombuffer(proc.stdout, dtype=np.float32)


def write_wav(path: Path, samples: np.ndarray) -> None:
    pcm = (np.clip(samples, -1.0, 1.0) * 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(pcm.tobytes())


def save_case(name: str, kind: str, samples: np.ndarray, reference: str, segments, meta) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    write_wav(OUT / f"{name}.wav", samples)
    case = {
        "name": name,
        "kind": kind,
        "duration": round(len(samples) / SR, 2),
        "reference": reference,
        "segments": segments,
        "meta": meta,
    }
    (OUT / f"{name}.json").write_text(json.dumps(case, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"{name}: {case['duration'] / 60:.1f} min, {len(reference.split())} ref words")


def prepare_ami() -> None:
    words_dir = RAW / "ami_manual" / "words"
    for meeting in AMI_MEETINGS:
        segments = []
        for xml in sorted(words_dir.glob(f"{meeting}.*.words.xml")):
            speaker = xml.name.split(".")[1]
            for el in ET.parse(xml).getroot():
                if not el.tag.endswith("w") or el.get("punc") == "true" or not el.text:
                    continue
                segments.append(
                    {
                        "start": float(el.get("starttime")),
                        "end": float(el.get("endtime")),
                        "speaker": speaker,
                        "text": el.text,
                    }
                )
        segments.sort(key=lambda s: s["start"])
        samples = decode((AMI / f"{meeting}.Mix-Headset.wav").read_bytes())
        reference = " ".join(s["text"] for s in segments)
        save_case(f"ami_{meeting}", "meeting", samples, reference, segments,
                  {"speakers": len({s["speaker"] for s in segments}), "source": "AMI Mix-Headset"})


def prepare_edacc() -> None:
    for shard, conv, max_s in EDACC:
        table = pq.read_table(RAW / shard)
        rows = [r for r in table.to_pylist() if r["speaker"].startswith(conv + "-")]
        audio, segments, t = [], [], 0.0
        gap = np.zeros(int(EDACC_GAP_S * SR), dtype=np.float32)
        accents = {}
        for r in rows:
            seg = decode(r["audio"]["bytes"])
            dur = len(seg) / SR
            if t + dur > max_s:
                break
            speaker = r["speaker"][-1]
            accents[speaker] = f'{r["accent"]} (L1 {r["l1"]})'
            segments.append({"start": round(t, 3), "end": round(t + dur, 3), "speaker": speaker, "text": r["text"]})
            audio += [seg, gap]
            t += dur + EDACC_GAP_S
        reference = " ".join(s["text"] for s in segments)
        name = "edacc_" + conv.split("-")[1].lower()
        save_case(name, "conversation", np.concatenate(audio), reference, segments,
                  {"speakers": len(accents), "accents": accents, "source": "EdAcc (turns concatenated)"})


def prepare_earnings() -> None:
    for shard, ticker in EARNINGS:
        table = pq.read_table(RAW / shard)
        row = next(r for r in table.to_pylist() if r["ticker_symbol"] == ticker)
        samples = decode(row["audio"]["bytes"])
        save_case(f"earnings_{ticker.lower()}", "earnings_call", samples, row["transcription"], None,
                  {"country": row["country_by_ticker"], "language_family": row["language_family"],
                   "source": "Earnings-22"})


if __name__ == "__main__":
    prepare_ami()
    prepare_edacc()
    prepare_earnings()
