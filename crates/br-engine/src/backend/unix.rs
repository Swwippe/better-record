//! What is the same on Linux and macOS: one capture, and one encoder that
//! needs no graphics device from us.

use std::convert::Infallible;
use std::sync::Arc;

use br_capture::{CaptureOptions, CaptureTarget, frame_interval};
use br_codec::EncoderConfig;
use br_codec::webcam::Device;
use br_core::MonotonicClock;
pub(crate) use br_input::InputRecorder;
use br_platform::{DisplayInfo, SystemClock};

#[cfg(target_os = "linux")]
use super::linux::{Capture, Encoder};
#[cfg(target_os = "macos")]
use super::macos::{Capture, Encoder};
use super::{OpenDisplay, Prepared, sustained_fps};
use crate::EngineError;
use crate::session::RecordingConfig;

/// There is no choice of graphics card.
pub type Adapter = Infallible;

pub(crate) fn prepare(config: &RecordingConfig, display: Option<&DisplayInfo>) -> Result<Prepared, EngineError> {
    let refresh = display.and_then(|d| d.refresh_hz);
    let open = |fps: u32| -> Result<Prepared, EngineError> {
        let interval = frame_interval(refresh, Some(fps));
        let capture = Capture::prepare(&CaptureOptions {
            target: config.target.clone(),
            frame_interval: interval,
        })?;
        let encoder_config = EncoderConfig {
            preference: config.encoder,
            ..EncoderConfig::new(capture.info().initial_size, fps)
        };
        // Created before the origin: its start-up time is not part of the recording.
        let encoder = Encoder::new(&encoder_config, SystemClock.now())?;
        Ok(Prepared {
            capture,
            encoder,
            interval,
            fps,
            open: open_display(fps),
        })
    };
    let prepared = open(config.fps)?;
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let sustained = sustained_fps(config.fps, prepared.encoder.info(), cores);
    if sustained < config.fps {
        tracing::info!("{cores} logical processors: {sustained} images per second");
        drop(prepared);
        return open(sustained);
    }
    Ok(prepared)
}

fn open_display(fps: u32) -> OpenDisplay {
    Arc::new(move |display| {
        Ok(Capture::prepare(&CaptureOptions {
            target: CaptureTarget::Display(display.id.clone()),
            frame_interval: frame_interval(display.refresh_hz, Some(fps)),
        })?)
    })
}

/// Read from the first keyframe instead.
pub(crate) fn avcc(_: &Encoder) -> Option<Vec<u8>> {
    None
}

pub(crate) fn webcam_device() -> Result<Device, EngineError> {
    Ok(Device)
}

pub(crate) fn webcam_encoder(_: Device, config: &EncoderConfig) -> Result<Encoder, EngineError> {
    Ok(Encoder::new(config, SystemClock.now())?)
}
