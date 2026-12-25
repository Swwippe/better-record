//! Capture through the X server: a thread that copies the picture, at most
//! once per frame interval and only when something was drawn (the Damage
//! extension). Frames are in memory; the pointer is never in them.
//!
//! Like on Windows, the thread never waits for the consumer: a frame it has
//! no room for is dropped and counted.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::{MonotonicClock, PhysicalRect, PhysicalSize, WindowId};
use br_platform::SystemClock;
use br_platform::x11::{Desktop, Grabber, Redirected};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{ConnectionExt as _, Damage, ReportLevel};
use x11rb::protocol::xfixes::{ConnectionExt as _, Region};
use x11rb::protocol::xproto::Window;

use crate::cadence::FrameTiming;
use crate::linux::{CHANNEL_CAPACITY, CaptureInfo, Frame, Shared, lock};
use crate::{CaptureError, CaptureOptions, CaptureTarget, EndReason};

/// How often a display that shows nothing new is checked to still exist.
const CHECK_PERIOD: Duration = Duration::from_secs(1);

/// A capture. Dropping it stops it.
#[derive(Debug)]
pub struct X11Capture {
    frames: Receiver<Frame>,
    info: CaptureInfo,
    shared: Arc<Shared>,
    start: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl X11Capture {
    /// Opens the source without capturing yet: see [`begin`](Self::begin).
    pub fn prepare(options: &CaptureOptions) -> Result<Self, CaptureError> {
        let desktop = Desktop::open()?;
        let not_found = || CaptureError::TargetNotFound(format!("{:?}", options.target));
        let (source_name, size) = match &options.target {
            CaptureTarget::Display(id) => {
                let (rect, _) = desktop.display_geometry(id).ok_or_else(not_found)?;
                (id.to_string(), rect.size())
            }
            CaptureTarget::Window(id) => {
                let place = desktop.window_place(*id).ok_or_else(not_found)?;
                // Fails here, rather than later, without the extension.
                drop(desktop.redirect(place.frame)?);
                let title = Window::try_from(id.as_raw()).ok().and_then(|w| desktop.title(w));
                (title.unwrap_or_default(), place.on_screen.size())
            }
            CaptureTarget::Picked(_) => return Err(not_found()),
        };
        let (sender, frames) = sync_channel(CHANNEL_CAPACITY);
        let (start, started) = channel();
        let shared = Arc::new(Shared::default());
        *lock(&shared.last_size) = size;
        let thread = std::thread::Builder::new()
            .name("x11-capture".into())
            .spawn({
                let (shared, target, interval) = (Arc::clone(&shared), options.target.clone(), options.frame_interval);
                move || {
                    if started.recv().is_err() {
                        return;
                    }
                    if let Err(e) = run(&desktop, &target, interval, &shared, &sender) {
                        // The server is gone, or refuses the source for good.
                        tracing::warn!("X11 capture ended: {e}");
                        lock(&shared.end).get_or_insert(EndReason::SourceLost);
                    }
                }
            })
            .map_err(|_| CaptureError::Unsupported("could not start the capture thread"))?;
        Ok(Self {
            frames,
            info: CaptureInfo {
                source_name,
                initial_size: size,
                cursor_excluded: true,
                frame_interval_ms: options.frame_interval.as_secs_f64() * 1e3,
            },
            shared,
            start: Some(start),
            thread: Some(thread),
        })
    }

    pub fn begin(&self) -> Result<(), CaptureError> {
        self.start
            .as_ref()
            .and_then(|s| s.send(()).ok())
            .ok_or(CaptureError::SourceLost)
    }

    /// Captured frames, in order. The channel disconnects when the source is
    /// lost; check `end_reason` then.
    pub fn frames(&self) -> &Receiver<Frame> {
        &self.frames
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub(crate) fn shared(&self) -> &Shared {
        &self.shared
    }
}

impl Drop for X11Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        self.start.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn failed<E: std::fmt::Display>(operation: &'static str) -> impl FnOnce(E) -> CaptureError {
    move |e| {
        CaptureError::Platform(br_platform::PlatformError::System {
            operation,
            detail: e.to_string(),
        })
    }
}

/// Tells when something is drawn.
struct Changes<'a> {
    desktop: &'a Desktop,
    damage: Damage,
    region: Region,
}

impl<'a> Changes<'a> {
    fn of(desktop: &'a Desktop, window: Window) -> Result<Self, CaptureError> {
        let connection = desktop.connection();
        // Both extensions must be greeted before they take requests.
        connection
            .xfixes_query_version(5, 0)
            .map_err(failed("XFixes::QueryVersion"))?
            .reply()
            .map_err(failed("XFixes::QueryVersion"))?;
        connection
            .damage_query_version(1, 1)
            .map_err(failed("Damage::QueryVersion"))?
            .reply()
            .map_err(failed("Damage::QueryVersion"))?;
        let damage = connection.generate_id().map_err(failed("Damage::Create"))?;
        connection
            .damage_create(damage, window, ReportLevel::NON_EMPTY)
            .map_err(failed("Damage::Create"))?
            .check()
            .map_err(failed("Damage::Create"))?;
        let region = connection.generate_id().map_err(failed("XFixes::CreateRegion"))?;
        connection
            .xfixes_create_region(region, &[])
            .map_err(failed("XFixes::CreateRegion"))?
            .check()
            .map_err(failed("XFixes::CreateRegion"))?;
        Ok(Self {
            desktop,
            damage,
            region,
        })
    }

    /// What was drawn since the last call: the rectangle around it, in the
    /// coordinates of the window.
    fn take(&self) -> Result<Option<PhysicalRect>, CaptureError> {
        let connection = self.desktop.connection();
        let mut changed = false;
        while let Some(event) = connection.poll_for_event().map_err(failed("waiting for a change"))? {
            changed |= matches!(event, Event::DamageNotify(e) if e.damage == self.damage);
        }
        if !changed {
            return Ok(None);
        }
        // Emptied before the picture is read: what is drawn meanwhile counts
        // for the next one.
        connection
            .damage_subtract(self.damage, x11rb::NONE, self.region)
            .map_err(failed("Damage::Subtract"))?;
        let extents = connection
            .xfixes_fetch_region(self.region)
            .map_err(failed("XFixes::FetchRegion"))?
            .reply()
            .map_err(failed("XFixes::FetchRegion"))?
            .extents;
        Ok(Some(PhysicalRect::new(
            extents.x.into(),
            extents.y.into(),
            extents.width.into(),
            extents.height.into(),
        )))
    }
}

impl Drop for Changes<'_> {
    fn drop(&mut self) {
        // The window may be gone, and its damage with it.
        let connection = self.desktop.connection();
        if let Ok(cookie) = connection.damage_destroy(self.damage) {
            cookie.ignore_error();
        }
        let _ = connection.xfixes_destroy_region(self.region);
    }
}

/// A captured window: its frame changes when a window manager adopts it, and
/// its picture when it is resized.
struct Tracked<'a> {
    frame: Window,
    size: PhysicalSize,
    pixmap: Redirected<'a>,
    changes: Changes<'a>,
}

impl<'a> Tracked<'a> {
    fn new(desktop: &'a Desktop, frame: Window, size: PhysicalSize) -> Result<Self, CaptureError> {
        Ok(Self {
            frame,
            size,
            pixmap: desktop.redirect(frame)?,
            changes: Changes::of(desktop, frame)?,
        })
    }
}

/// A window has a picture only while it is shown.
enum Seen {
    Nothing,
    Gone,
}

struct Output<'a> {
    shared: &'a Shared,
    sender: &'a SyncSender<Frame>,
    recycle: Sender<Vec<u8>>,
    recycled: Receiver<Vec<u8>>,
}

impl Output<'_> {
    fn grab(
        &self,
        desktop: &Desktop,
        grabber: &mut Grabber,
        drawable: Window,
        rect: PhysicalRect,
    ) -> Result<(), CaptureError> {
        let mut pixels = self.recycled.try_recv().unwrap_or_default();
        // The moment that the picture shows.
        let pts = SystemClock.now();
        let picture = grabber.grab(desktop, drawable, rect)?;
        pixels.clear();
        pixels.extend_from_slice(picture.bgrx);
        let frame = Frame {
            timing: FrameTiming {
                pts,
                arrival: SystemClock.now(),
                after_pool_starvation: false,
            },
            content_size: rect.size(),
            pixels,
            recycle: self.recycle.clone(),
        };
        self.shared.send(self.sender, frame);
        Ok(())
    }
}

fn run(
    desktop: &Desktop,
    target: &CaptureTarget,
    interval: Duration,
    shared: &Shared,
    sender: &SyncSender<Frame>,
) -> Result<(), CaptureError> {
    let (recycle, recycled) = channel();
    let output = Output {
        shared,
        sender,
        recycle,
        recycled,
    };
    let mut grabber = Grabber::new(desktop)?;
    let mut ticks = Ticks::new(interval);
    match target {
        CaptureTarget::Display(id) => {
            let lost = || CaptureError::SourceLost;
            let (mut rect, _) = desktop.display_geometry(id).ok_or_else(lost)?;
            let changes = Changes::of(desktop, desktop.root())?;
            let mut checked = Instant::now();
            let mut first = true;
            while !shared.stop.load(Ordering::Acquire) {
                if checked.elapsed() >= CHECK_PERIOD {
                    checked = Instant::now();
                    let (now, _) = desktop.display_geometry(id).ok_or_else(lost)?;
                    first |= now != rect;
                    rect = now;
                }
                let drawn = changes.take()?.is_some_and(|c| c.intersection(rect).is_some());
                if (drawn || std::mem::take(&mut first))
                    && let Err(e) = output.grab(desktop, &mut grabber, desktop.root(), rect)
                {
                    // The desktop just became smaller, for example.
                    tracing::warn!("a picture could not be read: {e}");
                    shared.errors.fetch_add(1, Ordering::Relaxed);
                }
                ticks.wait();
            }
        }
        CaptureTarget::Window(id) => {
            let mut tracked = None;
            while !shared.stop.load(Ordering::Acquire) {
                match window_frame(desktop, *id, &mut tracked, &mut grabber, &output) {
                    Ok(Some(Seen::Gone)) => return Err(CaptureError::SourceLost),
                    Ok(_) => {}
                    Err(e) => {
                        // It was closed, hidden or resized in between.
                        tracing::debug!("a window's picture could not be read: {e}");
                        shared.errors.fetch_add(1, Ordering::Relaxed);
                        tracked = None;
                    }
                }
                ticks.wait();
            }
        }
        CaptureTarget::Picked(_) => return Err(CaptureError::SourceLost),
    }
    Ok(())
}

/// One turn for a window: its picture, if it changed.
fn window_frame<'a>(
    desktop: &'a Desktop,
    id: WindowId,
    tracked: &mut Option<Tracked<'a>>,
    grabber: &mut Grabber,
    output: &Output<'_>,
) -> Result<Option<Seen>, CaptureError> {
    let Some(place) = desktop.window_place(id) else {
        *tracked = None;
        return Ok(Some(if desktop.window_exists(id) {
            Seen::Nothing
        } else {
            Seen::Gone
        }));
    };
    let size = place.picture.size();
    let known = tracked.take().filter(|t| t.frame == place.frame);
    let (t, changed) = match known {
        Some(mut t) => {
            let mut changed = t.changes.take()?.is_some();
            if t.size != size {
                // A window that changes size gets a new picture.
                t.pixmap = desktop.pixmap_of(t.frame)?;
                t.size = size;
                changed = true;
            }
            (t, changed)
        }
        None => (Tracked::new(desktop, place.frame, size)?, true),
    };
    let t = tracked.insert(t);
    if changed {
        output.grab(desktop, grabber, t.pixmap.pixmap(), place.picture)?;
    }
    Ok(None)
}

/// Regular moments. One that was missed is skipped, not caught up.
struct Ticks {
    interval: Duration,
    next: Instant,
}

impl Ticks {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            next: Instant::now() + interval,
        }
    }

    fn wait(&mut self) {
        let now = Instant::now();
        std::thread::sleep(self.next.saturating_duration_since(now));
        self.next = (self.next + self.interval).max(now);
    }
}
