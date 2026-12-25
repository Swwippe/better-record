//! macOS: displays, windows and permissions through Core Graphics, and what
//! ScreenCaptureKit offers.

pub(crate) mod awake;
mod desktop;
pub(crate) mod ink;
pub(crate) mod preview;
mod shareable;

pub use desktop::{Desktop, rect_of};
pub use shareable::{Source, allow_screen_recording, find_source, wait_for};

pub(crate) use desktop::{displays, windows};
