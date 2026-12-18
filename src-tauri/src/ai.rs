//! AI reply suggestions with the Claude API (raw HTTP: there is no official Rust SDK).
//!
//! Token discipline — the assistant must not fire on every word:
//! - Manual by default: a button or hotkey asks for one suggestion.
//! - Auto mode reacts only to a finished line from someone else that reads like
//!   a question, with a cooldown, never while a request is running, and lets the
//!   model answer `SKIP` (hidden) when the question isn't for the user.
//! - Only the recent transcript is sent (character budget), the scenario sits in
//!   a cached system prompt, answers are kept short, and usage is tracked.
//!
//! The API key lives in the OS credential store and never reaches the webview.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};

const API_URL: &str = "https://api.anthropic.com/v1/messages";
const MODELS_URL: &str = "https://api.anthropic.com/v1/models";
const API_VERSION: &str = "2026-10-21";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
const KEY_SERVICE: &str = "Live Captions";
const KEY_USER: &str = "anthropic-api-key";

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

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub model: String,
    pub mode: Mode,
    /// "brief" | "detailed"
    pub length: String,
    /// "auto" (language of the call) | "en" | "uk"
    pub language: String,
    pub scenario: Option<String>,
    /// Keep every window out of screenshots and screen sharing.
    pub hide_from_capture: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            model: "claude-opus-5-5".into(),
            mode: Mode::Manual,
            length: "brief".into(),
            language: "auto".into(),
            scenario: None,
            hide_from_capture: true,
        }
    }
}

/// $ per million tokens: (input, output, cache read). Cache writes cost 1.25x input.
fn prices(model: &str) -> (f64, f64, f64) {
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
    key: Mutex<Option<String>>,
    lines: Mutex<VecDeque<Line>>,
    busy: AtomicBool,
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
    },
    Delta {
        id: u64,
        text: String,
    },
    Done {
        id: u64,
        usage: Usage,
        cost_usd: f64,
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

impl Ai {
    pub fn new(config_dir: PathBuf, scenarios_dir: PathBuf) -> Self {
        let config_path = config_dir.join("ai.json");
        let config = std::fs::read_to_string(&config_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let key = keyring::Entry::new(KEY_SERVICE, KEY_USER)
            .and_then(|e| e.get_password())
            .ok()
            .filter(|k| !k.trim().is_empty());
        Self {
            config_path,
            scenarios_dir,
            config: Mutex::new(config),
            key: Mutex::new(key),
            lines: Mutex::new(VecDeque::new()),
            busy: AtomicBool::new(false),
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

    pub fn set_config(&self, config: Config) -> Result<()> {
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

    /* ---------------------------------------------------------- key -- */

    pub fn key_status(&self) -> KeyStatus {
        let key = self.key.lock().unwrap();
        KeyStatus {
            present: key.is_some(),
            hint: key.as_ref().map(|k| {
                let tail: String = k.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
                format!("{}…{tail}", k.chars().take(7).collect::<String>())
            }),
        }
    }

    pub fn set_key(&self, key: &str) -> Result<()> {
        let key = key.trim();
        if !key.starts_with("sk-ant-") || key.len() < 20 {
            return Err(anyhow!("This doesn't look like an Anthropic API key (it starts with sk-ant-)"));
        }
        keyring::Entry::new(KEY_SERVICE, KEY_USER)
            .and_then(|e| e.set_password(key))
            .context("cannot save the key in the system credential store")?;
        *self.key.lock().unwrap() = Some(key.to_string());
        Ok(())
    }

    pub fn clear_key(&self) -> Result<()> {
        if let Ok(entry) = keyring::Entry::new(KEY_SERVICE, KEY_USER) {
            let _ = entry.delete_credential();
        }
        *self.key.lock().unwrap() = None;
        Ok(())
    }

    /// Checks the stored key with the free Models endpoint (no tokens spent).
    pub fn test_key(&self) -> Result<()> {
        let key = self.key.lock().unwrap().clone().ok_or_else(|| anyhow!("No API key saved"))?;
        let resp = self
            .http
            .get(MODELS_URL)
            .header("x-api-key", key)
            .header("anthropic-version", API_VERSION)
            .send()
            .context("cannot reach api.anthropic.com")?;
        if resp.status().is_success() {
            Ok(())
        } else {
            let status = resp.status().as_u16();
            Err(anyhow!(api_error(status, &resp.text().unwrap_or_default())))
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
        if self.key.lock().unwrap().is_none() || self.busy.load(Ordering::Relaxed) {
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
        if self.key.lock().unwrap().is_none() {
            return Err(anyhow!("Add your Anthropic API key in Settings → AI assistant"));
        }
        if self.busy.load(Ordering::Relaxed) {
            return Err(anyhow!("A suggestion is already being written"));
        }
        if self.lines.lock().unwrap().is_empty() {
            return Err(anyhow!("Nothing to answer yet — start captions first"));
        }
        self.start(app.clone(), None);
        Ok(())
    }

    fn start(&self, app: AppHandle, question: Option<String>) {
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        std::thread::spawn(move || {
            let ai = app.state::<Ai>();
            if let Err(e) = ai.run(&app, id, question) {
                log::warn!("AI request failed: {e:#}");
                let _ = app.emit("ai", AiEvent::Error { id, message: format!("{e:#}") });
            }
            ai.busy.store(false, Ordering::SeqCst);
        });
    }

    fn system_prompt(&self, config: &Config) -> (String, Option<String>) {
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

    fn run(&self, app: &AppHandle, id: u64, question: Option<String>) -> Result<()> {
        let config = self.config();
        let key = self.key.lock().unwrap().clone().ok_or_else(|| anyhow!("No API key saved"))?;
        let (system, scenario) = self.system_prompt(&config);
        let auto = question.is_some();
        let instruction = match &question {
            Some(q) => format!(
                "Someone just asked: \"{q}\"\nSuggest what I should answer. If this question is not \
addressed to me, or there is nothing useful to add, reply with exactly SKIP."
            ),
            None => "Suggest what I should say next, given where the conversation is now.".to_string(),
        };
        let transcript = self.context();

        let mut body = json!({
            "model": config.model,
            // Includes the model's (adaptive) thinking; the prompt keeps answers short.
            "max_tokens": 3000,
            "stream": true,
            "system": [{ "type": "text", "text": system, "cache_control": { "type": "ephemeral" } }],
            "messages": [{
                "role": "user",
                "content": format!("<transcript>\n{transcript}\n</transcript>\n\n{instruction}")
            }],
            // Low effort: quick, cheap suggestions; this is not deep reasoning work.
            "output_config": { "effort": "low" }
        });
        let mut request = self
            .http
            .post(API_URL)
            .header("x-api-key", key)
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json");
        if supports_fallback(&config.model) {
            body["fallbacks"] = json!("default");
            request = request.header("anthropic-beta", FALLBACK_BETA);
        }

        // A manual request shows the answer window at once; an automatic one
        // waits until the model has decided it is not a SKIP.
        let start_event = AiEvent::Start {
            id,
            trigger: if auto { "question" } else { "manual" }.into(),
            question: question.clone(),
            scenario,
            model: config.model.clone(),
        };
        let mut started = false;
        let announce = |app: &AppHandle| {
            if let Some(w) = app.get_webview_window("assistant") {
                let _ = w.show();
            }
            let _ = app.emit("ai", start_event.clone());
        };
        if !auto {
            announce(app);
            started = true;
        }

        let resp = request.json(&body).send().context("cannot reach api.anthropic.com")?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            if !started {
                announce(app);
            }
            return Err(anyhow!(api_error(status, &resp.text().unwrap_or_default())));
        }

        let mut usage = Usage { requests: 1, ..Default::default() };
        let mut held = String::new(); // auto mode: text held back until it can't be SKIP
        let mut stop_reason = String::new();
        for line in BufReader::new(resp).lines() {
            let line = line.context("connection dropped")?;
            let Some(data) = line.strip_prefix("data: ") else { continue };
            let Ok(event) = serde_json::from_str::<Value>(data) else { continue };
            match event["type"].as_str() {
                Some("message_start") => {
                    let u = &event["message"]["usage"];
                    usage.input_tokens = u["input_tokens"].as_u64().unwrap_or(0);
                    usage.cache_read_tokens = u["cache_read_input_tokens"].as_u64().unwrap_or(0);
                    usage.cache_write_tokens = u["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                }
                Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                    let text = event["delta"]["text"].as_str().unwrap_or("");
                    if started {
                        let _ = app.emit("ai", AiEvent::Delta { id, text: text.to_string() });
                        continue;
                    }
                    held.push_str(text);
                    let trimmed = held.trim_start();
                    if trimmed.len() >= 5 || !"SKIP".starts_with(trimmed) {
                        announce(app);
                        started = true;
                        let _ = app.emit("ai", AiEvent::Delta { id, text: std::mem::take(&mut held) });
                    }
                }
                Some("message_delta") => {
                    if let Some(n) = event["usage"]["output_tokens"].as_u64() {
                        usage.output_tokens = n;
                    }
                    if let Some(r) = event["delta"]["stop_reason"].as_str() {
                        stop_reason = r.to_string();
                    }
                }
                Some("error") => {
                    let msg = event["error"]["message"].as_str().unwrap_or("stream error").to_string();
                    if !started {
                        announce(app);
                    }
                    return Err(anyhow!(msg));
                }
                _ => {}
            }
        }

        let (pin, pout, pcache) = prices(&config.model);
        usage.cost_usd = (usage.input_tokens as f64 * pin
            + usage.cache_write_tokens as f64 * pin * 1.25
            + usage.cache_read_tokens as f64 * pcache
            + usage.output_tokens as f64 * pout)
            / 1e6;
        let total = {
            let mut t = self.usage.lock().unwrap();
            t.requests += 1;
            t.input_tokens += usage.input_tokens;
            t.output_tokens += usage.output_tokens;
            t.cache_read_tokens += usage.cache_read_tokens;
            t.cache_write_tokens += usage.cache_write_tokens;
            t.cost_usd += usage.cost_usd;
            t.clone()
        };
        log::info!(
            "AI {} in={} cache_read={} cache_write={} out={} ${:.4} stop={stop_reason}",
            if auto { "auto" } else { "manual" },
            usage.input_tokens,
            usage.cache_read_tokens,
            usage.cache_write_tokens,
            usage.output_tokens,
            usage.cost_usd
        );
        if stop_reason == "refusal" && started {
            let _ = app.emit("ai", AiEvent::Error { id, message: "The model declined to answer this one.".into() });
        }
        if started {
            let _ = app.emit("ai", AiEvent::Done { id, usage: total, cost_usd: usage.cost_usd });
        }
        Ok(())
    }
}

fn api_error(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_default();
    match status {
        401 => "The API key was rejected. Check it in Settings → AI assistant.".into(),
        403 => format!("This API key has no access to that model. {detail}"),
        429 => "Rate limit reached — try again in a moment.".into(),
        529 => "Claude is overloaded right now — try again in a moment.".into(),
        _ => format!("API error {status}. {detail}"),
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
        "what ", "why ", "how ", "when ", "where ", "who ", "which ", "can you", "could you",
        "would you", "do you", "did you", "have you", "are you", "is there", "tell me", "tell us",
        "walk me through", "walk us through", "describe", "explain", "give me an example",
    ];
    STARTS.iter().any(|s| lower.starts_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_questions() {
        assert!(looks_like_question("Can you walk me through your last project?"));
        assert!(looks_like_question("Tell me about a time you failed"));
        assert!(looks_like_question("So what would you do differently?"));
        assert!(!looks_like_question("Okay?"));
        assert!(!looks_like_question("Thanks, that makes sense."));
    }
}
