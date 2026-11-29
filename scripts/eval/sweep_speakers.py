"""Grid-searches speaker settings on cached recognition output.

Needs a filled cache:  py -3.12 scripts/eval/run.py --tag base --cache nemotron560
Then:                  py -3.12 scripts/eval/sweep_speakers.py --cache nemotron560
"""

from __future__ import annotations

import argparse
import itertools
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUN = ROOT / "scripts" / "eval" / "run.py"
RESULTS = ROOT / "testdata" / "results"
SPEAKER_CASES = "ami_ES2004a,ami_IS1009a,edacc_c05,edacc_c26,edacc_c29,edacc_c36"


def run_combo(exe: str, cache: str, match: float, split: str) -> tuple[str, list[dict]]:
    tag = f"sweep_m{match}_s{split}"
    extra = f"--threshold {match} " + ("--no-split" if split == "none" else f"--split {split}")
    subprocess.run(
        [sys.executable, str(RUN), "--tag", tag, "--exe", exe, "--cache", cache,
         "--only", SPEAKER_CASES, "--extra", extra],
        check=True, capture_output=True,
    )
    return tag, json.loads((RESULTS / tag / "summary.json").read_text(encoding="utf-8"))


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cache", required=True)
    ap.add_argument("--exe", required=True)
    ap.add_argument("--match", default="0.4,0.45,0.5,0.55")
    ap.add_argument("--split", default="0.25,0.35,0.45,none")
    ap.add_argument("--jobs", type=int, default=3)
    args = ap.parse_args()

    combos = list(itertools.product([float(x) for x in args.match.split(",")], args.split.split(",")))
    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda c: run_combo(args.exe, args.cache, *c), combos))

    print(f"{'setting':22} {'avg acc':>8} {'meetings':>9} {'convos':>7} {'extra spk':>9}   per case acc (labels/real)")
    rows = []
    for tag, summary in results:
        acc = [r["spk_acc"] for r in summary]
        meet = [r["spk_acc"] for r in summary if r["kind"] == "meeting"]
        conv = [r["spk_acc"] for r in summary if r["kind"] == "conversation"]
        extra = sum(max(0, r["hyp_speakers"] - r["ref_speakers"]) for r in summary)
        detail = "  ".join(f"{r['case'].split('_')[1]}:{r['spk_acc']}({r['hyp_speakers']}/{r['ref_speakers']})" for r in summary)
        rows.append((sum(acc) / len(acc), tag, sum(meet) / len(meet), sum(conv) / len(conv), extra, detail))
    for avg, tag, meet, conv, extra, detail in sorted(rows, reverse=True):
        print(f"{tag:22} {avg:8.1f} {meet:9.1f} {conv:7.1f} {extra:9}   {detail}")


if __name__ == "__main__":
    main()
