//! Streaming speech recognition with sherpa-onnx.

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
        enable_endpoint: true,
        // Close a caption line after this much silence once words were recognized.
        rule1_min_trailing_silence: 2.4,
        rule2_min_trailing_silence: 0.8,
        // Force a line break for very long monologues.
        rule3_min_utterance_length: 15.0,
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

/// Keep at most this much audio per line for speaker identification.
const MAX_LINE_SAMPLES: usize = (ASR_SAMPLE_RATE * 30) as usize;

/// Feeds audio from `rx` into a new recognition stream until `stop` is set or
/// the sender is dropped. Calls `emit` for every partial change and final line.
pub fn run(
    recognizer: &OnlineRecognizer,
    rx: Receiver<Vec<f32>>,
    input_rate: u32,
    stop: &AtomicBool,
    mut emit: impl FnMut(Caption),
) {
    let stream = recognizer.create_stream();
    let resampler = (input_rate != ASR_SAMPLE_RATE)
        .then(|| LinearResampler::create(input_rate as i32, ASR_SAMPLE_RATE as i32))
        .flatten();
    let silence = vec![0.0f32; (ASR_SAMPLE_RATE / 10) as usize];
    let mut last_partial = String::new();
    let mut line_audio: Vec<f32> = Vec::new();
    let mut fed_samples: u64 = 0;

    while !stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(first) => {
                // Batch everything that is already queued.
                let mut samples = first;
                while let Ok(more) = rx.try_recv() {
                    samples.extend_from_slice(&more);
                }
                let samples = match &resampler {
                    Some(r) => r.resample(&samples, false),
                    None => samples,
                };
                stream.accept_waveform(ASR_SAMPLE_RATE as i32, &samples);
                push_capped(&mut line_audio, &samples);
                fed_samples += samples.len() as u64;
            }
            // Loopback delivers nothing while the system is silent; feed silence
            // so endpoint detection can still close the current line.
            Err(RecvTimeoutError::Timeout) => {
                stream.accept_waveform(ASR_SAMPLE_RATE as i32, &silence);
                push_capped(&mut line_audio, &silence);
                fed_samples += silence.len() as u64;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }

        while recognizer.is_ready(&stream) {
            recognizer.decode(&stream);
        }

        let end_secs = fed_samples as f32 / ASR_SAMPLE_RATE as f32;
        let result = recognizer.get_result(&stream);
        let text = result
            .as_ref()
            .map(|r| r.text.trim().to_string())
            .unwrap_or_default();

        if recognizer.is_endpoint(&stream) {
            let audio = std::mem::take(&mut line_audio);
            if !text.is_empty() {
                let line_start = end_secs - audio.len() as f32 / ASR_SAMPLE_RATE as f32;
                let (tokens, token_times) = match result {
                    Some(r) => {
                        // Timestamps are relative to the segment start the model
                        // reports; shift them so they index into `audio`.
                        let shift = r.start_time.unwrap_or(line_start) - line_start;
                        let times = r
                            .timestamps
                            .unwrap_or_default()
                            .into_iter()
                            .map(|t| (t + shift).max(0.0))
                            .collect();
                        (r.tokens, times)
                    }
                    None => (Vec::new(), Vec::new()),
                };
                emit(Caption { text, is_final: true, audio, end_secs, tokens, token_times });
            }
            recognizer.reset(&stream);
            last_partial.clear();
        } else if text != last_partial {
            last_partial = text.clone();
            emit(Caption {
                text,
                is_final: false,
                audio: Vec::new(),
                end_secs,
                tokens: Vec::new(),
                token_times: Vec::new(),
            });
        }
    }
}

fn push_capped(buf: &mut Vec<f32>, samples: &[f32]) {
    buf.extend_from_slice(samples);
    if buf.len() > MAX_LINE_SAMPLES {
        buf.drain(..buf.len() - MAX_LINE_SAMPLES);
    }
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
                tx.send(chunk.to_vec()).unwrap();
            }
            // 2 s of trailing silence so the endpoint fires, then hang up.
            for _ in 0..100 {
                tx.send(vec![0.0; (rate / 50) as usize]).unwrap();
            }
            drop(tx);

            let stop = AtomicBool::new(false);
            let mut finals = Vec::new();
            let t = std::time::Instant::now();
            run(&recognizer, rx, rate, &stop, |c| {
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
