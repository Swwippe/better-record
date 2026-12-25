//! Input recording on a Wayland desktop. The place and the shape of the
//! pointer come with the picture ([`PointerFeed`]); no program is told about the
//! clicks and the keys that go to the others.
//!
//! The buttons and the wheel are read from the mouse itself when the user may
//! open it (the `input` group). Keyboards are never opened.

mod mouse;
mod theme;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, SyncSender};
use std::time::Duration;

use br_core::{MonoTime, MonotonicClock, PhysicalRect, PhysicalSize, ScaleFactor};
use br_platform::{PointerFeed, PointerNews, PointerShape, SystemClock};

use self::mouse::Mice;
use self::theme::INSTALLED;
use crate::cursors::{CursorImage, straight};
use crate::raw::{RawEvent, RawKind};
use crate::threaded::Shape;

/// How long the thread waits for a button before it looks at the feed.
const TURN: Duration = Duration::from_millis(8);

/// Does what takes a moment, before the clock of a recording starts.
pub fn warm_up() {
    std::sync::LazyLock::force(&INSTALLED);
}

struct Follower {
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    shapes: Sender<Shape>,
    /// Handles of the shapes seen, by picture.
    known: HashMap<(u32, u32, [u32; 2], Vec<u8>), usize>,
    position: (i32, i32),
    /// Some desktops never tell the place: a click would be put in the corner.
    located: bool,
    cursor: Option<(usize, bool)>,
}

pub(crate) fn run(
    ring: rtrb::Producer<RawEvent>,
    dropped: Arc<AtomicU64>,
    feed: &PointerFeed,
    shapes: Sender<Shape>,
    ready: &SyncSender<Result<ScaleFactor, String>>,
    stop: &AtomicBool,
) {
    let mut mice = Mice::open();
    let mut follower = Follower {
        ring,
        dropped,
        shapes,
        known: HashMap::new(),
        position: (0, 0),
        located: false,
        cursor: None,
    };
    let _ = ready.send(Ok(ScaleFactor::IDENTITY));
    // What came with the first picture counts from the start of the recording.
    let origin = SystemClock.now();
    follower.push(
        origin,
        RawKind::Cursor {
            handle: 0,
            visible: false,
        },
    );
    while !stop.load(Ordering::Acquire) {
        for news in feed.take() {
            follower.hear(news, origin);
        }
        for kind in mice.wait(TURN) {
            follower.press(SystemClock.now(), kind);
        }
    }
}

impl Follower {
    /// A full ring drops the event and counts it.
    fn push(&mut self, time: MonoTime, kind: RawKind) {
        let event = RawEvent {
            time,
            x: self.position.0,
            y: self.position.1,
            modifiers: 0,
            kind,
        };
        if self.ring.push(event).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// A button or a wheel, which only mean something at a known place.
    fn press(&mut self, time: MonoTime, kind: RawKind) {
        if self.located {
            self.push(time, kind);
        }
    }

    fn hear(&mut self, news: PointerNews, origin: MonoTime) {
        match news {
            PointerNews::Moved { time, x, y } => {
                self.position = (x, y);
                self.located = true;
                self.push(time.max(origin), RawKind::Move);
            }
            PointerNews::Shaped { time, shape } => {
                let handle = self.handle_of(shape);
                self.show(time.max(origin), handle, true);
            }
            PointerNews::Hidden { time } => {
                let handle = self.cursor.map_or(0, |(handle, _)| handle);
                self.show(time.max(origin), handle, false);
            }
            PointerNews::Resized { time, size } => self.resized(time.max(origin), size),
        }
    }

    fn show(&mut self, time: MonoTime, handle: usize, visible: bool) {
        if self.cursor.replace((handle, visible)) != Some((handle, visible)) {
            self.push(time, RawKind::Cursor { handle, visible });
        }
    }

    /// Places are given inside what is recorded: it is always at the origin.
    fn resized(&mut self, time: MonoTime, size: PhysicalSize) {
        let rect = PhysicalRect::new(0, 0, size.width, size.height);
        let scale = ScaleFactor::IDENTITY;
        self.push(time, RawKind::Geometry { rect, scale });
    }

    fn handle_of(&mut self, shape: PointerShape) -> usize {
        // Zero is no cursor.
        let next = self.known.len() + 1;
        let kind = INSTALLED.kind_of(&shape);
        let PointerShape {
            width,
            height,
            hotspot,
            rgba,
        } = shape;
        *self
            .known
            .entry((width, height, hotspot, rgba))
            .or_insert_with_key(|(.., rgba)| {
                let (pixels, _) = rgba.as_chunks::<4>();
                // The writer is over only when this thread is.
                let _ = self.shapes.send(Shape {
                    serial: next,
                    kind,
                    image: CursorImage {
                        width,
                        height,
                        hotspot,
                        rgba: pixels.iter().flat_map(|p| straight(*p)).collect(),
                    },
                });
                next
            })
    }
}

#[cfg(test)]
mod tests {
    use br_project::input_log::MouseButton;

    use super::*;

    #[test]
    fn a_click_without_a_place_is_not_put_in_the_corner() {
        let (ring, mut events) = rtrb::RingBuffer::new(8);
        let (shapes, _shapes) = std::sync::mpsc::channel();
        let mut follower = Follower {
            ring,
            dropped: Arc::default(),
            shapes,
            known: HashMap::new(),
            position: (0, 0),
            located: false,
            cursor: None,
        };
        let click = RawKind::Button {
            button: MouseButton::Left,
            down: true,
        };
        let time = MonoTime::from_nanos;
        follower.press(time(1), click);
        assert!(events.pop().is_err());

        let moved = PointerNews::Moved {
            time: time(2),
            x: 30,
            y: 40,
        };
        follower.hear(moved, time(0));
        follower.press(time(3), click);
        assert_eq!(events.pop().unwrap().kind, RawKind::Move);
        let event = events.pop().unwrap();
        assert_eq!((event.kind, event.x, event.y), (click, 30, 40));
    }
}
