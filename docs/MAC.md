# Live Captions на MacBook (Apple Silicon)

Застосунок збирається на самому Mac: Apple не дозволяє збирати macOS-застосунки на Windows.
Потрібно ~3 ГБ вільного місця і ~15 хвилин (більшість — перша компіляція).

## 1. Перенести проєкт
Найпростіше — архів з вихідним кодом (~1 МБ, без моделей і збірок):
- на ПК: `dist-installers\live-captions-src.zip` (або `git archive --format=zip -o live-captions-src.zip HEAD`);
- перекинути на Mac (AirDrop / хмара / флешка) і розпакувати, наприклад у `~/live-captions`.

## 2. Зібрати й встановити
У Terminal:
```bash
cd ~/live-captions
bash scripts/build-mac.sh --install
```
Скрипт сам:
- попросить встановити **Xcode Command Line Tools**, якщо їх немає (після встановлення — запустити скрипт ще раз);
- встановить **Rust** (rustup) і **Node.js** (через Homebrew; якщо Homebrew немає — підкаже поставити Node з nodejs.org);
- завантажить моделі (~700 МБ);
- збере `Live Captions.app` і `.dmg` (`dist-installers/`), з `--install` — скопіює застосунок у `/Applications`.

## 3. Перший запуск і дозволи
1. Відкрий **Live Captions** з Launchpad / Applications. Оверлей з'явиться внизу екрана, іконка — в рядку меню.
2. **System audio** (звук дзвінків/відео): натисни Start → macOS попросить дозвіл на запис системного звуку,
   або увімкни вручну: *System Settings → Privacy & Security → Screen & System Audio Recording → System Audio Recording Only → Live Captions*.
   Після зміни дозволу натисни Stop/Start.
3. **Microphone**: при першому Start з джерелом Microphone macOS спитає дозвіл.

Гарячі клавіші: `⌘⇧L` — клік крізь оверлей, `⌘⇧K` — старт/стоп.

## Якщо щось не так
- **Субтитрів немає на System audio** — перевір дозвіл з п.3 і що звук справді грає через поточний вихідний пристрій.
- **Після перезбірки знову питає дозволи** — це нормально для локальних збірок без сертифіката Apple (кожна збірка має новий підпис).
- **Оверлей не видно поверх Zoom/Keynote у повноекранному режимі** — macOS не показує звичайні вікна поверх повноекранних Spaces; використовуй віконний режим дзвінка.
- **Лог**: `~/Library/Logs/com.livecaptions.desktop/`.
- **Помилка збірки** — скопіюй вивід `build-mac.sh`; найчастіше допомагає `xcode-select --install` і повторний запуск.

## Продуктивність на M4
Модель працює на CPU (як і на ПК). M4 швидший за i5-12400F на одне ядро, тож запас по швидкості є;
MacBook Air без вентилятора, тому в режимі «System + Mic» на годинних дзвінках він може трохи нагріватися.
