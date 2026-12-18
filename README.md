# Live Captions

Живі англійські субтитри поверх усіх вікон для дзвінків, відео й будь-якого звуку на комп'ютері.
Windows 10/11 і macOS 14.2+ (Apple Silicon). Розпізнавання повністю локальне: звук нікуди не відправляється.

- субтитри з затримкою ~0.5 с, з пунктуацією та великими літерами;
- **Speakers** — підписи `Speaker 1`, `Speaker 2`… за голосом;
- **Save .txt** — транскрипт кожної сесії в `Documents/Live Captions/`;
- клік крізь оверлей, гарячі клавіші, іконка в треї / рядку меню;
- **невидимий на демонстрації екрана** (Zoom, Teams, Meet, скріншоти, запис) — ти бачиш, інші ні;
- **AI-підказки відповідей** (Claude) на основі розмови та твого **сценарію**.

## AI-підказки і сценарії
1. Шестерня на панелі (або трей → *Settings and scenarios…*) → **AI assistant** → встав свій ключ Anthropic API
   (створити: platform.claude.com → API keys) → *Save key*. Ключ зберігається у Windows Credential Manager / macOS Keychain.
2. **Scenarios** → *New*: опиши мету розмови, себе, ключові факти, стиль відповіді, чого уникати → *Use for answers*.
   Сценарії — звичайні `.md` у `Documents/Live Captions/Scenarios`, їх може бути скільки завгодно.
3. Під час дзвінка: **✨ Ask AI** або `Ctrl+Shift+J` (`⌘⇧J`) — підказка з'явиться в окремій картці.

Щоб не палити токени: за замовчуванням ШІ працює **лише на запит**. Режим *Automatically on questions* відповідає
тільки на запитання інших людей (не на твої слова), не частіше ніж раз на 20 с, і мовчить, якщо питання не до тебе.
У запит іде лише остання частина розмови, сценарій кешується, відповіді короткі; витрати видно в Settings.
Модель на вибір: Opus 5.5 (найкращі відповіді), Sonnet 5.5, Haiku 5.5 (найдешевша і найшвидша).

## Встановлення

### Windows
Запусти `Live Captions_1.0.0_x64-setup.exe` (права адміністратора не потрібні). Моделі вже всередині.
Зібрати інсталятор самому: `powershell -ExecutionPolicy Bypass -File scripts\build-windows.ps1` → `dist-installers\`.

### macOS (MacBook, Apple Silicon)
Збирається на самому Mac однією командою (доставить Rust/Node, якщо їх немає, і завантажить моделі):
```bash
bash scripts/build-mac.sh --install
```
Результат: `/Applications/Live Captions.app` і `.dmg` у `dist-installers/`. Покроково — [docs/MAC.md](docs/MAC.md).

Перший запуск:
- **Microphone** — macOS спитає дозвіл на мікрофон.
- **System audio** — увімкни Live Captions у *System Settings → Privacy & Security → Screen & System Audio Recording* (розділ *System Audio Recording Only*) і натисни Start ще раз.

## Користування
Наведи мишу на оверлей — зверху з'явиться панель (поки субтитри вимкнені, вона видима постійно):

| Елемент | Що робить |
|---|---|
| System / Mic / Both | джерело: те, що чуєш (дзвінки, відео), мікрофон, або обидва (мітки `YOU` / інші) |
| ▶ Start / ■ Stop | старт/стоп; під час запису вгорі праворуч індикатор **LIVE** з рівнем звуку |
| 👥 | підписувати різних людей за голосом |
| 📄 | зберігати транскрипт (папка — у треї) |
| ✨ Ask AI | підказати, що відповісти (див. нижче) |
| ⌫ | очистити екран |
| ☰ | вигляд: розмір тексту, прозорість фону (до повністю прозорого), кількість рядків |
| ⚙ | налаштування: AI, сценарії, приховування від демонстрації екрана |
| 🔒 | клік крізь оверлей (панель ховається) |
| — / ✕ | сховати в трей / вийти |

| Гаряча клавіша | Windows | macOS |
|---|---|---|
| Заблокувати / розблокувати оверлей | `Ctrl+Shift+L` | `⌘⇧L` |
| Старт / стоп | `Ctrl+Shift+K` | `⌘⇧K` |
| AI-підказка відповіді | `Ctrl+Shift+J` | `⌘⇧J` |

Оверлей перетягується за ⠿ або за тло, розмір — за краї; позиція запам'ятовується.
Якщо змінився аудіопристрій (підключив навушники), захоплення само переключиться на новий.

Логи для діагностики: Windows `%LOCALAPPDATA%\com.livecaptions.desktop\logs`, macOS `~/Library/Logs/com.livecaptions.desktop`.

## Як це працює
**Стек:** Tauri 2 (Rust + TypeScript) · [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) · [cpal](https://github.com/RustAudio/cpal)

```
мік / системний звук (cpal) → mono → 16 kHz → Nemotron Speech Streaming 0.6B (sherpa-onnx, CPU)
   → рядки субтитрів → TitaNet (голос) → Speaker N → оверлей + .txt
```

- `src-tauri/src/audio.rs` — захоплення (WASAPI loopback / macOS process tap), перепідключення при зміні пристрою.
- `src-tauri/src/asr.rs` — потокове розпізнавання.
- `src-tauri/src/speakers.rs` — розпізнавання співрозмовників.
- `src-tauri/src/lib.rs` — команди, трей, гарячі клавіші; `src/` — інтерфейс оверлею.

Моделі (`scripts/download-models.*`): NVIDIA Nemotron Speech Streaming EN 0.6B int8 (чанк 560 мс) і NVIDIA TitaNet Small.
Застосунок шукає їх у `LIVE_CAPTIONS_MODEL_DIR`, `<app data>/models`, у ресурсах застосунку і в `./models`.

## Розробка
```bash
npm install
bash scripts/download-models.sh      # або scripts\download-models.ps1
npm run tauri dev                    # Windows: scripts\dev.ps1
npm run dev                          # лише інтерфейс у браузері, з демо-субтитрами
```

## Якість
Перевірено на 1 год 46 хв реальних записів (наради AMI, акценти EdAcc, звіти Earnings-22):
WER 10–14% на звітах компаній з акцентами, 17–24% у розмовах і на нарадах (середнє 19.4%);
точність підписів мовців 77–82% на нарадах на 4 особи і 95% у розмовах двох людей; затримка ~0.5 с.
Деталі й відтворення: [scripts/eval/README.md](scripts/eval/README.md), [docs/PROGRESS.md](docs/PROGRESS.md).

## GPU (експериментально, Windows + NVIDIA)
Звичайна збірка працює на CPU і цього достатньо (≈5× швидше за реальний час на i5-12400F).
Feature `cuda` лінкує sherpa-onnx з CUDA (`--no-default-features --features cuda` + `SHERPA_ONNX_LIB_DIR`);
стан і результати — у [docs/PROGRESS.md](docs/PROGRESS.md).
