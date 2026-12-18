# Changelog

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
  hotkeys; `.txt` transcripts in `Documents/Live Captions`; follows the default audio device.
