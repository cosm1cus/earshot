//! Audio capture: microphone or system output (loopback), downmixed to mono f32.
//!
//! cpal handles both platforms:
//! - Windows: opening an output device as input enables WASAPI loopback.
//! - macOS 14.4+: opening an output device as input creates a Core Audio process tap.

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use crossbeam_channel::Sender;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// Default input device (your voice).
    Mic,
    /// Default output device via loopback (call participants, videos, etc.).
    System,
}

/// A running capture. Dropping it stops the stream.
///
/// `cpal::Stream` is not `Send` on every platform, so keep this on the thread
/// that created it.
pub struct Capture {
    _stream: cpal::Stream,
    pub sample_rate: u32,
    pub device_name: String,
}

/// Opens the default device for `source` and sends mono chunks to `tx`.
pub fn open(source: Source, tx: Sender<Vec<f32>>) -> Result<Capture> {
    let host = cpal::default_host();
    let device = match source {
        Source::Mic => host.default_input_device(),
        Source::System => host.default_output_device(),
    }
    .ok_or_else(|| anyhow!("no default {source:?} device found"))?;

    let device_name = device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "unknown device".to_string());

    let supported = match source {
        Source::Mic => device.default_input_config(),
        Source::System => device.default_output_config(),
    }
    .with_context(|| format!("cannot query audio config of '{device_name}'"))?;

    let sample_rate = supported.sample_rate();
    let channels = supported.channels() as usize;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();

    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, channels, tx),
        SampleFormat::I16 => build::<i16>(&device, config, channels, tx),
        SampleFormat::I32 => build::<i32>(&device, config, channels, tx),
        SampleFormat::U16 => build::<u16>(&device, config, channels, tx),
        SampleFormat::U8 => build::<u8>(&device, config, channels, tx),
        other => Err(anyhow!("unsupported sample format {other:?}")),
    }
    .with_context(|| format!("cannot open audio stream on '{device_name}'"))?;

    stream.play().context("cannot start audio stream")?;

    Ok(Capture {
        _stream: stream,
        sample_rate,
        device_name,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    tx: Sender<Vec<f32>>,
) -> Result<cpal::Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = channels.max(1);
    let stream = device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], _| {
            let mono: Vec<f32> = data
                .chunks(channels)
                .map(|frame| {
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / frame.len() as f32
                })
                .collect();
            // Never block the audio thread; drop audio if the recognizer is far behind.
            let _ = tx.try_send(mono);
        },
        |err: cpal::Error| match err.kind() {
            // Loopback reports glitches whenever playback starts/stops; harmless.
            cpal::ErrorKind::Xrun => {}
            _ => eprintln!("audio stream error: {err}"),
        },
        None,
    )?;
    Ok(stream)
}
