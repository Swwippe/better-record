//! The controls of a recording: a small window of its own over everything,
//! with the time, pause and stop. It is left out of what is recorded, and so
//! are the clicks on it (`br-input`).

use br_core::PhysicalRect;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::dto::{ControlLabels, SourceRef};
use crate::error::AppError;

/// Label of the window; the page draws the pill when it is asked for
/// `index.html#pill`.
pub const LABEL: &str = "pill";
const WIDTH: f64 = 236.0;
const HEIGHT: f64 = 68.0;
/// Above the taskbar.
const MARGIN: f64 = 64.0;

/// Shows it at the bottom of the display being recorded. A recording goes on
/// without it: the main window has the same controls.
///
/// Linux cannot leave a window out of the picture of a display: there, it goes
/// to another display, or in the panel of the desktop.
pub fn show(app: &AppHandle, source: &SourceRef, labels: &ControlLabels) {
    #[cfg(not(target_os = "linux"))]
    let _ = labels;
    #[cfg(target_os = "linux")]
    let source = &match away_from(source) {
        Ok(Some(elsewhere)) => elsewhere,
        Ok(None) => return crate::tray::show(app, labels),
        Err(e) => {
            tracing::warn!("the controls are not shown: {e:?}");
            return;
        }
    };
    if let Err(e) = open(app, source) {
        tracing::warn!("the controls cannot be shown: {e:?}");
        crate::show_main_window(app);
    }
}

/// Where the controls are not in the picture. A window is recorded without
/// what is over it.
#[cfg(target_os = "linux")]
fn away_from(source: &SourceRef) -> Result<Option<SourceRef>, AppError> {
    let id = match source {
        SourceRef::Display { id } => id,
        SourceRef::Window { .. } | SourceRef::Asked { window: true } => return Ok(Some(source.clone())),
        // Which one it is, is not told.
        SourceRef::Asked { window: false } => return Ok(None),
    };
    let other = br_platform::list_displays()?.into_iter().find(|d| d.id.as_str() != id);
    Ok(other.map(|d| SourceRef::Display {
        id: d.id.as_str().to_owned(),
    }))
}

pub fn hide(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    crate::tray::hide(app);
    if let Some(window) = app.get_webview_window(LABEL)
        && let Err(e) = window.destroy()
    {
        tracing::warn!("closing the controls: {e}");
    }
}

fn open(app: &AppHandle, source: &SourceRef) -> Result<WebviewWindow, AppError> {
    let failed = |e: tauri::Error| AppError::internal(e.to_string());
    hide(app);
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html#pill".into()))
        .additional_browser_args(&crate::webview::arguments(app.state::<crate::webview::Gpu>().0))
        .title("Better Record")
        .inner_size(WIDTH, HEIGHT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        // The app being recorded keeps the keyboard.
        .focused(false)
        .focusable(false)
        .content_protected(true)
        .visible(false)
        .build()
        .map_err(failed)?;
    if let Some((area, scale)) = display_of(source)? {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a few hundred pixels"
        )]
        let px = |v: f64| (v * scale).round() as u32;
        let (width, height) = (px(WIDTH), px(HEIGHT));
        window
            .set_position(PhysicalPosition::new(
                area.x + (area.width.cast_signed() - width.cast_signed()) / 2,
                area.y + area.height.cast_signed() - height.cast_signed() - px(MARGIN).cast_signed(),
            ))
            .map_err(failed)?;
        window.set_size(PhysicalSize::new(width, height)).map_err(failed)?;
    }
    window.show().map_err(failed)?;
    Ok(window)
}

/// The display `source` is on, and its scale.
fn display_of(source: &SourceRef) -> Result<Option<(PhysicalRect, f64)>, AppError> {
    let displays = br_platform::list_displays()?;
    let display = match source {
        SourceRef::Display { id } => displays.iter().find(|d| d.id.as_str() == id),
        SourceRef::Window { id } => br_platform::list_windows()?
            .into_iter()
            .find(|w| w.id.to_string() == *id)
            .and_then(|w| displays.iter().find(|d| Some(&d.id) == w.display.as_ref())),
        SourceRef::Asked { .. } => None,
    };
    Ok(display.or_else(|| displays.first()).map(|d| (d.bounds, d.scale.get())))
}
