//! Appends finished caption lines to a timestamped .txt file.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::Local;

pub struct Transcript {
    path: PathBuf,
    file: BufWriter<File>,
}

impl Transcript {
    /// Creates `<dir>/YYYY-MM-DD_HH-MM-SS.txt`.
    pub fn create(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create folder {}", dir.display()))?;
        let now = Local::now();
        let path = dir.join(format!("{}.txt", now.format("%Y-%m-%d_%H-%M-%S")));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("cannot create {}", path.display()))?;
        let mut t = Self {
            path,
            file: BufWriter::new(file),
        };
        t.write_raw(&format!(
            "Live Captions — {}\n\n",
            now.format("%Y-%m-%d %H:%M")
        ));
        Ok(t)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&mut self, speaker: Option<&str>, text: &str) {
        let time = Local::now().format("%H:%M:%S");
        let line = match speaker {
            Some(s) => format!("[{time}] {s}: {text}\n"),
            None => format!("[{time}] {text}\n"),
        };
        self.write_raw(&line);
    }

    fn write_raw(&mut self, s: &str) {
        // Flush every line so nothing is lost if the app is killed.
        if let Err(e) = self
            .file
            .write_all(s.as_bytes())
            .and_then(|_| self.file.flush())
        {
            eprintln!("transcript write failed: {e}");
        }
    }
}
