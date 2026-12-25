//! Linux and macOS side of the preview: the child window follows the app's
//! window when it says that its size or its scale changed.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tauri::{AppHandle, WebviewWindow};

use super::child::Child;
use crate::dto::ViewportLayout;
use crate::error::AppError;
use crate::viewport::renderer::{Renderer, Shared, Target};

const RENDERER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

/// Where the child goes in the client area of the window, in physical pixels
/// from its top left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Place {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: u32,
    pub(super) height: u32,
    /// Physical pixels in a pixel of the page.
    pub(super) scale: f64,
    pub(super) visible: bool,
}

impl Place {
    fn new(layout: &ViewportLayout, client: (u32, u32), scale: f64) -> Self {
        // Each edge rounded on its own, as the browser snaps layout boxes.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "insets are validated to at most 16384 CSS px"
        )]
        let px = |css: f64| (css * scale).round() as i32;
        let (x, y) = (px(layout.left), px(layout.top));
        let size = |whole: u32, end: i32, start: i32| (whole.cast_signed() - end - start).max(0).unsigned_abs();
        let width = size(client.0, px(layout.right), x);
        let height = size(client.1, px(layout.bottom), y);
        Self {
            x,
            y,
            width,
            height,
            scale,
            visible: layout.visible && width > 0 && height > 0,
        }
    }
}

struct Host {
    // Drop order: the renderer draws in the child.
    renderer: Option<Renderer>,
    child: Child,
    window: WebviewWindow,
    layout: Option<ViewportLayout>,
}

/// Thread-safe handle kept in Tauri's state.
pub struct Viewport {
    shared: Arc<Shared>,
    host: Arc<Mutex<Host>>,
}

impl std::fmt::Debug for Viewport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Viewport").finish_non_exhaustive()
    }
}

fn lock(host: &Mutex<Host>) -> MutexGuard<'_, Host> {
    host.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Host {
    fn relayout(&self) -> Result<(), AppError> {
        let (Some(layout), Some(renderer)) = (&self.layout, &self.renderer) else {
            return Ok(());
        };
        let client = self.window.inner_size()?;
        let place = Place::new(layout, (client.width, client.height), self.window.scale_factor()?);
        self.child.place(&place)?;
        renderer.shared().request(Target {
            width: place.width,
            height: place.height,
            scale: place.scale,
            visible: place.visible,
            monitor: 0,
        });
        Ok(())
    }
}

impl Viewport {
    /// Creates the child window and its render thread. Main thread only.
    pub fn attach(app: &AppHandle, window: &WebviewWindow) -> Result<Self, AppError> {
        let (child, surface) = Child::new(window)?;
        let renderer = Renderer::spawn(surface, app.clone())?;
        #[cfg(target_os = "linux")]
        child.when_uncovered({
            let shared = Arc::clone(renderer.shared());
            move || shared.redraw()
        });
        Ok(Self {
            shared: Arc::clone(renderer.shared()),
            host: Arc::new(Mutex::new(Host {
                renderer: Some(renderer),
                child,
                window: window.clone(),
                layout: None,
            })),
        })
    }

    pub fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    pub fn set_layout(&self, app: &AppHandle, layout: ViewportLayout) -> Result<(), AppError> {
        let layout = layout.validate()?;
        let host = Arc::clone(&self.host);
        app.run_on_main_thread(move || {
            let mut host = lock(&host);
            host.layout = Some(layout);
            if let Err(e) = host.relayout() {
                tracing::warn!("placing the preview: {e}");
            }
        })?;
        Ok(())
    }

    /// The window has another size or scale. Main thread only.
    pub fn follow(&self) {
        if let Err(e) = lock(&self.host).relayout() {
            tracing::warn!("placing the preview: {e}");
        }
    }

    /// Stops drawing, before the window goes away. Main thread only.
    pub fn shutdown(&self) {
        let renderer = lock(&self.host).renderer.take();
        if let Some(renderer) = renderer {
            renderer.shutdown(RENDERER_SHUTDOWN_TIMEOUT, || {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_child_follows_the_edges_of_the_window() {
        let layout = ViewportLayout {
            left: 20.0,
            top: 50.5,
            right: 300.0,
            bottom: 200.0,
            visible: true,
        };
        let place = Place::new(&layout, (1360, 860), 1.0);
        assert_eq!((place.x, place.y, place.width, place.height), (20, 51, 1040, 609));
        let place = Place::new(&layout, (2720, 1720), 2.0);
        assert_eq!((place.x, place.y, place.width, place.height), (40, 101, 2080, 1219));
        // Too small for it: nothing to draw.
        assert!(!Place::new(&layout, (310, 860), 1.0).visible);
    }
}
