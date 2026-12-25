//! A recording that goes to the display where the pointer is.
//!
//! One display is captured at a time, so following costs nothing while the
//! pointer stays. The next display is opened on its own thread, and the
//! previous one is recorded until the first picture of the next is there:
//! nothing is missing in between.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use br_core::{DisplayId, MonoTime, MonotonicClock, PhysicalPoint, PhysicalRect, ScaleFactor};
use br_input::{Placed, Stage};
use br_platform::{DisplayInfo, SystemClock};

use crate::EngineError;
use crate::backend::{Capture, Frame, OpenDisplay};

/// How long the pointer stays on another display before the recording goes
/// there: not for a pointer that only overshot.
const STAY: Duration = Duration::from_millis(180);
/// How often displays are looked for: they are plugged in, moved and resized.
const LOOK: Duration = Duration::from_secs(1);
/// After a display could not be opened.
const RETRY: Duration = Duration::from_secs(3);

/// Decides when to go to another display.
#[derive(Debug)]
struct Chooser {
    current: DisplayId,
    /// The other display the pointer is on, and since when.
    away: Option<(DisplayId, Instant)>,
}

impl Chooser {
    /// The display to go to, if the pointer has been there long enough.
    fn choose<'a>(
        &mut self,
        displays: &'a [DisplayInfo],
        pointer: PhysicalPoint,
        now: Instant,
    ) -> Option<&'a DisplayInfo> {
        // Between two displays, or on one that is not known yet: stay.
        let Some(on) = displays.iter().find(|d| contains(&d.bounds, pointer)) else {
            self.away = None;
            return None;
        };
        if on.id == self.current {
            self.away = None;
            return None;
        }
        match &self.away {
            Some((id, since)) if *id == on.id => (now.duration_since(*since) >= STAY).then_some(on),
            _ => {
                self.away = Some((on.id.clone(), now));
                None
            }
        }
    }
}

fn contains(area: &PhysicalRect, p: PhysicalPoint) -> bool {
    let inside = |v: i32, start: i32, length: u32| (0..i64::from(length)).contains(&(i64::from(v) - i64::from(start)));
    inside(p.x, area.x, area.width) && inside(p.y, area.y, area.height)
}

/// The next display, on its way.
enum Next {
    Opening {
        display: DisplayInfo,
        thread: JoinHandle<Result<(Capture, MonoTime), EngineError>>,
    },
    Open(Box<Ready>),
}

/// A display that can take over.
pub(crate) struct Ready {
    display: DisplayInfo,
    pub(crate) capture: Capture,
    since: MonoTime,
    /// What it shows.
    pub(crate) frame: Option<Frame>,
}

impl Ready {
    /// When its first picture is shown. A display that does not change has
    /// one from before.
    pub(crate) fn time(&self, after: Option<MonoTime>) -> MonoTime {
        let shown = self.frame.as_ref().map_or(self.since, |f| f.timing.pts.max(self.since));
        // Times are kept to a tenth of a microsecond.
        after.map_or(shown, |last| shown.max(MonoTime::from_nanos(last.as_nanos() + 1_000)))
    }
}

pub(crate) struct Follower {
    stage: Stage,
    open: OpenDisplay,
    displays: Vec<DisplayInfo>,
    chooser: Chooser,
    /// What was last told of the current display.
    place: (PhysicalRect, ScaleFactor),
    look_at: Instant,
    not_before: Instant,
    next: Option<Next>,
}

impl Follower {
    pub(crate) fn new(stage: Stage, open: OpenDisplay, displays: Vec<DisplayInfo>, current: &DisplayInfo) -> Self {
        Self {
            stage,
            open,
            displays,
            chooser: Chooser {
                current: current.id.clone(),
                away: None,
            },
            place: (current.bounds, current.scale),
            look_at: Instant::now() + LOOK,
            not_before: Instant::now(),
            next: None,
        }
    }

    /// Never waits. The display that is ready to take over, with its picture.
    pub(crate) fn turn(&mut self) -> Option<&mut Ready> {
        let now = Instant::now();
        if now >= self.look_at {
            self.look_at = now + LOOK;
            self.look();
        }
        let wanted = self
            .stage
            .pointer()
            .and_then(|p| self.chooser.choose(&self.displays, p, now))
            .cloned();
        self.next = match (self.next.take(), wanted) {
            (None, Some(display)) if now >= self.not_before => self.start(display),
            (None, _) => None,
            (Some(Next::Opening { display, thread }), _) if thread.is_finished() => match thread.join() {
                Ok(Ok((capture, since))) => Some(Next::Open(Box::new(Ready {
                    display,
                    capture,
                    since,
                    frame: None,
                }))),
                failed => {
                    let name = &display.name;
                    if let Ok(Err(e)) = failed {
                        tracing::warn!("the recording stays on its display: {name} cannot be recorded: {e}");
                    }
                    self.not_before = now + RETRY;
                    None
                }
            },
            // The pointer came back, or went on to a third display.
            (Some(Next::Open(ready)), wanted) if wanted.as_ref().is_none_or(|d| d.id != ready.display.id) => {
                close(ready.capture);
                None
            }
            (next, _) => next,
        };
        let Some(Next::Open(ready)) = &mut self.next else {
            return None;
        };
        while let Ok(frame) = ready.capture.frames().try_recv() {
            ready.frame = Some(frame);
        }
        ready.frame.is_some().then_some(ready)
    }

    /// The display of [`turn`](Self::turn) took over at `time`: gives its capture.
    pub(crate) fn switched(&mut self, time: MonoTime) -> Option<Capture> {
        let Some(Next::Open(ready)) = self.next.take() else {
            return None;
        };
        tracing::info!("the recording goes to {}", ready.display.name);
        self.chooser.current = ready.display.id.clone();
        self.chooser.away = None;
        self.place = (ready.display.bounds, ready.display.scale);
        self.tell(time, true);
        Some(ready.capture)
    }

    fn start(&mut self, display: DisplayInfo) -> Option<Next> {
        let open = std::sync::Arc::clone(&self.open);
        let target = display.clone();
        std::thread::Builder::new()
            .name("next-display".into())
            .spawn(move || {
                let capture = open(&target)?;
                let since = SystemClock.now();
                capture.begin()?;
                Ok((capture, since))
            })
            .inspect_err(|e| tracing::warn!("no thread to open a display: {e}"))
            .ok()
            .map(|thread| Next::Opening { display, thread })
    }

    fn look(&mut self) {
        let Ok(displays) = br_platform::list_displays() else {
            return;
        };
        self.displays = displays;
        let place = self
            .displays
            .iter()
            .find(|d| d.id == self.chooser.current)
            .map(|d| (d.bounds, d.scale));
        if let Some(place) = place.filter(|p| *p != self.place) {
            self.place = place;
            self.tell(SystemClock.now(), false);
        }
    }

    fn tell(&self, time: MonoTime, cut: bool) {
        let (rect, scale) = self.place;
        self.stage.place(Placed { time, rect, scale, cut });
    }
}

/// Closing a capture can take a moment: not on the thread that records.
pub(crate) fn close(capture: Capture) {
    if let Err(e) = std::thread::Builder::new()
        .name("close-display".into())
        .spawn(move || drop(capture))
    {
        tracing::warn!("a capture was closed on the recording thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display(id: &str, x: i32) -> DisplayInfo {
        DisplayInfo {
            id: DisplayId::new(id),
            name: id.to_owned(),
            bounds: PhysicalRect::new(x, 0, 1920, 1080),
            work_area: PhysicalRect::new(x, 0, 1920, 1080),
            scale: ScaleFactor::IDENTITY,
            refresh_hz: Some(60.0),
            is_primary: x == 0,
            is_internal: false,
        }
    }

    #[test]
    fn goes_where_the_pointer_stays() {
        let displays = [display("a", 0), display("b", 1920)];
        let mut chooser = Chooser {
            current: DisplayId::new("a"),
            away: None,
        };
        let start = Instant::now();
        let mut at = |x, ms| {
            chooser
                .choose(&displays, PhysicalPoint::new(x, 500), start + Duration::from_millis(ms))
                .map(|d| d.name.clone())
        };
        assert_eq!(at(1919, 0), None);
        assert_eq!(at(1920, 10), None);
        assert_eq!(at(1950, 150), None);
        // Only overshot: the time starts again.
        assert_eq!(at(1900, 160), None);
        assert_eq!(at(2000, 200), None);
        assert_eq!(at(2000, 379), None);
        assert_eq!(at(2100, 380).as_deref(), Some("b"));
        // Beyond every display.
        assert_eq!(at(9000, 900), None);
    }
}
