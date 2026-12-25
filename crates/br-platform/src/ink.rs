//! Shows on the screen what is being drawn with the mouse. It is for the one
//! who draws: a recording leaves it out, and draws the lines itself.

#[cfg(any(windows, target_os = "macos", test))]
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
#[cfg(any(windows, target_os = "macos", test))]
use std::time::Instant;

#[cfg(any(windows, target_os = "macos"))]
use br_core::PhysicalRect;

#[cfg(any(windows, target_os = "macos", test))]
use crate::PlatformError;

/// What the pointer does, in physical pixels of the virtual desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// The line starts or goes on here.
    To(i32, i32),
    Lift,
    /// The line is taken back.
    Cancel,
}

/// How the lines look.
#[derive(Debug, Clone, Copy)]
pub struct InkStyle {
    pub color: [u8; 3],
    /// In unscaled pixels.
    pub width: f64,
    /// How long the lines stay after the last one, and take to go.
    pub stays: Duration,
    pub goes: Duration,
}

/// The lines on the screen. They go when all its copies are dropped.
#[derive(Debug, Clone)]
pub struct Ink(Sender<Stroke>);

impl Ink {
    /// Nothing is made before the first line. `None` where the lines cannot
    /// be left out of a recording: they would be drawn twice.
    pub fn start(style: InkStyle) -> Option<Self> {
        let run = runner()?;
        let (strokes, news) = channel();
        std::thread::Builder::new()
            .name("ink".into())
            .spawn(move || run(&news, style))
            .ok()?;
        Some(Self(strokes))
    }

    pub fn send(&self, stroke: Stroke) {
        // Without the lines on the screen, the recording still has them.
        let _ = self.0.send(stroke);
    }
}

type Run = fn(&Receiver<Stroke>, InkStyle);

#[cfg(windows)]
fn runner() -> Option<Run> {
    Some(run::<crate::win::ink::Board>)
}

#[cfg(target_os = "macos")]
fn runner() -> Option<Run> {
    Some(run::<crate::mac::ink::Board>)
}

#[cfg(target_os = "linux")]
fn runner() -> Option<Run> {
    None
}

/// How often the lines are drawn again, at most.
#[cfg(any(windows, target_os = "macos", test))]
const FRAME: Duration = Duration::from_millis(12);

/// What the lines are drawn on: one display, for as long as this lives.
#[cfg(any(windows, target_os = "macos", test))]
pub(crate) trait Canvas: Sized {
    /// On the display at this place.
    fn over(x: i32, y: i32, style: InkStyle) -> Result<Self, PlatformError>;
    fn holds(&self, x: i32, y: i32) -> bool;
    fn is_fading(&self) -> bool;
    /// Draws a line with round ends.
    fn line(&mut self, from: (i32, i32), to: (i32, i32));
    /// Puts it on the screen as it is now, with this opacity.
    fn show(&mut self, opacity: f64) -> Result<(), PlatformError>;
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) fn inside(r: &PhysicalRect, x: i32, y: i32) -> bool {
    (r.x..r.x + r.width.cast_signed()).contains(&x) && (r.y..r.y + r.height.cast_signed()).contains(&y)
}

#[cfg(any(windows, target_os = "macos", test))]
fn run<C: Canvas>(news: &Receiver<Stroke>, style: InkStyle) {
    let mut board: Option<C> = None;
    let mut last: Option<(i32, i32)> = None;
    // Set while no line is being drawn.
    let mut lifted: Option<Instant> = None;
    loop {
        let stroke = if board.is_some() {
            news.recv_timeout(FRAME)
        } else {
            news.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let mut next = match stroke {
            Ok(stroke) => Some(stroke),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        while let Some(stroke) = next {
            match stroke {
                Stroke::To(x, y) => {
                    if last.is_none() && board.as_ref().is_none_or(|b| !b.holds(x, y) || b.is_fading()) {
                        // Closed first: they are never two.
                        drop(board.take());
                        board = C::over(x, y, style)
                            .inspect_err(|e| tracing::warn!("the lines are not shown: {e}"))
                            .ok();
                    }
                    if let Some(board) = &mut board {
                        board.line(last.unwrap_or((x, y)), (x, y));
                    }
                    last = Some((x, y));
                    lifted = None;
                }
                Stroke::Lift => {
                    last = None;
                    lifted = Some(Instant::now());
                }
                Stroke::Cancel => {
                    last = None;
                    board = None;
                }
            }
            next = news.try_recv().ok();
        }
        let Some(shown) = &mut board else { continue };
        let over = lifted.map_or(Duration::ZERO, |l| l.elapsed().saturating_sub(style.stays));
        let left = 1.0 - over.as_secs_f64() / style.goes.as_secs_f64();
        if left <= 0.0 {
            board = None;
        } else if let Err(e) = shown.show(left) {
            tracing::warn!("the lines are not shown: {e}");
            board = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    thread_local! {
        static SEEN: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    fn note(what: String) {
        SEEN.with_borrow_mut(|s| s.push(what));
    }

    /// Displays are 100 pixels wide.
    struct Paper(i32);

    impl Canvas for Paper {
        fn over(x: i32, _: i32, _: InkStyle) -> Result<Self, PlatformError> {
            note(format!("open {}", x / 100));
            Ok(Self(x / 100))
        }
        fn holds(&self, x: i32, _: i32) -> bool {
            x / 100 == self.0
        }
        fn is_fading(&self) -> bool {
            false
        }
        fn line(&mut self, from: (i32, i32), to: (i32, i32)) {
            note(format!("{} to {}", from.0, to.0));
        }
        fn show(&mut self, _: f64) -> Result<(), PlatformError> {
            Ok(())
        }
    }

    impl Drop for Paper {
        fn drop(&mut self) {
            note(format!("close {}", self.0));
        }
    }

    #[test]
    fn lines_are_joined_and_each_display_has_its_own_board() {
        let (strokes, news) = channel();
        for stroke in [
            Stroke::To(10, 0),
            Stroke::To(20, 0),
            Stroke::Lift,
            Stroke::To(50, 0),
            Stroke::Lift,
            Stroke::To(150, 0),
            Stroke::Cancel,
        ] {
            strokes.send(stroke).unwrap();
        }
        drop(strokes);
        let style = InkStyle {
            color: [0; 3],
            width: 1.0,
            stays: Duration::from_secs(9),
            goes: Duration::from_secs(9),
        };
        run::<Paper>(&news, style);
        let seen = SEEN.take();
        assert_eq!(
            seen,
            [
                "open 0",
                "10 to 10",
                "10 to 20",
                "50 to 50",
                "close 0",
                "open 1",
                "150 to 150",
                "close 1"
            ]
        );
    }
}
