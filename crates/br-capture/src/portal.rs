//! Capture through the desktop portal, the only way under Wayland: the desktop
//! asks the user what to record ([`pick`]), then sends its pictures through
//! PipeWire, with the place and the shape of the pointer beside them.
//!
//! Pictures come when something changes. The latest one is kept until its
//! turn comes, so that a desktop faster than the recording loses nothing of
//! what it shows last.

mod dialog;
mod hyprland;
mod shortcut;
mod stream;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use br_core::PhysicalSize;
use br_platform::PointerFeed;

pub use self::dialog::{Picked, What, is_needed, pick};
pub use self::shortcut::DesktopShortcut;
use crate::CaptureError;
use crate::linux::{CHANNEL_CAPACITY, CaptureInfo, Frame, Shared, lock};

/// Time for the desktop to send its first picture.
const FIRST_PICTURE: Duration = Duration::from_secs(8);

#[derive(Debug)]
pub struct PortalCapture {
    frames: Receiver<Frame>,
    info: CaptureInfo,
    shared: Arc<Shared>,
    begun: Arc<AtomicBool>,
    pointer: PointerFeed,
    thread: Option<JoinHandle<()>>,
    /// Asks the compositor for the pointer that the portal does not tell.
    follower: Option<JoinHandle<()>>,
    /// The desktop stops sending when this goes.
    _picked: Picked,
}

impl PortalCapture {
    /// Receives the first picture, whose size is known only then. It becomes
    /// the first frame after [`begin`](Self::begin).
    pub(crate) fn prepare(picked: &Picked, interval: Duration) -> Result<Self, CaptureError> {
        let (sender, frames) = sync_channel(CHANNEL_CAPACITY);
        let (ready, opened) = sync_channel(1);
        let (news, pointer) = PointerFeed::new();
        let shared = Arc::new(Shared::default());
        let begun = Arc::new(AtomicBool::new(false));
        let remote = picked.open_remote()?;
        let places = news.clone();
        let thread = std::thread::Builder::new()
            .name("portal-capture".into())
            .spawn({
                let task = stream::Task {
                    remote,
                    node: picked.node(),
                    interval,
                    shared: Arc::clone(&shared),
                    begun: Arc::clone(&begun),
                    sender,
                    news,
                    ready: Some(ready),
                };
                move || stream::run(task)
            })
            .map_err(|_| CaptureError::Unsupported("could not start the capture thread"))?;
        // Built now: whatever happens next, dropping it ends the thread.
        let initial_size = PhysicalSize::default();
        let mut capture = Self {
            frames,
            info: CaptureInfo {
                source_name: picked.name().to_owned(),
                initial_size,
                cursor_excluded: picked.pointer_apart(),
                frame_interval_ms: interval.as_secs_f64() * 1e3,
            },
            shared,
            begun,
            pointer,
            thread: Some(thread),
            follower: None,
            _picked: picked.clone(),
        };
        capture.info.initial_size = opened
            .recv_timeout(FIRST_PICTURE)
            .map_err(|_| CaptureError::Unsupported("the desktop sent no picture"))??;
        *lock(&capture.shared.last_size) = capture.info.initial_size;
        if picked.what() == What::Display
            && !picked.pointer_apart()
            && let Some(socket) = hyprland::socket()
        {
            let (shared, size) = (Arc::clone(&capture.shared), capture.info.initial_size);
            capture.follower = std::thread::Builder::new()
                .name("hyprland-pointer".into())
                .spawn(move || hyprland::follow(&socket, size, &places, &shared))
                .ok();
        }
        Ok(capture)
    }

    pub(crate) fn begin(&self) {
        self.begun.store(true, Ordering::Release);
    }

    pub(crate) fn frames(&self) -> &Receiver<Frame> {
        &self.frames
    }

    pub(crate) fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub(crate) fn pointer(&self) -> PointerFeed {
        self.pointer.clone()
    }

    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }
}

impl Drop for PortalCapture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for thread in [self.thread.take(), self.follower.take()].into_iter().flatten() {
            let _ = thread.join();
        }
    }
}
