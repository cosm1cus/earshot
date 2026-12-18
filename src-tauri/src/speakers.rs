//! Lightweight online speaker identification.
//!
//! Every finished caption line is turned into a voice embedding; lines whose
//! embeddings are close (cosine similarity) get the same "Speaker N" label.
//!
//! Two refinements on top of per-line clustering:
//! - A line is split where the voice changes: at pauses between words we
//!   compare ~3 s of audio on each side and cut when they sound different.
//! - A new voice gets its own label only once two more lines confirm it, so a
//!   few noisy lines do not spawn "Speaker 7".

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};

const SAMPLE_RATE: i32 = 16_000;
/// Lines shorter than this give unreliable embeddings: never start a new speaker from them.
const MIN_NEW_SPEAKER_SECS: f32 = 1.2;
/// Similarity needed to reuse an existing speaker.
pub const DEFAULT_MATCH_THRESHOLD: f32 = 0.5;
/// Below this similarity the two sides of a pause are treated as different people.
pub const DEFAULT_SPLIT_THRESHOLD: f32 = 0.35;
/// Minimum pause between words to consider a split there (after ". ? !" a shorter one is enough).
const SPLIT_MIN_GAP_SECS: f32 = 0.32;
const SPLIT_MIN_GAP_AFTER_SENTENCE_SECS: f32 = 0.12;
/// Each side of a split must be at least this long.
const SPLIT_MIN_PART_SECS: f32 = 1.0;
/// Audio compared on each side of a candidate split.
const SPLIT_WINDOW_SECS: f32 = 3.0;
const MAX_SPEAKERS: usize = 8;
const MAX_PENDING: usize = 4;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub match_threshold: f32,
    /// Cut lines at voice changes (`None` disables splitting).
    pub split_threshold: Option<f32>,
    /// Hold back a label for a new voice until more lines confirm it.
    pub confirm_new: bool,
    /// Lines that must match a new voice before it gets a label (with `confirm_new`).
    pub confirm_count: u32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            match_threshold: DEFAULT_MATCH_THRESHOLD,
            split_threshold: Some(DEFAULT_SPLIT_THRESHOLD),
            confirm_new: true,
            // 3 cut spurious labels from 12 to 4 on the eval set for -0.5 pt accuracy.
            confirm_count: 3,
        }
    }
}

/// Part of a caption line attributed to one speaker.
#[derive(Clone, Debug)]
pub struct Segment {
    pub text: String,
    pub speaker: Option<String>,
    /// Seconds from the start of the line audio.
    pub start: f32,
    pub end: f32,
}

/// Finds `<dir>/speaker/*.onnx`.
pub fn find_model(dir: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("speaker"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "onnx"))
        .collect();
    files.sort();
    files.into_iter().next()
}

pub fn load_extractor(model: &Path) -> Result<SpeakerEmbeddingExtractor> {
    let config = SpeakerEmbeddingExtractorConfig {
        model: Some(model.to_string_lossy().into_owned()),
        num_threads: 2,
        provider: Some("cpu".to_string()),
        ..Default::default()
    };
    SpeakerEmbeddingExtractor::create(&config)
        .ok_or_else(|| anyhow!("failed to load speaker model {}", model.display()))
}

struct Cluster {
    centroid: Vec<f32>,
    count: u32,
    /// Display number once confirmed ("Speaker {label}").
    label: Option<usize>,
}

/// A word reconstructed from model tokens.
struct Word {
    text: String,
    start: f32,
    last_token: f32,
}

/// Assigns speaker labels within one capture session.
pub struct Diarizer {
    extractor: Arc<SpeakerEmbeddingExtractor>,
    opts: Options,
    clusters: Vec<Cluster>,
    next_label: usize,
    last_label: Option<usize>,
}

impl Diarizer {
    pub fn new(extractor: Arc<SpeakerEmbeddingExtractor>) -> Self {
        Self::with_options(extractor, Options::default())
    }

    pub fn with_options(extractor: Arc<SpeakerEmbeddingExtractor>, opts: Options) -> Self {
        Self {
            extractor,
            opts,
            clusters: Vec::new(),
            next_label: 1,
            last_label: None,
        }
    }

    /// Returns a label like "Speaker 2" for one stretch of 16 kHz audio.
    pub fn identify(&mut self, samples: &[f32]) -> Option<String> {
        let secs = samples.len() as f32 / SAMPLE_RATE as f32;
        let label = match self.embed(samples) {
            Some(embedding) => self.assign(embedding, secs >= MIN_NEW_SPEAKER_SECS),
            None => self.last_label,
        }?;
        self.last_label = Some(label);
        Some(format!("Speaker {label}"))
    }

    /// Splits a finished line at voice changes and labels each part.
    pub fn process_line(
        &mut self,
        text: &str,
        audio: &[f32],
        tokens: &[String],
        token_times: &[f32],
    ) -> Vec<Segment> {
        let total = audio.len() as f32 / SAMPLE_RATE as f32;
        let words = words_from_tokens(tokens, token_times);
        let mut cuts = Vec::new();
        if let (Some(th), true) = (self.opts.split_threshold, words.len() >= 2) {
            self.find_cuts(audio, &words, 0, words.len(), th, 0, &mut cuts);
            cuts.sort_unstable();
        }

        if cuts.is_empty() {
            let speaker = self.identify(audio);
            return vec![Segment {
                text: text.to_string(),
                speaker,
                start: 0.0,
                end: total,
            }];
        }

        let mut bounds = vec![0];
        bounds.extend(cuts.iter().copied());
        bounds.push(words.len());
        let mut merged: Vec<Segment> = Vec::new();
        for pair in bounds.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let start = if a == 0 { 0.0 } else { cut_time(&words, a) };
            let end = if b == words.len() {
                total
            } else {
                cut_time(&words, b)
            };
            let speaker = self.identify(slice_secs(audio, start, end));
            let part: String = words[a..b].iter().map(|w| w.text.as_str()).collect();
            let part = part.trim().to_string();
            // Neighbours that ended up with the same label stay one line.
            match merged.last_mut() {
                Some(prev) if prev.speaker == speaker => {
                    prev.text = format!("{} {}", prev.text, part);
                    prev.end = end;
                }
                _ => merged.push(Segment {
                    text: part,
                    speaker,
                    start,
                    end,
                }),
            }
        }
        merged
    }

    /// Recursively finds word indices `i` (cut before word i) inside `words[lo..hi]`.
    #[allow(clippy::too_many_arguments)]
    fn find_cuts(
        &self,
        audio: &[f32],
        words: &[Word],
        lo: usize,
        hi: usize,
        threshold: f32,
        depth: u32,
        cuts: &mut Vec<usize>,
    ) {
        if depth > 3 || hi - lo < 2 {
            return;
        }
        let total = audio.len() as f32 / SAMPLE_RATE as f32;
        let region_start = if lo == 0 { 0.0 } else { cut_time(words, lo) };
        let region_end = if hi == words.len() {
            total
        } else {
            cut_time(words, hi)
        };

        let mut best: Option<(usize, f32)> = None;
        for i in lo + 1..hi {
            let gap = words[i].start - words[i - 1].last_token;
            let after_sentence = words[i - 1].text.trim_end().ends_with(['.', '?', '!']);
            let min_gap = if after_sentence {
                SPLIT_MIN_GAP_AFTER_SENTENCE_SECS
            } else {
                SPLIT_MIN_GAP_SECS
            };
            if gap < min_gap {
                continue;
            }
            let t = cut_time(words, i);
            if t - region_start < SPLIT_MIN_PART_SECS || region_end - t < SPLIT_MIN_PART_SECS {
                continue;
            }
            let left = slice_secs(audio, (t - SPLIT_WINDOW_SECS).max(region_start), t);
            let right = slice_secs(audio, t, (t + SPLIT_WINDOW_SECS).min(region_end));
            let (Some(l), Some(r)) = (self.embed(left), self.embed(right)) else {
                continue;
            };
            let sim = dot(&l, &r);
            if best.is_none_or(|(_, s)| sim < s) {
                best = Some((i, sim));
            }
        }
        if let Some((i, sim)) = best
            && sim < threshold
        {
            cuts.push(i);
            self.find_cuts(audio, words, lo, i, threshold, depth + 1, cuts);
            self.find_cuts(audio, words, i, hi, threshold, depth + 1, cuts);
        }
    }

    fn embed(&self, samples: &[f32]) -> Option<Vec<f32>> {
        let stream = self.extractor.create_stream()?;
        stream.accept_waveform(SAMPLE_RATE, samples);
        stream.input_finished();
        if !self.extractor.is_ready(&stream) {
            return None;
        }
        let mut v = self.extractor.compute(&stream)?;
        normalize(&mut v);
        Some(v)
    }

    /// Returns the display label for an embedding, updating the clusters.
    fn assign(&mut self, embedding: Vec<f32>, may_create: bool) -> Option<usize> {
        let best = self
            .clusters
            .iter()
            .enumerate()
            .map(|(i, c)| (i, dot(&c.centroid, &embedding)))
            .max_by(|a, b| a.1.total_cmp(&b.1));

        if let Some((i, score)) = best
            && score >= self.opts.match_threshold
        {
            self.update(i, &embedding);
            let confirmed =
                self.clusters[i].count >= self.opts.confirm_count || !self.opts.confirm_new;
            if self.clusters[i].label.is_none() && confirmed && self.next_label <= MAX_SPEAKERS {
                self.clusters[i].label = Some(self.next_label);
                self.next_label += 1;
            }
            return self.clusters[i]
                .label
                .or_else(|| self.closest_label(&embedding));
        }

        if !may_create || self.next_label > MAX_SPEAKERS {
            // Short line or too many speakers: closest known voice.
            return self.closest_label(&embedding).or(self.last_label);
        }

        let any_labeled = self.clusters.iter().any(|c| c.label.is_some());
        let label = if self.opts.confirm_new && any_labeled {
            // Pending until enough lines match; keep only a few around.
            let pending: Vec<usize> = (0..self.clusters.len())
                .filter(|&i| self.clusters[i].label.is_none())
                .collect();
            if pending.len() >= MAX_PENDING {
                self.clusters.remove(pending[0]);
            }
            None
        } else {
            self.next_label += 1;
            Some(self.next_label - 1)
        };
        let shown = label.or_else(|| self.closest_label(&embedding));
        self.clusters.push(Cluster {
            centroid: embedding,
            count: 1,
            label,
        });
        shown
    }

    fn closest_label(&self, embedding: &[f32]) -> Option<usize> {
        self.clusters
            .iter()
            .filter_map(|c| c.label.map(|l| (l, dot(&c.centroid, embedding))))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(l, _)| l)
    }

    fn update(&mut self, i: usize, embedding: &[f32]) {
        let c = &mut self.clusters[i];
        // Running mean, capped so the centroid keeps adapting to the voice.
        let n = c.count.min(20) as f32;
        for (x, e) in c.centroid.iter_mut().zip(embedding) {
            *x = (*x * n + e) / (n + 1.0);
        }
        normalize(&mut c.centroid);
        c.count += 1;
    }
}

fn words_from_tokens(tokens: &[String], times: &[f32]) -> Vec<Word> {
    let mut words: Vec<Word> = Vec::new();
    if tokens.len() != times.len() {
        return words;
    }
    for (tok, &t) in tokens.iter().zip(times) {
        let tok = tok.replace('\u{2581}', " ");
        let is_punct =
            !tok.trim().is_empty() && tok.trim().chars().all(|c| c.is_ascii_punctuation());
        match words.last_mut() {
            Some(w) if !tok.starts_with(' ') || is_punct => {
                w.text.push_str(&tok);
                if !is_punct {
                    w.last_token = t;
                }
            }
            _ => words.push(Word {
                text: tok,
                start: t,
                last_token: t,
            }),
        }
    }
    words
}

/// Cut point between word `i - 1` and word `i`: middle of the pause.
fn cut_time(words: &[Word], i: usize) -> f32 {
    (words[i - 1].last_token + words[i].start) / 2.0
}

fn slice_secs(audio: &[f32], start: f32, end: f32) -> &[f32] {
    let a = ((start * SAMPLE_RATE as f32) as usize).min(audio.len());
    let b = ((end * SAMPLE_RATE as f32) as usize).clamp(a, audio.len());
    &audio[a..b]
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn normalize(v: &mut [f32]) {
    let norm = dot(v, v).sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run with: cargo test --release speakers -- --ignored --nocapture
    #[test]
    #[ignore = "needs ../models/speaker/*.onnx and ../models/speaker_test/*.wav"]
    fn speakers_are_told_apart() {
        let models = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models");
        let extractor = Arc::new(load_extractor(&find_model(&models).unwrap()).unwrap());
        // Every clip is one clean utterance, so no confirmation delay here.
        let opts = Options {
            confirm_new: false,
            ..Default::default()
        };
        let mut d = Diarizer::with_options(extractor, opts);
        let order = [
            ("fangjun-sr-1", "A"),
            ("leijun-sr-1", "B"),
            ("fangjun-sr-2", "A"),
            ("liudehua-sr-1", "C"),
            ("leijun-sr-2", "B"),
            ("fangjun-test-sr-1", "A"),
            ("liudehua-sr-2", "C"),
            ("leijun-test-sr-1", "B"),
        ];
        let mut mapping = std::collections::HashMap::new();
        for (file, truth) in order {
            let path = models.join("speaker_test").join(format!("{file}.wav"));
            let wave = sherpa_onnx::Wave::read(path.to_str().unwrap()).unwrap();
            assert_eq!(wave.sample_rate(), SAMPLE_RATE);
            let t = std::time::Instant::now();
            let label = d.identify(wave.samples()).unwrap();
            println!("{file:20} -> {label} ({} ms)", t.elapsed().as_millis());
            let expected = mapping.entry(truth).or_insert_with(|| label.clone());
            assert_eq!(*expected, label, "{file} mislabeled");
        }
        assert_eq!(mapping.len(), 3);
        let unique: std::collections::HashSet<_> = mapping.values().collect();
        assert_eq!(unique.len(), 3, "different people got the same label");
    }

    #[test]
    fn words_are_rebuilt_from_tokens() {
        let tokens: Vec<String> = [" Hi", ",", " how", " are", " y", "ou", "?"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let times = [0.1, 0.2, 0.8, 1.0, 1.2, 1.3, 1.4];
        let words = words_from_tokens(&tokens, &times);
        let texts: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
        assert_eq!(texts, [" Hi,", " how", " are", " you?"]);
        assert_eq!(words[0].last_token, 0.1);
        assert_eq!(words[3].start, 1.2);
        assert_eq!(words[3].last_token, 1.3);
    }
}
