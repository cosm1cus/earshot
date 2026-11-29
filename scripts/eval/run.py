"""Runs every case in testdata/cases through the eval harness and scores it.

Metrics
  WER        word error rate vs. the human reference, after normalization
             (lowercase, no punctuation, numbers -> words, fillers like "uh" removed)
  spk_acc    share of speech time whose line got the right speaker label, using
             the best one-to-one mapping between our labels and real speakers
  spk_ceil   the best spk_acc possible with one label per line (lines that mix
             two people can't be fully right)
  RTF        processing time / audio duration on this machine (CPU)

Usage: py -3.12 scripts/eval/run.py [--threshold 0.5] [--only ami_ES2004a,edacc_c05] [--tag name]
"""

from __future__ import annotations

import argparse
import itertools
import json
import re
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "testdata" / "cases"
RESULTS = ROOT / "testdata" / "results"
EVAL_EXE = ROOT / "src-tauri" / "target" / "release" / "examples" / ("eval.exe" if sys.platform == "win32" else "eval")

FILLERS = {"uh", "um", "umm", "uhm", "hmm", "hm", "mm", "mmm", "mhm", "er", "erm", "ah", "eh", "uh-huh", "huh", "oh"}
DROP = {"inaudible", "<unk>", "crosstalk", "laughter", "noise"}
# Spelling variants that are not recognition errors.
SAME = {"gonna": "going to", "wanna": "want to", "gotta": "got to", "alright": "all right", "ok": "okay",
        "favourite": "favorite", "colour": "color", "behaviour": "behavior", "centre": "center",
        "organisation": "organization", "programme": "program", "whiteboard": "white board",
        "per cent": "percent", "e mail": "email", "cannot": "can not"}

ONES = "zero one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen".split()
TENS = "_ _ twenty thirty forty fifty sixty seventy eighty ninety".split()


def int_to_words(n: int) -> str:
    if n < 20:
        return ONES[n]
    if n < 100:
        return TENS[n // 10] + ("" if n % 10 == 0 else " " + ONES[n % 10])
    for div, name in ((10**9, "billion"), (10**6, "million"), (1000, "thousand"), (100, "hundred")):
        if n >= div:
            rest = n % div
            return int_to_words(n // div) + " " + name + ("" if rest == 0 else " " + int_to_words(rest))
    return str(n)


def number_to_words(tok: str) -> str:
    tok = tok.replace(",", "")
    if re.fullmatch(r"(19|20)\d\d", tok):  # years: 2021 -> twenty twenty one
        hi, lo = int(tok[:2]), int(tok[2:])
        return int_to_words(hi) + " " + ("hundred" if lo == 0 else ("oh " + ONES[lo] if lo < 10 else int_to_words(lo)))
    if "." in tok:
        whole, frac = tok.split(".", 1)
        return (int_to_words(int(whole)) if whole else "") + " point " + " ".join(ONES[int(d)] for d in frac if d.isdigit())
    return int_to_words(int(tok))


def normalize(text: str) -> list[str]:
    t = text.lower()
    t = re.sub(r"\[[^\]]*\]|<(?!unk>)[^>]*>", " ", t)
    t = re.sub(r"\$\s?([\d.,]+)\s*(million|billion|thousand)?", lambda m: f"{m.group(1)} {m.group(2) or ''} dollars", t)
    t = t.replace("%", " percent ").replace("&", " and ")
    t = re.sub(r"(\d+)(st|nd|rd|th)\b", r"\1", t)
    t = re.sub(r"\d[\d,]*(\.\d+)?", lambda m: " " + number_to_words(m.group(0)) + " ", t)
    t = re.sub(r"[-–—/]", " ", t)
    t = re.sub(r"[^a-z0-9' <>]", " ", t)
    t = " " + " ".join(t.split()) + " "
    for a, b in SAME.items():
        t = t.replace(f" {a} ", f" {b} ")
    words = [w.strip("'") for w in t.split()]
    return [w for w in words if w and w not in FILLERS and w not in DROP]


def wer(ref: list[str], hyp: list[str]) -> tuple[float, dict]:
    n, m = len(ref), len(hyp)
    prev = list(range(m + 1))
    # Track (cost, sub, del, ins) per cell to report the error breakdown.
    ops_prev = [(j, 0, 0, j) for j in range(m + 1)]
    for i in range(1, n + 1):
        cur = [i] + [0] * m
        ops_cur = [(i, 0, i, 0)] + [None] * m
        for j in range(1, m + 1):
            if ref[i - 1] == hyp[j - 1]:
                cur[j], ops_cur[j] = prev[j - 1], ops_prev[j - 1]
            else:
                s, d, ins = prev[j - 1], prev[j], cur[j - 1]
                best = min(s, d, ins)
                cur[j] = best + 1
                c, a, b, e = (ops_prev[j - 1] if best == s else ops_prev[j] if best == d else ops_cur[j - 1])
                if best == s:
                    ops_cur[j] = (c + 1, a + 1, b, e)
                elif best == d:
                    ops_cur[j] = (c + 1, a, b + 1, e)
                else:
                    ops_cur[j] = (c + 1, a, b, e + 1)
        prev, ops_prev = cur, ops_cur
    _, sub, dele, ins = ops_prev[m]
    return prev[m] / max(n, 1), {"sub": sub, "del": dele, "ins": ins, "ref_words": n, "hyp_words": m}


def speaker_scores(lines: list[dict], segments: list[dict]) -> dict:
    by_speaker = defaultdict(list)
    for s in segments:
        by_speaker[s["speaker"]].append((s["start"], s["end"]))
    table = defaultdict(lambda: defaultdict(float))  # hyp label -> ref speaker -> seconds
    total = ceiling = 0.0
    for ln in lines:
        if not ln.get("speaker"):
            continue
        overlaps = {
            spk: sum(max(0.0, min(e, ln["end"]) - max(s, ln["start"])) for s, e in spans)
            for spk, spans in by_speaker.items()
        }
        speech = sum(overlaps.values())
        if speech <= 0:
            continue
        total += speech
        ceiling += max(overlaps.values())
        for spk, sec in overlaps.items():
            table[ln["speaker"]][spk] += sec
    hyp_labels, ref_speakers = list(table), list(by_speaker)
    best = 0.0
    k = min(len(hyp_labels), len(ref_speakers))
    for refs in itertools.permutations(ref_speakers, k):
        for hyps in itertools.permutations(hyp_labels, k):
            best = max(best, sum(table[h][r] for h, r in zip(hyps, refs)))
    return {
        "spk_acc": best / total if total else None,
        "spk_ceil": ceiling / total if total else None,
        "hyp_speakers": len(hyp_labels),
        "ref_speakers": len(ref_speakers),
    }


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--threshold", type=float, default=None)
    ap.add_argument("--only", default="")
    ap.add_argument("--tag", default="latest")
    ap.add_argument("--exe", default=str(EVAL_EXE), help="eval binary (copy it to keep rebuilding while a run is going)")
    ap.add_argument("--extra", default="", help="extra args passed to the eval binary, space-separated")
    ap.add_argument("--rescore", action="store_true", help="only re-score existing outputs of --tag")
    ap.add_argument("--cache", default="", help="name of a speech-recognition cache: first run fills it, later runs only redo speakers")
    args = ap.parse_args()

    out_dir = RESULTS / args.tag
    out_dir.mkdir(parents=True, exist_ok=True)
    only = {s for s in args.only.split(",") if s}
    summary = []
    for case_path in sorted(CASES.glob("*.json")):
        case = json.loads(case_path.read_text(encoding="utf-8"))
        if only and case["name"] not in only:
            continue
        hyp_path = out_dir / f"{case['name']}.jsonl"
        cmd = [str(Path(args.exe).resolve()), str(case_path.with_suffix(".wav")), str(hyp_path)] + args.extra.split()
        if args.threshold is not None:
            cmd += ["--threshold", str(args.threshold)]
        if not case["segments"]:
            cmd.append("--no-speakers")
        cached_perf = None
        if args.cache:
            cache_dir = RESULTS / f"_asr_{args.cache}"
            cache_dir.mkdir(parents=True, exist_ok=True)
            asr_file = cache_dir / f"{case['name']}.asr.jsonl"
            cache_perf = cache_dir / f"{case['name']}.perf.json"
            if asr_file.exists() and cache_perf.exists():
                cmd += ["--replay", str(asr_file)]
                cached_perf = json.loads(cache_perf.read_text())
            else:
                cmd += ["--dump", str(asr_file)]
        perf_path = out_dir / f"{case['name']}.perf.json"
        if args.rescore:
            if not hyp_path.exists():
                continue
            perf = json.loads(perf_path.read_text()) if perf_path.exists() else {"rtf": 0, "lines": 0, "speaker_ms_total": 0}
        else:
            proc = subprocess.run(cmd, capture_output=True, text=True, check=True)
            perf = json.loads(proc.stdout.strip().splitlines()[-1])
            if args.cache and cached_perf is None:
                cache_perf.write_text(json.dumps(perf))
            if cached_perf is not None:  # recognition was replayed: keep its timing
                perf = {**cached_perf, "speaker_ms_total": perf["speaker_ms_total"]}
            perf_path.write_text(json.dumps(perf))
        perf["lines"] = sum(1 for x in hyp_path.read_text(encoding="utf-8").splitlines() if x.strip())
        lines = [json.loads(x) for x in hyp_path.read_text(encoding="utf-8").splitlines() if x.strip()]

        hyp_text = " ".join(ln["text"] for ln in lines)
        w, detail = wer(normalize(case["reference"]), normalize(hyp_text))
        row = {"case": case["name"], "kind": case["kind"], "minutes": round(case["duration"] / 60, 1),
               "wer": round(w * 100, 1), **detail, "rtf": perf["rtf"], "lines": perf["lines"],
               "avg_line_s": round(case["duration"] / max(perf["lines"], 1), 1),
               "speaker_ms_per_line": round(perf["speaker_ms_total"] / max(perf["lines"], 1), 1),
               "delay_p50": perf.get("delay_p50"), "delay_p90": perf.get("delay_p90"),
               "meta": case["meta"]}
        if case["segments"]:
            row.update({k: (round(v * 100, 1) if isinstance(v, float) else v)
                        for k, v in speaker_scores(lines, case["segments"]).items()})
        summary.append(row)
        print(f"{row['case']:16} {row['minutes']:5} min  WER {row['wer']:5}%  RTF {row['rtf']:.3f}  "
              f"delay p50/p90 {row['delay_p50']}/{row['delay_p90']}s  "
              f"lines {row['lines']:4}  spk_acc {row.get('spk_acc', '-')}  ceil {row.get('spk_ceil', '-')}  "
              f"speakers {row.get('hyp_speakers', '-')}/{row.get('ref_speakers', '-')}", flush=True)

    if not summary:
        return
    (out_dir / "summary.json").write_text(json.dumps(summary, indent=1, ensure_ascii=False), encoding="utf-8")


if __name__ == "__main__":
    main()
