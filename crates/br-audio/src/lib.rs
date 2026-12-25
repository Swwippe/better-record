//! Sound: recording the computer and the microphone on separate tracks,
//! mixing them along the edited video, and playing the mix.
//!
//! Recorded tracks are 16-bit WAV files aligned with their segment: sample
//! `n` is at `n / SAMPLE_RATE` seconds from the segment origin, whatever the
//! device did meanwhile (silence, clock drift, unplugging). Everything after
//! that only deals with positions.

pub mod align;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac;
pub mod mix;
pub mod player;
pub mod program;
pub mod recorder;
pub mod resample;
mod stretch;
mod voice;
pub mod wav;
#[cfg(windows)]
pub mod win;

use std::path::{Path, PathBuf};

use br_core::{ErrorCode, MediaTime};
#[cfg(target_os = "linux")]
pub use linux::{has_output, microphones};
#[cfg(target_os = "macos")]
pub use mac::{has_output, microphones};
#[cfg(windows)]
pub use win::{has_output, microphones};

/// Of every track, and of the mix.
pub const SAMPLE_RATE: u32 = 48_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Microphone {
    pub id: String,
    pub name: String,
    pub default: bool,
}

/// The sample at `time`.
pub fn frame_of(time: MediaTime) -> i64 {
    let frame = (i128::from(time.as_nanos()) * i128::from(SAMPLE_RATE)).div_euclid(1_000_000_000);
    i64::try_from(frame).unwrap_or(i64::MAX)
}

/// A number of samples, to compute with positions.
pub(crate) fn signed(samples: usize) -> i64 {
    i64::try_from(samples).unwrap_or(i64::MAX)
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AudioError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{} is not a sound file this app can read", .0.display())]
    Format(PathBuf),
    #[error("there is no {0}")]
    NoDevice(&'static str),
    #[cfg_attr(target_os = "linux", error("the system does not let the app use the microphone"))]
    #[cfg_attr(
        windows,
        error(
            "Windows does not let the app use the microphone. Allow desktop apps in Settings > Privacy & security > Microphone"
        )
    )]
    #[cfg_attr(
        target_os = "macos",
        error(
            "macOS does not let the app use the microphone. Allow it in System Settings > Privacy & Security > Microphone"
        )
    )]
    MicrophoneDenied,
    #[cfg(target_os = "macos")]
    #[error(
        "macOS does not let the app record the sound of the computer. Allow it in System Settings > Privacy & Security > Screen & System Audio Recording, then start it again"
    )]
    SystemSoundDenied,
    #[cfg(target_os = "macos")]
    #[error("{operation} failed: {detail}")]
    System { operation: &'static str, detail: String },
    #[cfg(windows)]
    #[error("{operation} failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[cfg(target_os = "linux")]
    #[error("the sound server: {0}")]
    Server(#[from] pulseaudio::ClientError),
    #[error("internal error: {0}")]
    Internal(String),
}

impl AudioError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }

    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io { .. } => ErrorCode::Io,
            Self::Format(_) => ErrorCode::InvalidData,
            Self::NoDevice(_) => ErrorCode::SourceNotFound,
            Self::MicrophoneDenied => ErrorCode::PermissionDenied,
            #[cfg(target_os = "macos")]
            Self::SystemSoundDenied => ErrorCode::PermissionDenied,
            #[cfg(target_os = "macos")]
            Self::System { .. } => ErrorCode::Os,
            #[cfg(windows)]
            Self::Win32 { .. } => ErrorCode::Os,
            #[cfg(target_os = "linux")]
            Self::Server(_) => ErrorCode::Os,
            Self::Internal(_) => ErrorCode::Internal,
        }
    }
}
