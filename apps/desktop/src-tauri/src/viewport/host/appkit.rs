//! The child view on macOS: above the web page, with a Metal layer that the
//! render thread draws into.

use std::ffi::c_void;
use std::ptr::NonNull;

use dispatch2::MainThreadBound;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSView, NSWindowOrderingMode};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CAMetalLayer, kCAGravityTopLeft};
use tauri::WebviewWindow;

use super::unix::Place;
use crate::error::AppError;
use crate::viewport::renderer::SurfaceHandle;

struct Views {
    parent: Retained<NSView>,
    view: Retained<NSView>,
    layer: Retained<CAMetalLayer>,
}

pub(super) struct Child(MainThreadBound<Views>);

fn main_thread() -> Result<MainThreadMarker, AppError> {
    MainThreadMarker::new().ok_or_else(|| AppError::internal("the preview is placed from the main thread only"))
}

impl Child {
    pub(super) fn new(window: &WebviewWindow) -> Result<(Self, SurfaceHandle), AppError> {
        let main = main_thread()?;
        let parent = NonNull::new(window.ns_view()?.cast::<NSView>())
            .ok_or_else(|| AppError::internal("the window has no view"))?;
        // SAFETY: the content view of a live window.
        let parent =
            unsafe { Retained::retain(parent.as_ptr()) }.ok_or_else(|| AppError::internal("the window has no view"))?;
        let layer = CAMetalLayer::new();
        // The picture does not stretch until the next one comes.
        // SAFETY: a constant of the system.
        layer.setContentsGravity(unsafe { kCAGravityTopLeft });
        let view = NSView::initWithFrame(
            NSView::alloc(main),
            NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1.0, 1.0)),
        );
        // In this order, the view leaves the layer to us.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        view.setHidden(true);
        parent.addSubview_positioned_relativeTo(&view, NSWindowOrderingMode::Above, None);
        let raw = NonNull::from(&*layer).cast::<c_void>();
        // SAFETY: the child keeps the layer, longer than the renderer.
        let surface = unsafe { SurfaceHandle::new(raw) };
        Ok((Self(MainThreadBound::new(Views { parent, view, layer }, main)), surface))
    }

    pub(super) fn place(&self, place: &Place) -> Result<(), AppError> {
        let views = self.0.get(main_thread()?);
        views.view.setHidden(!place.visible);
        if place.visible {
            let points = |px: u32| f64::from(px) / place.scale;
            let (width, height) = (points(place.width), points(place.height));
            let top = f64::from(place.y) / place.scale;
            let y = if views.parent.isFlipped() {
                top
            } else {
                views.parent.bounds().size.height - top - height
            };
            views.layer.setContentsScale(place.scale);
            views.view.setFrame(NSRect::new(
                NSPoint::new(f64::from(place.x) / place.scale, y),
                NSSize::new(width, height),
            ));
        }
        Ok(())
    }
}
