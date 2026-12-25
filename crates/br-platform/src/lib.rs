//! Thin OS layer: monotonic clock (QPC, mach, CLOCK_MONOTONIC), DPI handling,
//! enumeration of displays and windows, and OS permission checks.
//!
//! Every geometry returned here is in physical pixels of the virtual desktop,
//! whatever the DPI awareness of the calling process.

use br_core::{DisplayId, ErrorCode, PhysicalRect, ScaleFactor, WindowId};
use serde::Serialize;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::qpc;

/// Native handles for other Windows backends of this workspace.
#[cfg(windows)]
pub mod win32 {
    pub use crate::win::displays::{display_geometry, monitor_handle, scale_at};
    pub use crate::win::windows::window_geometry;
}

pub mod ink;

#[cfg(unix)]
mod unix;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod pointer;
#[cfg(target_os = "linux")]
pub use pointer::{PointerFeed, PointerNews, PointerShape};
/// The X server, for other Linux backends of this workspace.
#[cfg(target_os = "linux")]
pub mod x11 {
    pub use crate::linux::{Desktop, Grabber, Picture, Redirected, WindowPlace, has_library};
}

#[cfg(any(target_os = "macos", test))]
mod layout;
#[cfg(target_os = "macos")]
mod mac;
/// The desktop and its sources, for other macOS backends of this workspace.
#[cfg(target_os = "macos")]
pub mod macos {
    pub use crate::mac::{Desktop, Source, allow_screen_recording, find_source, rect_of, wait_for};
}

/// The process-wide monotonic clock that every producer timestamps against.
///
/// - Windows: `QueryPerformanceCounter`, the base of WGC `SystemRelativeTime`.
/// - macOS: `CLOCK_UPTIME_RAW`, the host time of `CMSampleBuffer` and `CGEvent`.
/// - Linux: `CLOCK_MONOTONIC`, the clock of PipeWire buffer timestamps.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl br_core::MonotonicClock for SystemClock {
    fn now(&self) -> br_core::MonoTime {
        #[cfg(windows)]
        return win::clock::now();
        #[cfg(unix)]
        return unix::clock::now();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClockInfo {
    pub source: &'static str,
    /// Tick frequency of the underlying counter.
    pub frequency_hz: u64,
}

pub fn clock_info() -> ClockInfo {
    #[cfg(windows)]
    return win::clock::info();
    #[cfg(unix)]
    return unix::clock::info();
}

/// DPI awareness of the process (Windows). Other OSes always report physical
/// pixels to us and return [`DpiAwareness::NotApplicable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DpiAwareness {
    PerMonitorV2,
    PerMonitor,
    System,
    Unaware,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DpiStatus {
    pub awareness: DpiAwareness,
    /// False when the awareness was already in place at startup, which is the
    /// expected case: it comes from the application manifest.
    pub changed_at_runtime: bool,
}

/// Makes the process per-monitor DPI aware (v2) if it is not already.
///
/// Call once at startup, before any window or capture is created. Without it,
/// Windows virtualizes coordinates on scaled monitors and the cursor drifts.
pub fn ensure_dpi_awareness() -> Result<DpiStatus, PlatformError> {
    #[cfg(windows)]
    return win::dpi::ensure_per_monitor_v2();
    #[cfg(unix)]
    return Ok(DpiStatus {
        awareness: DpiAwareness::NotApplicable,
        changed_at_runtime: false,
    });
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub id: DisplayId,
    /// Human-readable name ("DELL U2723QE", "Built-in display").
    pub name: String,
    pub bounds: PhysicalRect,
    /// `bounds` minus the taskbar and docked bars.
    pub work_area: PhysicalRect,
    pub scale: ScaleFactor,
    pub refresh_hz: Option<f64>,
    pub is_primary: bool,
    pub is_internal: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    pub id: WindowId,
    pub title: String,
    pub process_id: u32,
    /// Executable file name, if the process can be queried (elevated processes cannot).
    pub executable: Option<String>,
    /// Visible frame, without the invisible resize borders of Windows 10/11.
    /// `None` while minimized: the window then has no on-screen geometry.
    pub bounds: Option<PhysicalRect>,
    /// Display holding the largest part of the window.
    pub display: Option<DisplayId>,
    pub is_minimized: bool,
}

/// Active displays, primary first, then left to right and top to bottom.
pub fn list_displays() -> Result<Vec<DisplayInfo>, PlatformError> {
    #[cfg(windows)]
    return win::displays::list();
    #[cfg(target_os = "linux")]
    return linux::displays();
    #[cfg(target_os = "macos")]
    return mac::displays();
}

/// Windows a user could pick for capture, front to back. Excludes this
/// process's own windows, tool windows, cloaked windows (other virtual
/// desktops, suspended UWP apps) and windows without a title.
pub fn list_windows() -> Result<Vec<WindowInfo>, PlatformError> {
    #[cfg(windows)]
    return win::windows::list();
    #[cfg(target_os = "linux")]
    return linux::windows();
    #[cfg(target_os = "macos")]
    return mac::windows();
}

/// Where the display is now, in the coordinates of the desktop, and its scale.
pub fn display_geometry(id: &DisplayId) -> Option<(PhysicalRect, ScaleFactor)> {
    #[cfg(windows)]
    return win::displays::display_geometry(id);
    #[cfg(target_os = "linux")]
    return linux::display_geometry(id);
    #[cfg(target_os = "macos")]
    return mac::Desktop::now().ok()?.display_geometry(id);
}

/// Where the visible part of the window is now. `None` while it is minimized.
pub fn window_geometry(id: WindowId) -> Option<(PhysicalRect, ScaleFactor)> {
    #[cfg(windows)]
    return win::windows::window_geometry(id);
    #[cfg(target_os = "linux")]
    return linux::window_geometry(id);
    #[cfg(target_os = "macos")]
    return mac::Desktop::now().ok()?.window_geometry(id);
}

/// A small still picture.
#[derive(Clone, PartialEq, Eq)]
pub struct Preview {
    pub width: u32,
    pub height: u32,
    /// Opaque, row by row from the top.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Preview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Preview({} x {})", self.width, self.height)
    }
}

/// What the display `id` shows now, at most `max_width` pixels wide.
pub fn display_preview(id: &DisplayId, max_width: u32) -> Result<Preview, PlatformError> {
    #[cfg(windows)]
    return win::preview::display(id, max_width);
    #[cfg(target_os = "linux")]
    return linux::display_preview(id, max_width);
    #[cfg(target_os = "macos")]
    return mac::preview::display(id, max_width);
}

/// What the window `id` shows now, even behind others, at most `max_width`
/// pixels wide. Can block for as long as the window takes to draw itself.
pub fn window_preview(id: WindowId, max_width: u32) -> Result<Preview, PlatformError> {
    #[cfg(windows)]
    return win::preview::window(id, max_width);
    #[cfg(target_os = "linux")]
    return linux::window_preview(id, max_width);
    #[cfg(target_os = "macos")]
    return mac::preview::window(id, max_width);
}

/// While it exists, the computer does not go to sleep on its own.
pub struct KeepAwake {
    #[cfg(windows)]
    _request: win::system::PowerRequest,
    #[cfg(target_os = "linux")]
    _request: linux::awake::KeptAwake,
    #[cfg(target_os = "macos")]
    _request: mac::awake::Assertion,
}

impl std::fmt::Debug for KeepAwake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeepAwake").finish_non_exhaustive()
    }
}

impl KeepAwake {
    /// `reason` is what the system shows about it. With `display`, the screen
    /// stays on too.
    pub fn new(reason: &str, display: bool) -> Result<Self, PlatformError> {
        #[cfg(windows)]
        return Ok(Self {
            _request: win::system::keep_awake(reason, display)?,
        });
        #[cfg(target_os = "linux")]
        {
            // The X server knows neither reasons nor halves.
            let _ = (reason, display);
            Ok(Self {
                _request: linux::awake::keep_awake()?,
            })
        }
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                _request: mac::awake::keep_awake(reason, display)?,
            })
        }
    }
}

/// The bytes that can still be written in the existing folder `dir`.
pub fn free_space(dir: &std::path::Path) -> Result<u64, PlatformError> {
    #[cfg(windows)]
    return win::system::free_space(dir);
    #[cfg(unix)]
    return unix::free_space(dir);
}

/// Ends the process at once, without the libraries' own cleanup: a graphics
/// driver can block in it for ever. Everything must be saved before.
#[cfg(windows)]
pub fn terminate(code: u32) {
    win::system::terminate(code);
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PlatformError {
    #[error("not supported: {0}")]
    Unsupported(&'static str),
    #[error("display {0} is not connected")]
    DisplayNotFound(DisplayId),
    #[error("window {0} is closed, minimized or not responding")]
    WindowNotFound(WindowId),
    #[error("could not enable per-monitor DPI awareness (current: {0:?})")]
    DpiAwarenessUnavailable(DpiAwareness),
    #[cfg(target_os = "macos")]
    #[error(
        "macOS does not let the app record the screen. Allow it in System Settings > Privacy & Security > Screen & System Audio Recording, then start it again"
    )]
    ScreenRecordingDenied,
    #[cfg(unix)]
    #[error("{operation} failed: {detail}")]
    System { operation: &'static str, detail: String },
    #[cfg(windows)]
    #[error("{operation} failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl PlatformError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Unsupported(_) | Self::DpiAwarenessUnavailable(_) => ErrorCode::Unsupported,
            Self::DisplayNotFound(_) | Self::WindowNotFound(_) => ErrorCode::SourceNotFound,
            #[cfg(target_os = "macos")]
            Self::ScreenRecordingDenied => ErrorCode::PermissionDenied,
            #[cfg(unix)]
            Self::System { .. } => ErrorCode::Os,
            #[cfg(windows)]
            Self::Win32 { .. } => ErrorCode::Os,
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn the_computer_is_kept_awake_and_the_disk_measured() {
        let awake = KeepAwake::new("a test", true).unwrap();
        std::thread::spawn(move || drop(awake)).join().unwrap();
        assert!(free_space(&std::env::temp_dir()).unwrap() > 0);
        assert!(free_space(std::path::Path::new(r"C:\no such folder")).is_err());
    }
}
