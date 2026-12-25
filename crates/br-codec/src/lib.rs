//! Hardware video encode and decode behind the `VideoEncoder` / `VideoDecoder`
//! traits. Backends: Media Foundation, VideoToolbox, Vulkan Video.
//!
//! H.264 through Media Foundation on Windows (the `mf` module), on the
//! processor on Linux (the `openh264` module), and through VideoToolbox on
//! macOS (the `videotoolbox` module), with frame-accurate access to recorded
//! fMP4 files (the [`reader`] module). The encoder's output is what the MP4 muxer expects: Annex B access
//! units, no B-frames (`pts == dts`), a keyframe at least every second,
//! timestamps taken from the capture (variable frame rate), and BT.709
//! limited-range colour signalled in the bitstream.

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod aac;
/// H.264 bitstream helpers, shared with the muxer.
pub use br_mux::h264;
pub mod i420;
#[cfg(windows)]
pub mod mf;
pub mod nv12;
#[cfg(target_os = "linux")]
pub mod openh264;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod picture;
pub mod reader;
#[cfg(target_os = "macos")]
pub mod videotoolbox;
pub mod webcam;

use std::time::Duration;

use br_core::{ErrorCode, MediaTime, PhysicalSize};
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncoderConfig {
    /// Size of the captured picture. The encoded size is its even crop, see
    /// [`nv12::encoded_size`].
    pub source_size: PhysicalSize,
    /// Nominal frame rate, used for the GOP length and the bitrate. Actual
    /// frame times are variable and come from the capture.
    pub fps: u32,
    /// Maximum time between keyframes (seeking granularity in the editor).
    pub keyframe_interval: Duration,
    /// 1 to 100, for encoders that support quality-based rate control.
    pub quality: u8,
    /// Target bitrate when the encoder needs one, in bits per second.
    /// `None` derives it from size and frame rate.
    pub bitrate: Option<u32>,
    pub preference: EncoderPreference,
}

impl EncoderConfig {
    pub fn new(source_size: PhysicalSize, fps: u32) -> Self {
        Self {
            source_size,
            fps,
            keyframe_interval: Duration::from_secs(1),
            quality: 70,
            bitrate: None,
            preference: EncoderPreference::HardwareFirst,
        }
    }

    /// Bits per second: about 0.1 bit per pixel per frame, which keeps screen
    /// content (text, sharp edges) clean, within 2 and 80 Mbit/s.
    pub fn effective_bitrate(&self) -> u32 {
        self.bitrate.unwrap_or_else(|| {
            let size = nv12::encoded_size(self.source_size);
            let bits = size.area() * u64::from(self.fps.max(1)) / 10;
            u32::try_from(bits.clamp(2_000_000, 80_000_000)).unwrap_or(80_000_000)
        })
    }

    /// Frames between keyframes at the nominal rate (at least 1).
    pub fn gop_frames(&self) -> u32 {
        let frames = self.keyframe_interval.as_secs_f64() * f64::from(self.fps.max(1));
        // Bounded to u32 by the clamp.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=u32::MAX"
        )]
        let gop = frames.round().clamp(1.0, f64::from(u32::MAX)) as u32;
        gop
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderPreference {
    /// A hardware encoder on the capture adapter, else the software encoder.
    HardwareFirst,
    /// Always the software encoder (tests, broken drivers).
    SoftwareOnly,
}

/// One encoded access unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedPacket {
    /// Presentation time on the segment timeline.
    pub pts: MediaTime,
    /// Decode time. Equal to `pts`: the stream has no B-frames.
    pub dts: MediaTime,
    pub keyframe: bool,
    /// Annex B (start codes). Keyframes carry SPS and PPS in-band.
    pub data: Vec<u8>,
}

/// How bitrate is controlled, as accepted by the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum RateControl {
    Quality {
        quality: u8,
    },
    UnconstrainedVbr {
        bitrate: u32,
    },
    PeakConstrainedVbr {
        bitrate: u32,
        peak: u32,
    },
    Cbr {
        bitrate: u32,
    },
    /// The encoder refused every mode we asked for.
    EncoderDefault,
}

/// What converts BGRA to NV12.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Converter {
    /// The GPU video processor, on the capture device.
    VideoProcessor,
    /// Read back and converted on the CPU (no video processor available).
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderInfo {
    pub name: String,
    pub hardware: bool,
    /// Adapter the encoder runs on, for hardware encoders.
    pub adapter_luid: Option<String>,
    /// Frames reach the encoder as GPU textures (no CPU copy).
    pub gpu_input: bool,
    pub asynchronous: bool,
    pub converter: Converter,
    pub encoded_size: PhysicalSize,
    pub rate_control: RateControl,
    pub gop_frames: u32,
    /// The encoder accepted "zero B-frames". The bitstream is checked too.
    pub b_frames_disabled: bool,
}

/// Counters for one encoding session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncoderStats {
    pub submitted: u64,
    /// No free NV12 surface (or input slot): the encoder is behind.
    pub dropped_no_slot: u64,
    /// Frames composed before the segment origin.
    pub skipped_before_origin: u64,
    /// Times a timestamp was nudged forward to stay strictly increasing.
    pub timestamp_adjustments: u64,
    pub packets: u64,
    pub keyframes: u64,
    /// Keyframes requested because `keyframe_interval` passed without one
    /// (the GOP counts frames, and capture slows down on static content).
    pub forced_keyframes: u64,
    pub bytes: u64,
    /// Output type renegotiations requested by the encoder.
    pub stream_changes: u64,
    /// NV12 surfaces still held after draining. Must be zero.
    pub surfaces_leaked: u64,
}

/// What happened to a frame given to the encoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submitted {
    Queued,
    /// The encoder is behind; the frame was dropped, never waited for.
    DroppedNoSlot,
    SkippedBeforeOrigin,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CodecError {
    #[error("not supported by the video codec: {0}")]
    Unsupported(&'static str),
    #[error("no usable H.264 encoder: {0}")]
    NoEncoder(String),
    #[error("the video codec could not be downloaded from Cisco, check the internet connection: {0}")]
    VideoCodecMissing(String),
    #[error("the video codec is turned off: turn it on in the settings")]
    VideoCodecOff,
    #[error("{operation} failed on the NVIDIA card: status {status} {detail}")]
    Nvenc {
        operation: &'static str,
        status: u32,
        detail: String,
    },
    #[cfg(target_os = "macos")]
    #[error("{operation} failed in VideoToolbox: status {status}")]
    VideoToolbox { operation: &'static str, status: i32 },
    #[error("the webcam: {0}")]
    Webcam(String),
    #[error("the camera may not be used: allow Better Record in System Settings, Privacy & Security, Camera")]
    CameraDenied,
    #[error("the encoder thread stopped: {0}")]
    WorkerStopped(String),
    #[error("the encoder did not finish draining within {0:?}")]
    DrainTimeout(Duration),
    #[error(transparent)]
    Bitstream(#[from] br_mux::h264::BitstreamError),
    #[error("cannot read the video: {0}")]
    Container(String),
    #[cfg(windows)]
    #[error("{operation} failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl CodecError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Unsupported(_) | Self::NoEncoder(_) | Self::VideoCodecOff => ErrorCode::Unsupported,
            Self::Bitstream(_) | Self::Container(_) => ErrorCode::InvalidData,
            Self::WorkerStopped(_) | Self::DrainTimeout(_) => ErrorCode::Internal,
            // The device is gone or was never usable.
            Self::Nvenc { status: 4 | 5, .. } => ErrorCode::DeviceLost,
            Self::Nvenc { .. } | Self::Webcam(_) | Self::VideoCodecMissing(_) => ErrorCode::Os,
            Self::CameraDenied => ErrorCode::PermissionDenied,
            #[cfg(target_os = "macos")]
            Self::VideoToolbox { .. } => ErrorCode::Os,
            #[cfg(windows)]
            Self::Win32 { source, .. } => {
                use windows::Win32::Graphics::Dxgi::{
                    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
                };
                let removed = [
                    DXGI_ERROR_DEVICE_REMOVED,
                    DXGI_ERROR_DEVICE_RESET,
                    DXGI_ERROR_DEVICE_HUNG,
                    DXGI_ERROR_DRIVER_INTERNAL_ERROR,
                ];
                if removed.contains(&source.code()) {
                    ErrorCode::DeviceLost
                } else {
                    ErrorCode::Os
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_settings() {
        let c = EncoderConfig::new(PhysicalSize::new(1921, 1081), 60);
        assert_eq!(c.gop_frames(), 60);
        assert_eq!(c.effective_bitrate(), 12_441_600); // 1920x1080x60 / 10
        let small = EncoderConfig::new(PhysicalSize::new(320, 240), 30);
        assert_eq!(small.effective_bitrate(), 2_000_000);
        let half = EncoderConfig {
            keyframe_interval: Duration::from_millis(500),
            ..EncoderConfig::new(PhysicalSize::new(8, 8), 30)
        };
        assert_eq!(half.gop_frames(), 15);
    }
}
