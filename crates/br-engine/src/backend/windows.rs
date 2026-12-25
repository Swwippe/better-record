use std::sync::Arc;

pub use br_capture::wgc::{AdapterLuid as Adapter, CaptureInfo};
use br_capture::wgc::{AdapterSelection, D3D11Device, graphics_cards};
pub(crate) use br_capture::wgc::{Frame, WgcCapture as Capture};
use br_capture::{CaptureOptions, CaptureTarget, frame_interval};
pub(crate) use br_codec::mf::MfH264Encoder as Encoder;
use br_codec::webcam::{Device, Image};
use br_codec::{EncoderConfig, EncoderPreference, Submitted};
use br_core::{MonoTime, MonotonicClock, PhysicalSize};
pub(crate) use br_input::win::InputRecorder;
use br_platform::{DisplayInfo, SystemClock};

use super::{OpenDisplay, Prepared, sustained_fps};
use crate::EngineError;
use crate::session::RecordingConfig;

/// Chooses the graphics card and opens the capture and the encoder on it.
pub(crate) fn prepare(config: &RecordingConfig, display: Option<&DisplayInfo>) -> Result<Prepared, EngineError> {
    let selection = match (config.adapter, display) {
        (Some(luid), _) => AdapterSelection::Luid(luid),
        (None, Some(d)) => AdapterSelection::ForDisplay(d.id.clone()),
        (None, None) => AdapterSelection::Default,
    };
    let mut device = D3D11Device::create(&selection).or_else(|_| D3D11Device::create(&AdapterSelection::Default))?;
    let refresh = display.and_then(|d| d.refresh_hz);
    let open = |device: &Arc<D3D11Device>, fps: u32| -> Result<Prepared, EngineError> {
        device.go_first();
        let interval = frame_interval(refresh, Some(fps));
        let capture = Capture::prepare(
            Arc::clone(device),
            &CaptureOptions {
                target: config.target.clone(),
                frame_interval: interval,
            },
        )?;
        let encoder_config = EncoderConfig {
            preference: config.encoder,
            ..EncoderConfig::new(capture.info().initial_size, fps)
        };
        // Created before the origin: its start-up time is not part of the recording.
        let encoder = Encoder::new(Arc::clone(device), &encoder_config, SystemClock.now())?;
        Ok(Prepared {
            capture,
            encoder,
            interval,
            fps,
            open: open_display(device, fps),
        })
    };
    let mut prepared = open(&device, config.fps)?;
    if !prepared.encoder.info().hardware && config.encoder == EncoderPreference::HardwareFirst {
        // The card that drives this display cannot encode, but another one
        // may: Windows copies the pictures to it, for far less than
        // encoding on the processor.
        let first = device.adapter().luid;
        for luid in graphics_cards().unwrap_or_default().into_iter().filter(|&l| l != first) {
            let other = D3D11Device::create(&AdapterSelection::Luid(luid))
                .map_err(EngineError::from)
                .and_then(|d| open(&d, config.fps).map(|p| (d, p)));
            match other {
                Ok((d, p)) if p.encoder.info().hardware => {
                    tracing::info!("encoding on another graphics card: {}", d.adapter().name);
                    (device, prepared) = (d, p);
                    break;
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("graphics card {luid} cannot record: {e}"),
            }
        }
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let sustained = sustained_fps(config.fps, prepared.encoder.info(), cores);
    if sustained < config.fps {
        tracing::info!("no graphics card encodes and {cores} logical processors: {sustained} images per second");
        drop(prepared);
        prepared = open(&device, sustained)?;
    }
    Ok(prepared)
}

/// Windows copies the pictures of a display that another card drives.
fn open_display(device: &Arc<D3D11Device>, fps: u32) -> OpenDisplay {
    let device = Arc::clone(device);
    Arc::new(move |display| {
        let options = CaptureOptions {
            target: CaptureTarget::Display(display.id.clone()),
            frame_interval: frame_interval(display.refresh_hz, Some(fps)),
        };
        Ok(Capture::prepare(Arc::clone(&device), &options)?)
    })
}

/// Never waits: a busy encoder drops the frame and counts it (`false`).
pub(crate) fn encode(encoder: &mut Encoder, frame: &Frame, pts: MonoTime) -> Result<bool, EngineError> {
    Ok(encoder.encode(&frame.texture()?, frame.valid_size(), pts)? != Submitted::DroppedNoSlot)
}

pub(crate) fn avcc(encoder: &Encoder) -> Option<Vec<u8>> {
    encoder.avcc()
}

pub(crate) fn webcam_device() -> Result<Device, EngineError> {
    Ok(D3D11Device::create(&AdapterSelection::Default)?)
}

pub(crate) fn webcam_encoder(device: Device, config: &EncoderConfig) -> Result<Encoder, EngineError> {
    Ok(Encoder::new(device, config, SystemClock.now())?)
}

pub(crate) fn encode_image(
    encoder: &mut Encoder,
    image: &Image,
    size: PhysicalSize,
    pts: MonoTime,
) -> Result<(), EngineError> {
    encoder.encode(image, size, pts)?;
    Ok(())
}
