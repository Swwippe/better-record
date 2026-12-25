//! The native child window that the preview is drawn in, above the web page.

#[cfg(target_os = "linux")]
#[path = "x11.rs"]
mod child;
#[cfg(target_os = "macos")]
#[path = "appkit.rs"]
mod child;
#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
pub use unix::Viewport;
#[cfg(windows)]
pub use windows::Viewport;
