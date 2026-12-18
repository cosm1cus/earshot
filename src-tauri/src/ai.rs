//! AI reply suggestions: Anthropic Claude, OpenAI (or any OpenAI-compatible
//! endpoint) and Google Gemini, all over raw HTTP with streaming.
//!
//! Token discipline — the assistant must not fire on every word:
//! - Manual by default: a button or hotkey asks for one suggestion.
//! - Auto mode reacts only to a finished line from someone else that reads like
//!   a question, with a cooldown, never while a request is running, and lets the
//!   model answer `SKIP` (hidden) when the question isn't for the user.
//! - Only the recent transcript is sent (character budget), the scenario sits in
//!   a cached system prompt (Anthropic), answers are kept short, usage is tracked.
//!
//! API keys live in the OS credential store and never reach the webview.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager};

const ANTHROPIC_URL: &str = "https://api.anthropic.com/v1";
const ANTHROPIC_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const OPENAI_URL: &str = "https://api.openai.com/v1";
const GEMINI_URL: &str = "https://generativelanguage.googleapis.com/v1beta";
const KEY_SERVICE: &str = "Earshot";

/// Transcript sent with each request: the most recent lines up to this size.
const CONTEXT_CHARS: usize = 6_000;
const CONTEXT_MAX_AGE: Duration = Duration::from_secs(8 * 60);
const MAX_LINES: usize = 400;
/// Minimum gap between two automatic requests.
const AUTO_COOLDOWN: Duration = Duration::from_secs(20);

/* ------------------------------------------------------------- config -- */

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Manual,
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Openai,
    Gemini,
}

impl Provider {
    fn key_user(self) -> &'static str {
        match self {
            Provider::Anthropic => "anthropic-api-key",
            Provider::Openai => "openai-api-key",
            Provider::Gemini => "gemini-api-key",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Screenshot {
    /// Never attach a screenshot.
    Off,
    /// Only when the user asks (button / hotkey).
    Manual,
    /// Also on automatic suggestions.
    Always,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub provider: Provider,
    /// Anthropic model id.
    pub model: String,
    pub openai_base_url: String,
    pub openai_model: String,
    pub gemini_base_url: String,
    pub gemini_model: String,
    pub mode: Mode,
    /// "brief" | "detailed"
    pub length: String,
    /// "auto" (language of the call) | "en" | "uk"
    pub language: String,
    pub scenario: Option<String>,
    pub screenshot: Screenshot,
    /// Keep every window out of screenshots and screen sharing.
    pub hide_from_capture: bool,
    /// Speech recognition language: "en" (streaming English) | "multi" (Ukrainian and other languages).
    pub speech_language: String,
    /// Term dictionary applied to captions, one `variants → term` rule per line (see `text::Terms`).
    pub term_fixes: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: Provider::Anthropic,
            model: "claude-opus-5-5".into(),
            openai_base_url: OPENAI_URL.into(),
            openai_model: String::new(),
            gemini_base_url: GEMINI_URL.into(),
            gemini_model: String::new(),
            mode: Mode::Manual,
            length: "brief".into(),
            language: "auto".into(),
            scenario: None,
            screenshot: Screenshot::Manual,
            hide_from_capture: true,
            speech_language: "en".into(),
            term_fixes: String::new(),
        }
    }
}

/// $ per million tokens for Claude models: (input, output, cache read). Cache writes cost 1.25x input.
fn anthropic_prices(model: &str) -> (f64, f64, f64) {
    match model {
        "claude-haiku-5-5" => (0.10, 0.50, 0.01),
        "claude-sonnet-5-5" => (2.0, 10.0, 0.10),
        _ => (4.0, 20.0, 0.20), // claude-opus-5-5
    }
}

/// Server-side refusal fallback is available for these models (not Haiku).
fn supports_fallback(model: &str) -> bool {
    matches!(model, "claude-opus-5-5" | "claude-sonnet-5-5")
}

/* -------------------------------------------------------------- state -- */

#[derive(Clone, Default, Serialize)]
pub struct Usage {
    pub requests: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    /// Known only for Claude models; other providers add tokens but no cost.
    pub cost_usd: f64,
}

struct Line {
    at: Instant,
    who: String,
    text: String,
}

pub struct Ai {
    config_path: PathBuf,
    scenarios_dir: PathBuf,
    config: Mutex<Config>,
    keys: Mutex<[Option<String>; 3]>,
    lines: Mutex<VecDeque<Line>>,
    busy: AtomicBool,
    cancel: AtomicBool,
    last_auto: Mutex<Option<Instant>>,
    usage: Mutex<Usage>,
    next_id: AtomicU64,
    http: reqwest::blocking::Client,
}

#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum AiEvent {
    Start {
        id: u64,
        trigger: String,
        question: Option<String>,
        scenario: Option<String>,
        model: String,
        screenshot: bool,
    },
    Delta {
        id: u64,
        text: String,
    },
    Done {
        id: u64,
        usage: Usage,
        cost_usd: Option<f64>,
    },
    Error {
        id: u64,
        message: String,
    },
}

#[derive(Serialize)]
pub struct KeyStatus {
    pub present: bool,
    /// e.g. "sk-ant-…3fA9"
    pub hint: Option<String>,
}

fn slot(p: Provider) -> usize {
    p as usize
}

/// What one request sends, independent of the provider.
struct Prompt {
    system: String,
    user: String,
    image_jpeg_b64: Option<String>,
}

/// Token counts reported by the provider for one request.
#[derive(Default)]
struct Counts {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    refused: bool,
}

impl Ai {
    pub fn new(config_dir: PathBuf, scenarios_dir: PathBuf) -> Self {
        let config_path = config_dir.join("ai.json");
        let config = std::fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let load = |p: Provider| {
            keyring::Entry::new(KEY_SERVICE, p.key_user())
                .and_then(|e| e.get_password())
                .ok()
                .filter(|k| !k.trim().is_empty())
        };
        Self {
            config_path,
            scenarios_dir,
            config: Mutex::new(config),
            keys: Mutex::new([
                load(Provider::Anthropic),
                load(Provider::Openai),
                load(Provider::Gemini),
            ]),
            lines: Mutex::new(VecDeque::new()),
            busy: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            last_auto: Mutex::new(None),
            usage: Mutex::new(Usage::default()),
            next_id: AtomicU64::new(1),
            http: reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(90))
                .build()
                .expect("http client"),
        }
    }

    pub fn config(&self) -> Config {
        self.config.lock().unwrap().clone()
    }

    pub fn set_config(&self, mut config: Config) -> Result<()> {
        config.openai_base_url = config
            .openai_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        config.gemini_base_url = config
            .gemini_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();
        if config.openai_base_url.is_empty() {
            config.openai_base_url = OPENAI_URL.into();
        }
        if config.gemini_base_url.is_empty() {
            config.gemini_base_url = GEMINI_URL.into();
        }
        config.openai_model = config.openai_model.trim().to_string();
        config.gemini_model = config.gemini_model.trim().to_string();
        if let Some(dir) = self.config_path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&self.config_path, serde_json::to_string_pretty(&config)?)?;
        *self.config.lock().unwrap() = config;
        Ok(())
    }

    pub fn usage(&self) -> Usage {
        self.usage.lock().unwrap().clone()
    }

    /// Stops a running request (panic button). No further events are sent for it.
    pub fn cancel(&self) {
        if self.busy.load(Ordering::SeqCst) {
            self.cancel.store(true, Ordering::SeqCst);
        }
        self.clear_transcript();
    }

    /* ---------------------------------------------------------- keys -- */

    fn key(&self, p: Provider) -> Option<String> {
        self.keys.lock().unwrap()[slot(p)].clone()
    }

    /// A local OpenAI-compatible server (Ollama, LM Studio…) may need no key.
    fn has_credentials(&self, config: &Config) -> bool {
        self.key(config.provider).is_some()
            || (config.provider == Provider::Openai
                && !config.openai_base_url.starts_with(OPENAI_URL))
    }

    pub fn key_status(&self, p: Provider) -> KeyStatus {
        let key = self.key(p);
        KeyStatus {
            present: key.is_some(),
            hint: key.map(|k| {
                let tail: String = k
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("{}…{tail}", k.chars().take(6).collect::<String>())
            }),
        }
    }

    pub fn set_key(&self, p: Provider, key: &str) -> Result<()> {
        let key = key.trim();
        if key.len() < 8 || key.contains(char::is_whitespace) {
            return Err(anyhow!("This doesn't look like an API key"));
        }
        if p == Provider::Anthropic && !key.starts_with("sk-ant-") {
            return Err(anyhow!("An Anthropic API key starts with sk-ant-"));
        }
        keyring::Entry::new(KEY_SERVICE, p.key_user())
            .and_then(|e| e.set_password(key))
            .context("cannot save the key in the system credential store")?;
        self.keys.lock().unwrap()[slot(p)] = Some(key.to_string());
        Ok(())
    }

    pub fn clear_key(&self, p: Provider) -> Result<()> {
        if let Ok(entry) = keyring::Entry::new(KEY_SERVICE, p.key_user()) {
            let _ = entry.delete_credential();
        }
        self.keys.lock().unwrap()[slot(p)] = None;
        Ok(())
    }

    /// Checks the key with the provider's (free) list-models endpoint.
    pub fn test_key(&self, p: Provider) -> Result<()> {
        let config = self.config();
        let key = self.key(p);
        let request = match p {
            Provider::Anthropic => self
                .http
                .get(format!("{ANTHROPIC_URL}/models"))
                .header(
                    "x-api-key",
                    key.clone().ok_or_else(|| anyhow!("No API key saved"))?,
                )
                .header("anthropic-version", ANTHROPIC_VERSION),
            Provider::Openai => {
                let mut r = self.http.get(format!("{}/models", config.openai_base_url));
                if let Some(k) = &key {
                    r = r.bearer_auth(k);
                }
                r
            }
            Provider::Gemini => self
                .http
                .get(format!("{}/models", config.gemini_base_url))
                .header(
                    "x-goog-api-key",
                    key.clone().ok_or_else(|| anyhow!("No API key saved"))?,
                ),
        };
        let resp = request.send().context("cannot reach the API")?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            Err(anyhow!(api_error(
                p,
                status,
                &resp.text().unwrap_or_default()
            )))
        }
    }

    /* --------------------------------------------------- transcript -- */

    pub fn clear_transcript(&self) {
        self.lines.lock().unwrap().clear();
    }

    /// Records a finished caption line; may start an automatic suggestion.
    pub fn on_final_line(&self, app: &AppHandle, who: &str, text: &str, from_me: bool) {
        {
            let mut lines = self.lines.lock().unwrap();
            lines.push_back(Line {
                at: Instant::now(),
                who: who.to_string(),
                text: text.to_string(),
            });
            while lines.len() > MAX_LINES {
                lines.pop_front();
            }
        }
        let config = self.config();
        if config.mode != Mode::Auto || from_me || !looks_like_question(text) {
            return;
        }
        if !self.has_credentials(&config) || self.busy.load(Ordering::Relaxed) {
            return;
        }
        {
            let mut last = self.last_auto.lock().unwrap();
            if last.is_some_and(|t| t.elapsed() < AUTO_COOLDOWN) {
                return;
            }
            *last = Some(Instant::now());
        }
        self.start(app.clone(), Some(text.to_string()));
    }

    fn context(&self) -> String {
        let lines = self.lines.lock().unwrap();
        let mut picked: Vec<String> = Vec::new();
        let mut size = 0;
        for line in lines.iter().rev() {
            if line.at.elapsed() > CONTEXT_MAX_AGE && !picked.is_empty() {
                break;
            }
            let row = format!("{}: {}", line.who, line.text);
            size += row.len() + 1;
            if size > CONTEXT_CHARS && !picked.is_empty() {
                break;
            }
            picked.push(row);
        }
        picked.reverse();
        picked.join("\n")
    }

    /* ------------------------------------------------------ request -- */

    /// Manual request from the button or hotkey.
    pub fn ask_now(&self, app: &AppHandle) -> Result<()> {
        let config = self.config();
        if !self.has_credentials(&config) {
            return Err(anyhow!("Add your API key in Settings → AI assistant"));
        }
        if self.busy.load(Ordering::Relaxed) {
            return Err(anyhow!("A suggestion is already being written"));
        }
        let wants_screen = config.screenshot != Screenshot::Off;
        if self.lines.lock().unwrap().is_empty() && !wants_screen {
            return Err(anyhow!("Nothing to answer yet — start captions first"));
        }
        self.start(app.clone(), None);
        Ok(())
    }

    fn start(&self, app: AppHandle, question: Option<String>) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        self.cancel.store(false, Ordering::SeqCst);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            let ai = app.state::<Ai>();
            if let Err(e) = ai.run(&app, id, question)
                && !ai.cancel.load(Ordering::SeqCst)
            {
                log::warn!("AI request failed: {e:#}");
                let _ = app.emit(
                    "ai",
                    AiEvent::Error {
                        id,
                        message: format!("{e:#}"),
                    },
                );
            }
            ai.busy.store(false, Ordering::SeqCst);
        });
    }

    fn system_prompt(&self, config: &Config, with_screen: bool) -> (String, Option<String>) {
        let length = if config.length == "detailed" {
            "Up to 5 sentences, or up to 4 short bullet points when listing."
        } else {
            "At most 2–3 short sentences."
        };
        let language = match config.language.as_str() {
            "uk" => "Answer in Ukrainian.",
            "en" => "Answer in English.",
            _ => "Answer in the language of the conversation.",
        };
        let mut prompt = format!(
            "You are a discreet live assistant helping the user during a call, meeting or interview. \
You receive an automatically transcribed live transcript: it can contain recognition errors and \
speaker labels can be wrong. Lines labelled \"You\" are the user; other labels are other people.

Your job: give the user something they can say right now.
- Write it exactly as the user would say it: first person, natural spoken language, ready to read \
aloud. No preamble such as \"You could say\", no quotes, no headings.
- {length}
- {language}
- Ground the answer in the scenario and the transcript. Never invent specific numbers, names, \
prices or commitments that are not given; use a placeholder like [number] instead.
- If the transcript is garbled, answer the most likely meaning."
        );
        if with_screen {
            prompt.push_str(
                "\n- A screenshot of the user's screen is attached. Use it when it helps (a question, \
code, slide or document shown on screen); otherwise ignore it.",
            );
        }
        let mut scenario_name = None;
        match config.scenario.as_deref() {
            Some(name) => match crate::scenarios::read(&self.scenarios_dir, name) {
                Ok(body) => {
                    prompt.push_str(&format!(
                        "\n\nThe user prepared this scenario for the conversation. Rely on it.\n<scenario name=\"{name}\">\n{}\n</scenario>",
                        body.trim()
                    ));
                    scenario_name = Some(name.to_string());
                }
                Err(e) => log::warn!("scenario '{name}' not loaded: {e:#}"),
            },
            None => prompt.push_str("\n\nNo scenario is set; rely on the transcript."),
        }
        (prompt, scenario_name)
    }

    fn model_label(config: &Config) -> String {
        match config.provider {
            Provider::Anthropic => config.model.clone(),
            Provider::Openai => config.openai_model.clone(),
            Provider::Gemini => config.gemini_model.clone(),
        }
    }

    fn run(&self, app: &AppHandle, id: u64, question: Option<String>) -> Result<()> {
        let config = self.config();
        let auto = question.is_some();
        let model = Self::model_label(&config);
        if model.is_empty() {
            return Err(anyhow!("Set the model name in Settings → AI assistant"));
        }

        let want_screen = match config.screenshot {
            Screenshot::Off => false,
            Screenshot::Manual => !auto,
            Screenshot::Always => true,
        };
        let image = if want_screen {
            let point = app.cursor_position().ok().map(|p| (p.x as i32, p.y as i32));
            match crate::screen::capture_jpeg_base64(point) {
                Ok(b64) => Some(b64),
                Err(e) => {
                    log::warn!("screenshot skipped: {e:#}");
                    let _ = app.emit("notice", format!("Screenshot skipped: {e:#}"));
                    None
                }
            }
        } else {
            None
        };

        let (system, scenario) = self.system_prompt(&config, image.is_some());
        let instruction = match &question {
            Some(q) => format!(
                "Someone just asked: \"{q}\"\nSuggest what I should answer. If this question is not \
addressed to me, or there is nothing useful to add, reply with exactly SKIP."
            ),
            None => {
                "Suggest what I should say next, given where the conversation is now.".to_string()
            }
        };
        let transcript = self.context();
        let transcript = if transcript.is_empty() {
            "(nothing said yet)".to_string()
        } else {
            transcript
        };
        let prompt = Prompt {
            system,
            user: format!("<transcript>\n{transcript}\n</transcript>\n\n{instruction}"),
            image_jpeg_b64: image,
        };

        // A manual request shows the answer window at once; an automatic one
        // waits until the model has decided it is not a SKIP.
        let start_event = AiEvent::Start {
            id,
            trigger: if auto { "question" } else { "manual" }.into(),
            question: question.clone(),
            scenario,
            model: model.clone(),
            screenshot: prompt.image_jpeg_b64.is_some(),
        };
        let announce = |app: &AppHandle| {
            if let Some(w) = app.get_webview_window("assistant") {
                let _ = w.show();
            }
            let _ = app.emit("ai", start_event.clone());
        };
        let mut started = false;
        if !auto {
            announce(app);
            started = true;
        }

        let mut held = String::new(); // auto mode: text held back until it can't be SKIP
        let mut on_text = |text: &str| -> bool {
            if self.cancel.load(Ordering::SeqCst) {
                return false;
            }
            if started {
                let _ = app.emit(
                    "ai",
                    AiEvent::Delta {
                        id,
                        text: text.to_string(),
                    },
                );
                return true;
            }
            held.push_str(text);
            let trimmed = held.trim_start();
            if trimmed.len() >= 5 || !"SKIP".starts_with(trimmed) {
                announce(app);
                started = true;
                let _ = app.emit(
                    "ai",
                    AiEvent::Delta {
                        id,
                        text: std::mem::take(&mut held),
                    },
                );
            }
            true
        };

        let result = match config.provider {
            Provider::Anthropic => self.stream_anthropic(&config, &prompt, &mut on_text),
            Provider::Openai => self.stream_openai(&config, &prompt, &mut on_text),
            Provider::Gemini => self.stream_gemini(&config, &prompt, &mut on_text),
        };
        if self.cancel.load(Ordering::SeqCst) {
            return Ok(());
        }
        let counts = match result {
            Ok(c) => c,
            Err(e) => {
                if !started {
                    announce(app);
                }
                return Err(e);
            }
        };

        let cost = (config.provider == Provider::Anthropic).then(|| {
            let (pin, pout, pcache) = anthropic_prices(&config.model);
            (counts.input as f64 * pin
                + counts.cache_write as f64 * pin * 1.25
                + counts.cache_read as f64 * pcache
                + counts.output as f64 * pout)
                / 1e6
        });
        let total = {
            let mut t = self.usage.lock().unwrap();
            t.requests += 1;
            t.input_tokens += counts.input;
            t.output_tokens += counts.output;
            t.cache_read_tokens += counts.cache_read;
            t.cache_write_tokens += counts.cache_write;
            t.cost_usd += cost.unwrap_or(0.0);
            t.clone()
        };
        log::info!(
            "AI {:?}/{model} {} in={} cache_read={} cache_write={} out={} screen={} cost={cost:?}",
            config.provider,
            if auto { "auto" } else { "manual" },
            counts.input,
            counts.cache_read,
            counts.cache_write,
            counts.output,
            prompt.image_jpeg_b64.is_some()
        );
        if counts.refused && started {
            let _ = app.emit(
                "ai",
                AiEvent::Error {
                    id,
                    message: "The model declined to answer this one.".into(),
                },
            );
        }
        if started {
            let _ = app.emit(
                "ai",
                AiEvent::Done {
                    id,
                    usage: total,
                    cost_usd: cost,
                },
            );
        }
        Ok(())
    }

    /// Reads `data:` lines of a server-sent-event stream; `handle` returns false to stop.
    fn read_sse(
        resp: reqwest::blocking::Response,
        mut handle: impl FnMut(&str) -> Result<bool>,
    ) -> Result<()> {
        for line in BufReader::new(resp).lines() {
            let line = line.context("connection dropped")?;
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            if !handle(data.trim_start())? {
                break;
            }
        }
        Ok(())
    }

    fn check(
        provider: Provider,
        resp: reqwest::blocking::Response,
    ) -> Result<reqwest::blocking::Response> {
        if resp.status().is_success() {
            Ok(resp)
        } else {
            let status = resp.status().as_u16();
            Err(anyhow!(api_error(
                provider,
                status,
                &resp.text().unwrap_or_default()
            )))
        }
    }

    fn stream_anthropic(
        &self,
        config: &Config,
        p: &Prompt,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Counts> {
        let key = self
            .key(Provider::Anthropic)
            .ok_or_else(|| anyhow!("No API key saved"))?;
        let mut content = Vec::new();
        if let Some(img) = &p.image_jpeg_b64 {
            content.push(json!({ "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": img } }));
        }
        content.push(json!({ "type": "text", "text": p.user }));
        let mut body = json!({
            "model": config.model,
            // Includes the model's (adaptive) thinking; the prompt keeps answers short.
            "max_tokens": 3000,
            "stream": true,
            "system": [{ "type": "text", "text": p.system, "cache_control": { "type": "ephemeral" } }],
            "messages": [{ "role": "user", "content": content }],
            // Low effort: quick, cheap suggestions; this is not deep reasoning work.
            "output_config": { "effort": "low" }
        });
        let mut request = self
            .http
            .post(format!("{ANTHROPIC_URL}/messages"))
            .header("x-api-key", key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json");
        if supports_fallback(&config.model) {
            body["fallbacks"] = json!("default");
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }
        let resp = Self::check(
            Provider::Anthropic,
            request
                .json(&body)
                .send()
                .context("cannot reach api.anthropic.com")?,
        )?;

        let mut counts = Counts::default();
        Self::read_sse(resp, |data| {
            let Ok(event) = serde_json::from_str::<Value>(data) else {
                return Ok(true);
            };
            match event["type"].as_str() {
                Some("message_start") => {
                    let u = &event["message"]["usage"];
                    counts.input = u["input_tokens"].as_u64().unwrap_or(0);
                    counts.cache_read = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                    counts.cache_write = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                }
                Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                    return Ok(on_text(event["delta"]["text"].as_str().unwrap_or("")));
                }
                Some("message_delta") => {
                    if let Some(n) = event["usage"]["output_tokens"].as_u64() {
                        counts.output = n;
                    }
                    counts.refused |= event["delta"]["stop_reason"] == "refusal";
                }
                Some("error") => {
                    return Err(anyhow!(
                        event["error"]["message"]
                            .as_str()
                            .unwrap_or("stream error")
                            .to_string()
                    ));
                }
                _ => {}
            }
            Ok(true)
        })?;
        Ok(counts)
    }

    fn stream_openai(
        &self,
        config: &Config,
        p: &Prompt,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Counts> {
        let official = config.openai_base_url.starts_with(OPENAI_URL);
        let user = match &p.image_jpeg_b64 {
            Some(img) => json!([
                { "type": "text", "text": p.user },
                { "type": "image_url", "image_url": { "url": format!("data:image/jpeg;base64,{img}") } }
            ]),
            None => json!(p.user),
        };
        let mut body = json!({
            "model": config.openai_model,
            "stream": true,
            "messages": [
                { "role": "system", "content": p.system },
                { "role": "user", "content": user }
            ]
        });
        if official {
            // OpenAI reports usage at the end of a stream only when asked.
            body["stream_options"] = json!({ "include_usage": true });
            body["max_completion_tokens"] = json!(3000);
        } else {
            body["max_tokens"] = json!(1200);
        }
        let mut request = self
            .http
            .post(format!("{}/chat/completions", config.openai_base_url))
            .json(&body);
        if let Some(key) = self.key(Provider::Openai) {
            request = request.bearer_auth(key);
        }
        let resp = Self::check(
            Provider::Openai,
            request.send().context("cannot reach the OpenAI endpoint")?,
        )?;

        let mut counts = Counts::default();
        Self::read_sse(resp, |data| {
            if data == "[DONE]" {
                return Ok(false);
            }
            let Ok(event) = serde_json::from_str::<Value>(data) else {
                return Ok(true);
            };
            if let Some(msg) = event["error"]["message"].as_str() {
                return Err(anyhow!(msg.to_string()));
            }
            let u = &event["usage"];
            if u.is_object() {
                counts.input = u["prompt_tokens"].as_u64().unwrap_or(0);
                counts.output = u["completion_tokens"].as_u64().unwrap_or(0);
                counts.cache_read = u["prompt_tokens_details"]["cached_tokens"]
                    .as_u64()
                    .unwrap_or(0);
                counts.input = counts.input.saturating_sub(counts.cache_read);
            }
            let choice = &event["choices"][0];
            counts.refused |= choice["finish_reason"] == "content_filter";
            if let Some(text) = choice["delta"]["content"].as_str() {
                return Ok(on_text(text));
            }
            Ok(true)
        })?;
        Ok(counts)
    }

    fn stream_gemini(
        &self,
        config: &Config,
        p: &Prompt,
        on_text: &mut dyn FnMut(&str) -> bool,
    ) -> Result<Counts> {
        let key = self
            .key(Provider::Gemini)
            .ok_or_else(|| anyhow!("No API key saved"))?;
        let mut parts = vec![json!({ "text": p.user })];
        if let Some(img) = &p.image_jpeg_b64 {
            parts.push(json!({ "inlineData": { "mimeType": "image/jpeg", "data": img } }));
        }
        let body = json!({
            "systemInstruction": { "parts": [{ "text": p.system }] },
            "contents": [{ "role": "user", "parts": parts }],
            "generationConfig": { "maxOutputTokens": 3000 }
        });
        let model = config.gemini_model.trim_start_matches("models/");
        let resp = self
            .http
            .post(format!(
                "{}/models/{model}:streamGenerateContent?alt=sse",
                config.gemini_base_url
            ))
            .header("x-goog-api-key", key)
            .json(&body)
            .send()
            .context("cannot reach the Gemini endpoint")?;
        let resp = Self::check(Provider::Gemini, resp)?;

        let mut counts = Counts::default();
        Self::read_sse(resp, |data| {
            let Ok(event) = serde_json::from_str::<Value>(data) else {
                return Ok(true);
            };
            if let Some(msg) = event["error"]["message"].as_str() {
                return Err(anyhow!(msg.to_string()));
            }
            let u = &event["usageMetadata"];
            if u.is_object() {
                counts.cache_read = u["cachedContentTokenCount"].as_u64().unwrap_or(0);
                counts.input = u["promptTokenCount"]
                    .as_u64()
                    .unwrap_or(0)
                    .saturating_sub(counts.cache_read);
                counts.output = u["candidatesTokenCount"].as_u64().unwrap_or(0)
                    + u["thoughtsTokenCount"].as_u64().unwrap_or(0);
            }
            let candidate = &event["candidates"][0];
            counts.refused |= candidate["finishReason"] == "SAFETY";
            if let Some(parts) = candidate["content"]["parts"].as_array() {
                for part in parts {
                    // Skip "thought" parts some models stream before the answer.
                    if part["thought"] == true {
                        continue;
                    }
                    if let Some(text) = part["text"].as_str()
                        && !on_text(text)
                    {
                        return Ok(false);
                    }
                }
            }
            Ok(true)
        })?;
        Ok(counts)
    }
}

fn api_error(provider: Provider, status: u16, body: &str) -> String {
    let json = serde_json::from_str::<Value>(body).ok();
    let detail = json
        .as_ref()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_default();
    let name = match provider {
        Provider::Anthropic => "Anthropic",
        Provider::Openai => "OpenAI",
        Provider::Gemini => "Gemini",
    };
    match status {
        401 => format!("The {name} API key was rejected. Check it in Settings → AI assistant."),
        403 => format!("No access ({name}). {detail}"),
        404 => format!("Not found ({name}) — check the model name and endpoint. {detail}"),
        429 => format!("Rate limit reached ({name}) — try again in a moment."),
        529 | 503 => format!("{name} is overloaded right now — try again in a moment."),
        _ => format!("{name} API error {status}. {detail}"),
    }
}

/// A finished line that is probably a question to answer.
pub fn looks_like_question(text: &str) -> bool {
    let t = text.trim();
    let words = t.split_whitespace().count();
    if words < 4 {
        return false;
    }
    if t.ends_with('?') {
        return true;
    }
    let lower = t.to_lowercase();
    const STARTS: &[&str] = &[
        "what ",
        "why ",
        "how ",
        "when ",
        "where ",
        "who ",
        "which ",
        "can you",
        "could you",
        "would you",
        "do you",
        "did you",
        "have you",
        "are you",
        "is there",
        "tell me",
        "tell us",
        "walk me through",
        "walk us through",
        "describe",
        "explain",
        "give me an example",
        // Ukrainian
        "що ",
        "чому ",
        "як ",
        "коли ",
        "де ",
        "хто ",
        "який ",
        "яка ",
        "яке ",
        "які ",
        "скільки ",
        "чи ",
        "розкажіть",
        "розкажи",
        "поясніть",
        "поясни",
        "опишіть",
        "наведіть",
    ];
    STARTS.iter().any(|s| lower.starts_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_questions() {
        assert!(looks_like_question(
            "Can you walk me through your last project?"
        ));
        assert!(looks_like_question("Tell me about a time you failed"));
        assert!(looks_like_question("So what would you do differently?"));
        assert!(looks_like_question("Розкажіть про ваш останній проєкт"));
        assert!(!looks_like_question("Okay?"));
        assert!(!looks_like_question("Thanks, that makes sense."));
    }

    #[test]
    fn old_config_files_still_load() {
        let c: Config =
            serde_json::from_str(r#"{"model":"claude-haiku-5-5","mode":"auto"}"#).unwrap();
        assert_eq!(c.provider, Provider::Anthropic);
        assert_eq!(c.mode, Mode::Auto);
        assert_eq!(c.screenshot, Screenshot::Manual);
    }
}
