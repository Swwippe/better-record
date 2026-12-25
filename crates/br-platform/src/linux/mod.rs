//! Linux implementation, over X11. A Wayland session only gives this app the
//! windows that go through its X server (XWayland).

pub(crate) mod awake;
mod desktop;
mod grab;

pub use desktop::{Desktop, Redirected, WindowPlace};
pub use grab::{Grabber, Picture};

use br_core::{DisplayId, PhysicalRect, ScaleFactor, WindowId};

use crate::{DisplayInfo, PlatformError, Preview, WindowInfo};

/// Whether one of these libraries can be loaded.
pub fn has_library(names: &[&std::ffi::CStr]) -> bool {
    names.iter().any(|name| {
        // SAFETY: a valid name; the library stays loaded, for whoever needs it.
        !unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY) }.is_null()
    })
}

/// Any error of the X11 library, with what was being done.
fn failed<E: std::fmt::Display>(operation: &'static str) -> impl FnOnce(E) -> PlatformError {
    move |e| PlatformError::System {
        operation,
        detail: e.to_string(),
    }
}

pub(crate) fn displays() -> Result<Vec<DisplayInfo>, PlatformError> {
    Desktop::open()?.displays()
}

pub(crate) fn windows() -> Result<Vec<WindowInfo>, PlatformError> {
    Desktop::open()?.windows()
}

pub(crate) fn display_geometry(id: &DisplayId) -> Option<(PhysicalRect, ScaleFactor)> {
    Desktop::open().ok()?.display_geometry(id)
}

pub(crate) fn window_geometry(id: WindowId) -> Option<(PhysicalRect, ScaleFactor)> {
    Desktop::open().ok()?.window_geometry(id)
}

pub(crate) fn display_preview(id: &DisplayId, max_width: u32) -> Result<Preview, PlatformError> {
    let desktop = Desktop::open()?;
    let (rect, _) = desktop
        .display_geometry(id)
        .ok_or_else(|| PlatformError::DisplayNotFound(id.clone()))?;
    let mut grabber = Grabber::new(&desktop)?;
    let picture = grabber.grab(&desktop, desktop.root(), rect)?;
    Ok(picture.preview(max_width))
}

pub(crate) fn window_preview(id: WindowId, max_width: u32) -> Result<Preview, PlatformError> {
    let desktop = Desktop::open()?;
    let place = desktop.window_place(id).ok_or(PlatformError::WindowNotFound(id))?;
    let redirected = desktop.redirect(place.frame)?;
    let mut grabber = Grabber::new(&desktop)?;
    let picture = grabber.grab(&desktop, redirected.pixmap(), place.picture)?;
    Ok(picture.preview(max_width))
}
