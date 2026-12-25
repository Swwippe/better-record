//! Screen and window capture behind the `ScreenCapture` trait. Backends: Windows
//! Graphics Capture, ScreenCaptureKit, xdg-desktop-portal with PipeWire, and X11.
//!
//! Windows (the `wgc` module): frames stay on the GPU, as textures of the capture
//! device. Linux (the `x11` and `portal` modules): frames are in memory.
//! macOS (the `sck` module): frames stay on the GPU, already in the encoder's format.

pub mod cadence;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod portal;
#[cfg(target_os = "macos")]
pub mod sck;
#[cfg(windows)]
pub mod wgc;
#[cfg(target_os = "linux")]
pub mod x11;

use std::time::Duration;

use br_core::{DisplayId, ErrorCode, PhysicalSize, WindowId};
use serde::Serialize;

pub use cadence::{CadenceAnalyzer, CadenceReport, FrameTiming};

/// What to capture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureTarget {
    Display(DisplayId),
    Window(WindowId),
    /// What the user chose in the dialog of the desktop ([`portal::pick`]).
    #[cfg(target_os = "linux")]
    Picked(portal::Picked),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureOptions {
    pub target: CaptureTarget,
    /// Minimum time between two delivered frames, normally from
    /// [`frame_interval`]. Always set explicitly: left alone, Windows 11
    /// throttles capture to roughly 60 fps, which on a 144 Hz display becomes
    /// one frame every third vsync (48 fps).
    pub frame_interval: Duration,
}

/// The capture pacing that guarantees at least `target_fps` when content
/// moves: a whole number of vsync periods, as long as possible but not
/// longer than `1 / target_fps`. Frames are only composed on vsync, so asking
/// for exactly 60 fps on a 144 Hz display would yield 48 fps.
///
/// `None` captures every vsync. Displays too slow for the target capture
/// every vsync too.
pub fn frame_interval(refresh_hz: Option<f64>, target_fps: Option<u32>) -> Duration {
    let refresh = refresh_hz.filter(|hz| hz.is_finite() && *hz >= 1.0).unwrap_or(60.0);
    let vsync = 1.0 / refresh;
    let periods = match target_fps.filter(|&f| f > 0) {
        // The epsilon keeps 120 Hz / 60 fps at exactly two periods despite rounding.
        Some(fps) => ((1.0 / f64::from(fps)) / vsync + 1e-6).floor().max(1.0),
        None => 1.0,
    };
    Duration::from_secs_f64(periods * vsync)
}

/// How the OS capture indicator ended up after the session started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderState {
    Hidden,
    /// This Windows version always draws the yellow capture border.
    ShownUnsupported,
    /// The user or a policy refused borderless capture.
    ShownDenied,
}

/// Why a capture session ended on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The captured window closed, or the display was disconnected.
    SourceLost,
}

/// Counters kept by the capture callback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureStats {
    pub delivered: u64,
    /// Frames discarded because the consumer had not taken the previous ones.
    pub dropped_backpressure: u64,
    /// Times every pool buffer was held at once, letting the OS skip frames.
    pub pool_starvations: u64,
    /// Frame pool recreations after the source changed size.
    pub resizes: u64,
    /// Callback invocations that failed (logged).
    pub callback_errors: u64,
    pub last_content_size: PhysicalSize,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(d: Duration) -> f64 {
        (d.as_secs_f64() * 1e3 * 100.0).round() / 100.0
    }

    #[test]
    fn interval_is_a_whole_number_of_vsyncs() {
        assert_eq!(ms(frame_interval(Some(144.0), Some(60))), 13.89); // 2 vsyncs, 72 fps
        assert_eq!(ms(frame_interval(Some(60.0), Some(60))), 16.67);
        assert_eq!(ms(frame_interval(Some(120.0), Some(60))), 16.67); // exactly 2 vsyncs
        assert_eq!(ms(frame_interval(Some(75.0), Some(60))), 13.33); // 1 vsync, 75 fps
        assert_eq!(ms(frame_interval(Some(59.94), Some(60))), 16.68); // cannot reach 60: every vsync
        assert_eq!(ms(frame_interval(Some(50.0), Some(60))), 20.0);
        assert_eq!(ms(frame_interval(Some(144.0), Some(30))), 27.78); // 4 vsyncs, 36 fps
        assert_eq!(ms(frame_interval(Some(144.0), None)), 6.94);
        assert_eq!(ms(frame_interval(None, Some(60))), 16.67);
        assert_eq!(ms(frame_interval(Some(f64::NAN), Some(0))), 16.67);
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CaptureError {
    #[error("screen capture is not supported: {0}")]
    Unsupported(&'static str),
    #[error("capture target not found: {0}")]
    TargetNotFound(String),
    /// The user closed the dialog of the desktop.
    #[cfg(target_os = "linux")]
    #[error("nothing was chosen")]
    Cancelled,
    #[error("the capture source disappeared")]
    SourceLost,
    #[error(transparent)]
    Platform(#[from] br_platform::PlatformError),
    #[cfg(windows)]
    #[error("{operation} failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl CaptureError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::TargetNotFound(_) => ErrorCode::SourceNotFound,
            Self::SourceLost => ErrorCode::SourceLost,
            #[cfg(target_os = "linux")]
            Self::Cancelled => ErrorCode::SourceNotFound,
            Self::Platform(e) => e.code(),
            #[cfg(windows)]
            Self::Win32 { .. } => ErrorCode::Os,
        }
    }
}
