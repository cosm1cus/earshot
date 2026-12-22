<p align="center">
  <img src="src-tauri/icons/128x128@2x.png" width="96" alt="Earshot icon">
</p>

<h1 align="center">Earshot</h1>

<p align="center">
  <b>Live subtitles for calls, videos and anything else your computer plays.</b><br>
  English or Ukrainian (and 24 more languages), who said what, and AI reply suggestions. Speech recognition runs on your computer.
</p>

<p align="center">
  <a href="https://github.com/cosm1cus/earshot/actions/workflows/ci.yml"><img src="https://github.com/cosm1cus/earshot/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/cosm1cus/earshot/releases/latest"><img src="https://img.shields.io/github/v/release/cosm1cus/earshot?color=8b5cf6" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-8b5cf6" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-27272a?logo=windows&logoColor=white" alt="Windows 10 / 11 x64">
  <img src="https://img.shields.io/badge/macOS-14.2%2B%20Apple%20Silicon-27272a?logo=apple&logoColor=white" alt="macOS 14.2+ Apple Silicon">
  <img src="https://img.shields.io/badge/Rust-2024-27272a?logo=rust&logoColor=white" alt="Rust 2024">
  <img src="https://img.shields.io/badge/Tauri-2-27272a?logo=tauri&logoColor=white" alt="Tauri 2">
  <a href="https://ko-fi.com/cosm1cus"><img src="https://img.shields.io/badge/Ko--fi-support-7c3aed?logo=kofi&logoColor=white" alt="Support on Ko-fi"></a>
</p>

<p align="center">
  <img src="docs/images/hero.png" width="860" alt="The caption overlay and a suggested reply over a video call">
</p>

## Highlights

- **Captions in about half a second.** A streaming NVIDIA Nemotron model writes English with punctuation and
  capitals, on the CPU, about 5× faster than real time. No audio leaves the computer.
- **Ukrainian and 24 more languages.** Switch to NVIDIA Parakeet TDT v3 in Settings (a one-time 673 MB
  download). It detects the language by itself, even when people switch mid-call.
- **Your terms.** Names and jargon the model mishears get fixed as you go (`клод*, клот → Claude`).
- **Who said what.** Voices are told apart as you go and lines are labelled `Speaker 1`, `Speaker 2`…
  With *Both* sources, your microphone is labelled `You`.
- **AI reply suggestions** from Anthropic Claude, OpenAI or any OpenAI-compatible endpoint (Azure, OpenRouter,
  Groq, LM Studio, Ollama), or Google Gemini. They use the transcript, your **scenario** and, if you allow it,
  a **screenshot** of the screen under the cursor.
- **Light on tokens.** Suggestions come only when you ask. The optional automatic mode answers only other people's
  questions, at most once every 20 seconds, and stays silent when a question isn't for you. Costs are shown in Settings.
- **Hidden from screen sharing.** The overlay, the answer card and Settings don't show up in Zoom, Teams, Meet,
  screenshots or recordings. Only you see them.
- **Panic button.** `Ctrl+Shift+X` stops everything, wipes the text and hides every window. Press it again to bring the overlay back.
- **Stays out of the way.** Always on top, click-through, adjustable text size, transparency and number of lines.
  It follows the default audio device when you plug in headphones, and saves a `.txt` transcript of every session.

## A closer look

<table>
  <tr>
    <td colspan="2"><img src="docs/images/overlay.png" alt="The caption overlay with speaker labels"></td>
  </tr>
  <tr>
    <td colspan="2" align="center"><b>Overlay</b>: speaker labels, the line still being spoken, a level meter</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/assistant.png" alt="A suggested reply card"></td>
    <td width="50%"><img src="docs/images/settings-ai.png" alt="AI assistant settings with three providers"></td>
  </tr>
  <tr>
    <td align="center"><b>Suggested reply</b>: <code>Ctrl+Shift+J</code>, with the model and cost</td>
    <td align="center"><b>AI assistant</b>: Claude, OpenAI / compatible or Gemini, keys in the OS keychain</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/scenarios.png" alt="The scenario editor"></td>
    <td width="50%"><img src="docs/images/general.png" alt="General settings: speech language, hiding from screen sharing, hotkeys"></td>
  </tr>
  <tr>
    <td align="center"><b>Scenarios</b>: Markdown notes the AI relies on, as many as you like</td>
    <td align="center"><b>General</b>: speech language, screen-sharing protection, hotkeys</td>
  </tr>
</table>

## Install

From the [latest release](https://github.com/cosm1cus/earshot/releases/latest):

- **Windows 10 / 11:** `Earshot_<version>_x64-setup.exe`. It installs for the current user (no admin rights)
  and has the English and speaker models inside. The installer isn't code-signed yet, so SmartScreen may warn
  the first time: *More info → Run anyway*.
- **macOS 14.2+ (Apple Silicon):** `Earshot_<version>_aarch64.dmg`, drag the app to Applications. It isn't
  notarized yet, so open it the first time with right-click → *Open* (or allow it in *System Settings → Privacy & Security*).
  macOS then asks for the **microphone**. For **system audio**, turn on Earshot in
  *System Settings → Privacy & Security → Screen & System Audio Recording* (*System Audio Recording Only*) and press Start again.

The SHA-256 of every file is in `SHA256SUMS.txt`. Settings live in the app data folder and transcripts in
`Documents/Earshot`; both stay when you uninstall.

### From source

```powershell
git clone https://github.com/cosm1cus/earshot.git
cd earshot
powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1   # Windows → dist-installers\
```

```bash
bash scripts/build-mac.sh --install   # macOS: installs Rust and Node if missing, downloads the models
```

Step by step for the Mac: [docs/MAC.md](docs/MAC.md).

## Use

Hover over the overlay to show its toolbar (it stays visible while captions are off).

| Control | What it does |
|---|---|
| System / Mic / Both | what to caption: what you hear (calls, videos), your microphone, or both |
| Start / Stop | start or stop; **LIVE** with a level meter shows while it listens |
| ✨ Ask AI | suggest what to say next |
| 👥 | label speakers by voice |
| 📄 | save the transcript to `Documents/Earshot` (on by default) |
| ⌫ | clear the captions |
| ☰ | text size, background transparency (down to none), number of lines |
| ⚙ | settings: AI assistant, scenarios, speech language, screen-sharing protection |
| 🔒 | click-through (the toolbar hides) |
| — / ✕ | hide to the tray / quit |

Drag the overlay by its background or ⠿, resize it by the edges; the position is remembered.

## Keys

| | Windows | macOS |
|---|---|---|
| Start / stop captions | `Ctrl+Shift+K` | `⌘⇧K` |
| Suggest a reply | `Ctrl+Shift+J` | `⌘⇧J` |
| Click-through on / off | `Ctrl+Shift+L` | `⌘⇧L` |
| Panic: stop and hide everything (again: show) | `Ctrl+Shift+X` | `⌘⇧X` |

## AI suggestions and scenarios

1. ⚙ → **AI assistant** → pick a provider and paste your API key → *Save key* (*Test* checks it for free).
   For OpenAI and Gemini, type the model name; for an OpenAI-compatible service, also its base URL.
2. **Scenarios** → *New*: the goal of the call, who you are, key facts, how to answer, what to avoid →
   *Use for answers*. Scenarios are plain `.md` files in `Documents/Earshot/Scenarios`.
3. During the call press **✨ Ask AI** or `Ctrl+Shift+J`. The suggestion streams into its own card.

Each request carries only the last few minutes of the conversation, the scenario is cached, and answers are short.
Claude models: Opus 5.5 (best answers), Sonnet 5.5, Haiku 5.5 (fastest and cheapest).
*Screen context* adds a screenshot of the screen under the cursor: off, only when you ask (default), or always.
Earshot's own windows are never in it.

## Quality

Measured on 1 h 46 min of real recordings (AMI meetings, EdAcc accents, Earnings-22 calls) through the live pipeline:

| | Result |
|---|---|
| English word error rate | 10–14% on accented earnings calls, 17–24% in meetings and conversations (19.4% on average) |
| Ukrainian word error rate | 8% on spontaneous podcast speech (studio sound, 13 min), 7% on read sentences (FLEURS); expect more errors on real calls, which are not measured yet |
| Speaker labels | 95% correct in two-person conversations, 77–82% in four-person meetings |
| Delay from speech to text | ~0.5 s |
| Speed on an i5-12400F | ~5× faster than real time (English), 2–3× (multilingual) |

How to reproduce: [scripts/eval/README.md](scripts/eval/README.md). Details and history: [docs/PROGRESS.md](docs/PROGRESS.md).

## Your data

Speech recognition and speaker labels run on your computer; audio is never sent anywhere.
Transcripts are plain `.txt` files in `Documents/Earshot` (turn 📄 off to keep none).
Only an AI suggestion goes online: when you ask (or in automatic mode), the recent transcript, the active scenario
and, if enabled, one screenshot go to the provider you chose. API keys are stored in Windows Credential Manager or
the macOS Keychain. Logs: `%LOCALAPPDATA%\com.livecaptions.desktop\logs` or `~/Library/Logs/com.livecaptions.desktop`.

## How it works

```
mic / system audio (cpal: WASAPI loopback, macOS process tap) → mono 16 kHz
  ├─ English:  Nemotron Speech Streaming 0.6B (sherpa-onnx, 560 ms chunks)
  └─ 25 langs: Silero VAD → Parakeet TDT 0.6B v3 (re-decoded while you speak)
  → caption lines from word timings → TitaNet voice embeddings → Speaker N
  → overlay + .txt → (on request) Claude / OpenAI / Gemini
```

| File | |
|---|---|
| `src-tauri/src/audio.rs` | capture, follows the default device |
| `src-tauri/src/asr.rs` | both speech engines, line cutting |
| `src-tauri/src/speakers.rs` | online speaker clustering |
| `src-tauri/src/ai.rs`, `scenarios.rs`, `screen.rs` | AI providers over raw HTTP with streaming, scenarios, screenshots |
| `src-tauri/src/models.rs` | in-app download of the multilingual model |
| `src-tauri/src/lib.rs` | commands, tray, hotkeys, panic, windows |
| `src/` | overlay, answer card and settings (TypeScript, no framework) |

## Develop

```bash
npm install
bash scripts/download-models.sh       # or scripts\download-models.ps1 → models/
npm run dev                           # UI only, in the browser, with a demo backend
npm run tauri dev                     # the app (Windows: scripts\dev.ps1)
```

```powershell
scripts\build-fast.ps1 -Run           # optimized build without LTO: seconds after the first one
scripts\docs\screenshots.ps1          # re-render the README images (with npm run dev running)
```

`EARSHOT_AUTOSTART=1` starts captions on launch; `EARSHOT_MODEL_DIR` points at a models folder.
A CUDA build (Windows + NVIDIA) is experimental and parked: see [docs/PROGRESS.md](docs/PROGRESS.md).

## License

[MIT](LICENSE). The speech models keep their own licenses (NVIDIA Open Model License, CC BY 4.0, Apache 2.0, MIT):
see [MODEL-LICENSES.md](MODEL-LICENSES.md). Each release also carries `THIRD-PARTY-NOTICES.html` for the Rust crates.

## Credits

[Tauri](https://tauri.app) · [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) · [cpal](https://github.com/RustAudio/cpal) ·
[xcap](https://github.com/nashaofu/xcap) · NVIDIA Nemotron Speech Streaming, Parakeet TDT v3 and TitaNet ·
[Silero VAD](https://github.com/snakers4/silero-vad)
