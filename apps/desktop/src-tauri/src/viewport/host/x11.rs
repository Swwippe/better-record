//! The child window on Linux: one of the X server, as the whole app is, in a
//! Wayland session too (see `crate::linux`).

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use br_core::ErrorCode;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tauri::WebviewWindow;
use x11rb::COPY_DEPTH_FROM_PARENT;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ColormapAlloc, ConfigureWindowAux, ConnectionExt, CreateWindowAux, EventMask, StackMode,
    Window, WindowClass,
};
use x11rb::xcb_ffi::XCBConnection;

use super::unix::Place;
use crate::error::AppError;
use crate::viewport::renderer::SurfaceHandle;

fn failed<E: std::fmt::Display>(operation: &'static str) -> impl FnOnce(E) -> AppError {
    move |e| AppError::new(ErrorCode::Os, format!("{operation}: {e}"))
}

pub(super) struct Child {
    connection: Arc<XCBConnection>,
    window: Window,
}

/// The window of the app, as the X server knows it.
fn id_of(window: &WebviewWindow) -> Result<Window, AppError> {
    let id = match window.window_handle().map_err(failed("the window"))?.as_raw() {
        RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    };
    id.ok_or_else(|| {
        AppError::new(
            ErrorCode::Unsupported,
            "the preview needs an X server; in a Wayland session, install XWayland",
        )
    })
}

impl Child {
    pub(super) fn when_uncovered(&self, uncovered: impl Fn() + Send + 'static) {
        if let Err(e) = watch(self.window, uncovered) {
            tracing::warn!("the preview may stay hidden after another window: {e}");
        }
    }

    pub(super) fn new(app: &WebviewWindow) -> Result<(Self, SurfaceHandle), AppError> {
        let parent = id_of(app)?;
        let (connection, screen) = XCBConnection::connect(None).map_err(failed("the X server"))?;
        let connection = Arc::new(connection);
        let root = connection
            .setup()
            .roots
            .get(screen)
            .ok_or_else(|| AppError::internal("the X server has no screen"))?;
        // Opaque, whatever the window of the app is.
        let (colors, window) = (
            connection.generate_id().map_err(failed("a color map"))?,
            connection.generate_id().map_err(failed("the preview's window"))?,
        );
        connection
            .create_colormap(ColormapAlloc::NONE, colors, root.root, root.root_visual)
            .map_err(failed("a color map"))?;
        // Without events: they go to the window of the app.
        let options = CreateWindowAux::new()
            .background_pixel(root.black_pixel)
            .border_pixel(0)
            .colormap(colors);
        let depth = if root.root_depth == 0 {
            COPY_DEPTH_FROM_PARENT
        } else {
            root.root_depth
        };
        connection
            .create_window(
                depth,
                window,
                parent,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_OUTPUT,
                root.root_visual,
                &options,
            )
            .map_err(failed("the preview's window"))?
            .check()
            .map_err(failed("the preview's window"))?;
        let raw = NonNull::new(connection.get_raw_xcb_connection().cast::<c_void>())
            .ok_or_else(|| AppError::internal("the X server has no connection"))?;
        // SAFETY: the window and the connection belong to the child, which is
        // kept longer than the renderer.
        let surface = unsafe { SurfaceHandle::new(raw, i32::try_from(screen).unwrap_or(0), window) }
            .ok_or_else(|| AppError::internal("the preview has no window"))?;
        Ok((Self { connection, window }, surface))
    }

    pub(super) fn place(&self, place: &Place) -> Result<(), AppError> {
        let operation = "moving the preview";
        if place.visible {
            let place = ConfigureWindowAux::new()
                .x(place.x)
                .y(place.y)
                .width(place.width)
                .height(place.height)
                .stack_mode(StackMode::ABOVE);
            self.connection
                .configure_window(self.window, &place)
                .map_err(failed(operation))?;
            self.connection.map_window(self.window).map_err(failed(operation))?;
        } else {
            self.connection.unmap_window(self.window).map_err(failed(operation))?;
        }
        self.connection.flush().map_err(failed(operation))
    }
}

/// Calls `uncovered` each time that a part of `window` has to be drawn again.
/// Only happens on desktops without a compositor.
fn watch(window: Window, uncovered: impl Fn() + Send + 'static) -> Result<(), AppError> {
    let operation = "watching the preview";
    // Apart: the other connection belongs to the renderer.
    let (connection, _) = x11rb::connect(None).map_err(failed(operation))?;
    let events = ChangeWindowAttributesAux::new().event_mask(EventMask::EXPOSURE | EventMask::STRUCTURE_NOTIFY);
    connection
        .change_window_attributes(window, &events)
        .map_err(failed(operation))?
        .check()
        .map_err(failed(operation))?;
    std::thread::Builder::new()
        .name("preview-exposed".into())
        .spawn(move || {
            loop {
                match connection.wait_for_event() {
                    // The last of a group.
                    Ok(Event::Expose(e)) if e.count == 0 => uncovered(),
                    Ok(Event::DestroyNotify(_)) | Err(_) => break,
                    Ok(_) => {}
                }
            }
        })
        .map_err(failed(operation))?;
    Ok(())
}

impl Drop for Child {
    fn drop(&mut self) {
        // Already gone with the window of the app, most of the time.
        if let Ok(done) = self.connection.destroy_window(self.window) {
            done.ignore_error();
        }
        let _ = self.connection.flush();
    }
}
