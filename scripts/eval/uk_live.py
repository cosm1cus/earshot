"""Live-like Ukrainian test: spontaneous podcast speech through the app's own pipeline.

Source: https://huggingface.co/datasets/taras-sereda/uk-pods (CC BY-NC 4.0, local
evaluation only): runs of consecutive clips from 11 episodes, "tune" (5) for choosing
parameters, "held" (6) only for the final check. Get them once with --prepare.
The dataset keeps clips another recognizer mostly agreed on and has no long pauses,
so real calls score worse. Variants:
  natural   clips joined as they are
  pauses    0.6-3 s of the episode's own background at two of three clip boundaries
  noise     pauses + white noise 15 dB below the speech

  py -3.12 scripts/eval/uk_live.py --prepare
  py -3.12 scripts/eval/uk_live.py --split tune --variant pauses noise --join 0,0,0,0 1.5,3,16,24
"""

from __future__ import annotations

import argparse
import difflib
import json
import os
import re
import subprocess
import sys
import tarfile
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "testdata" / "uk" / "pods"
APP_MODELS = Path(os.environ.get("APPDATA", "")) / "com.livecaptions.desktop" / "models"
sys.path.insert(0, str(Path(__file__).parent))
from run import wer  # noqa: E402

RATE = 16_000
SOURCE = "https://huggingface.co/datasets/taras-sereda/uk-pods/resolve/main"
# Episode id prefix -> first and last clip.
EPISODES = {
    "tune": {"01533e46": (85, 100), "f41ab107": (13, 38), "f91d9ab6": (281, 296), "50ea5f8b": (207, 222),
             "5c050eea": (90, 107)},
    "held": {"0e222083": (93, 112), "a266fed3": (32, 56), "7acd67cb": (13, 34), "0521d99e": (248, 264),
             "286fec7d": (228, 239), "9ef62570": (73, 85)},
}
# Digits or words is a formatting choice, not a recognition error.
NUMBER = re.compile(
    r"^(\d[\d\w-]*|нул\w*|один|одна|одне|одного|дв[аіо]|двох|двоє|три|трьох|троє|чотир\w*|п'ят\w*|шіст\w*|шест\w*|"
    r"сім|семи|сімнадцят\w*|сімдесят\w*|вісім\w*|восьм\w*|дев'ят\w*|десят\w*|одинадцят\w*|дванадцят\w*|"
    r"тринадцят\w*|двадцят\w*|тридцят\w*|сорок\w*|сто|двісті|триста|тисяч\w*|мільйон\w*)$"
)


def prepare() -> None:
    """Downloads the manifests, then streams the 5 GB archive and keeps only our clips."""
    DATA.mkdir(parents=True, exist_ok=True)
    rows = []
    for name in ("pods_test.json", "pods_train.json"):
        path = DATA / name
        if not path.exists():
            subprocess.run(["curl", "-sL", "--fail", "-o", str(path), f"{SOURCE}/{name}"], check=True)
        rows += [json.loads(x) for x in path.read_text(encoding="utf-8").splitlines() if x.strip()]
    selection = []
    for split, episodes in EPISODES.items():
        for r in rows:
            m = re.search(r"([^/]+)_(\d+)\.wav$", r["audio_filepath"])
            ep, i = m[1][:8], int(m[2])
            if ep in episodes and episodes[ep][0] <= i <= episodes[ep][1]:
                selection.append({"split": split, "ep": ep, "i": i, "file": r["audio_filepath"],
                                  "dur": r["duration"], "text": r["text_no_preprocessing"]})
    selection.sort(key=lambda s: (s["split"], s["ep"], s["i"]))
    (DATA / "selection.json").write_text(json.dumps(selection, ensure_ascii=False, indent=0), encoding="utf-8")
    missing = {s["file"] for s in selection if not (DATA / s["file"]).exists()}
    if missing:
        with subprocess.Popen(["curl", "-sL", "--fail", f"{SOURCE}/clips.tar.gz"], stdout=subprocess.PIPE) as curl:
            with tarfile.open(fileobj=curl.stdout, mode="r|gz") as tar:
                for member in tar:
                    if member.name in missing:
                        target = DATA / member.name
                        target.parent.mkdir(exist_ok=True)
                        target.write_bytes(tar.extractfile(member).read())
                        missing.discard(member.name)
                        if not missing:
                            break
            curl.kill()
    print(f"{len(selection)} clips, {sum(s['dur'] for s in selection) / 60:.1f} min, missing {len(missing)}")


def norm(text: str) -> list[str]:
    text = text.lower().replace("’", "'").replace("ʼ", "'").replace("<unk>", " ")
    return [w for w in re.sub(r"[^\w']+", " ", text).split() if not NUMBER.match(w)]


def read_wav(path: Path) -> np.ndarray:
    with wave.open(str(path)) as w:
        return np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768


def background(clips: list[np.ndarray]) -> np.ndarray:
    """The quietest 0.2 s of the episode, to fill pauses with."""
    win = RATE // 5
    parts = [c[i : i + win] for c in clips for i in range(0, len(c) - win, win // 4)]
    return min(parts, key=lambda p: float((p**2).mean()))


def build(split: str, variant: str) -> list[tuple[str, Path, list[str]]]:
    selection = json.loads((DATA / "selection.json").read_text(encoding="utf-8"))
    out = []
    for n, ep in enumerate(sorted({s["ep"] for s in selection if s["split"] == split})):
        rng = np.random.default_rng(100 + n)
        rows = [s for s in selection if s["ep"] == ep]
        clips = [read_wav(DATA / s["file"]) for s in rows]
        tone = background(clips)
        parts = []
        for clip in clips:
            parts.append(clip)
            if variant != "natural" and rng.random() < 0.67:
                gap = np.tile(np.concatenate([tone, tone[::-1]]), 10)[: int(rng.uniform(0.6, 3.0) * RATE)]
                parts.append(gap)
        audio = np.concatenate(parts)
        if variant == "noise":
            speech = np.concatenate(clips)
            audio = audio + rng.normal(0, np.sqrt((speech**2).mean()) * 10 ** (-15 / 20), len(audio))
        path = DATA / f"{split}-{variant}-{ep}.wav"
        with wave.open(str(path), "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(RATE)
            w.writeframes((np.clip(audio, -1, 1) * 32767).astype(np.int16).tobytes())
        out.append((ep, path, [s["text"] for s in rows]))
    return out


def sentence_ends(texts: list[str]) -> tuple[list[str], set[int]]:
    """Reference words and the indexes of those that end a sentence."""
    words, ends = [], set()
    for token in " ".join(texts).split():
        words += norm(token)
        if re.search(r"[.?!…][»\")]*$", token) and words:
            ends.add(len(words) - 1)
    return words, ends


def recognize(exe: str, wav: Path, join: str) -> list[dict]:
    dump = wav.with_name(f"{wav.stem}-{join}.jsonl")
    env = dict(os.environ)
    if join != "default":
        env["EARSHOT_JOIN"] = join
    subprocess.run(
        [exe, str(wav), str(dump.with_suffix(".out")), "--no-speakers", "--dump", str(dump), "--threads", "1",
         "--model-dir", str(APP_MODELS / "parakeet-tdt-0.6b-v3"), "--multi", str(APP_MODELS / "silero_vad.onnx")],
        env=env, check=True, capture_output=True,
    )
    return [json.loads(x) for x in dump.read_text(encoding="utf-8").splitlines() if x.strip()]


def report(name: str, episodes: list, results: list[list[dict]], show: bool) -> None:
    total = {"sub": 0, "del": 0, "ins": 0, "ref_words": 0}
    n_lines = short = cut = russian = 0
    longest = 0.0
    per_episode = []
    for (ep, _, texts), rows in zip(episodes, results):
        lines = [r["text"] for r in rows]
        longest = max([longest] + [r["end"] - r["start"] for r in rows])
        ref, ends = sentence_ends(texts)
        hyp = [norm(x) for x in lines]
        flat = [w for x in hyp for w in x]
        rate, ops = wer(ref, flat)
        per_episode.append(f"{ep[:4]} {100 * rate:.1f}")
        for k in total:
            total[k] += ops[k]
        # Which reference word does each line end on?
        to_ref = {}
        for b in difflib.SequenceMatcher(None, flat, ref, autojunk=False).get_matching_blocks():
            to_ref.update({b.a + i: b.b + i for i in range(b.size)})
        at = 0
        for words, text in zip(hyp, lines):
            at += len(words)
            n_lines += 1
            short += len(text.split()) <= 3
            russian += bool(re.search("[ыэъё]", text.lower()))
            end = to_ref.get(at - 1)
            is_cut = end is not None and end not in ends
            cut += is_cut
            if show:
                print(f"   {'CUT ' if is_cut else '    '}{text}")
    errors = total["sub"] + total["del"] + total["ins"]
    print(
        f"{name:34} WER {100 * errors / total['ref_words']:5.2f}% (sub {total['sub']} del {total['del']} "
        f"ins {total['ins']} of {total['ref_words']}) lines {n_lines:3} cut mid-sentence {cut:3} "
        f"<=3 words {short:2} russian {russian} longest {longest:.0f}s | {', '.join(per_episode)}"
    )


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--split", choices=["tune", "held"], default="tune")
    ap.add_argument("--variant", nargs="+", choices=["natural", "pauses", "noise"], default=["pauses"])
    ap.add_argument("--join", nargs="+", default=["default"], help="gap,open_gap,max,open_max (0,0,0,0 = off)")
    ap.add_argument("--exe", default=str(ROOT / "src-tauri/target/fast/examples/eval.exe"))
    ap.add_argument("--show", action="store_true", help="print the lines")
    ap.add_argument("--prepare", action="store_true", help="download the clips and exit")
    a = ap.parse_args()
    if a.prepare:
        return prepare()
    episodes = {v: build(a.split, v) for v in a.variant}
    # One single-threaded recognizer per job, on half of the CPU at most.
    with ThreadPoolExecutor(max(1, (os.cpu_count() or 2) // 2)) as pool:
        jobs = {
            (v, j): [pool.submit(recognize, str(Path(a.exe).resolve()), wav, j) for _, wav, _ in episodes[v]]
            for v in a.variant
            for j in a.join
        }
        for (v, j), futures in jobs.items():
            report(f"{a.split} {v} {j}", episodes[v], [f.result() for f in futures], a.show)


if __name__ == "__main__":
    main()
