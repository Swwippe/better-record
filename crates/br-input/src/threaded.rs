//! Input recording on Linux and macOS: one thread listens to the system, sees
//! the shapes of the pointer and sends them ahead of the events that name them.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel, sync_channel};
use std::thread::JoinHandle;

use br_core::{PhysicalPoint, ScaleFactor};
use br_project::input_log::ClockKind;
use br_project::tracks::CursorKind;

#[cfg(target_os = "linux")]
use crate::GeometrySource;
use crate::cursors::{CursorImage, CursorSource};
#[cfg(target_os = "macos")]
use crate::mac::{caret, run};
use crate::recorder::{Files, RING_CAPACITY, WriterThread};
#[cfg(target_os = "linux")]
use crate::x11::{caret, run};
use crate::{InputError, InputOptions, InputStats};

#[cfg(target_os = "linux")]
const CLOCK: ClockKind = ClockKind::Monotonic;
#[cfg(target_os = "macos")]
const CLOCK: ClockKind = ClockKind::UptimeRaw;

/// A running input recording. Stop it with [`stop`](Self::stop).
#[derive(Debug)]
pub struct InputRecorder {
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
    writer: WriterThread,
}

impl InputRecorder {
    pub fn start(options: InputOptions) -> Result<Self, InputError> {
        // From the caller's thread: the main one, in the command line.
        #[cfg(target_os = "macos")]
        crate::mac::connect();
        let files = Files::create(&options, CLOCK)?;
        let (ring, consumer) = rtrb::RingBuffer::new(RING_CAPACITY);
        let dropped = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (ready, opened) = sync_channel(1);
        let (shapes, received) = channel();
        let typed = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("input-listener".into())
            .spawn({
                let (dropped, stop, typed) = (Arc::clone(&dropped), Arc::clone(&stop), Arc::clone(&typed));
                let geometry = options.geometry.clone();
                move || {
                    #[cfg(target_os = "linux")]
                    if let Some(GeometrySource::Feed(feed)) = &geometry {
                        return crate::fed::run(ring, dropped, feed, shapes, &ready, &stop);
                    }
                    run(ring, dropped, geometry.as_ref(), shapes, typed, &ready, &stop);
                }
            })
            .map_err(|e| InputError::Thread(e.to_string()))?;
        let scale = opened
            .recv()
            .map_err(|_| InputError::Thread("the input thread exited during setup".into()))?
            .map_err(InputError::Hooks)?;
        let (caret_tx, carets) = channel();
        #[cfg(target_os = "linux")]
        let follows = !matches!(options.geometry, Some(GeometrySource::Feed(_)));
        #[cfg(target_os = "macos")]
        let follows = true;
        if follows {
            // Never joined: it may be waiting for another application's
            // answer. It holds nothing of the recording and ends at its next step.
            let (stop, source) = (Arc::clone(&stop), options.geometry.clone());
            std::thread::Builder::new()
                .name("input-caret".into())
                .spawn(move || caret::run(&typed, &stop, source.as_ref(), &caret_tx))
                .map_err(|e| InputError::Thread(e.to_string()))?;
        }
        let source = ReceivedCursors {
            received,
            shapes: HashMap::new(),
            scale,
        };
        let writer = WriterThread::start(options, files, consumer, dropped, carets, source)?;
        Ok(Self {
            thread: Some(thread),
            stop,
            writer,
        })
    }

    /// While `paused`, only where the pointer is and what it looks like are
    /// kept: it must be right when the recording goes on.
    pub fn set_paused(&self, paused: bool) {
        self.writer.set_paused(paused);
    }

    /// Stops listening, writes everything still buffered and makes the files durable.
    pub fn stop(mut self) -> Result<InputStats, InputError> {
        self.shutdown()
    }

    fn shutdown(&mut self) -> Result<InputStats, InputError> {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.writer.stop()
    }
}

impl Drop for InputRecorder {
    fn drop(&mut self) {
        if self.writer.is_running() {
            let _ = self.shutdown();
        }
    }
}

/// A shape of the pointer, sent before the event that names it.
pub(crate) struct Shape {
    pub(crate) serial: usize,
    pub(crate) kind: CursorKind,
    pub(crate) image: CursorImage,
}

struct ReceivedCursors {
    received: Receiver<Shape>,
    shapes: HashMap<usize, (CursorKind, Option<CursorImage>)>,
    scale: ScaleFactor,
}

impl CursorSource for ReceivedCursors {
    fn kind(&mut self, handle: usize) -> CursorKind {
        for s in self.received.try_iter() {
            self.shapes.insert(s.serial, (s.kind, Some(s.image)));
        }
        self.shapes.get(&handle).map_or(CursorKind::Custom, |(kind, _)| *kind)
    }

    fn capture(&mut self, handle: usize) -> Option<CursorImage> {
        // Asked for once.
        self.shapes.get_mut(&handle)?.1.take()
    }

    fn scale_at(&self, _: PhysicalPoint) -> ScaleFactor {
        self.scale
    }
}
