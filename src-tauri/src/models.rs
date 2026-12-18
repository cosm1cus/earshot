//! In-app download of the multilingual speech model (Ukrainian and 24 more
//! languages), so the installer stays small for English-only users.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use serde::Serialize;

const HF_BASE: &str =
    "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/main";
const VAD_URL: &str =
    "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx";
const MODEL_FILES: [&str; 4] = [
    "tokens.txt",
    "decoder.int8.onnx",
    "joiner.int8.onnx",
    "encoder.int8.onnx",
];
/// Rough total for the progress bar before servers report sizes.
pub const APPROX_BYTES: u64 = 673_000_000;

#[derive(Clone, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Progress {
    Running { done: u64, total: u64 },
    Done,
    Error { message: String },
}

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Downloads into `models_dir/<MULTI_MODEL_DIR>` and `models_dir/silero_vad.onnx`.
/// Files go to `.part` names first, so a broken download never looks complete.
pub fn download_multi(models_dir: PathBuf, report: impl Fn(Progress) + Send + 'static) {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let result = run(&models_dir, &report);
        RUNNING.store(false, Ordering::SeqCst);
        match result {
            Ok(()) => report(Progress::Done),
            Err(e) => {
                log::warn!("model download failed: {e:#}");
                report(Progress::Error {
                    message: format!("{e:#}"),
                });
            }
        }
    });
}

fn run(models_dir: &Path, report: &dyn Fn(Progress)) -> Result<()> {
    let model_dir = models_dir.join(crate::asr::MULTI_MODEL_DIR);
    std::fs::create_dir_all(&model_dir)
        .with_context(|| format!("cannot create {}", model_dir.display()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(None)
        .build()?;

    let mut jobs: Vec<(String, PathBuf)> = MODEL_FILES
        .iter()
        .map(|f| (format!("{HF_BASE}/{f}"), model_dir.join(f)))
        .collect();
    jobs.push((
        VAD_URL.to_string(),
        models_dir.join(crate::asr::VAD_MODEL_FILE),
    ));
    jobs.retain(|(_, path)| !path.is_file());

    let mut done: u64 = 0;
    let mut last_report = Instant::now();
    for (url, path) in jobs {
        let mut resp = client
            .get(&url)
            .send()
            .with_context(|| format!("cannot download {url}"))?;
        if !resp.status().is_success() {
            return Err(anyhow!("download failed ({}) for {url}", resp.status()));
        }
        let part = path.with_extension("part");
        let mut file =
            File::create(&part).with_context(|| format!("cannot write {}", part.display()))?;
        let mut buf = vec![0u8; 1 << 16];
        loop {
            let n = resp.read(&mut buf).context("connection dropped")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            done += n as u64;
            if last_report.elapsed() > Duration::from_millis(250) {
                last_report = Instant::now();
                report(Progress::Running {
                    done,
                    total: APPROX_BYTES.max(done),
                });
            }
        }
        file.flush()?;
        drop(file);
        std::fs::rename(&part, &path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real download (~673 MB) into $LC_DOWNLOAD_DIR:
    /// LC_DOWNLOAD_DIR=... cargo test --profile fast download_multi_real -- --ignored --nocapture
    #[test]
    #[ignore = "downloads ~673 MB"]
    fn download_multi_real() {
        let dir = PathBuf::from(std::env::var("LC_DOWNLOAD_DIR").expect("set LC_DOWNLOAD_DIR"));
        let t = Instant::now();
        run(&dir, &|p| {
            if let Progress::Running { done, .. } = p
                && done % 100_000_000 < 3_000_000
            {
                println!("{} MB", done / 1_000_000);
            }
        })
        .unwrap();
        println!("done in {:.0}s", t.elapsed().as_secs_f32());
        assert!(crate::asr::find_multi_model(&dir).is_some());
    }
}
