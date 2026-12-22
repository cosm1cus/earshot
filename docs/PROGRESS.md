# Прогрес і наступні кроки

_Стан на 2026-12-01: версія 1.0.0 для Windows готова (інсталятор), для macOS підготовлена збірка (`scripts/build-mac.sh`, [MAC.md](MAC.md))._

## Що готово і працює
- **Оверлей субтитрів** (Tauri 2 + Rust + TS): прозоре вікно поверх усіх, старі рядки прибираються цілком, розмір шрифту, позиція запам'ятовується, перший запуск — внизу по центру.
- **Джерела звуку**: системний звук (WASAPI loopback / macOS process tap), мікрофон, обидва разом (`YOU` / інші). Захоплення само перепідключається при зміні пристрою за замовчуванням.
- **Розпізнавання**: sherpa-onnx, NVIDIA Nemotron Speech Streaming EN 0.6B int8, чанк 560 мс, на CPU (RTF ≈ 0.2 на i5-12400F). Межі рядків — за паузами між словами (`asr.rs`), без скидання стану моделі на коротких паузах.
- **Кліки крізь оверлей**: кнопка 🔒 / `Ctrl+Shift+L` (`⌘⇧L`); старт/стоп `Ctrl+Shift+K` (`⌘⇧K`); трей / рядок меню. Зайнята гаряча клавіша не валить застосунок — показується попередження.
- **Розпізнавання співрозмовників**: NVIDIA TitaNet Small + онлайн-кластеризація, розрізання рядка на зміні голосу, новий мовець після 3 підтверджень (`speakers.rs`).
- **Збереження .txt**: `Documents/Earshot/<дата_час>.txt` (до перейменування — `Documents/Live Captions`), з часом і мовцем.
- **Продукт**: один екземпляр, лог-файл, моделі в інсталяторі, іконка; `scripts/build-windows.ps1`, `scripts/build-mac.sh`.
- **Оцінка на реальних даних**: `scripts/eval/` (див. `scripts/eval/README.md`).

Windows: інсталятор зібрано, встановлено й перевірено наскрізно (гаряча клавіша → системний звук → оверлей → .txt).
macOS: код кросплатформний, але **ще не зібраний і не перевірений на Mac**.

## Результати оцінки (CPU, версія 1.0.0)
| Запис | WER | Мовці: точність | знайдено/реально |
|---|---|---|---|
| AMI ES2004a (нарада, 4 особи) | 21.1% | 82.1% | 4/4 |
| AMI IS1009a (нарада, 4 особи) | 22.9% | 77.1% | 4/4 |
| EdAcc C05 (румунський + індійський) | 17.0% | 95.4% | 2/2 |
| EdAcc C26 (латиноамериканці) | 24.3% | 95.0% | 2/2 |
| EdAcc C29 (нігерійці) | 23.7% | 95.5% | 3/2 |
| EdAcc C36 (індійський + ганський) | 22.1% | 94.8% | 3/2 |
| Earnings-22 QD (Китай) | 10.4% | — | — |
| Earnings-22 LOMA (Аргентина) | 13.6% | — | — |

Середній WER 19.4% (до виправлення сегментації рядків було 26.9%: на межах рядків губились слова).
Затримка субтитрів: p50 ~0.5 с, p90 0.7 с. Пороги мовців підібрані перебором (`scripts/eval/sweep_speakers.py`) на старій сегментації.

## Українська на живій мові (2026-12-22)
Подкасти uk-pods, `scripts/eval/uk_live.py`; паузи 0.6–3 с додані штучно. Відкладені 6 епізодів (13 хв), WER без чисел:

| Склеювання фраз | WER | WER з шумом (SNR 15 дБ) | Обірвано посеред речення |
|---|---|---|---|
| вимкнене (1.0.0) | 8.6% | 9.6% | 34 |
| 16/24 с (1.0.1) | 8.4% | 8.5% | 26 |
| **20/28 с (зараз)** | **8.1%** | **8.2%** | **20** |

Різниця WER між 1.0.1 і новими межами — кілька слів, тобто в межах похибки; виграш саме в цілих реченнях.
Готова збірка з живим текстом: 8.0%, 19 обірваних. Модель сама по собі, кліп за кліпом, на епізодах для підбору — 8.6%,
тож решта помилок здебільшого від моделі (власні назви, англійські слова), а не від нарізки.
Обмеження: у датасеті лише кліпи, з якими здебільшого погодився інший розпізнавач, і студійний звук.
На справжніх дзвінках буде гірше; запису дзвінка з еталонним текстом ще немає.

«Втрата мови в шумі» зі старого тесту — помилка тесту, а не застосунку: ті два речення FLEURS записані так тихо,
що доданий шум був на 3 дБ гучніший за голос.

## Перевірка GPU (відкладено)
**Мета:** модель Parakeet Unified 0.6B на AMI IS1009a дала WER 23.4% проти 29.2% у Nemotron, але на CPU вона в 2.6 раза повільніша за реальний час.

Що з'ясовано:
1. Готових Windows-збірок sherpa-onnx з CUDA для C/Rust немає, але Python-wheel `sherpa_onnx-2.0.1+cuda12.cudnn9` містить `sherpa-onnx-c-api.dll/.lib` і onnxruntime з CUDA.
2. **int8-моделі на GPU повільніші, ніж на CPU** (квантизовані операції onnxruntime виконує на CPU). Nemotron int8 на CUDA: RTF 0.49 проти 0.2 на CPU.
3. Написав `scripts/eval/dequantize_onnx.py`: переводить int8 → float (ваги fp16 + Cast). Parakeet після цього на RTX 5070 Ti: **RTF ≈ 0.14** (≈7× швидше за реальний час), ~3.3 ГБ відеопам'яті.
4. Перший запуск компілює CUDA-ядра під Blackwell (~60 с, далі кешується в `%APPDATA%\NVIDIA\ComputeCache`); кожен запуск ще має ~13 с прогріву на першому кроці → у застосунку треба прогрівати модель під час завантаження.
5. **Rust-збірка з CUDA працює**: крейт `sherpa-onnx` закріплено на `=2.0.1`, feature `cuda` (shared-лінкування), `onnxruntime.lib` згенеровано з DLL (`lib.exe /def`).
6. **Знайдено проблему Parakeet Unified**: після кожного endpoint/reset модель втрачає ~2.5 с аудіо (слова на межах рядків зникають; так само на CPU). WER 23.4% отримано попри це.

Повний прогін Parakeet на GPU на всіх 8 записах **не завершено** (зупинено на паузу).

## Наступні кроки
1. ~~Виправити втрату слів після reset~~ — зроблено для Nemotron (WER 26.9% → 19.4%). Для Parakeet перевірити заново: та сама сегментація має прибрати й її втрати.
2. Повний прогін Parakeet fp16 на GPU на всіх 8 записах (`gpu_bench.py` або Rust `eval` з `--features cuda`), порівняти з Nemotron.
3. Якщо Parakeet + GPU виграє: у застосунку — вибір моделі/провайдера (GPU → Parakeet fp16, без GPU → Nemotron CPU), прогрів моделі при завантаженні, пакування NVIDIA DLL (~1.5 ГБ) або шлях до них.
4. Збірка й перевірка на MacBook Air M4 (`bash scripts/build-mac.sh --install`, див. [MAC.md](MAC.md)).
5. ~~Пакування моделей в інсталятор~~ — зроблено (інсталятор Windows ~500 МБ).
6. Перепідібрати пороги мовців на новій сегментації (`sweep_speakers.py`).

## Як відтворити GPU-середовище
```powershell
# 1. Ізольований venv з CUDA-збіркою sherpa-onnx і рантаймом NVIDIA (~2.8 ГБ)
py -3.12 -m venv testdata\venv-gpu
testdata\venv-gpu\Scripts\python.exe -m pip install --no-cache-dir "https://huggingface.co/csukuangfj2/sherpa-onnx-wheels/resolve/main/cuda/2.0.1/sherpa_onnx-2.0.1+cuda12.cudnn9-cp312-cp312-win_amd64.whl" numpy onnx nvidia-cuda-runtime-cu12 nvidia-cublas-cu12 nvidia-cufft-cu12 nvidia-curand-cu12 "nvidia-cudnn-cu12>=9,<10"
# 2. float-версія Parakeet
testdata\venv-gpu\Scripts\python.exe scripts\eval\dequantize_onnx.py <int8-dir>\encoder.int8.onnx <out-dir>\encoder.onnx
# 3. Rust з CUDA: testdata\gpu-sdk = DLL і .lib з wheel + згенерований onnxruntime.lib
$env:SHERPA_ONNX_LIB_DIR = "D:\04_Projects\live_captions\testdata\gpu-sdk"
$env:CARGO_TARGET_DIR = "target-cuda"
cargo build --release --example eval --no-default-features --features cuda
# NVIDIA DLL мають бути в PATH: testdata\venv-gpu\Lib\site-packages\nvidia\*\bin
```

## Де що лежить (не в git)
- `models/nemotron-streaming-en-0.6b-560ms/` — робоча модель, `models/speaker/` — TitaNet Small (`scripts/download-models.*`).
- `testdata/cases/` — 8 тестових випадків (wav + еталон), `testdata/results/` — усі прогони.
- `testdata/models_alt/` — Nemotron 1120 мс, Parakeet Unified int8 і fp16.
- `testdata/venv-gpu/`, `testdata/gpu-sdk/` — GPU-середовище.
