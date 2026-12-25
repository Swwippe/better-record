//! The part of an input recording that is the same on every system.
//!
//! ```text
//! input thread ──lock-free ring──► writer thread ──► input.bin
//!                                       ├──► cursors/*.png, cursors/index.json
//!                                       └──► geometry.json
//! caret thread, if any ──channel──► writer thread
//! ```

use std::fs::File;
use std::io::BufWriter;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Receiver;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::{MediaTime, MonotonicClock, PhysicalPoint, PhysicalRect, ScaleFactor};
use br_platform::SystemClock;
use br_platform::ink::Stroke;
use br_project::drawing::{Pen, Step};
use br_project::input_log::{
    Appended, Buttons, ClockKind, Header, InputEvent, InputKind, InputLogWriter, Modifiers, MouseButton,
};
use br_project::tracks::{GeometryChange, GeometryTrack};

use crate::cursors::{CursorCache, CursorSource};
use crate::merge::Merger;
use crate::raw::{RawEvent, RawKind};
use crate::{GeometrySource, HIDDEN_CURSOR, InputError, InputOptions, InputStats};

/// Events between the input thread and the writer: minutes of 1000 Hz mouse
/// input, far more than the writer ever lets accumulate.
pub(crate) const RING_CAPACITY: usize = 32_768;
/// How often the writer drains the ring.
const DRAIN_PERIOD: Duration = Duration::from_millis(16);
/// How long events wait in the merge buffer for older ones.
const MERGE_WINDOW: MediaTime = MediaTime::from_nanos(30_000_000);
const MERGE_CAPACITY: usize = 8_192;

/// The files of a segment, created before anything is hooked.
pub(crate) struct Files(InputLogWriter<BufWriter<File>>);

impl Files {
    pub(crate) fn create(options: &InputOptions, clock: ClockKind) -> Result<Self, InputError> {
        std::fs::create_dir_all(&options.paths.cursor_dir).map_err(|e| InputError::Io {
            path: options.paths.cursor_dir.clone(),
            source: e,
        })?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&options.paths.events)
            .map_err(|e| InputError::Io {
                path: options.paths.events.clone(),
                source: e,
            })?;
        let origin = options.origin;
        Ok(Self(InputLogWriter::new(
            BufWriter::new(file),
            Header { clock, origin },
        )?))
    }
}

/// The running writer.
#[derive(Debug)]
pub(crate) struct WriterThread {
    thread: Option<JoinHandle<Result<InputStats, InputError>>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

impl WriterThread {
    pub(crate) fn start<S: CursorSource + Send + 'static>(
        options: InputOptions,
        files: Files,
        ring: rtrb::Consumer<RawEvent>,
        dropped: Arc<AtomicU64>,
        carets: Receiver<RawEvent>,
        source: S,
    ) -> Result<Self, InputError> {
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("input-writer".into())
            .spawn({
                let (stop, paused) = (Arc::clone(&stop), Arc::clone(&paused));
                move || Writer::new(options, files.0, ring, dropped, carets, paused, source).run(&stop)
            })
            .map_err(|e| InputError::Thread(e.to_string()))?;
        Ok(Self {
            thread: Some(thread),
            stop,
            paused,
        })
    }

    pub(crate) fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    pub(crate) fn is_running(&self) -> bool {
        self.thread.is_some()
    }

    /// Writes everything still buffered. The input thread must be over.
    pub(crate) fn stop(&mut self) -> Result<InputStats, InputError> {
        self.stop.store(true, Ordering::Release);
        match self.thread.take() {
            Some(w) => w
                .join()
                .map_err(|_| InputError::Thread("the writer thread panicked".into()))?,
            None => Err(InputError::Thread("already stopped".into())),
        }
    }
}

struct Writer<S> {
    options: InputOptions,
    log: InputLogWriter<BufWriter<File>>,
    ring: rtrb::Consumer<RawEvent>,
    ring_dropped: Arc<AtomicU64>,
    carets: Receiver<RawEvent>,
    merger: Merger,
    cursors: CursorCache<S>,
    geometry: GeometryTrack,
    geometry_dirty: bool,
    buttons: Buttons,
    cursor_id: u16,
    paused: Arc<AtomicBool>,
    pen: Pen,
    stats: InputStats,
}

impl<S: CursorSource> Writer<S> {
    fn new(
        options: InputOptions,
        log: InputLogWriter<BufWriter<File>>,
        ring: rtrb::Consumer<RawEvent>,
        ring_dropped: Arc<AtomicU64>,
        carets: Receiver<RawEvent>,
        paused: Arc<AtomicBool>,
        source: S,
    ) -> Self {
        let cursors = CursorCache::new(
            source,
            options.paths.cursor_dir.clone(),
            options.paths.cursor_dir_in_bundle.clone(),
        );
        Self {
            options,
            log,
            ring,
            ring_dropped,
            carets,
            merger: Merger::new(MERGE_WINDOW, MERGE_CAPACITY),
            cursors,
            geometry: GeometryTrack::default(),
            geometry_dirty: false,
            buttons: Buttons::default(),
            cursor_id: HIDDEN_CURSOR,
            paused,
            pen: Pen::default(),
            stats: InputStats::default(),
        }
    }

    fn run(mut self, stop: &AtomicBool) -> Result<InputStats, InputError> {
        let mut next_flush = Instant::now() + self.options.flush_interval;
        while !stop.load(Ordering::Acquire) {
            self.drain_ring()?;
            let now = self.now();
            self.release(now, false)?;
            if Instant::now() >= next_flush {
                self.flush(false)?;
                next_flush += self.options.flush_interval;
            }
            std::thread::sleep(DRAIN_PERIOD);
        }
        // The hook thread has exited: whatever is in the ring is final.
        self.drain_ring()?;
        self.release(self.now(), true)?;
        self.flush(true)?;
        self.stats.ring_overflows = self.ring_dropped.load(Ordering::Relaxed);
        self.stats.late_events = self.merger.late_events();
        self.stats.cursor_shapes = self.cursors.shapes() as u64;
        self.stats.cursor_images = self.cursors.exported();
        Ok(self.stats)
    }

    fn now(&self) -> MediaTime {
        SystemClock.now().media_time_since(self.options.origin)
    }

    fn drain_ring(&mut self) -> Result<(), InputError> {
        let stage = match &self.options.geometry {
            Some(GeometrySource::Stage(stage)) => Some(stage.clone()),
            _ => None,
        };
        for placed in stage.iter().flat_map(crate::Stage::take) {
            let time = placed.time.media_time_since(self.options.origin);
            self.record_geometry(time, placed.rect, placed.scale, placed.cut);
        }
        while let Ok(raw) = self.ring.pop() {
            if let Some(stage) = &stage
                && !matches!(raw.kind, RawKind::Geometry { .. } | RawKind::Caret)
            {
                stage.see(PhysicalPoint::new(raw.x, raw.y));
            }
            if let Some(event) = self.convert(&raw)? {
                self.draw(&event);
                self.merger.push(event);
            }
        }
        while let Ok(raw) = self.carets.try_recv() {
            if let Some(event) = self.convert(&raw)? {
                self.merger.push(event);
            }
        }
        Ok(())
    }

    /// Shows on the screen what the renderer will draw for this event.
    fn draw(&mut self, event: &InputEvent) {
        let Some(ink) = &self.options.ink else { return };
        let to = |x: f32, y: f32| Stroke::To(x as i32, y as i32);
        match self.pen.see(event) {
            Step::Up => {}
            Step::Start(x, y) => {
                ink.send(to(x, y));
                ink.send(to(event.x, event.y));
            }
            Step::Draw => ink.send(to(event.x, event.y)),
            Step::Lift => ink.send(Stroke::Lift),
            Step::Cancel => ink.send(Stroke::Cancel),
        }
    }

    /// Turns a raw hook event into a log record, tracking button and cursor state.
    fn convert(&mut self, raw: &RawEvent) -> Result<Option<InputEvent>, InputError> {
        let time = raw.time.media_time_since(self.options.origin);
        let (kind, data) = match raw.kind {
            RawKind::Move => (InputKind::Move, 0),
            RawKind::PolledMove => {
                self.stats.polled_moves += 1;
                (InputKind::Move, 0)
            }
            RawKind::Button { button, down } => {
                let bit = 1u8 << button as u8;
                self.buttons.0 = if down {
                    self.buttons.0 | bit
                } else {
                    self.buttons.0 & !bit
                };
                (
                    if down { InputKind::Press } else { InputKind::Release },
                    button_code(button),
                )
            }
            RawKind::Wheel { delta, horizontal } => (
                if horizontal {
                    InputKind::HorizontalWheel
                } else {
                    InputKind::Wheel
                },
                i32::from(delta),
            ),
            RawKind::Shortcut { key } if self.options.own_shortcut.is_some_and(|c| c.is(raw.modifiers, key)) => {
                return Ok(None);
            }
            RawKind::Shortcut { key } => (InputKind::Shortcut, key),
            RawKind::Caret => {
                self.stats.caret_moves += 1;
                (InputKind::Caret, 0)
            }
            RawKind::Geometry { rect, scale } => {
                self.record_geometry(time, rect, scale, false);
                return Ok(None);
            }
            RawKind::Cursor { handle, visible } => {
                let id = self
                    .cursors
                    .resolve(handle, visible, PhysicalPoint::new(raw.x, raw.y))?;
                if id == self.cursor_id {
                    return Ok(None);
                }
                self.cursor_id = id;
                (InputKind::CursorShape, 0)
            }
        };
        if self.paused.load(Ordering::Relaxed) && !matches!(kind, InputKind::Move | InputKind::CursorShape) {
            return Ok(None);
        }
        Ok(Some(InputEvent {
            time,
            kind,
            buttons: self.buttons,
            modifiers: Modifiers(raw.modifiers),
            cursor_id: self.cursor_id,
            x: raw.x as f32,
            y: raw.y as f32,
            data,
        }))
    }

    fn release(&mut self, now: MediaTime, everything: bool) -> Result<(), InputError> {
        let mut ready = Vec::new();
        if everything {
            self.merger.drain(&mut |e| ready.push(e));
        } else {
            self.merger.release(now, &mut |e| ready.push(e));
        }
        for event in &ready {
            match self.log.append(event)? {
                Appended::Written => self.stats.events_written += 1,
                Appended::SkippedBeforeOrigin => self.stats.events_before_origin += 1,
            }
        }
        Ok(())
    }

    fn record_geometry(&mut self, time: MediaTime, rect: PhysicalRect, scale: ScaleFactor, cut: bool) {
        let time = if time.is_negative() { MediaTime::ZERO } else { time };
        let time = self.geometry.changes.last().map_or(time, |l| time.max(l.time));
        self.geometry.changes.push(GeometryChange { time, rect, scale, cut });
        self.geometry_dirty = true;
        self.stats.geometry_changes += 1;
    }

    /// Hands buffered events to the OS (crash-safe: `input.bin` tolerates a
    /// torn last record) and rewrites changed JSON side files atomically.
    /// The final flush also makes the log durable.
    fn flush(&mut self, last: bool) -> Result<(), InputError> {
        if last {
            self.log.sync()?;
        } else {
            self.log.flush()?;
        }
        if let Some(index) = self.cursors.take_dirty_index() {
            let json = serde_json::to_vec_pretty(index).map_err(|e| InputError::Invalid(e.to_string()))?;
            br_project::write_atomically(&self.options.paths.cursor_index, &json)?;
        }
        if std::mem::take(&mut self.geometry_dirty) {
            let json = serde_json::to_vec_pretty(&self.geometry).map_err(|e| InputError::Invalid(e.to_string()))?;
            br_project::write_atomically(&self.options.paths.geometry, &json)?;
        }
        self.stats.flushes += 1;
        Ok(())
    }
}

fn button_code(button: MouseButton) -> i32 {
    button as i32
}
