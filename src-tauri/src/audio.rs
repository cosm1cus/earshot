//! Audio capture: microphone or system output (loopback), downmixed to mono f32.
//!
//! cpal handles both platforms:
//! - Windows: opening an output device as input enables WASAPI loopback.
//! - macOS 14.4+: opening an output device as input creates a Core Audio process tap.
//!
//! Capture runs on a supervisor thread that follows the system default device:
//! plugging in headphones or switching the output mid-call reopens the stream
//! on the new device instead of silently capturing nothing.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use crossbeam_channel::Sender;
use serde::{Deserialize, Serialize};

use crate::asr::AudioChunk as Chunk;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Default input device (your voice).
    Mic,
    /// Default output device via loopback (call participants, videos, etc.).
    System,
}

/// How often the supervisor checks whether the default device changed.
const DEVICE_POLL: Duration = Duration::from_secs(2);

/// Starts capturing `source` on a background thread until `stop` is set.
/// Returns the initial device name, or an error if no device could be opened.
/// `on_switch` is called with the new device name after a reconnect.
/// `level` receives the peak amplitude seen since it was last reset (as f32 bits).
pub fn spawn_capture(
    source: Source,
    tx: Sender<Chunk>,
    stop: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    on_switch: impl Fn(String) + Send + 'static,
) -> Result<String> {
    let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<String, String>>(1);
    std::thread::Builder::new()
        .name(format!("capture-{source:?}"))
        .spawn(move || supervise(source, tx, stop, level, ready_tx, on_switch))?;
    match ready_rx.recv() {
        Ok(Ok(name)) => Ok(name),
        Ok(Err(e)) => Err(anyhow!(e)),
        Err(_) => Err(anyhow!("audio thread exited unexpectedly")),
    }
}

fn supervise(
    source: Source,
    tx: Sender<Chunk>,
    stop: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
    ready_tx: Sender<Result<String, String>>,
    on_switch: impl Fn(String),
) {
    let failed = Arc::new(AtomicBool::new(false));
    let mut current = match open(source, tx.clone(), failed.clone(), level.clone()) {
        Ok(c) => {
            let _ = ready_tx.send(Ok(c.device_name.clone()));
            Some(c)
        }
        Err(e) => {
            let _ = ready_tx.send(Err(format!("{e:#}")));
            return;
        }
    };

    let mut last_poll = Instant::now();
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        let broken = failed.load(Ordering::Relaxed) || current.is_none();
        let poll_due = last_poll.elapsed() >= DEVICE_POLL;
        if !broken && !poll_due {
            continue;
        }
        last_poll = Instant::now();
        let default_id = default_device(source).and_then(|d| d.id().ok());
        let changed = match (&current, &default_id) {
            (Some(c), Some(id)) => c.device_id.as_ref() != Some(id),
            _ => false,
        };
        if !broken && !changed {
            continue;
        }
        // Reopen on whatever the default device is now.
        current = None;
        failed.store(false, Ordering::Relaxed);
        match open(source, tx.clone(), failed.clone(), level.clone()) {
            Ok(c) => {
                log::info!("{source:?} capture switched to '{}'", c.device_name);
                on_switch(c.device_name.clone());
                current = Some(c);
            }
            Err(e) => log::warn!("{source:?} capture reopen failed: {e:#}"),
        }
    }
}

/// A running capture. Dropping it stops the stream. `cpal::Stream` is not
/// `Send` on every platform, so it lives and dies on the supervisor thread.
struct Capture {
    _stream: cpal::Stream,
    device_name: String,
    device_id: Option<cpal::DeviceId>,
}

fn default_device(source: Source) -> Option<cpal::Device> {
    let host = cpal::default_host();
    match source {
        Source::Mic => host.default_input_device(),
        Source::System => host.default_output_device(),
    }
}

fn open(
    source: Source,
    tx: Sender<Chunk>,
    failed: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
) -> Result<Capture> {
    let device = default_device(source).ok_or_else(|| match source {
        Source::Mic => anyhow!("no microphone found"),
        Source::System => anyhow!("no audio output device found"),
    })?;

    let device_name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "unknown device".to_string());

    let supported = match source {
        Source::Mic => device.default_input_config(),
        Source::System => device.default_output_config(),
    }
    .with_context(|| format!("cannot query audio config of '{device_name}'"))?;

    let rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, channels, rate, tx, failed, level),
        SampleFormat::I16 => build::<i16>(&device, config, channels, rate, tx, failed, level),
        SampleFormat::I32 => build::<i32>(&device, config, channels, rate, tx, failed, level),
        SampleFormat::U16 => build::<u16>(&device, config, channels, rate, tx, failed, level),
        SampleFormat::U8 => build::<u8>(&device, config, channels, rate, tx, failed, level),
        other => Err(anyhow!("unsupported sample format {other:?}")),
    }
    .with_context(|| format!("cannot open audio stream on '{device_name}'"))?;

    stream.play().context("cannot start audio stream")?;

    Ok(Capture {
        _stream: stream,
        device_name,
        device_id: device.id().ok(),
    })
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    rate: u32,
    tx: Sender<Chunk>,
    failed: Arc<AtomicBool>,
    level: Arc<AtomicU32>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    let stream = device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let samples: Vec<f32> = data
                .chunks(channels)
                .map(|frame| {
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32
                })
                .collect();
            // Non-negative f32 bit patterns sort like the numbers, so fetch_max works.
            let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
            level.fetch_max(peak.to_bits(), Ordering::Relaxed);
            // Never block the audio thread; drop audio if the recognizer is far behind.
            let _ = tx.try_send(Chunk { rate, samples });
        },
        move |err: cpal::Error| match err.kind() {
            // Glitches (loopback reports them whenever playback starts/stops) and
            // rerouting the stream already handled are harmless.
            cpal::ErrorKind::Xrun
            | cpal::ErrorKind::RealtimeDenied
            | cpal::ErrorKind::DeviceChanged => {}
            _ => {
                log::warn!("audio stream error: {err}");
                failed.store(true, Ordering::Relaxed);
            }
        },
        None,
    )?;
    Ok(stream)
}
