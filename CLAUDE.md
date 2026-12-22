# Earshot — notes for Claude

Context carried over from the Windows session where this project was built (Nov–Dec 2026).

## Working with the user
- Reply in **Ukrainian**; code, identifiers and code comments stay in English.
- Don't saturate the CPU: run heavy jobs (eval runs, release builds) one at a time, with capped threads
  (`CARGO_BUILD_JOBS=4`) and low priority (`nice`), and say how long they will take.
- The user delegates decisions ("просто роби все що треба") but wants things to just work: verify end to end.

## Where things stand
- Read `docs/PROGRESS.md` first (status, eval numbers, next steps), then `docs/MAC.md`.
- Releases are built by GitHub Actions for Windows (NSIS) and macOS (dmg); see "Releases" and `CHANGELOG.md`.
  1.0.0 was installed and verified end to end on the PC (RTX 5070 Ti, i5-12400F, Windows 11).
- macOS: the user ran the 1.0.0 dmg on the MacBook Air M4 for a real 40-minute Ukrainian call (2026-12-18).
  System audio, speaker labels and transcripts worked; the microphone was silent (hardened runtime without the
  audio-input entitlement). Fixed in 1.0.1, **not confirmed on the Mac yet**. macOS builds can't be checked from Windows.
- Ukrainian is measured on podcasts only (about 8% WER, `scripts/eval/uk_live.py`); real calls are unmeasured until
  the user provides a recording.

## Architecture in one breath
Tauri 2 app. `src-tauri/src/audio.rs` captures mic or system audio with cpal (WASAPI loopback / macOS
process tap) on a supervisor thread that follows the default device. `asr.rs` runs sherpa-onnx
(Nemotron Speech Streaming EN 0.6B int8, 560 ms chunks, CPU) and cuts caption lines from word timings —
the model's own endpoint reset swallowed words, so it is only used after 2.4 s of silence.
`speakers.rs` labels voices with TitaNet Small embeddings (online clustering, line splitting at voice
changes, new speaker after 3 confirming lines). `lib.rs` wires commands, tray, hotkeys, plugins
(single-instance, window-state, log, opener, global-shortcut). Frontend: `src/main.ts`, `src/styles.css`.
Multilingual engine (`asr.rs` `run_offline`): Parakeet TDT 0.6B v3 offline + Silero VAD pseudo-streaming with AGC,
downloaded in-app (`models.rs`) into `<app data>/models/parakeet-tdt-0.6b-v3`; switch in Settings → General.
`screen.rs` (xcap) adds a screenshot to AI requests; panic button `Ctrl/Cmd+Shift+X` in `lib.rs`.
`ai.rs` speaks Anthropic, OpenAI(-compatible) and Gemini; it calls the Claude API over raw HTTP (no Rust SDK; streaming SSE, key in the OS keychain via `keyring`,
manual by default, auto only on others' questions with cooldown and `SKIP`), `scenarios.rs` manages the
Markdown scenarios. Three windows (`index.html` overlay, `assistant.html` answer card, `settings.html`), all
content-protected (hidden from screen sharing). `npm run dev` previews every window with a demo backend (`src/api.ts`).
The AI path was never run against the real API (no key on the build machine) — verify after the user adds a key.

## Build workflow (keep it fast)
- Batch features; test each in the fast loop; build the installer **once** at the end.
- UI only: `npm run dev` (browser, demo backend, instant reload).
- App: `scripts/build-fast.ps1 -Run` → `target/fast/earshot.exe` (no LTO, incremental: seconds after the first build).
- Pipelines: `cargo build --profile fast --example eval` + `scripts/eval/*`.
- Windows links with `rust-lld` (`src-tauri/.cargo/config.toml`): incremental debug builds 23 s → 5 s.
- Installer: `scripts/build-windows.ps1` (full LTO, NSIS) only for a release.

## Useful commands
- Models: `bash scripts/download-models.sh` (→ `models/`, not in git).
- Dev: `npm install && npm run tauri dev`.
- Eval (needs `testdata/`, which lives only on the PC): see `scripts/eval/README.md`.
- `EARSHOT_AUTOSTART=1` starts captions on launch (handy for testing without clicking);
  `EARSHOT_MODEL_DIR` points at a models folder.
- Don't synthesize keystrokes to test hotkeys while the user is at the computer.

## Name
- The app was called **Live Captions** until the repo went public; it is now **Earshot** (repo `cosm1cus/earshot`,
  crate `earshot`, env vars `EARSHOT_*`). The bundle identifier `com.livecaptions.desktop`, the localStorage key
  `live-captions-settings` and the local folder `D:\04_Projects\live_captions` keep the old name on purpose:
  settings, the downloaded model, window positions and logs live under them. `Documents/Live Captions` is moved
  to `Documents/Earshot` on first start (`documents_home` in `lib.rs`).

## Releases
- The repo is public: MIT `LICENSE`, `MODEL-LICENSES.md` (bundled into the app), `CHANGELOG.md`,
  issue templates, `.github/workflows/ci.yml` (clippy `-D warnings` + tests on Windows and macOS, cached dependencies) and `release.yml` (tag `vX.Y.Z` = `tauri.conf.json` version → NSIS + dmg + checksums
  + THIRD-PARTY-NOTICES.html on a GitHub release).
- Commit with the GitHub noreply address (set in this repo's git config); history was rewritten to it.

## Parked
GPU path (Parakeet Unified fp16 via CUDA, Windows only) — see `docs/PROGRESS.md`, "Перевірка GPU".
