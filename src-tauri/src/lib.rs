mod ai;
// asr and speakers are public for examples/eval.rs.
pub mod asr;
mod audio;
mod models;
mod scenarios;
mod screen;
pub mod speakers;
pub mod text;
mod transcript;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use audio::Source;
use serde::Serialize;
use sherpa_onnx::SpeakerEmbeddingExtractor;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_window_state::StateFlags;
use transcript::Transcript;

#[cfg(target_os = "macos")]
const LOCK_SHORTCUT: &str = "super+shift+KeyL";
#[cfg(not(target_os = "macos"))]
const LOCK_SHORTCUT: &str = "ctrl+shift+KeyL";
#[cfg(target_os = "macos")]
const CAPTURE_SHORTCUT: &str = "super+shift+KeyK";
#[cfg(not(target_os = "macos"))]
const CAPTURE_SHORTCUT: &str = "ctrl+shift+KeyK";
#[cfg(target_os = "macos")]
const ASK_SHORTCUT: &str = "super+shift+KeyJ";
#[cfg(not(target_os = "macos"))]
const ASK_SHORTCUT: &str = "ctrl+shift+KeyJ";
#[cfg(target_os = "macos")]
const PANIC_SHORTCUT: &str = "super+shift+KeyX";
#[cfg(not(target_os = "macos"))]
const PANIC_SHORTCUT: &str = "ctrl+shift+KeyX";

/// Windows of the app: the caption overlay, the AI answer card and Settings.
const WINDOWS: [&str; 3] = ["main", "assistant", "settings"];

/// Payload of the `caption` event.
#[derive(Clone, Serialize)]
struct CaptionEvent {
    source: Source,
    text: String,
    is_final: bool,
    speaker: Option<String>,
}

/// Payload of the `level` event: input loudness for the overlay's meter.
#[derive(Clone, Serialize)]
struct LevelEvent {
    source: Source,
    /// Peak amplitude over the last ~100 ms, 0..1.
    level: f32,
}

/// Payload of the `status` event.
#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
enum Status {
    Loading { model: String },
    Ready { model: String, speakers: bool },
    Error { message: String },
}

#[derive(Serialize)]
struct StartInfo {
    devices: Vec<String>,
    transcript: Option<String>,
    speakers: bool,
}

struct Pipeline {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

type SharedTranscript = Arc<Mutex<Transcript>>;

#[derive(Default)]
struct AppState {
    recognizer: Mutex<Option<asr::SharedRecognizer>>,
    speaker_extractor: Mutex<Option<Arc<SpeakerEmbeddingExtractor>>>,
    status: Mutex<Option<Status>>,
    pipelines: Mutex<Vec<Pipeline>>,
    transcript: Mutex<Option<SharedTranscript>>,
    click_through: AtomicBool,
    /// Set by the panic button: everything is hidden until it is pressed again.
    panicked: AtomicBool,
    /// Startup problems worth showing in the overlay (e.g. a taken hotkey).
    notices: Mutex<Vec<String>>,
}

fn set_status(app: &AppHandle, status: Status) {
    *app.state::<AppState>().status.lock().unwrap() = Some(status.clone());
    let _ = app.emit("status", status);
}

/// Where to look for models, in priority order.
fn model_search_dirs(app: &AppHandle) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("EARSHOT_MODEL_DIR") {
        dirs.push(PathBuf::from(dir));
    }
    if let Ok(dir) = app.path().app_data_dir() {
        dirs.push(dir.join("models"));
    }
    if let Ok(dir) = app.path().resource_dir() {
        dirs.push(dir.join("models"));
    }
    // Development checkout: <repo>/models
    #[cfg(debug_assertions)]
    dirs.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("models"),
    );
    dirs
}

/// `Documents/Earshot`: transcripts, and scenarios in `Scenarios/`. The app was called
/// Live Captions before 1.0 went public; its old folder is moved here once.
fn documents_home(app: &AppHandle) -> PathBuf {
    let docs = app
        .path()
        .document_dir()
        .or_else(|_| app.path().home_dir())
        .unwrap_or_else(|_| PathBuf::from("."));
    let home = docs.join("Earshot");
    let old = docs.join("Live Captions");
    if !home.exists() && old.is_dir() {
        match std::fs::rename(&old, &home) {
            Ok(()) => log::info!("moved {} to {}", old.display(), home.display()),
            Err(e) => log::warn!("cannot move {}: {e}", old.display()),
        }
    }
    home
}

fn transcripts_dir(app: &AppHandle) -> PathBuf {
    documents_home(app)
}

/// Where a downloaded multilingual model goes.
fn download_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .app_data_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("models")
}

fn find_multi(app: &AppHandle) -> Option<(PathBuf, PathBuf)> {
    model_search_dirs(app)
        .iter()
        .find_map(|d| asr::find_multi_model(d))
}

/// Loads the speech engine for the configured language (plus the speaker
/// model once) on a background thread; status events tell the UI.
fn load_models_in_background(app: AppHandle) {
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        *state.recognizer.lock().unwrap() = None;
        let searched = model_search_dirs(&app);
        let multi = app.state::<ai::Ai>().config().speech_language == "multi";
        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 4) as i32)
            .unwrap_or(2);

        let loaded = if multi {
            match find_multi(&app) {
                Some((model_dir, vad)) => {
                    set_status(
                        &app,
                        Status::Loading {
                            model: "Multilingual (Parakeet TDT v3)".into(),
                        },
                    );
                    asr::load_offline(&model_dir, &vad, threads).map(|e| {
                        (
                            asr::Engine::Offline(e),
                            "Multilingual · Parakeet TDT v3".to_string(),
                        )
                    })
                }
                None => Err(anyhow::anyhow!(
                    "The Ukrainian / multilingual model isn't downloaded yet — open Settings → General"
                )),
            }
        } else {
            match searched.iter().find_map(|d| asr::find_model_dir(d)) {
                Some(model_dir) => {
                    let name = model_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    set_status(
                        &app,
                        Status::Loading {
                            model: name.clone(),
                        },
                    );
                    asr::load_recognizer(&model_dir, threads)
                        .map(|r| (asr::Engine::Streaming(r), name))
                }
                None => {
                    let list: Vec<String> =
                        searched.iter().map(|d| d.display().to_string()).collect();
                    Err(anyhow::anyhow!(
                        "No model found. Looked in: {}",
                        list.join("; ")
                    ))
                }
            }
        };
        let (engine, model) = match loaded {
            Ok(x) => x,
            Err(e) => {
                log::error!("model load failed: {e:#}");
                set_status(
                    &app,
                    Status::Error {
                        message: format!("{e:#}"),
                    },
                );
                return;
            }
        };
        *state.recognizer.lock().unwrap() = Some(Arc::new(engine));

        // Speaker identification is optional: missing model just disables it.
        if state.speaker_extractor.lock().unwrap().is_none() {
            let extractor = searched
                .iter()
                .find_map(|d| speakers::find_model(d))
                .and_then(|path| match speakers::load_extractor(&path) {
                    Ok(x) => Some(Arc::new(x)),
                    Err(e) => {
                        log::warn!("speaker model not loaded: {e:#}");
                        None
                    }
                });
            *state.speaker_extractor.lock().unwrap() = extractor;
        }
        let has_speakers = state.speaker_extractor.lock().unwrap().is_some();

        log::info!("models ready: {model}, speakers: {has_speakers}, threads: {threads}");
        set_status(
            &app,
            Status::Ready {
                model,
                speakers: has_speakers,
            },
        );
    });
}

#[derive(Serialize)]
struct SpeechModels {
    language: String,
    multi_installed: bool,
    downloading: bool,
    download_mb: u64,
}

#[tauri::command]
fn speech_models(app: AppHandle, ai: State<ai::Ai>) -> SpeechModels {
    SpeechModels {
        language: ai.config().speech_language,
        multi_installed: find_multi(&app).is_some(),
        downloading: models::is_running(),
        download_mb: models::APPROX_BYTES / 1_000_000,
    }
}

#[tauri::command]
fn download_multi_model(app: AppHandle) {
    let dir = download_dir(&app);
    let report_app = app.clone();
    models::download_multi(dir, move |p| {
        let done = matches!(p, models::Progress::Done);
        let _ = report_app.emit("model-download", p);
        if done && report_app.state::<ai::Ai>().config().speech_language == "multi" {
            load_models_in_background(report_app.clone());
        }
    });
}

/// Switches the speech language: "en" (streaming English) or "multi".
#[tauri::command]
fn set_speech_language(
    app: AppHandle,
    state: State<AppState>,
    ai: State<ai::Ai>,
    language: String,
) -> Result<(), String> {
    if language != "en" && language != "multi" {
        return Err("unknown language".into());
    }
    let mut config = ai.config();
    if config.speech_language == language {
        return Ok(());
    }
    config.speech_language = language;
    ai.set_config(config).map_err(|e| format!("{e:#}"))?;
    let _ = app.emit("ai-config", ai.config());
    stop_all(&state);
    let _ = app.emit("panic", ()); // resets the overlay to "not running"
    load_models_in_background(app.clone());
    Ok(())
}

fn stop_all(state: &AppState) {
    let pipelines: Vec<Pipeline> = state.pipelines.lock().unwrap().drain(..).collect();
    for p in &pipelines {
        p.stop.store(true, Ordering::Relaxed);
    }
    for p in pipelines {
        let _ = p.handle.join();
    }
    *state.transcript.lock().unwrap() = None;
}

/// 6 s of digital silence from the microphone (level ticks are 100 ms apart).
const MIC_SILENT_TICKS: u32 = 60;
#[cfg(target_os = "macos")]
const MIC_SILENT_NOTICE: &str = "The microphone gives no sound. Allow Earshot in System Settings → Privacy & Security → Microphone, then restart it.";
#[cfg(not(target_os = "macos"))]
const MIC_SILENT_NOTICE: &str = "The microphone gives no sound. Check that it isn't muted and that apps may use it (Settings → Privacy & security → Microphone).";

struct PipelineOptions {
    source: Source,
    /// Fixed label for every line (e.g. "You" for the mic when both sources run).
    fixed_label: Option<&'static str>,
    diarizer: Option<speakers::Diarizer>,
    transcript: Option<SharedTranscript>,
}

/// Starts capture (its own supervisor thread) plus a recognition thread.
/// Returns the device name.
fn start_pipeline(
    app: &AppHandle,
    recognizer: asr::SharedRecognizer,
    opts: PipelineOptions,
) -> Result<(Pipeline, String), String> {
    let stop = Arc::new(AtomicBool::new(false));
    // ~10 s of audio chunks of headroom before we start dropping.
    let (tx, rx) = crossbeam_channel::bounded::<asr::AudioChunk>(1000);
    let source = opts.source;
    let notice_app = app.clone();
    let level = Arc::new(AtomicU32::new(0));
    let device = audio::spawn_capture(source, tx, stop.clone(), level.clone(), move |name| {
        let _ = notice_app.emit("notice", format!("Audio switched to {name}"));
    })
    .map_err(|e| format!("{e:#}"))?;
    log::info!("{source:?} capture started on '{device}'");

    // Level meter: ~10 updates per second while capturing.
    let level_app = app.clone();
    let level_stop = stop.clone();
    std::thread::spawn(move || {
        // A microphone that delivers exact zeros is blocked (macOS privacy settings)
        // or muted, never just quiet: say so once instead of showing no captions.
        let mut silent_ticks = 0u32;
        while !level_stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let peak = f32::from_bits(level.swap(0, Ordering::Relaxed)).min(1.0);
            if source == Source::Mic && silent_ticks != u32::MAX {
                silent_ticks = if peak == 0.0 {
                    silent_ticks + 1
                } else {
                    u32::MAX
                };
                if silent_ticks == MIC_SILENT_TICKS {
                    silent_ticks = u32::MAX;
                    log::warn!("microphone delivers only silence");
                    let _ = level_app.emit("notice", MIC_SILENT_NOTICE.to_string());
                }
            }
            let _ = level_app.emit(
                "level",
                LevelEvent {
                    source,
                    level: peak,
                },
            );
        }
    });

    let app = app.clone();
    let thread_stop = stop.clone();
    let handle = std::thread::spawn(move || {
        let PipelineOptions {
            source,
            fixed_label,
            mut diarizer,
            transcript,
        } = opts;

        // Hesitations and `<unk>` out, the user's terms in.
        let polish = |text: &str| {
            let text = text::clean(text)?;
            let terms = text::Terms::parse(&app.state::<ai::Ai>().config().term_fixes);
            Some(terms.apply(&text))
        };
        asr::run_engine(&recognizer, rx, &thread_stop, |c| {
            if !c.is_final {
                let _ = app.emit(
                    "caption",
                    CaptionEvent {
                        source,
                        text: polish(&c.text).unwrap_or_default(),
                        is_final: false,
                        speaker: None,
                    },
                );
                return;
            }
            // A finished line may be split between several speakers.
            let parts: Vec<(String, Option<String>)> = match (fixed_label, diarizer.as_mut()) {
                (Some(label), _) => vec![(c.text, Some(label.to_string()))],
                (None, Some(d)) => d
                    .process_line(&c.text, &c.audio, &c.tokens, &c.token_times)
                    .into_iter()
                    .map(|s| (s.text, s.speaker))
                    .collect(),
                (None, None) => vec![(c.text, None)],
            };
            for (text, speaker) in parts {
                let Some(text) = polish(&text) else { continue };
                if let Some(t) = &transcript {
                    t.lock().unwrap().append(speaker.as_deref(), &text);
                }
                let who = match (&speaker, source) {
                    (Some(s), _) => s.clone(),
                    (None, Source::Mic) => "You".to_string(),
                    (None, Source::System) => "Speaker".to_string(),
                };
                app.state::<ai::Ai>()
                    .on_final_line(&app, &who, &text, source == Source::Mic);
                let _ = app.emit(
                    "caption",
                    CaptionEvent {
                        source,
                        text,
                        is_final: true,
                        speaker,
                    },
                );
            }
        });
    });

    Ok((Pipeline { stop, handle }, device))
}

#[tauri::command]
fn start(
    app: AppHandle,
    state: State<AppState>,
    sources: Vec<Source>,
    speakers: bool,
    save: bool,
) -> Result<StartInfo, String> {
    let recognizer = state
        .recognizer
        .lock()
        .unwrap()
        .clone()
        .ok_or("Model is not loaded yet")?;
    stop_all(&state);
    app.state::<ai::Ai>().clear_transcript();

    let extractor = if speakers {
        state.speaker_extractor.lock().unwrap().clone()
    } else {
        None
    };
    let transcript = if save {
        let t = Transcript::create(&transcripts_dir(&app)).map_err(|e| format!("{e:#}"))?;
        Some(Arc::new(Mutex::new(t)))
    } else {
        None
    };
    *state.transcript.lock().unwrap() = transcript.clone();

    let both = sources.len() > 1;
    let mut devices = Vec::new();
    let mut started = Vec::new();
    for source in sources {
        let fixed_label = match (both, source) {
            (true, Source::Mic) => Some("You"),
            (true, Source::System) if extractor.is_none() => Some("Them"),
            _ => None,
        };
        let diarizer = match fixed_label {
            None => extractor.clone().map(speakers::Diarizer::new),
            Some(_) => None,
        };
        let opts = PipelineOptions {
            source,
            fixed_label,
            diarizer,
            transcript: transcript.clone(),
        };
        match start_pipeline(&app, recognizer.clone(), opts) {
            Ok((pipeline, device)) => {
                started.push(pipeline);
                devices.push(device);
            }
            Err(e) => {
                log::warn!("{source:?} start failed: {e}");
                state.pipelines.lock().unwrap().extend(started);
                stop_all(&state);
                let what = match source {
                    Source::Mic => "Microphone",
                    Source::System => "System audio",
                };
                return Err(format!("{what}: {e}"));
            }
        }
    }
    state.pipelines.lock().unwrap().extend(started);

    Ok(StartInfo {
        devices,
        transcript: transcript.map(|t| t.lock().unwrap().path().display().to_string()),
        speakers: extractor.is_some(),
    })
}

#[tauri::command]
fn stop(state: State<AppState>) {
    stop_all(&state);
}

#[tauri::command]
fn get_status(state: State<AppState>) -> Option<Status> {
    state.status.lock().unwrap().clone()
}

/// `EARSHOT_AUTOSTART=1` starts captions as soon as the model is ready
/// (for automated checks and kiosk-style use).
#[tauri::command]
fn autostart_requested() -> bool {
    std::env::var("EARSHOT_AUTOSTART").is_ok_and(|v| v == "1")
}

#[tauri::command]
fn take_notices(state: State<AppState>) -> Vec<String> {
    std::mem::take(&mut *state.notices.lock().unwrap())
}

/// Opens the transcripts folder (or highlights the current file in it).
#[tauri::command]
fn open_transcripts(app: AppHandle, state: State<AppState>) -> Result<(), String> {
    let current = state
        .transcript
        .lock()
        .unwrap()
        .as_ref()
        .map(|t| t.lock().unwrap().path().to_path_buf());
    let opener = app.opener();
    match current {
        Some(file) => opener.reveal_item_in_dir(file),
        None => {
            let dir = transcripts_dir(&app);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            opener.open_path(dir.to_string_lossy(), None::<&str>)
        }
    }
    .map_err(|e| e.to_string())
}

/// Click-through mode: the overlay ignores the mouse so you can click what is behind it.
fn set_click_through_impl(app: &AppHandle, enabled: bool) {
    if let Some(window) = app.get_webview_window("main")
        && let Err(e) = window.set_ignore_cursor_events(enabled)
    {
        log::warn!("set_ignore_cursor_events failed: {e}");
        return;
    }
    app.state::<AppState>()
        .click_through
        .store(enabled, Ordering::Relaxed);
    let _ = app.emit("click-through", enabled);
}

fn toggle_click_through(app: &AppHandle) {
    let current = app
        .state::<AppState>()
        .click_through
        .load(Ordering::Relaxed);
    set_click_through_impl(app, !current);
}

#[tauri::command]
fn set_click_through(app: AppHandle, enabled: bool) {
    set_click_through_impl(&app, enabled);
}

fn toggle_visibility(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(true) {
            let _ = window.hide();
        } else {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

/// First launch: put the overlay at the bottom centre of the screen, where
/// subtitles usually are. Later launches restore the saved position.
fn place_on_first_run(app: &tauri::App) {
    let saved = app
        .path()
        .app_config_dir()
        .map(|d| d.join(tauri_plugin_window_state::DEFAULT_FILENAME).exists())
        .unwrap_or(false);
    let Some(window) = app.get_webview_window("main") else {
        return;
    };
    if saved {
        return;
    }
    let (Ok(Some(monitor)), Ok(size)) = (window.current_monitor(), window.outer_size()) else {
        return;
    };
    let area = monitor.work_area();
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = area.position.y + area.size.height as i32
        - size.height as i32
        - (48.0 * monitor.scale_factor()) as i32;
    let _ = window.set_position(tauri::PhysicalPosition::new(x, y.max(area.position.y)));
}

/// Registers the global hotkeys; a hotkey taken by another app is reported, not fatal.
fn register_shortcuts(app: &tauri::App, shortcuts: &[(Shortcut, String)]) {
    for (shortcut, label) in shortcuts {
        if let Err(e) = app.global_shortcut().register(*shortcut) {
            log::warn!("hotkey {label} unavailable: {e}");
            app.state::<AppState>()
                .notices
                .lock()
                .unwrap()
                .push(format!("Hotkey {label} is used by another app"));
        }
    }
}

/// "ctrl+shift+KeyL" -> "Ctrl+Shift+L" (Cmd on macOS).
fn hotkey_label(spec: &str) -> String {
    spec.split('+')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_string(),
            "super" => "Cmd".to_string(),
            "shift" => "Shift".to_string(),
            key => key.trim_start_matches("Key").to_string(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    let lock = MenuItem::with_id(
        app,
        "lock",
        "Lock / unlock overlay",
        true,
        Some("CmdOrCtrl+Shift+L"),
    )?;
    let capture = MenuItem::with_id(
        app,
        "capture",
        "Start / stop captions",
        true,
        Some("CmdOrCtrl+Shift+K"),
    )?;
    let ask = MenuItem::with_id(
        app,
        "ask",
        "Suggest a reply (AI)",
        true,
        Some("CmdOrCtrl+Shift+J"),
    )?;
    let panic = MenuItem::with_id(
        app,
        "panic",
        "Panic: stop and hide everything",
        true,
        Some("CmdOrCtrl+Shift+X"),
    )?;
    let show = MenuItem::with_id(app, "show", "Show / hide overlay", true, None::<&str>)?;
    let folder = MenuItem::with_id(app, "folder", "Open transcripts folder", true, None::<&str>)?;
    let settings = MenuItem::with_id(
        app,
        "settings",
        "Settings and scenarios…",
        true,
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(
        app,
        &[
            &lock, &capture, &ask, &panic, &sep, &show, &folder, &settings, &sep2, &quit,
        ],
    )?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Earshot")
        .menu(&menu)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "lock" => toggle_click_through(app),
            "capture" => {
                let _ = app.emit("toggle-capture", ());
            }
            "show" => toggle_visibility(app),
            "folder" => {
                let _ = open_transcripts(app.clone(), app.state::<AppState>());
            }
            "ask" => ask_from_hotkey(app),
            "panic" => panic_button(app),
            "settings" => show_settings(app),
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/* ---------------------------------------------------- AI & scenarios -- */

fn ask_from_hotkey(app: &AppHandle) {
    if let Err(e) = app.state::<ai::Ai>().ask_now(app) {
        let _ = app.emit("notice", format!("{e:#}"));
    }
}

/// Panic button: stop listening, abort the AI, wipe what is on screen and hide
/// every window at once. Pressing it again brings the caption overlay back.
fn panic_button(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.panicked.swap(true, Ordering::SeqCst) {
        state.panicked.store(false, Ordering::SeqCst);
        if let Some(w) = app.get_webview_window("main") {
            let _ = w.show();
        }
        return;
    }
    for label in WINDOWS {
        if let Some(w) = app.get_webview_window(label) {
            let _ = w.hide();
        }
    }
    stop_all(&state);
    app.state::<ai::Ai>().cancel();
    let _ = app.emit("panic", ());
    log::info!("panic button: captions stopped, windows hidden");
}

#[tauri::command]
fn panic(app: AppHandle) {
    panic_button(&app);
}

fn show_settings(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Keeps every window out of screenshots, recordings and screen sharing
/// (Windows: WDA_EXCLUDEFROMCAPTURE, macOS: NSWindowSharingNone).
fn apply_capture_protection(app: &AppHandle, hidden: bool) {
    for label in WINDOWS {
        if let Some(w) = app.get_webview_window(label)
            && let Err(e) = w.set_content_protected(hidden)
        {
            log::warn!("content protection on {label}: {e}");
        }
    }
}

fn scenarios_dir(app: &AppHandle) -> PathBuf {
    scenarios::dir(&documents_home(app))
}

#[tauri::command]
fn ai_get_config(ai: State<ai::Ai>) -> ai::Config {
    ai.config()
}

#[tauri::command]
fn ai_set_config(app: AppHandle, ai: State<ai::Ai>, config: ai::Config) -> Result<(), String> {
    let hide = config.hide_from_capture;
    ai.set_config(config).map_err(|e| format!("{e:#}"))?;
    apply_capture_protection(&app, hide);
    let _ = app.emit("ai-config", ai.config());
    Ok(())
}

#[tauri::command]
fn ai_key_status(ai: State<ai::Ai>, provider: ai::Provider) -> ai::KeyStatus {
    ai.key_status(provider)
}

#[tauri::command]
fn ai_set_key(
    ai: State<ai::Ai>,
    provider: ai::Provider,
    key: String,
) -> Result<ai::KeyStatus, String> {
    ai.set_key(provider, &key).map_err(|e| format!("{e:#}"))?;
    Ok(ai.key_status(provider))
}

#[tauri::command]
fn ai_clear_key(ai: State<ai::Ai>, provider: ai::Provider) -> Result<ai::KeyStatus, String> {
    ai.clear_key(provider).map_err(|e| format!("{e:#}"))?;
    Ok(ai.key_status(provider))
}

/// Validates the saved key against the provider's free list-models endpoint.
#[tauri::command]
async fn ai_test_key(app: AppHandle, provider: ai::Provider) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || app.state::<ai::Ai>().test_key(provider))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn ai_ask_now(app: AppHandle, ai: State<ai::Ai>) -> Result<(), String> {
    ai.ask_now(&app).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn ai_usage(ai: State<ai::Ai>) -> ai::Usage {
    ai.usage()
}

#[tauri::command]
fn scenarios_list(app: AppHandle) -> Result<Vec<scenarios::ScenarioInfo>, String> {
    scenarios::list(&scenarios_dir(&app)).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn scenario_read(app: AppHandle, name: String) -> Result<String, String> {
    scenarios::read(&scenarios_dir(&app), &name).map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn scenario_save(
    app: AppHandle,
    ai: State<ai::Ai>,
    name: String,
    content: String,
    old_name: Option<String>,
) -> Result<String, String> {
    let saved = scenarios::write(&scenarios_dir(&app), &name, &content, old_name.as_deref())
        .map_err(|e| format!("{e:#}"))?;
    // Keep the active scenario pointing at a renamed file.
    let mut config = ai.config();
    if old_name.is_some() && config.scenario == old_name {
        config.scenario = Some(saved.clone());
        ai.set_config(config).map_err(|e| format!("{e:#}"))?;
        let _ = app.emit("ai-config", ai.config());
    }
    Ok(saved)
}

#[tauri::command]
fn scenario_delete(app: AppHandle, ai: State<ai::Ai>, name: String) -> Result<(), String> {
    scenarios::delete(&scenarios_dir(&app), &name).map_err(|e| format!("{e:#}"))?;
    let mut config = ai.config();
    if config.scenario.as_deref() == Some(name.as_str()) {
        config.scenario = None;
        ai.set_config(config).map_err(|e| format!("{e:#}"))?;
        let _ = app.emit("ai-config", ai.config());
    }
    Ok(())
}

#[tauri::command]
fn scenario_template() -> &'static str {
    scenarios::TEMPLATE
}

#[tauri::command]
fn open_scenarios_folder(app: AppHandle) -> Result<(), String> {
    let dir = scenarios_dir(&app);
    scenarios::ensure(&dir).map_err(|e| format!("{e:#}"))?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    show_settings(&app);
}

#[tauri::command]
fn open_url(app: AppHandle, url: String) -> Result<(), String> {
    // Only the pages the Settings window links to.
    const ALLOWED: [&str; 4] = [
        "https://platform.claude.com/",
        "https://console.anthropic.com/",
        "https://platform.openai.com/",
        "https://aistudio.google.com/",
    ];
    if !ALLOWED.iter().any(|p| url.starts_with(p)) {
        return Err("blocked".into());
    }
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let lock_shortcut: Shortcut = LOCK_SHORTCUT.parse().expect("valid shortcut");
    let capture_shortcut: Shortcut = CAPTURE_SHORTCUT.parse().expect("valid shortcut");
    let ask_shortcut: Shortcut = ASK_SHORTCUT.parse().expect("valid shortcut");
    let panic_shortcut: Shortcut = PANIC_SHORTCUT.parse().expect("valid shortcut");

    let shortcuts = vec![
        (lock_shortcut, hotkey_label(LOCK_SHORTCUT)),
        (capture_shortcut, hotkey_label(CAPTURE_SHORTCUT)),
        (ask_shortcut, hotkey_label(ASK_SHORTCUT)),
        (panic_shortcut, hotkey_label(PANIC_SHORTCUT)),
    ];

    tauri::Builder::default()
        // Must be first: a second launch just brings the running overlay forward.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(
            tauri_plugin_log::Builder::new()
                .level(log::LevelFilter::Info)
                .max_file_size(2_000_000)
                .build(),
        )
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(StateFlags::POSITION | StateFlags::SIZE)
                .build(),
        )
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state != ShortcutState::Pressed {
                        return;
                    }
                    if *shortcut == lock_shortcut {
                        toggle_click_through(app);
                    } else if *shortcut == capture_shortcut {
                        let _ = app.emit("toggle-capture", ());
                    } else if *shortcut == ask_shortcut {
                        ask_from_hotkey(app);
                    } else if *shortcut == panic_shortcut {
                        panic_button(app);
                    }
                })
                .build(),
        )
        .manage(AppState::default())
        .setup(move |app| {
            log::info!("Earshot {} starting", app.package_info().version);
            let handle = app.handle().clone();
            let config_dir = handle
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| PathBuf::from("."));
            let ai = ai::Ai::new(config_dir, scenarios_dir(&handle));
            let hide = ai.config().hide_from_capture;
            app.manage(ai);
            apply_capture_protection(&handle, hide);
            register_shortcuts(app, &shortcuts);
            place_on_first_run(app);
            setup_tray(app)?;
            load_models_in_background(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            start,
            stop,
            get_status,
            take_notices,
            autostart_requested,
            open_transcripts,
            set_click_through,
            ai_get_config,
            ai_set_config,
            ai_key_status,
            ai_set_key,
            ai_clear_key,
            ai_test_key,
            ai_ask_now,
            ai_usage,
            scenarios_list,
            scenario_read,
            scenario_save,
            scenario_delete,
            scenario_template,
            open_scenarios_folder,
            open_settings,
            open_url,
            panic,
            speech_models,
            download_multi_model,
            set_speech_language,
            quit
        ])
        // The answer card and Settings hide instead of closing, so they reopen instantly.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event
                && window.label() != "main"
            {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_all(&app.state::<AppState>());
            }
        });
}
