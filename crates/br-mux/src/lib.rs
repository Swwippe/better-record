//! Pure Rust fragmented MP4 writer and reader. Fragments are flushed
//! incrementally so that a recording survives a crash. Exported videos are
//! classic MP4 files ([`progressive`]).
//!
//! Also home of the H.264 bitstream helpers ([`h264`]) shared with the
//! encoders: the container and the codec must agree on parameter sets, NAL
//! framing and coded size.

#![forbid(unsafe_code)]

pub mod audio;
mod boxes;
pub mod h264;
pub mod import;
pub mod join;
pub mod progressive;
pub mod reader;
pub mod timing;
pub mod writer;

use br_core::{ErrorCode, MediaTime};

pub use audio::AudioTrackConfig;
pub use join::join;
pub use progressive::{ProgressiveStats, ProgressiveWriter};
pub use reader::{Mp4Info, Recovery, parse, read, recover, repair};
pub use writer::{Mp4Writer, MuxStats, Sink, VideoSample, VideoTrackConfig};

/// Colour description of an `nclx` `colr` box (ISO/IEC 23091-2 code points).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nclx {
    pub primaries: u16,
    pub transfer: u16,
    pub matrix: u16,
    pub full_range: bool,
}

impl Nclx {
    /// What `br-codec` produces: BT.709 primaries, transfer and matrix, limited range.
    pub const BT709_LIMITED: Self = Self {
        primaries: 1,
        transfer: 1,
        matrix: 1,
        full_range: false,
    };
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum MuxError {
    #[error("MP4 I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Bitstream(#[from] h264::BitstreamError),
    #[error("invalid video track: {0}")]
    InvalidTrack(&'static str),
    #[error("pts {pts} differs from dts {dts}: B-frames are not supported")]
    PtsDtsMismatch { pts: MediaTime, dts: MediaTime },
    #[error("sample at {next} does not follow {previous}")]
    OutOfOrder { previous: MediaTime, next: MediaTime },
    #[error("sample time {0} is before the segment origin")]
    NegativeTime(MediaTime),
    #[error("the first sample must be a keyframe")]
    NotStartingWithKeyframe,
    #[error("SPS or PPS in the stream differ from avcC")]
    ParameterSetsChanged,
    #[error("sample without any NAL unit")]
    EmptySample,
    #[error("{0:?} box exceeds 4 GiB")]
    BoxTooLarge([u8; 4]),
    #[error("not a Better Record MP4: no init segment")]
    NoInit,
    #[error("malformed MP4 at byte {1}: {0}")]
    Malformed(&'static str, usize),
}

impl MuxError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io(e) if e.kind() == std::io::ErrorKind::NotFound => ErrorCode::SourceNotFound,
            Self::Io(_) => ErrorCode::Io,
            Self::NoInit | Self::Malformed(..) | Self::Bitstream(_) => ErrorCode::InvalidData,
            _ => ErrorCode::Internal,
        }
    }
}
