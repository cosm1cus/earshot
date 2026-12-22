# Changelog

## Unreleased

- Ukrainian and other languages: lines may grow to 20 s (28 s when unfinished) instead of 16 (24), so fewer
  sentences are cut. On 13 minutes of spontaneous Ukrainian speech, lines cut mid-sentence went from 26 to 20;
  the word error rate is about the same (8.4% → 8.1%).

## 1.0.1

- macOS: the microphone works. The app is signed with the hardened runtime, which blocked the
  microphone without a permission prompt; it now has the audio-input entitlement. The overlay
  warns when a microphone delivers only silence (blocked or muted).
- Ukrainian and other languages: phrases that a pause cut mid-sentence are decoded again together,
  so fewer lines are fragments.
- Hesitations (`um`, `mm-hmm`, `е`…) are dropped, and the model's `<unk>` becomes a dash.
- Terms in Settings → General: fix names and jargon the model mishears (`клод*, клот → Claude`).

## 1.0.0

The first release.

- Live English captions from system audio, the microphone or both, about 0.5 s behind speech
  (NVIDIA Nemotron Speech Streaming 0.6B on the CPU, with punctuation and capitals).
- Ukrainian and 24 more languages with automatic language detection (NVIDIA Parakeet TDT 0.6B v3),
  downloaded from Settings on request.
- Speaker labels by voice (TitaNet), `You` for your microphone in *Both* mode.
- AI reply suggestions from Anthropic Claude, OpenAI or OpenAI-compatible endpoints, or Google Gemini,
  on request or automatically on other people's questions; Markdown scenarios; optional screenshot context.
- Windows hidden from screen sharing and recordings; panic hotkey that stops and hides everything.
- Always-on-top overlay with click-through, text size, transparency and line count; tray / menu bar icon;
  hotkeys; `.txt` transcripts in `Documents/Earshot`; follows the default audio device.
