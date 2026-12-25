//! Drawing on the recording with the mouse: while Ctrl and the left Alt key
//! are held, the pointer leaves a line. Nothing more than the log of the
//! pointer is needed, so that the line follows the zooms and can be changed
//! or hidden later.

use crate::input_log::{InputEvent, InputKind, Modifiers};

/// The line's width on the screen, in unscaled pixels.
pub const WIDTH: f64 = 7.0;
/// How long lines stay once the last one is finished, and how long they take
/// to go (ns).
pub const STAYS: i64 = 1_600_000_000;
pub const GOES: i64 = 450_000_000;
/// The pointer moves this far before a line starts: shortcuts such as
/// Ctrl+Alt+Delete leave none (physical pixels).
const STARTS_AFTER: f32 = 12.0;

/// Whether the pointer draws while these keys are held. Not with the right Alt
/// key: Windows reports AltGr, which types, as Ctrl and right Alt.
pub fn draws(held: Modifiers) -> bool {
    const CTRL: u16 = Modifiers::LEFT_CTRL | Modifiers::RIGHT_CTRL;
    held.0 & CTRL != 0 && held.0 & !CTRL == Modifiers::LEFT_ALT
}

/// What an event does to the lines.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Nothing is being drawn.
    Up,
    /// A line starts at this place, then goes to the event's.
    Start(f32, f32),
    /// The line goes on to the event's place.
    Draw,
    /// The line ends.
    Lift,
    /// The keys were for a shortcut: the line is taken back.
    Cancel,
}

#[derive(Debug, Clone, Copy, Default)]
enum State {
    #[default]
    Up,
    /// The keys are held since the pointer was there.
    Held(f32, f32),
    Down,
    Cancelled,
}

/// Tells lines apart in a log of events.
#[derive(Debug, Clone, Copy, Default)]
pub struct Pen(State);

impl Pen {
    pub fn see(&mut self, event: &InputEvent) -> Step {
        // The caret is not where the pointer is.
        if event.kind == InputKind::Caret {
            return if matches!(self.0, State::Down) {
                Step::Draw
            } else {
                Step::Up
            };
        }
        let down = matches!(self.0, State::Down);
        if !draws(event.modifiers) {
            self.0 = State::Up;
            return if down { Step::Lift } else { Step::Up };
        }
        if event.kind == InputKind::Shortcut {
            self.0 = State::Cancelled;
            return if down { Step::Cancel } else { Step::Up };
        }
        match self.0 {
            State::Up => {
                self.0 = State::Held(event.x, event.y);
                Step::Up
            }
            State::Held(x, y) if (event.x - x).hypot(event.y - y) >= STARTS_AFTER => {
                self.0 = State::Down;
                Step::Start(x, y)
            }
            State::Held(..) | State::Cancelled => Step::Up,
            State::Down => Step::Draw,
        }
    }
}

#[cfg(test)]
mod tests {
    use br_core::MediaTime;

    use super::*;
    use crate::input_log::Buttons;

    const PEN: u16 = Modifiers::LEFT_CTRL | Modifiers::LEFT_ALT;

    fn event(kind: InputKind, modifiers: u16, x: f32) -> InputEvent {
        InputEvent {
            time: MediaTime::ZERO,
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers(modifiers),
            cursor_id: 0,
            x,
            y: 0.0,
            data: 0,
        }
    }

    #[test]
    fn a_line_lasts_as_long_as_the_keys_are_held() {
        let mut pen = Pen::default();
        let steps = [
            (0, 0.0),
            (PEN, 10.0),
            (PEN, 15.0),
            (PEN, 30.0),
            (PEN, 40.0),
            (0, 50.0),
            (0, 60.0),
        ]
        .map(|(m, x)| pen.see(&event(InputKind::Move, m, x)));
        use Step::{Draw, Lift, Start, Up};
        assert_eq!(steps, [Up, Up, Up, Start(10.0, 0.0), Draw, Lift, Up]);
    }

    #[test]
    fn a_shortcut_takes_the_line_back() {
        let mut pen = Pen::default();
        pen.see(&event(InputKind::Move, PEN, 0.0));
        pen.see(&event(InputKind::Move, PEN, 20.0));
        assert_eq!(pen.see(&event(InputKind::Shortcut, PEN, 20.0)), Step::Cancel);
        assert_eq!(pen.see(&event(InputKind::Move, PEN, 90.0)), Step::Up);
        assert_eq!(pen.see(&event(InputKind::Move, 0, 90.0)), Step::Up);
    }

    #[test]
    fn other_keys_do_not_draw() {
        let alt_gr = Modifiers::LEFT_CTRL | Modifiers::RIGHT_ALT;
        for held in [
            0,
            Modifiers::LEFT_CTRL,
            Modifiers::LEFT_ALT,
            alt_gr,
            PEN | Modifiers::LEFT_SHIFT,
        ] {
            assert!(!draws(Modifiers(held)), "{held}");
        }
        assert!(draws(Modifiers(PEN)));
    }
}
