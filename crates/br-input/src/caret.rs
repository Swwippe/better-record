//! Where text is being typed, so that the editor can keep it in view.
//!
//! A thread of its own asks the focused application for its text caret, since
//! such a request can take long when that application is busy. It does so
//! only after a key was pressed, at most every [`PERIOD`], and learns from the
//! keyboard nothing but that fact: not which key, nor how many.
//!
//! What is kept is never more than the recorded picture shows: a caret
//! outside the recorded area is ignored, and so are password fields that
//! identify themselves.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;

use br_core::{MonotonicClock, PhysicalPoint, PhysicalRect};
use br_platform::SystemClock;

use crate::raw::{RawEvent, RawKind};

const PERIOD: Duration = Duration::from_millis(120);

/// Runs until `stop`, sending the caret's place while keys are pressed.
pub(crate) fn follow(
    typed: &AtomicBool,
    stop: &AtomicBool,
    out: &Sender<RawEvent>,
    mut find: impl FnMut() -> Option<PhysicalPoint>,
) {
    let mut last = None;
    let mut again = false;
    while !stop.load(Ordering::Acquire) {
        std::thread::sleep(PERIOD);
        // Once more after the last key: the application may lag behind it.
        let typing = typed.swap(false, Ordering::AcqRel);
        if !typing && !std::mem::replace(&mut again, false) {
            continue;
        }
        again = typing;
        let Some(at) = find() else { continue };
        if last == Some(at) {
            continue;
        }
        last = Some(at);
        let event = RawEvent {
            time: SystemClock.now(),
            x: at.x,
            y: at.y,
            modifiers: 0,
            kind: RawKind::Caret,
        };
        if out.send(event).is_err() {
            return;
        }
    }
}

pub(crate) fn contains(area: &PhysicalRect, p: PhysicalPoint) -> bool {
    let inside = |v: i32, start: i32, size: u32| {
        let offset = i64::from(v) - i64::from(start);
        (0..i64::from(size)).contains(&offset)
    };
    inside(p.x, area.x, area.width) && inside(p.y, area.y, area.height)
}

/// Whether `p` is in what is recorded (anywhere without a source).
#[cfg(unix)]
pub(crate) fn is_recorded(source: Option<&crate::GeometrySource>, p: PhysicalPoint) -> bool {
    use crate::GeometrySource;
    let area = match source {
        Some(GeometrySource::Window(id)) => br_platform::window_geometry(*id),
        Some(GeometrySource::Display(id)) => br_platform::display_geometry(id),
        #[cfg(target_os = "linux")]
        Some(GeometrySource::Feed(_)) => None,
        // The recording may go there.
        Some(GeometrySource::Stage(_)) | None => return true,
    };
    area.is_some_and(|(area, _)| contains(&area, p))
}
