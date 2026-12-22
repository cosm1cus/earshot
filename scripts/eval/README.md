# Evaluation on real-world audio

Runs the app's own recognition and speaker pipeline (`src-tauri/examples/eval.rs`)
over long, hard recordings and scores it against human transcripts.

| Case | What it tests | Source |
|---|---|---|
| `ami_ES2004a`, `ami_IS1009a` | Real 4-person meetings (14–17 min), many non-native speakers, overlaps | [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/corpus/) (CC BY 4.0), Mix-Headset audio |
| `edacc_c05` | Romanian + Indian English conversation | [EdAcc](https://huggingface.co/datasets/edinburghcstr/edacc) (CC BY-SA) |
| `edacc_c36` | Indian (Hindi L1) + Ghanaian English | EdAcc |
| `edacc_c29` | Two Nigerian English speakers | EdAcc |
| `edacc_c26` | Two Latin American Spanish speakers (similar voices/accent) | EdAcc |
| `earnings_qd` | Chinese company earnings call, 15 min | [Earnings-22](https://huggingface.co/datasets/distil-whisper/earnings22) |
| `earnings_loma` | Argentine company earnings call, 20 min | Earnings-22 |

EdAcc ships single turns; `prepare.py` concatenates the first ~10 min of each
conversation with 0.35 s pauses, so speaker turns are exact but the pauses are
shorter and more regular than in a live call.

## Metrics
- **WER**: word error rate after normalization (lowercase, no punctuation, digits → words, fillers like "uh" dropped). References have their own conventions, so a few points of WER are formatting, not mistakes.
- **spk_acc**: share of speech time on lines with the right speaker, using the best one-to-one mapping of our labels to real people.
- **spk_ceil**: the best spk_acc achievable with one label per line — the gap to 100% is lines that contain two people.
- **speakers**: labels we produced / real speakers.
- **delay p50/p90**: seconds from a word being spoken to it appearing on screen (in audio time; add compute time, which is small).
- **RTF**: processing time / audio time. Only meaningful when nothing else is running.

## Running
```powershell
# 1. download sources into testdata/raw and testdata/ami (see prepare.py header), then
py -3.12 scripts/eval/prepare.py
# 2. build the harness
cd src-tauri; cargo build --release --example eval; cd ..
# 3. evaluate (results in testdata/results/<tag>/)
py -3.12 scripts/eval/run.py --tag mytest
py -3.12 scripts/eval/run.py --tag nosplit --extra "--no-split"
```
Requires Python 3.10+ with `numpy` and `pyarrow`, and `ffmpeg` on PATH.

## Ukrainian, spontaneous speech
`uk_live.py` runs the multilingual engine on 25 minutes of Ukrainian podcasts
([uk-pods](https://huggingface.co/datasets/taras-sereda/uk-pods), CC BY-NC 4.0: local evaluation only, neither
audio nor text belongs in this repository). Five episodes (`tune`) are for choosing parameters, six (`held`) only
for the final check. Variants: clips joined as they are (`natural`), with 0.6-3 s pauses (`pauses`), and with white
noise 15 dB below the speech on top (`noise`).

```powershell
py -3.12 scripts/eval/uk_live.py --prepare   # streams a 5 GB archive, keeps 47 MB
py -3.12 scripts/eval/uk_live.py --split tune --variant pauses noise --join 0,0,0,0 1.5,3,16,24
```
- `--join` sets the phrase joining limits (`EARSHOT_JOIN`: pause, pause after an unfinished phrase, longest line,
  longest unfinished line, in seconds); `0,0,0,0` turns joining off.
- **cut mid-sentence**: lines that end where the reference sentence goes on.
- Numbers are left out of WER (digits or words is formatting).
- The dataset kept only clips that another recognizer mostly agreed with, the speech is studio quality and the pauses
  are inserted, so expect worse results on real calls.
