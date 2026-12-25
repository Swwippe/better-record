//! Global pointer and shortcut tracking behind the `InputTracker` trait, with cursor
//! shape capture. Typed text is never recorded, only where on the screen it goes.
//!
//! Backends: Windows (the `win` module), Linux (the `x11` module, and `fed` under Wayland) and macOS (`mac`). They write a
//! segment's `input.bin`, `cursors/` and `geometry.json` (see `br-project`).
//! Coordinates are physical pixels of the virtual desktop.

mod caret;
mod cursors;
#[cfg(target_os = "linux")]
mod fed;
pub mod keys;
#[cfg(target_os = "macos")]
mod mac;
pub mod merge;
mod raw;
mod recorder;
mod stage;
#[cfg(unix)]
mod threaded;
#[cfg(windows)]
pub mod win;
#[cfg(target_os = "linux")]
mod x11;

use std::path::{Path, PathBuf};
use std::time::Duration;

use br_core::{DisplayId, ErrorCode, MonoTime, WindowId};
use serde::Serialize;

pub use br_project::tracks::HIDDEN_CURSOR;
#[cfg(target_os = "linux")]
pub use fed::warm_up;
pub use stage::{Placed, Stage};
#[cfg(unix)]
pub use threaded::InputRecorder;

/// Whether the system lets the app know where text is typed; `None` where it
/// does not ask the user.
pub fn typing_allowed() -> Option<bool> {
    #[cfg(target_os = "macos")]
    return Some(mac::caret::allowed());
    #[cfg(not(target_os = "macos"))]
    None
}

/// Has the system ask the user. The answer comes later, or never.
pub fn ask_for_typing() {
    #[cfg(target_os = "macos")]
    mac::caret::ask();
}

/// Files of one segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputPaths {
    pub events: PathBuf,
    pub cursor_dir: PathBuf,
    /// `cursor_dir` relative to the bundle root, with `/` separators.
    pub cursor_dir_in_bundle: String,
    pub cursor_index: PathBuf,
    pub geometry: PathBuf,
}

impl InputPaths {
    /// The standard layout inside a segment directory named `segment`
    /// (e.g. `seg_000`) of a bundle at `bundle_root`.
    pub fn for_segment(bundle_root: &Path, segment: &str) -> Self {
        let dir = bundle_root.join(segment);
        Self {
            events: dir.join("input.bin"),
            cursor_dir: dir.join("cursors"),
            cursor_dir_in_bundle: format!("{segment}/cursors"),
            cursor_index: dir.join("cursors").join("index.json"),
            geometry: dir.join("geometry.json"),
        }
    }
}

/// What the recorded area follows, for `geometry.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GeometrySource {
    Display(DisplayId),
    Window(WindowId),
    /// Told by the recording, which goes from display to display.
    Stage(Stage),
    /// Told by the capture itself, with the pointer.
    #[cfg(target_os = "linux")]
    Feed(br_platform::PointerFeed),
}

#[derive(Debug, Clone)]
pub struct InputOptions {
    /// The segment origin (start gate): event times are relative to it, and
    /// earlier events are dropped.
    pub origin: MonoTime,
    pub paths: InputPaths,
    pub geometry: Option<GeometrySource>,
    /// How often buffered events reach the OS. A crash loses at most this much.
    pub flush_interval: Duration,
    /// Also takes shortcuts sent by programs (dictation, macros, remappers)
    /// and not by a keyboard. They were not pressed, so a recording leaves
    /// them out; the tests need them. Only Windows tells them apart.
    pub synthetic_shortcuts: bool,
    /// Shows on the screen what is drawn with the mouse.
    pub ink: Option<br_platform::ink::Ink>,
    /// Left out: the app's own shortcut.
    pub own_shortcut: Option<Chord>,
}

/// A key and what is held with it, on either side of the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    /// USB HID usage (page 0x07).
    pub key: i32,
}

impl Chord {
    fn is(self, modifiers: u16, key: i32) -> bool {
        use br_project::input_log::Modifiers as M;
        let held = |bits: u16| modifiers & bits != 0;
        self.key == key
            && self.ctrl == held(M::LEFT_CTRL | M::RIGHT_CTRL)
            && self.shift == held(M::LEFT_SHIFT | M::RIGHT_SHIFT)
            && self.alt == held(M::LEFT_ALT | M::RIGHT_ALT)
            && self.meta == held(M::LEFT_META | M::RIGHT_META)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InputStats {
    pub events_written: u64,
    pub events_before_origin: u64,
    /// Events lost because the writer fell minutes behind. Expected zero.
    pub ring_overflows: u64,
    /// Events that arrived after later ones had been written (clamped).
    pub late_events: u64,
    /// Positions seen by the cursor poll but not by the mouse hook, typically
    /// while an elevated window has focus (UIPI).
    pub polled_moves: u64,
    pub cursor_shapes: u64,
    pub cursor_images: u64,
    pub geometry_changes: u64,
    /// Places of the text caret while typing.
    pub caret_moves: u64,
    pub flushes: u64,
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InputError {
    #[error("{}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Project(#[from] br_project::ProjectError),
    #[error(transparent)]
    Log(#[from] br_project::input_log::InputLogError),
    #[error("could not install input hooks: {0}")]
    Hooks(String),
    #[error("input thread failure: {0}")]
    Thread(String),
    #[error("invalid input data: {0}")]
    Invalid(String),
}

impl InputError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io { .. } => ErrorCode::Io,
            Self::Project(e) => e.code(),
            Self::Log(_) | Self::Invalid(_) => ErrorCode::InvalidData,
            Self::Hooks(_) => ErrorCode::Os,
            Self::Thread(_) => ErrorCode::Internal,
        }
    }
}
