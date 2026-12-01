//! Streaming speech recognition with sherpa-onnx.

use std::collections::VecDeque;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use crossbeam_channel::{Receiver, RecvTimeoutError};
use sherpa_onnx::{
    LinearResampler, OnlineModelConfig, OnlineRecognizer, OnlineRecognizerConfig,
    OnlineTransducerModelConfig,
};

const ASR_SAMPLE_RATE: u32 = 16_000;

/// Finds a model folder: either `dir` itself or its first subfolder with `tokens.txt`.
pub fn find_model_dir(dir: &Path) -> Option<PathBuf> {
    if dir.join("tokens.txt").is_file() {
        return Some(dir.to_path_buf());
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir() && p.join("tokens.txt").is_file())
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

/// "cuda" in GPU builds, "cpu" otherwise; `LIVE_CAPTIONS_PROVIDER` overrides it.
pub fn default_provider() -> String {
    std::env::var("LIVE_CAPTIONS_PROVIDER")
        .unwrap_or_else(|_| if cfg!(feature = "cuda") { "cuda" } else { "cpu" }.to_string())
}

/// Loads a streaming transducer model (encoder/decoder/joiner + tokens.txt).
pub fn load_recognizer(model_dir: &Path, num_threads: i32) -> Result<OnlineRecognizer> {
    let transducer = OnlineTransducerModelConfig {
        encoder: Some(find_onnx(model_dir, "encoder")?),
        decoder: Some(find_onnx(model_dir, "decoder")?),
        joiner: Some(find_onnx(model_dir, "joiner")?),
        ..Default::default()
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
/// (~0.6 s), so this is ~0.9 s of real silence. `LIVE_CAPTIONS_LINE_GAP` overrides it.
const LINE_GAP_SECS: f32 = 1.5;

fn line_gap_secs() -> f32 {
    std::env::var("LIVE_CAPTIONS_LINE_GAP")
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
        let idx = |t: f32| ((t * ASR_SAMPLE_RATE as f32) as u64).saturating_sub(self.start) as usize;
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
    let silence = vec![0.0f32; (ASR_SAMPLE_RATE as f32 * SILENCE_FILL_AFTER.as_secs_f32()) as usize];
    let mut history = AudioHistory { samples: VecDeque::new(), start: 0 };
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
                let times: Vec<f32> = r.timestamps.unwrap_or_default().iter().map(|t| seg_start + t).collect();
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

        let mut finish = |range: Range<usize>, history: &mut AudioHistory, last_line_end: &mut f32| {
            let text = tokens[range.clone()].concat().trim().to_string();
            if text.is_empty() {
                return;
            }
            let first = times[range.start];
            let last = times[range.end - 1];
            let start = (first - 0.4).max(*last_line_end).max(history.start_secs());
            let end = (last + 0.6).min(now).max(start);
            let audio = history.slice(start, end);
            let token_times = times[range.clone()].iter().map(|t| (t - start).max(0.0)).collect();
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
                    .max_by(|&a, &b| (times[a] - times[a - 1]).total_cmp(&(times[b] - times[b - 1])).then(a.cmp(&b)));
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

/// Shared handle to the loaded recognizer.
pub type SharedRecognizer = Arc<OnlineRecognizer>;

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
                tx.send(AudioChunk { rate, samples: chunk.to_vec() }).unwrap();
            }
            // 2 s of trailing silence so the endpoint fires, then hang up.
            for _ in 0..100 {
                tx.send(AudioChunk { rate, samples: vec![0.0; (rate / 50) as usize] }).unwrap();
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
