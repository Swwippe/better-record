//! 3, 2, 1 in the middle of what is about to be recorded: a small window of
//! its own, above everything and transparent to clicks, gone before the
//! recording starts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use br_core::PhysicalRect;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::dto::SourceRef;
use crate::error::AppError;

/// Label of the window; the page draws the countdown when it is asked for
/// `index.html#countdown=<end, milliseconds since 1970>-<seconds>`.
pub const LABEL: &str = "countdown";
/// Added for the window to appear.
const LOADING: Duration = Duration::from_millis(400);
const SIZE: f64 = 260.0;
const POLL: Duration = Duration::from_millis(30);
/// Time for the desktop to be drawn again without the window.
const GONE_AFTER: Duration = Duration::from_millis(120);

#[derive(Debug, Default)]
pub struct Countdown {
    running: AtomicBool,
    cancelled: AtomicBool,
}

impl Countdown {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    /// Counts `seconds` down over `source`; `false` if it was cancelled. Blocks: not
    /// for the main thread. Without its window it still waits.
    pub fn run(&self, app: &AppHandle, source: &SourceRef, seconds: u8) -> Result<bool, AppError> {
        if self.running.swap(true, Ordering::AcqRel) {
            return Err(AppError::internal("a countdown is already running"));
        }
        self.cancelled.store(false, Ordering::Release);
        let length = Duration::from_secs(seconds.into()) + LOADING;
        let start = Instant::now();
        let end = SystemTime::now() + length;
        let window = open(app, source, end, seconds)
            .inspect_err(|e| tracing::warn!("the countdown cannot be shown: {e:?}"))
            .ok();
        while start.elapsed() < length && !self.cancelled.load(Ordering::Acquire) {
            std::thread::sleep(POLL);
        }
        if let Some(window) = window {
            if let Err(e) = window.destroy() {
                tracing::warn!("closing the countdown: {e}");
            }
            std::thread::sleep(GONE_AFTER);
        }
        self.running.store(false, Ordering::Release);
        Ok(!self.cancelled.load(Ordering::Acquire))
    }
}

fn open(app: &AppHandle, source: &SourceRef, end: SystemTime, seconds: u8) -> Result<WebviewWindow, AppError> {
    let failed = |e: tauri::Error| AppError::internal(e.to_string());
    if let Some(old) = app.get_webview_window(LABEL) {
        old.destroy().map_err(failed)?;
    }
    let end = end.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let window = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App(format!("index.html#countdown={end}-{seconds}").into()),
    )
    .additional_browser_args(&crate::webview::arguments(app.state::<crate::webview::Gpu>().0))
    .title("Countdown")
    .inner_size(SIZE, SIZE)
    .decorations(false)
    .transparent(true)
    .shadow(false)
    .resizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .focused(false)
    .visible(false)
    .build()
    .map_err(failed)?;
    // On Linux, only a window that is shown takes this: before, the app stops.
    #[cfg(not(target_os = "linux"))]
    window.set_ignore_cursor_events(true).map_err(failed)?;
    if let Some((area, scale)) = place(source)? {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few hundred pixels"
        )]
        let side = (SIZE * scale).round() as u32;
        let middle = |start: i32, length: u32| start + (length.cast_signed() - side.cast_signed()) / 2;
        window
            .set_position(PhysicalPosition::new(
                middle(area.x, area.width),
                middle(area.y, area.height),
            ))
            .map_err(failed)?;
        window.set_size(PhysicalSize::new(side, side)).map_err(failed)?;
    }
    window.show().map_err(failed)?;
    #[cfg(target_os = "linux")]
    window.set_ignore_cursor_events(true).map_err(failed)?;
    Ok(window)
}

/// Where `source` is on the desktop, and the scale of its display.
fn place(source: &SourceRef) -> Result<Option<(PhysicalRect, f64)>, AppError> {
    let displays = br_platform::list_displays()?;
    Ok(match source {
        SourceRef::Display { id } => displays
            .iter()
            .find(|d| d.id.as_str() == id)
            .map(|d| (d.bounds, d.scale.get())),
        SourceRef::Window { id } => br_platform::list_windows()?
            .into_iter()
            .find(|w| w.id.to_string() == *id)
            .and_then(|w| {
                let display = displays.iter().find(|d| Some(&d.id) == w.display.as_ref())?;
                Some((w.bounds?, display.scale.get()))
            }),
        // Not told where it is.
        SourceRef::Asked { .. } => displays.first().map(|d| (d.bounds, d.scale.get())),
    })
}
