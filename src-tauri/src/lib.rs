// asr and speakers are public for examples/eval.rs.
pub mod asr;
mod audio;
pub mod speakers;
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
    if let Some(dir) = std::env::var_os("LIVE_CAPTIONS_MODEL_DIR") {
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
    dirs.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("models"));
    dirs
}

fn transcripts_dir(app: &AppHandle) -> PathBuf {
    app.path()
        .document_dir()
        .or_else(|_| app.path().home_dir())
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("Live Captions")
}

fn load_models_in_background(app: AppHandle) {
    std::thread::spawn(move || {
        let searched = model_search_dirs(&app);
        let Some(model_dir) = searched.iter().find_map(|d| asr::find_model_dir(d)) else {
            let list: Vec<String> = searched.iter().map(|d| d.display().to_string()).collect();
            log::error!("no model found in {list:?}");
            set_status(
                &app,
                Status::Error {
                    message: format!("No model found. Looked in: {}", list.join("; ")),
                },
            );
            return;
        };
        let model = model_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        set_status(&app, Status::Loading { model: model.clone() });

        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(1, 4) as i32)
            .unwrap_or(2);
        let recognizer = match asr::load_recognizer(&model_dir, threads) {
            Ok(r) => r,
            Err(e) => {
                log::error!("model load failed: {e:#}");
                set_status(&app, Status::Error { message: format!("{e:#}") });
                return;
            }
        };
        let state = app.state::<AppState>();
        *state.recognizer.lock().unwrap() = Some(Arc::new(recognizer));

        // Speaker identification is optional: missing model just disables it.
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
        let has_speakers = extractor.is_some();
        *state.speaker_extractor.lock().unwrap() = extractor;

        log::info!("models ready: {model}, speakers: {has_speakers}, threads: {threads}");
        set_status(&app, Status::Ready { model, speakers: has_speakers });
    });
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
        while !level_stop.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let peak = f32::from_bits(level.swap(0, Ordering::Relaxed)).min(1.0);
            let _ = level_app.emit("level", LevelEvent { source, level: peak });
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

        asr::run(&recognizer, rx, &thread_stop, |c| {
            if !c.is_final {
                let _ = app.emit(
                    "caption",
                    CaptionEvent {
                        source,
                        text: c.text,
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
                if let Some(t) = &transcript {
                    t.lock().unwrap().append(speaker.as_deref(), &text);
                }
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

/// `LIVE_CAPTIONS_AUTOSTART=1` starts captions as soon as the model is ready
/// (for automated checks and kiosk-style use).
#[tauri::command]
fn autostart_requested() -> bool {
    std::env::var("LIVE_CAPTIONS_AUTOSTART").is_ok_and(|v| v == "1")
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
    if let Some(window) = app.get_webview_window("main") {
        if let Err(e) = window.set_ignore_cursor_events(enabled) {
            log::warn!("set_ignore_cursor_events failed: {e}");
            return;
        }
    }
    app.state::<AppState>()
        .click_through
        .store(enabled, Ordering::Relaxed);
    let _ = app.emit("click-through", enabled);
}

fn toggle_click_through(app: &AppHandle) {
    let current = app.state::<AppState>().click_through.load(Ordering::Relaxed);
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
    let Some(window) = app.get_webview_window("main") else { return };
    if saved {
        return;
    }
    let (Ok(Some(monitor)), Ok(size)) = (window.current_monitor(), window.outer_size()) else {
        return;
    };
    let area = monitor.work_area();
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = area.position.y + area.size.height as i32 - size.height as i32 - (48.0 * monitor.scale_factor()) as i32;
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
    let lock = MenuItem::with_id(app, "lock", "Lock / unlock overlay", true, Some("CmdOrCtrl+Shift+L"))?;
    let capture = MenuItem::with_id(app, "capture", "Start / stop captions", true, Some("CmdOrCtrl+Shift+K"))?;
    let show = MenuItem::with_id(app, "show", "Show / hide overlay", true, None::<&str>)?;
    let folder = MenuItem::with_id(app, "folder", "Open transcripts folder", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&lock, &capture, &show, &folder, &sep, &quit])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Live Captions")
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
            "quit" => app.exit(0),
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let lock_shortcut: Shortcut = LOCK_SHORTCUT.parse().expect("valid shortcut");
    let capture_shortcut: Shortcut = CAPTURE_SHORTCUT.parse().expect("valid shortcut");

    let shortcuts = vec![
        (lock_shortcut, hotkey_label(LOCK_SHORTCUT)),
        (capture_shortcut, hotkey_label(CAPTURE_SHORTCUT)),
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
                    }
                })
                .build(),
        )
        .manage(AppState::default())
        .setup(move |app| {
            log::info!("Live Captions {} starting", app.package_info().version);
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
            set_click_through
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                stop_all(&app.state::<AppState>());
            }
        });
}
