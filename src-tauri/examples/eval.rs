//! Runs a WAV file through the app's real recognition + speaker pipeline and
//! writes the caption lines as JSON lines.
//!
//! Audio is fed in 20 ms chunks through a tiny channel, exactly as the live
//! capture thread does, just faster than real time.
//!
//! Usage:
//!   cargo run --release --example eval -- <in.wav> <out.jsonl> [--threshold 0.5] [--no-speakers]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use earshot_lib::{asr, speakers};
use serde::{Deserialize, Serialize};

/// A finished line from speech recognition, before speaker labelling.
#[derive(Serialize, Deserialize)]
struct AsrLine {
    start: f32,
    end: f32,
    text: String,
    tokens: Vec<String>,
    token_times: Vec<f32>,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let input = args.first().expect("usage: eval <in.wav> <out.jsonl>");
    let output = args.get(1).expect("usage: eval <in.wav> <out.jsonl>");
    let use_speakers = !args.iter().any(|a| a == "--no-speakers");
    let value = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .and_then(|i| args.get(i + 1))
            .map(|v| v.parse::<f32>().expect("number"))
    };
    let opts = speakers::Options {
        match_threshold: value("--threshold").unwrap_or(speakers::DEFAULT_MATCH_THRESHOLD),
        split_threshold: if args.iter().any(|a| a == "--no-split") {
            None
        } else {
            Some(value("--split").unwrap_or(speakers::DEFAULT_SPLIT_THRESHOLD))
        },
        confirm_new: !args.iter().any(|a| a == "--no-confirm"),
        confirm_count: value("--confirm").map(|v| v as u32).unwrap_or(3),
    };

    let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models");
    let model_dir = match args.iter().position(|a| a == "--model-dir") {
        Some(i) => PathBuf::from(&args[i + 1]),
        None => asr::find_model_dir(&models).expect("no ASR model in ../models"),
    };
    let replaying = args.iter().any(|a| a == "--replay");
    // `--multi <vad.onnx>`: the multilingual offline engine (model dir from --model-dir).
    let threads = args
        .iter()
        .position(|a| a == "--threads")
        .map_or(4, |i| args[i + 1].parse().expect("--threads <n>"));
    let multi_vad = args
        .iter()
        .position(|a| a == "--multi")
        .map(|i| PathBuf::from(&args[i + 1]));
    let recognizer = if replaying {
        None
    } else if let Some(vad) = &multi_vad {
        Some(asr::Engine::Offline(asr::load_offline(
            &model_dir, vad, threads,
        )?))
    } else {
        Some(asr::Engine::Streaming(asr::load_recognizer(&model_dir, 4)?))
    };
    let mut diarizer = if use_speakers {
        let path = speakers::find_model(&models).expect("no speaker model in ../models/speaker");
        Some(speakers::Diarizer::with_options(
            Arc::new(speakers::load_extractor(&path)?),
            opts,
        ))
    } else {
        None
    };

    let wave = sherpa_onnx::Wave::read(input).expect("cannot read wav");
    let rate = wave.sample_rate() as u32;
    assert_eq!(rate, 16_000, "eval expects 16 kHz input");
    let all_samples = wave.samples().to_vec();
    let audio_secs = all_samples.len() as f32 / rate as f32;
    let flag_path = |flag: &str| {
        args.iter()
            .position(|a| a == flag)
            .map(|i| PathBuf::from(&args[i + 1]))
    };

    // 1. Speech recognition (or reuse a previous run's lines via --replay).
    let t0 = Instant::now();
    let mut delays: Vec<f32> = Vec::new();
    let asr_lines: Vec<AsrLine> = match flag_path("--replay") {
        Some(path) => std::fs::read_to_string(path)?
            .lines()
            .map(|l| serde_json::from_str(l).expect("bad replay line"))
            .collect(),
        None => {
            let samples = all_samples.clone();
            let (tx, rx) = crossbeam_channel::bounded::<asr::AudioChunk>(2);
            let chunk = (rate / 50) as usize;
            let producer = std::thread::spawn(move || {
                for c in samples.chunks(chunk) {
                    if tx
                        .send(asr::AudioChunk {
                            rate,
                            samples: c.to_vec(),
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                // Trailing silence so the last line gets closed.
                for _ in 0..150 {
                    let _ = tx.send(asr::AudioChunk {
                        rate,
                        samples: vec![0.0; chunk],
                    });
                }
            });
            let mut lines = Vec::new();
            // Caption delay: audio time when a word first shows up minus when it was spoken.
            let mut partial_history: Vec<(f32, usize)> = Vec::new(); // (audio time, words shown)
            let stop = AtomicBool::new(false);
            asr::run_engine(recognizer.as_ref().unwrap(), rx, &stop, |c| {
                if !c.is_final {
                    partial_history.push((c.end_secs, c.text.split_whitespace().count()));
                    return;
                }
                let line_start = (c.end_secs - c.audio.len() as f32 / 16_000.0).max(0.0);
                let word_starts = c
                    .tokens
                    .iter()
                    .zip(&c.token_times)
                    .filter(|(tok, _)| {
                        tok.starts_with(' ') && tok.trim().chars().any(char::is_alphanumeric)
                    })
                    .map(|(_, &t)| line_start + t);
                for (k, spoken) in word_starts.enumerate() {
                    let shown = partial_history
                        .iter()
                        .find(|(t, n)| *n > k && *t >= spoken)
                        .map(|(t, _)| *t)
                        .unwrap_or(c.end_secs);
                    delays.push((shown - spoken).max(0.0));
                }
                // Live text can run past this line (a held phrase plus what follows it):
                // those words are on screen already and belong to the next line.
                let words = c.text.split_whitespace().count();
                partial_history.retain_mut(|(_, n)| {
                    *n = n.saturating_sub(words);
                    *n > 0
                });
                lines.push(AsrLine {
                    start: line_start,
                    end: c.end_secs,
                    text: c.text,
                    tokens: c.tokens,
                    token_times: c.token_times,
                });
            });
            producer.join().unwrap();
            lines
        }
    };
    if let Some(path) = flag_path("--dump") {
        let dump: Vec<String> = asr_lines
            .iter()
            .map(|l| serde_json::to_string(l).unwrap())
            .collect();
        std::fs::write(path, dump.join("\n"))?;
    }

    // 2. Speaker labels on the finished lines (same order as live).
    let mut out = String::new();
    let mut lines = 0usize;
    let td = Instant::now();
    for l in &asr_lines {
        let a = ((l.start * 16_000.0) as usize).min(all_samples.len());
        let b = ((l.end * 16_000.0) as usize).clamp(a, all_samples.len());
        let audio = &all_samples[a..b];
        let segments = match diarizer.as_mut() {
            Some(d) => d.process_line(&l.text, audio, &l.tokens, &l.token_times),
            None => vec![speakers::Segment {
                text: l.text.clone(),
                speaker: None,
                start: 0.0,
                end: l.end - l.start,
            }],
        };
        for seg in segments {
            let line = serde_json::json!({
                "start": l.start + seg.start, "end": l.start + seg.end,
                "speaker": seg.speaker, "text": seg.text,
            });
            out.push_str(&line.to_string());
            out.push('\n');
            lines += 1;
        }
    }
    let diar_time = td.elapsed();
    let elapsed = t0.elapsed().as_secs_f32();
    std::fs::write(output, out)?;

    delays.sort_by(f32::total_cmp);
    let pct = |p: f32| {
        delays
            .get(((delays.len() as f32 - 1.0) * p) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    println!(
        "{{\"audio_secs\":{audio_secs:.1},\"elapsed_secs\":{elapsed:.1},\"rtf\":{:.3},\"speaker_ms_total\":{},\"lines\":{lines},\"delay_p50\":{:.2},\"delay_p90\":{:.2}}}",
        elapsed / audio_secs,
        diar_time.as_millis(),
        pct(0.5),
        pct(0.9)
    );
    Ok(())
}
