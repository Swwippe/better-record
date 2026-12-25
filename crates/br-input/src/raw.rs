//! What a system's input thread gives to the writer.

use br_core::{MonoTime, PhysicalRect, ScaleFactor};
use br_project::input_log::MouseButton;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RawKind {
    Move,
    /// A position seen by the cursor poll but not reported by the mouse hook
    /// (input to an elevated window, see the module docs).
    PolledMove,
    Button {
        button: MouseButton,
        down: bool,
    },
    Wheel {
        delta: i16,
        horizontal: bool,
    },
    /// `key` is a USB HID usage, see [`crate::keys`].
    Shortcut {
        key: i32,
    },
    /// The text caret moved (from the caret thread, not from a hook).
    Caret,
    /// `handle` identifies the shape for the [`CursorSource`](crate::cursors::CursorSource).
    Cursor {
        handle: usize,
        visible: bool,
    },
    /// The captured area changed, seen by the poll in the same tick as the
    /// pointer position (same timestamp), so that the two stay consistent
    /// while a window is dragged.
    Geometry {
        rect: PhysicalRect,
        scale: ScaleFactor,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RawEvent {
    pub(crate) time: MonoTime,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) modifiers: u16,
    pub(crate) kind: RawKind,
}
