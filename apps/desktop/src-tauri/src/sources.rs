//! Capture targets, as the source picker shows them.

use br_capture::CaptureTarget;
use br_core::{DisplayId, ErrorCode, WindowId};
use tauri::AppHandle;
#[cfg(windows)]
use tauri::{Manager, WebviewWindow};
#[cfg(windows)]
use windows::Win32::Graphics::Dwm::DwmFlush;

use crate::dto::{DisplaySource, MicrophoneSource, SourceRef, Sources, WebcamSource, WindowSource};
use crate::error::AppError;
use crate::thumbnail;

/// Displays (primary first) and capturable windows. Minimized windows are
/// left out: they have nothing to capture until restored. The app's own
/// windows are never listed (`br_platform::list_windows`).
pub fn list() -> Result<Sources, AppError> {
    #[cfg(target_os = "linux")]
    if br_capture::portal::is_needed() {
        return Ok(Sources {
            displays: Vec::new(),
            windows: Vec::new(),
            asked: true,
        });
    }
    let displays = br_platform::list_displays()?
        .into_iter()
        .map(|d| DisplaySource {
            id: d.id.as_str().to_owned(),
            name: d.name,
            width: d.bounds.width,
            height: d.bounds.height,
            scale_percent: whole(d.scale.get() * 100.0),
            refresh_hz: d.refresh_hz.map(whole),
            primary: d.is_primary,
        })
        .collect();
    let windows = br_platform::list_windows()?
        .into_iter()
        .filter_map(|w| {
            let bounds = w.bounds.filter(|_| !w.is_minimized)?;
            Some(WindowSource {
                id: w.id.to_string(),
                title: w.title,
                app: w.executable,
                width: bounds.width,
                height: bounds.height,
            })
        })
        .collect();
    Ok(Sources {
        displays,
        windows,
        asked: false,
    })
}

/// Rounded to the nearest whole number, within `u32`.
fn whole(v: f64) -> u32 {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to u32 first"
    )]
    let n = v.round().clamp(0.0, f64::from(u32::MAX)) as u32;
    n
}

/// What to record. For [`SourceRef::Asked`], shows the dialog of the desktop
/// and waits: `None` when the user closed it.
pub fn choose(source: &SourceRef) -> Result<Option<CaptureTarget>, AppError> {
    #[cfg(target_os = "linux")]
    if let SourceRef::Asked { window } = source {
        use br_capture::portal::{What, pick};
        return match pick(if *window { What::Window } else { What::Display }) {
            Ok(picked) => Ok(Some(CaptureTarget::Picked(picked))),
            Err(br_capture::CaptureError::Cancelled) => Ok(None),
            Err(e) => Err(AppError::new(e.code(), e.to_string())),
        };
    }
    target(source).map(Some)
}

fn target(source: &SourceRef) -> Result<CaptureTarget, AppError> {
    match source {
        SourceRef::Display { id } => Ok(CaptureTarget::Display(DisplayId::new(id.as_str()))),
        SourceRef::Window { id } => {
            let raw = id
                .strip_prefix("0x")
                .and_then(|hex| u64::from_str_radix(hex, 16).ok())
                .ok_or_else(|| AppError::new(ErrorCode::SourceNotFound, format!("invalid window id {id:?}")))?;
            Ok(CaptureTarget::Window(WindowId::from_raw(raw)))
        }
        SourceRef::Asked { .. } => Err(AppError::new(ErrorCode::Unsupported, "this desktop does not ask")),
    }
}

/// The widest picture the page may ask for.
const PREVIEW_WIDTH: u32 = 1920;

/// What `source` shows now, as a `data:` URL.
pub fn preview(source: &SourceRef, width: u32) -> Result<String, AppError> {
    let width = width.clamp(1, PREVIEW_WIDTH);
    let picture = match target(source)? {
        CaptureTarget::Display(id) => br_platform::display_preview(&id, width)?,
        CaptureTarget::Window(id) => br_platform::window_preview(id, width)?,
        #[cfg(target_os = "linux")]
        CaptureTarget::Picked(_) => return Err(AppError::internal("the desktop shows this source itself")),
    };
    let png = thumbnail::encode_png(&picture.rgba, picture.width, picture.height)?;
    Ok(format!("data:image/png;base64,{}", thumbnail::base64(&png)))
}

/// While it exists, the app's window is on the screen but not in pictures of it.
#[cfg(windows)]
#[derive(Debug)]
pub struct OutOfPictures(WebviewWindow);

#[cfg(windows)]
impl OutOfPictures {
    pub fn new(app: &AppHandle) -> Option<Self> {
        let window = app.get_webview_window("main")?;
        window.set_content_protected(true).ok()?;
        let hidden = Self(window);
        // Asks the main thread, so the change above is done when it answers.
        let _ = hidden.0.is_visible();
        // Shown by the desktop from its next images on.
        for _ in 0..2 {
            // SAFETY: no argument.
            let _ = unsafe { DwmFlush() };
        }
        Some(hidden)
    }
}

/// macOS leaves the app out by itself; Linux cannot.
#[cfg(not(windows))]
#[derive(Debug)]
pub struct OutOfPictures;

#[cfg(not(windows))]
impl OutOfPictures {
    pub fn new(_app: &AppHandle) -> Option<Self> {
        None
    }
}

#[cfg(windows)]
impl Drop for OutOfPictures {
    fn drop(&mut self) {
        if let Err(e) = self.0.set_content_protected(false) {
            tracing::warn!("the window stays out of screenshots: {e}");
        }
    }
}

pub fn microphones() -> Result<Vec<MicrophoneSource>, AppError> {
    Ok(br_audio::microphones()?
        .into_iter()
        .map(|m| MicrophoneSource {
            id: m.id,
            name: m.name,
            default: m.default,
        })
        .collect())
}

/// The webcams plugged in; this does not turn them on.
pub fn webcams() -> Result<Vec<WebcamSource>, AppError> {
    Ok(br_engine::webcam::webcams()?
        .into_iter()
        .map(|w| WebcamSource { id: w.id, name: w.name })
        .collect())
}
