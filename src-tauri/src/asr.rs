//! Speech recognition with sherpa-onnx.
//!
//! Two engines:
//! - English: Nemotron Speech Streaming (a true streaming model, words appear as spoken).
//! - Multilingual (Ukrainian and 24 more languages, auto-detected): Parakeet TDT
//!   0.6B v3, an offline model run as pseudo-streaming — Silero VAD cuts phrases,
//!   the phrase in progress is re-decoded every ~0.8 s for live text, and the
//!   finished phrase is decoded once more as the final line.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use sherpa_onnx::{
    LinearResampler, OfflineModelConfig, OfflineRecognizer, OfflineRecognizerConfig,
    OfflineTransducerModelConfig, OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig,
    OnlineTransducerModelConfig, SileroVadModelConfig, VadModelConfig, VoiceActivityDetector,
};

const ASR_SAMPLE_RATE: u32 = 16_000;

/// Folder name of the multilingual model inside a models directory.
pub const MULTI_MODEL_DIR: &str = "parakeet-tdt-0.6b-v3";
/// Silero VAD model file inside a models directory (needed by the multilingual engine).
pub const VAD_MODEL_FILE: &str = "silero_vad.onnx";

/// The multilingual model folder in `dir`, if it is complete.
pub fn find_multi_model(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let model = dir.join(MULTI_MODEL_DIR);
    let vad = dir.join(VAD_MODEL_FILE);
    let complete = [
        "encoder.int8.onnx",
        "decoder.int8.onnx",
        "joiner.int8.onnx",
        "tokens.txt",
    ]
    .iter()
    .all(|f| model.join(f).is_file());
    (complete && vad.is_file()).then_some((model, vad))
}

/// Finds a model folder: either `dir` itself or its first subfolder with `tokens.txt`
/// (skipping the multilingual model, which has its own loader).
pub fn find_model_dir(dir: &Path) -> Option<PathBuf> {
    if dir.join("tokens.txt").is_file() {
        return Some(dir.to_path_buf());
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.join("tokens.txt").is_file())
        .filter(|p| p.file_name().is_some_and(|n| n != MULTI_MODEL_DIR))
        .collect();
    subdirs.sort();
    subdirs.into_iter().next()
}

/// Picks `<prefix>*.onnx`, preferring int8 variants.
fn find_onnx(dir: &Path, prefix: &str) -> Result<String> {
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.starts_with(prefix) && name.ends_with(".onnx")
        })
        .collect();
    candidates.sort_by_key(|p| !p.to_string_lossy().contains("int8"));
    candidates
        .into_iter()
        .next()
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow!("no {prefix}*.onnx in {}", dir.display()))
}

/// "cuda" in GPU builds, "cpu" otherwise; `EARSHOT_PROVIDER` overrides it.
pub fn default_provider() -> String {
    std::env::var("EARSHOT_PROVIDER").unwrap_or_else(|_| {
        if cfg!(feature = "cuda") {
            "cuda"
        } else {
            "cpu"
        }
        .to_string()
    })
}

/// Loads a streaming transducer model (encoder/decoder/joiner + tokens.txt).
pub fn load_recognizer(model_dir: &Path, num_threads: i32) -> Result<OnlineRecognizer> {
    let transducer = OnlineTransducerModelConfig {
        encoder: Some(find_onnx(model_dir, "encoder")?),
        decoder: Some(find_onnx(model_dir, "decoder")?),
        joiner: Some(find_onnx(model_dir, "joiner")?),
    };
    let config = OnlineRecognizerConfig {
        model_config: OnlineModelConfig {
            transducer,
            tokens: Some(model_dir.join("tokens.txt").to_string_lossy().into_owned()),
            num_threads,
            provider: Some(default_provider()),
            ..Default::default()
        },
        decoding_method: Some("greedy_search".to_string()),
        // Caption lines are cut by `run` from word timings. The model's own
        // endpoint resets the encoder state, which can swallow the first word
        // after a short pause, so it is only used after long silence.
        enable_endpoint: true,
        rule1_min_trailing_silence: 2.4,
        rule2_min_trailing_silence: 2.4,
        rule3_min_utterance_length: 60.0,
        ..Default::default()
    };
    OnlineRecognizer::create(&config)
        .with_context(|| format!("failed to load model from {}", model_dir.display()))
}

pub struct Caption {
    pub text: String,
    pub is_final: bool,
    /// 16 kHz audio of the whole line (finals only; empty for partials).
    pub audio: Vec<f32>,
    /// Seconds of audio consumed since the stream started, when this was emitted.
    pub end_secs: f32,
    /// Finals only: model tokens (word starts have a leading space) and their
    /// emission times in seconds from the start of `audio`.
    pub tokens: Vec<String>,
    pub token_times: Vec<f32>,
}

/// Mono audio at the capture device's sample rate (resampled to 16 kHz here).
pub struct AudioChunk {
    pub rate: u32,
    pub samples: Vec<f32>,
}

/// Pause after the last word that closes a caption line. Measured in fed
/// audio, which runs ahead of the decoded words by the model's latency
/// (~0.6 s), so this is ~0.9 s of real silence. `EARSHOT_LINE_GAP` overrides it.
const LINE_GAP_SECS: f32 = 1.5;

fn line_gap_secs() -> f32 {
    std::env::var("EARSHOT_LINE_GAP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(LINE_GAP_SECS)
}
/// A line longer than this is closed before the word being spoken.
const MAX_LINE_SECS: f32 = 15.0;
/// Audio kept around for slicing out finished lines (speaker identification).
const AUDIO_KEEP_SECS: f32 = 45.0;
/// Loopback delivers nothing while the system is silent; after this long
/// without audio, silence is fed so lines can still close.
const SILENCE_FILL_AFTER: Duration = Duration::from_millis(300);

/// Recent 16 kHz audio addressed by absolute time since the stream started.
struct AudioHistory {
    samples: VecDeque<f32>,
    /// Absolute index of `samples[0]`.
    start: u64,
}

impl AudioHistory {
    fn push(&mut self, chunk: &[f32]) {
        self.samples.extend(chunk);
        let keep = (AUDIO_KEEP_SECS * ASR_SAMPLE_RATE as f32) as usize;
        if self.samples.len() > keep {
            let drop = self.samples.len() - keep;
            self.samples.drain(..drop);
            self.start += drop as u64;
        }
    }

    fn start_secs(&self) -> f32 {
        self.start as f32 / ASR_SAMPLE_RATE as f32
    }

    fn slice(&mut self, from_secs: f32, to_secs: f32) -> Vec<f32> {
        let idx =
            |t: f32| ((t * ASR_SAMPLE_RATE as f32) as u64).saturating_sub(self.start) as usize;
        let len = self.samples.len();
        let (a, b) = (idx(from_secs).min(len), idx(to_secs).min(len));
        self.samples.make_contiguous()[a..b.max(a)].to_vec()
    }
}

/// Feeds audio from `rx` into a recognition stream until `stop` is set or the
/// sender is dropped. Calls `emit` for every partial change and finished line.
/// The input sample rate may change between chunks (e.g. after a device switch).
pub fn run(
    recognizer: &OnlineRecognizer,
    rx: Receiver<AudioChunk>,
    stop: &AtomicBool,
    mut emit: impl FnMut(Caption),
) {
    let stream = recognizer.create_stream();
    let mut resampler: Option<(u32, LinearResampler)> = None;
    let silence =
        vec![0.0f32; (ASR_SAMPLE_RATE as f32 * SILENCE_FILL_AFTER.as_secs_f32()) as usize];
    let mut history = AudioHistory {
        samples: VecDeque::new(),
        start: 0,
    };
    let mut fed_samples: u64 = 0;
    // Tokens of the current model segment already emitted as finished lines.
    let mut committed = 0usize;
    let mut last_line_end = 0.0f32;
    let mut last_partial = String::new();
    let line_gap = line_gap_secs();

    while !stop.load(Ordering::Relaxed) {
        let samples = match rx.recv_timeout(SILENCE_FILL_AFTER) {
            Ok(first) => {
                // Batch everything that is already queued at the same rate.
                let rate = first.rate;
                let mut samples = first.samples;
                while let Ok(more) = rx.try_recv() {
                    if more.rate == rate {
                        samples.extend_from_slice(&more.samples);
                    }
                }
                if rate == ASR_SAMPLE_RATE {
                    samples
                } else {
                    if resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                        resampler = LinearResampler::create(rate as i32, ASR_SAMPLE_RATE as i32)
                            .map(|r| (rate, r));
                    }
                    match &resampler {
                        Some((_, r)) => r.resample(&samples, false),
                        None => continue,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => silence.clone(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        stream.accept_waveform(ASR_SAMPLE_RATE as i32, &samples);
        history.push(&samples);
        fed_samples += samples.len() as u64;

        while recognizer.is_ready(&stream) {
            recognizer.decode(&stream);
        }

        let now = fed_samples as f32 / ASR_SAMPLE_RATE as f32;
        let (tokens, times) = match recognizer.get_result(&stream) {
            Some(r) => {
                let seg_start = r.start_time.unwrap_or(0.0);
                let times: Vec<f32> = r
                    .timestamps
                    .unwrap_or_default()
                    .iter()
                    .map(|t| seg_start + t)
                    .collect();
                (r.tokens, times)
            }
            None => (Vec::new(), Vec::new()),
        };
        let usable = tokens.len().min(times.len());
        committed = committed.min(usable);
        // Punctuation that closes the previous sentence can arrive after its
        // line was finished; never start a new line with it.
        while committed < usable && is_punctuation(&tokens[committed]) {
            committed += 1;
        }

        let mut finish =
            |range: Range<usize>, history: &mut AudioHistory, last_line_end: &mut f32| {
                let text = tokens[range.clone()].concat().trim().to_string();
                if text.is_empty() {
                    return;
                }
                let first = times[range.start];
                let last = times[range.end - 1];
                let start = (first - 0.4).max(*last_line_end).max(history.start_secs());
                let end = (last + 0.6).min(now).max(start);
                let audio = history.slice(start, end);
                let token_times = times[range.clone()]
                    .iter()
                    .map(|t| (t - start).max(0.0))
                    .collect();
                *last_line_end = end;
                emit(Caption {
                    text,
                    is_final: true,
                    audio,
                    end_secs: end,
                    tokens: tokens[range].to_vec(),
                    token_times,
                });
            };

        if committed < usable {
            let first = times[committed];
            let last = times[usable - 1];
            if now - last >= line_gap {
                finish(committed..usable, &mut history, &mut last_line_end);
                committed = usable;
            } else if last - first > MAX_LINE_SECS {
                // Long monologue: break at the longest pause between words in
                // the second half of the line (the latest one on ties).
                let half = first + MAX_LINE_SECS / 2.0;
                let best = (committed + 1..usable)
                    .filter(|&k| tokens[k].starts_with(' ') && times[k] >= half)
                    .max_by(|&a, &b| {
                        (times[a] - times[a - 1])
                            .total_cmp(&(times[b] - times[b - 1]))
                            .then(a.cmp(&b))
                    });
                if let Some(k) = best {
                    finish(committed..k, &mut history, &mut last_line_end);
                    committed = k;
                }
            }
        }

        if recognizer.is_endpoint(&stream) {
            if committed < usable {
                finish(committed..usable, &mut history, &mut last_line_end);
            }
            recognizer.reset(&stream);
            committed = 0;
        }

        let partial = if committed < usable {
            tokens[committed..usable].concat().trim().to_string()
        } else {
            String::new()
        };
        if partial != last_partial {
            last_partial = partial.clone();
            emit(Caption {
                text: partial,
                is_final: false,
                audio: Vec::new(),
                end_secs: now,
                tokens: Vec::new(),
                token_times: Vec::new(),
            });
        }
    }
}

fn is_punctuation(token: &str) -> bool {
    let t = token.trim();
    !t.is_empty() && t.chars().all(|c| c.is_ascii_punctuation())
}

/// A loaded speech engine.
pub enum Engine {
    Streaming(OnlineRecognizer),
    Offline(OfflineEngine),
}

/// Shared handle to the loaded engine.
pub type SharedRecognizer = Arc<Engine>;

pub struct OfflineEngine {
    recognizer: OfflineRecognizer,
    vad_model: PathBuf,
}

/// Loads the multilingual Parakeet TDT v3 model.
pub fn load_offline(model_dir: &Path, vad_model: &Path, num_threads: i32) -> Result<OfflineEngine> {
    let config = OfflineRecognizerConfig {
        model_config: OfflineModelConfig {
            transducer: OfflineTransducerModelConfig {
                encoder: Some(find_onnx(model_dir, "encoder")?),
                decoder: Some(find_onnx(model_dir, "decoder")?),
                joiner: Some(find_onnx(model_dir, "joiner")?),
            },
            tokens: Some(model_dir.join("tokens.txt").to_string_lossy().into_owned()),
            num_threads,
            provider: Some(default_provider()),
            model_type: Some("nemo_transducer".into()),
            ..Default::default()
        },
        ..Default::default()
    };
    let recognizer = OfflineRecognizer::create(&config)
        .with_context(|| format!("failed to load model from {}", model_dir.display()))?;
    Ok(OfflineEngine {
        recognizer,
        vad_model: vad_model.to_path_buf(),
    })
}

/// Runs whichever engine is loaded; see [`run`] and [`run_offline`].
pub fn run_engine(
    engine: &Engine,
    rx: Receiver<AudioChunk>,
    stop: &AtomicBool,
    emit: impl FnMut(Caption),
) {
    match engine {
        Engine::Streaming(r) => run(r, rx, stop, emit),
        Engine::Offline(o) => run_offline(o, rx, stop, emit),
    }
}

/// Seconds between re-decodes of the phrase in progress (live text).
const PARTIAL_EVERY_SECS: f32 = 0.8;
/// Audio kept before the VAD's speech start for the live text.
const PRE_ROLL_SECS: f32 = 0.35;
/// Audio added before each VAD segment for the final decode.
const SEGMENT_PAD_SECS: f32 = 0.25;
const VAD_WINDOW: usize = 512;

/// A pause cuts speech into VAD phrases, often mid-sentence. A finished phrase is
/// held back for a moment and, if the same voice goes on, decoded again together
/// with what follows: whole sentences read better and give the model enough context
/// to stay in one language. The model ends almost every phrase with a period, so a
/// period alone doesn't mean the sentence is over. Longest pause that a finished
/// sentence is still joined across:
const JOIN_GAP_SECS: f32 = 1.5;
/// ... and after an unfinished one (no final punctuation, or only a few words).
const JOIN_GAP_OPEN_SECS: f32 = 3.0;
/// Longest line that joining builds.
const JOIN_MAX_SECS: f32 = 20.0;
const JOIN_MAX_OPEN_SECS: f32 = 28.0;

/// A decoded phrase and the span of stream audio it covers.
struct Phrase {
    start: f32,
    end: f32,
    caption: Caption,
}

impl Phrase {
    /// Whether the text reads as cut off.
    fn is_open(&self) -> bool {
        let text = self.caption.text.trim_end();
        text.split_whitespace().count() < 4 || !text.ends_with(['.', '?', '!', '…'])
    }

    fn join_gap(&self) -> f32 {
        let l = join_limits();
        if self.is_open() { l[1] } else { l[0] }
    }

    fn join_max(&self) -> f32 {
        let l = join_limits();
        if self.is_open() { l[3] } else { l[2] }
    }
}

/// The four limits above; `EARSHOT_JOIN="gap,open_gap,max,open_max"` overrides them
/// for evaluation (zeros turn joining off).
fn join_limits() -> [f32; 4] {
    static LIMITS: std::sync::OnceLock<[f32; 4]> = std::sync::OnceLock::new();
    *LIMITS.get_or_init(|| {
        std::env::var("EARSHOT_JOIN")
            .ok()
            .and_then(|v| {
                let n: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                n.try_into().ok()
            })
            .unwrap_or([
                JOIN_GAP_SECS,
                JOIN_GAP_OPEN_SECS,
                JOIN_MAX_SECS,
                JOIN_MAX_OPEN_SECS,
            ])
    })
}

/// Automatic gain: brings quiet speakers up to a level the VAD and model
/// handle well, without boosting silence or loud audio.
struct Agc {
    level: f32,
}

impl Agc {
    const TARGET_RMS: f32 = 0.05;
    const MAX_GAIN: f32 = 24.0;
    /// Below this, treat the input as silence/noise and leave it alone.
    const FLOOR_RMS: f32 = 0.0004;

    fn process(&mut self, samples: &mut [f32]) {
        for block in samples.chunks_mut(320) {
            let rms = (block.iter().map(|s| s * s).sum::<f32>() / block.len() as f32).sqrt();
            // Fast attack, slow release (~2 s) so gain doesn't pump between words.
            let k = if rms > self.level { 0.3 } else { 0.01 };
            self.level += (rms - self.level) * k;
            let gain = if self.level < Self::FLOOR_RMS {
                1.0
            } else {
                (Self::TARGET_RMS / self.level).clamp(1.0, Self::MAX_GAIN)
            };
            if gain > 1.0 {
                block
                    .iter_mut()
                    .for_each(|s| *s = (*s * gain).clamp(-1.0, 1.0));
            }
        }
    }
}

impl OfflineEngine {
    fn decode(&self, samples: &[f32]) -> Option<sherpa_onnx::OfflineRecognizerResult> {
        if samples.is_empty() {
            return None;
        }
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(ASR_SAMPLE_RATE as i32, samples);
        self.recognizer.decode(&stream);
        stream.get_result()
    }

    /// Decodes stream audio from `start` to `end` seconds into a finished line.
    fn decode_phrase(&self, history: &mut AudioHistory, start: f32, end: f32) -> Option<Phrase> {
        let start = start.max(history.start_secs());
        let audio = history.slice(start, end);
        let r = self.decode(&audio)?;
        let text = r.text.trim().to_string();
        if text.is_empty() {
            return None;
        }
        Some(Phrase {
            start,
            end,
            caption: Caption {
                text,
                is_final: true,
                end_secs: start + audio.len() as f32 / ASR_SAMPLE_RATE as f32,
                token_times: r.timestamps.unwrap_or_default(),
                tokens: r.tokens,
                audio,
            },
        })
    }
}

/// Pseudo-streaming with an offline model: VAD phrases, live re-decodes, final decode.
pub fn run_offline(
    engine: &OfflineEngine,
    rx: Receiver<AudioChunk>,
    stop: &AtomicBool,
    mut emit: impl FnMut(Caption),
) {
    let vad_config = VadModelConfig {
        silero_vad: SileroVadModelConfig {
            model: Some(engine.vad_model.to_string_lossy().into_owned()),
            threshold: 0.5,
            // A pause this long ends a caption line.
            min_silence_duration: 0.6,
            min_speech_duration: 0.25,
            window_size: VAD_WINDOW as i32,
            // Long monologues are cut into lines of at most this length.
            max_speech_duration: 15.0,
        },
        sample_rate: ASR_SAMPLE_RATE as i32,
        num_threads: 1,
        provider: Some("cpu".into()),
        ..Default::default()
    };
    let Some(vad) = VoiceActivityDetector::create(&vad_config, 40.0) else {
        log::error!("cannot load VAD model {}", engine.vad_model.display());
        return;
    };

    let mut resampler: Option<(u32, LinearResampler)> = None;
    let silence =
        vec![0.0f32; (ASR_SAMPLE_RATE as f32 * SILENCE_FILL_AFTER.as_secs_f32()) as usize];
    let mut history = AudioHistory {
        samples: VecDeque::new(),
        start: 0,
    };
    let mut pending: Vec<f32> = Vec::new();
    let mut fed_samples: u64 = 0;
    let mut speech_start: Option<f32> = None;
    let mut last_partial_at = 0.0f32;
    let mut last_partial = String::new();
    let mut agc = Agc { level: 0.0 };
    // The last finished phrase, kept back in case the speaker continues it.
    let mut held: Option<Phrase> = None;

    while !stop.load(Ordering::Relaxed) {
        let mut samples = match rx.recv_timeout(SILENCE_FILL_AFTER) {
            Ok(first) => {
                let rate = first.rate;
                let mut samples = first.samples;
                while let Ok(more) = rx.try_recv() {
                    if more.rate == rate {
                        samples.extend_from_slice(&more.samples);
                    }
                }
                if rate == ASR_SAMPLE_RATE {
                    samples
                } else {
                    if resampler.as_ref().is_none_or(|(r, _)| *r != rate) {
                        resampler = LinearResampler::create(rate as i32, ASR_SAMPLE_RATE as i32)
                            .map(|r| (rate, r));
                    }
                    match &resampler {
                        Some((_, r)) => r.resample(&samples, false),
                        None => continue,
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => silence.clone(),
            Err(RecvTimeoutError::Disconnected) => break,
        };
        agc.process(&mut samples);
        history.push(&samples);
        fed_samples += samples.len() as u64;
        pending.extend_from_slice(&samples);
        let whole = pending.len() / VAD_WINDOW * VAD_WINDOW;
        for window in pending[..whole].chunks(VAD_WINDOW) {
            vad.accept_waveform(window);
        }
        pending.drain(..whole);
        let now = fed_samples as f32 / ASR_SAMPLE_RATE as f32;

        // Finished phrases.
        while !vad.is_empty() {
            let Some(segment) = vad.front() else { break };
            let seg_start = segment.start() as f32 / ASR_SAMPLE_RATE as f32;
            let seg_end = seg_start + segment.n() as f32 / ASR_SAMPLE_RATE as f32;
            vad.pop();
            // The VAD can clip a short first syllable ("У …"); decode a little
            // audio before the segment too.
            let start = seg_start - SEGMENT_PAD_SECS;
            let mut phrase = None;
            if let Some(h) = held.take() {
                if seg_start - h.end <= h.join_gap() && seg_end - h.start <= h.join_max() {
                    phrase = engine.decode_phrase(&mut history, h.start, seg_end);
                }
                if phrase.is_none() {
                    emit(h.caption);
                }
            }
            let phrase = phrase.or_else(|| engine.decode_phrase(&mut history, start, seg_end));
            if let Some(p) = phrase {
                if p.end - p.start >= p.join_max() {
                    emit(p.caption);
                } else {
                    // Show it in full right away; it becomes final once nothing follows.
                    emit(Caption {
                        text: p.caption.text.clone(),
                        is_final: false,
                        audio: Vec::new(),
                        end_secs: now,
                        tokens: Vec::new(),
                        token_times: Vec::new(),
                    });
                    held = Some(p);
                }
            }
            speech_start = None;
            last_partial.clear();
        }

        // Nothing followed the held phrase in time: it is finished.
        if let Some(h) = &held {
            let deadline = h.end + h.join_gap();
            let late = match speech_start {
                Some(s) => s + PRE_ROLL_SECS > deadline,
                None => now > deadline + 0.2,
            };
            if late {
                emit(held.take().unwrap().caption);
            }
        }

        // Phrase in progress: refresh the live text now and then.
        if vad.detected() {
            let start =
                *speech_start.get_or_insert((now - PRE_ROLL_SECS - 0.3).max(history.start_secs()));
            if now - last_partial_at >= PARTIAL_EVERY_SECS {
                last_partial_at = now;
                let audio = history.slice(start, now);
                if let Some(r) = engine.decode(&audio) {
                    let mut text = r.text.trim().to_string();
                    // Keep the held phrase on screen in front of its continuation.
                    if let Some(h) = &held {
                        text = format!("{} {text}", h.caption.text);
                    }
                    if text != last_partial {
                        last_partial = text.clone();
                        emit(Caption {
                            text,
                            is_final: false,
                            audio: Vec::new(),
                            end_secs: now,
                            tokens: Vec::new(),
                            token_times: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    if let Some(h) = held {
        emit(h.caption);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Streams the model's bundled test WAVs through `run` in 20 ms chunks
    /// (like a live device would) and prints captions plus real-time factor.
    /// Run with: cargo test --release -- --ignored --nocapture
    #[test]
    #[ignore = "needs a downloaded model in ../models"]
    fn transcribe_test_wavs() {
        let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models");
        let dir = find_model_dir(&models).expect("no model in ../models");
        let t0 = std::time::Instant::now();
        let recognizer = load_recognizer(&dir, 4).unwrap();
        println!("model loaded in {:.1}s", t0.elapsed().as_secs_f32());

        for name in ["0.wav", "1.wav", "8k.wav"] {
            let wave = sherpa_onnx::Wave::read(dir.join("test_wavs").join(name).to_str().unwrap())
                .expect("cannot read wav");
            let rate = wave.sample_rate() as u32;
            let (tx, rx) = crossbeam_channel::unbounded();
            for chunk in wave.samples().chunks((rate / 50) as usize) {
                tx.send(AudioChunk {
                    rate,
                    samples: chunk.to_vec(),
                })
                .unwrap();
            }
            // 2 s of trailing silence so the endpoint fires, then hang up.
            for _ in 0..100 {
                tx.send(AudioChunk {
                    rate,
                    samples: vec![0.0; (rate / 50) as usize],
                })
                .unwrap();
            }
            drop(tx);

            let stop = AtomicBool::new(false);
            let mut finals = Vec::new();
            let t = std::time::Instant::now();
            run(&recognizer, rx, &stop, |c| {
                if c.is_final {
                    finals.push(c.text);
                }
            });
            let audio_secs = wave.num_samples() as f32 / rate as f32 + 2.0;
            let rtf = t.elapsed().as_secs_f32() / audio_secs;
            println!("{name} ({rate} Hz, RTF {rtf:.3}): {}", finals.join(" | "));
            assert!(!finals.is_empty(), "no final caption for {name}");
        }
    }
}
