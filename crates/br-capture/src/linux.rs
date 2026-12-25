//! What the two captures of Linux share: the X server's ([`x11`](crate::x11))
//! and the one of the desktop portal ([`portal`](crate::portal)).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Mutex, MutexGuard, PoisonError};

use br_core::PhysicalSize;
use br_platform::PointerFeed;
use serde::Serialize;

use crate::cadence::FrameTiming;
use crate::portal::PortalCapture;
use crate::x11::X11Capture;
use crate::{CaptureError, CaptureOptions, CaptureStats, CaptureTarget, EndReason};

/// Frames waiting for the consumer.
pub(crate) const CHANNEL_CAPACITY: usize = 2;

/// What the session could configure, reported once at start.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub source_name: String,
    /// Size of the source when the session started.
    pub initial_size: PhysicalSize,
    /// The pointer is not drawn into frames (we render our own).
    pub cursor_excluded: bool,
    pub frame_interval_ms: f64,
}

/// One captured picture. Its memory is used again once it is dropped.
#[derive(Debug)]
pub struct Frame {
    pub timing: FrameTiming,
    pub content_size: PhysicalSize,
    /// BGRX rows without padding.
    pub(crate) pixels: Vec<u8>,
    pub(crate) recycle: Sender<Vec<u8>>,
}

impl Frame {
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Bytes from a row to the next.
    pub fn stride(&self) -> usize {
        self.content_size.width as usize * 4
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // The capture may be over: the memory is then freed here.
        let _ = self.recycle.send(std::mem::take(&mut self.pixels));
    }
}

/// What the thread of a capture tells its owner.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    pub(crate) stop: AtomicBool,
    pub(crate) end: Mutex<Option<EndReason>>,
    pub(crate) last_size: Mutex<PhysicalSize>,
    delivered: AtomicU64,
    dropped: AtomicU64,
    resizes: AtomicU64,
    pub(crate) errors: AtomicU64,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Plain data: a panic elsewhere cannot leave it inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    /// Never waits: without room for it, the frame is dropped and counted.
    pub(crate) fn send(&self, sender: &SyncSender<Frame>, frame: Frame) {
        let size = frame.content_size;
        if std::mem::replace(&mut *lock(&self.last_size), size) != size {
            self.resizes.fetch_add(1, Ordering::Relaxed);
        }
        match sender.try_send(frame) {
            Ok(()) => self.delivered.fetch_add(1, Ordering::Relaxed),
            Err(TrySendError::Full(_)) => self.dropped.fetch_add(1, Ordering::Relaxed),
            Err(TrySendError::Disconnected(_)) => 0,
        };
    }

    pub(crate) fn stats(&self) -> CaptureStats {
        CaptureStats {
            delivered: self.delivered.load(Ordering::Relaxed),
            dropped_backpressure: self.dropped.load(Ordering::Relaxed),
            pool_starvations: 0,
            resizes: self.resizes.load(Ordering::Relaxed),
            callback_errors: self.errors.load(Ordering::Relaxed),
            last_content_size: *lock(&self.last_size),
        }
    }
}

/// A capture. Dropping it stops it.
#[derive(Debug)]
pub enum LinuxCapture {
    X11(X11Capture),
    Portal(PortalCapture),
}

impl LinuxCapture {
    /// Opens the source without giving frames yet: see [`begin`](Self::begin).
    pub fn prepare(options: &CaptureOptions) -> Result<Self, CaptureError> {
        match &options.target {
            CaptureTarget::Picked(picked) => PortalCapture::prepare(picked, options.frame_interval).map(Self::Portal),
            CaptureTarget::Display(_) | CaptureTarget::Window(_) => X11Capture::prepare(options).map(Self::X11),
        }
    }

    pub fn begin(&self) -> Result<(), CaptureError> {
        match self {
            Self::X11(c) => c.begin(),
            Self::Portal(c) => {
                c.begin();
                Ok(())
            }
        }
    }

    /// Captured frames, in order. The channel disconnects when the source is
    /// lost; check [`end_reason`](Self::end_reason) then.
    pub fn frames(&self) -> &Receiver<Frame> {
        match self {
            Self::X11(c) => c.frames(),
            Self::Portal(c) => c.frames(),
        }
    }

    pub fn info(&self) -> &CaptureInfo {
        match self {
            Self::X11(c) => c.info(),
            Self::Portal(c) => c.info(),
        }
    }

    /// The pointer, when only the capture sees it.
    pub fn pointer(&self) -> Option<PointerFeed> {
        match self {
            Self::X11(_) => None,
            Self::Portal(c) => Some(c.pointer()),
        }
    }

    pub fn end_reason(&self) -> Option<EndReason> {
        *lock(&self.shared().end)
    }

    pub fn stats(&self) -> CaptureStats {
        self.shared().stats()
    }

    fn shared(&self) -> &Shared {
        match self {
            Self::X11(c) => c.shared(),
            Self::Portal(c) => c.shared(),
        }
    }
}
