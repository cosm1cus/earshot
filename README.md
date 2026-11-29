# Live Captions

Живі англійські субтитри поверх усіх вікон: Windows і macOS (Apple Silicon).
Розпізнавання повністю локальне — звук нікуди не відправляється.

**Стек:** Tauri 2 (Rust + TypeScript) · [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) · [cpal](https://github.com/RustAudio/cpal)

```
мік / системний звук (cpal) → mono → resample 16 kHz → sherpa-onnx streaming ASR
   → події "caption" (partial / final) → прозорий оверлей (WebView)
```

## Джерела звуку
- **System audio** — те, що грає в колонках/навушниках (Zoom, Teams, YouTube).
  Windows: WASAPI loopback. macOS 14.4+: Core Audio process tap (при першому запуску macOS попросить дозвіл).
- **Microphone** — пристрій вводу за замовчуванням.
- **System + Mic** — обидва потоки одночасно, з мітками `THEM` / `YOU`.

## Модель
За замовчуванням — NVIDIA Nemotron Speech Streaming EN 0.6B (int8, чанк 560 мс), з пунктуацією та регістром.

```bash
mkdir -p models && cd models
curl -LO https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25.tar.bz2
tar xjf sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25.tar.bz2
```

Підходить будь-яка **streaming transducer** модель sherpa-onnx (папка з `encoder*.onnx`, `decoder*.onnx`, `joiner*.onnx`, `tokens.txt`).
Є варіанти з чанком 80 / 160 / 1120 мс: менший чанк — менша затримка, але більше навантаження на CPU.

Де застосунок шукає модель (перша знайдена папка з `tokens.txt`):
1. змінна середовища `LIVE_CAPTIONS_MODEL_DIR`
2. `<app data>/models` (Windows: `%APPDATA%\com.livecaptions.app\models`, macOS: `~/Library/Application Support/com.livecaptions.app/models`)
3. `<resources>/models` поруч зі встановленим застосунком
4. `./models` у репозиторії (режим розробки)

## Запуск
Потрібно: Rust, Node.js, [передумови Tauri](https://tauri.app/start/prerequisites/).

```bash
npm install
npm run tauri dev      # розробка
npm run tauri build    # інсталятор (.msi/.exe на Windows, .dmg на macOS)
```

## GPU (експериментально, Windows + NVIDIA)
Звичайна збірка працює на CPU. Є feature `cuda`, яка лінкує sherpa-onnx з CUDA
(`--no-default-features --features cuda` + `SHERPA_ONNX_LIB_DIR`). Моделі int8 на GPU
не прискорюються, потрібна float-версія (`scripts/eval/dequantize_onnx.py`).
Деталі, результати і стан — у [docs/PROGRESS.md](docs/PROGRESS.md).

## Оцінка якості
Прогін на реальних записах (наради, акценти, звіти компаній): [scripts/eval/README.md](scripts/eval/README.md).

## Керування
Наведи мишу на оверлей — з'явиться панель: джерело звуку, Start/Stop, розмір шрифту, Clear, вихід.
Перетягування — за значок ⠿ або будь-де на тлі. Розмір вікна змінюється за краї.
