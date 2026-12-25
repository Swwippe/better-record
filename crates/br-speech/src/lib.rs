//! Speech to text on this computer, for captions: nothing that is said leaves
//! it. The model is fetched once ([`model`]), then [`transcribe`] works
//! without a network.

mod listen;
pub mod model;
mod sound;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use br_core::{ErrorCode, MediaTime};

pub use listen::transcribe;

const PAUSE: Duration = Duration::from_millis(100);

/// Something that was said, short enough to be read at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub start: MediaTime,
    pub end: MediaTime,
    pub text: String,
}

/// Follows and cancels work from another thread.
#[derive(Debug, Default)]
pub struct Control {
    cancelled: AtomicBool,
    paused: AtomicBool,
    per_mille: AtomicU32,
}

impl Control {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// While paused the work stops at its next step, within a few seconds.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire)
    }

    /// 0 to 1000, of the work under way.
    pub fn per_mille(&self) -> u32 {
        self.per_mille.load(Ordering::Relaxed)
    }

    fn progress(&self, done: u64, total: u64) {
        let part = done.min(total) * 1000 / total.max(1);
        self.per_mille
            .store(u32::try_from(part).unwrap_or(1000), Ordering::Relaxed);
        while self.is_paused() && !self.is_cancelled() {
            std::thread::sleep(PAUSE);
        }
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SpeechError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the voice model could not be downloaded: {0}")]
    Download(String),
    #[error("the voice model is damaged")]
    Damaged,
    #[error("this processor is too old for captions")]
    Processor,
    #[error(transparent)]
    Audio(#[from] br_audio::AudioError),
    #[error("speech recognition: {0}")]
    Engine(#[from] whisper_rs::WhisperError),
}

impl SpeechError {
    fn io(path: &std::path::Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }

    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io { .. } | Self::Download(_) => ErrorCode::Io,
            Self::Damaged => ErrorCode::InvalidData,
            Self::Processor => ErrorCode::Unsupported,
            Self::Audio(e) => e.code(),
            Self::Engine(_) => ErrorCode::Internal,
        }
    }
}
