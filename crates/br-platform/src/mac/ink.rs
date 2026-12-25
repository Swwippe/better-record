//! The lines are in a transparent panel over the display. Clicks go through
//! it, and the recording leaves out the windows of this application.
//!
//! `AppKit` belongs to the main thread: the lines are put in [`Shared`], and the
//! main thread takes them when it can.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use br_core::{PhysicalPoint, PhysicalRect};
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSPanel, NSScreenSaverWindowLevel, NSView, NSWindowAnimationBehavior,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_foundation::{CFRetained, CGRect};
use objc2_core_graphics::{CGColor, CGMutablePath, CGPath};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use objc2_quartz_core::{CAShapeLayer, kCALineCapRound, kCALineJoinRound};

use super::Desktop;
use crate::PlatformError;
use crate::ink::{Canvas, InkStyle};

type Point = (i32, i32);

struct Shown {
    panel: Retained<NSPanel>,
    layer: Retained<CAShapeLayer>,
    path: CFRetained<CGMutablePath>,
    last: Option<Point>,
}

struct Shared {
    /// Not on the panel yet.
    lines: Vec<(Point, Point)>,
    opacity: f64,
    closed: bool,
    /// Whether the main thread was already asked to come.
    asked: bool,
    shown: Option<MainThreadBound<Shown>>,
}

/// The panel over one display.
pub(crate) struct Board {
    shared: Arc<Mutex<Shared>>,
    place: Place,
    fading: bool,
}

#[derive(Clone, Copy)]
struct Place {
    /// In the pixels of the pointer's log.
    area: PhysicalRect,
    /// In points, from the bottom left of the main display, as `AppKit` counts.
    frame: NSRect,
    /// Pixels per point.
    scale: f64,
    style: InkStyle,
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Canvas for Board {
    fn over(x: i32, y: i32, style: InkStyle) -> Result<Self, PlatformError> {
        let (area, points, main_height) = Desktop::now()?
            .screen_at(PhysicalPoint::new(x, y))
            .ok_or(PlatformError::Unsupported("the pointer is on no display"))?;
        Ok(Self {
            shared: Arc::new(Mutex::new(Shared {
                lines: Vec::new(),
                opacity: 1.0,
                closed: false,
                asked: false,
                shown: None,
            })),
            place: Place {
                area,
                frame: turned_over(points, main_height),
                scale: f64::from(area.width) / points.size.width.max(1.0),
                style,
            },
            fading: false,
        })
    }

    fn holds(&self, x: i32, y: i32) -> bool {
        crate::ink::inside(&self.place.area, x, y)
    }

    fn is_fading(&self) -> bool {
        self.fading
    }

    fn line(&mut self, from: Point, to: Point) {
        lock(&self.shared).lines.push((from, to));
    }

    fn show(&mut self, opacity: f64) -> Result<(), PlatformError> {
        self.fading = opacity < 1.0;
        let mut shared = lock(&self.shared);
        #[expect(clippy::float_cmp, reason = "unchanged")]
        let same = shared.opacity == opacity;
        shared.opacity = opacity;
        if !(same && shared.lines.is_empty()) {
            ask(&self.shared, &mut shared, self.place);
        }
        Ok(())
    }
}

impl Drop for Board {
    fn drop(&mut self) {
        let mut shared = lock(&self.shared);
        shared.closed = true;
        ask(&self.shared, &mut shared, self.place);
    }
}

/// Has the main thread put on the screen what `shared` says.
fn ask(whole: &Arc<Mutex<Shared>>, shared: &mut Shared, place: Place) {
    if !std::mem::replace(&mut shared.asked, true) {
        let whole = Arc::clone(whole);
        DispatchQueue::main().exec_async(move || {
            if let Some(main) = MainThreadMarker::new() {
                update(&whole, place, main);
            }
        });
    }
}

fn update(shared: &Mutex<Shared>, place: Place, main: MainThreadMarker) {
    let mut shared = lock(shared);
    shared.asked = false;
    if shared.closed {
        if let Some(shown) = shared.shown.take() {
            shown.into_inner(main).panel.close();
        }
        return;
    }
    let lines = std::mem::take(&mut shared.lines);
    let opacity = shared.opacity;
    let shown = shared
        .shown
        .get_or_insert_with(|| MainThreadBound::new(Shown::new(place, main), main))
        .get_mut(main);
    for (from, to) in lines {
        shown.line(from, to, place);
    }
    shown.layer.setPath(CGPath::new_copy(Some(&shown.path)).as_deref());
    shown.panel.setAlphaValue(opacity);
}

impl Shown {
    fn new(place: Place, main: MainThreadMarker) -> Self {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(main),
            place.frame,
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            false,
        );
        // SAFETY: `Retained` releases it.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setIgnoresMouseEvents(true);
        panel.setOpaque(false);
        panel.setHasShadow(false);
        panel.setHidesOnDeactivate(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setLevel(NSScreenSaverWindowLevel);
        panel.setAnimationBehavior(NSWindowAnimationBehavior::None);
        panel.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary
                | NSWindowCollectionBehavior::Stationary
                | NSWindowCollectionBehavior::IgnoresCycle,
        );
        let layer = CAShapeLayer::new();
        let [r, g, b] = place.style.color.map(|c| f64::from(c) / 255.0);
        layer.setStrokeColor(Some(&CGColor::new_srgb(r, g, b, 1.0)));
        layer.setFillColor(None);
        // The width is in points already.
        layer.setLineWidth(place.style.width);
        // SAFETY: constants of the system.
        let (cap, join) = unsafe { (kCALineCapRound, kCALineJoinRound) };
        layer.setLineCap(cap);
        layer.setLineJoin(join);
        layer.setContentsScale(place.scale);
        let view = NSView::initWithFrame(
            NSView::alloc(main),
            NSRect::new(NSPoint::new(0.0, 0.0), place.frame.size),
        );
        // In this order, the view leaves the layer to us.
        view.setLayer(Some(&layer));
        view.setWantsLayer(true);
        panel.setContentView(Some(&view));
        panel.orderFrontRegardless();
        Self {
            panel,
            layer,
            path: CGMutablePath::new(),
            last: None,
        }
    }

    fn line(&mut self, from: Point, to: Point, place: Place) {
        let at = |p: Point| {
            let across = (f64::from(p.0 - place.area.x) + 0.5) / place.scale;
            let down = (f64::from(p.1 - place.area.y) + 0.5) / place.scale;
            NSPoint::new(across, place.frame.size.height - down)
        };
        if self.last != Some(from) {
            let p = at(from);
            // SAFETY: a path of ours, and no transform.
            unsafe { CGMutablePath::move_to_point(Some(&self.path), std::ptr::null(), p.x, p.y) };
        }
        let p = at(to);
        // SAFETY: as above.
        unsafe { CGMutablePath::add_line_to_point(Some(&self.path), std::ptr::null(), p.x, p.y) };
        self.last = Some(to);
    }
}

/// From the top left of the main display, down, to its bottom left, up.
fn turned_over(points: CGRect, main_height: f64) -> NSRect {
    NSRect::new(
        NSPoint::new(points.origin.x, main_height - points.origin.y - points.size.height),
        NSSize::new(points.size.width, points.size.height),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_are_placed_from_the_bottom() {
        let rect = |x, y, w, h| CGRect::new(NSPoint::new(x, y), NSSize::new(w, h));
        assert_eq!(turned_over(rect(0.0, 0.0, 1440.0, 900.0), 900.0).origin.y, 0.0);
        // Another one, higher, whose top is 180 points above.
        let other = turned_over(rect(1440.0, -180.0, 1920.0, 1080.0), 900.0);
        assert_eq!((other.origin.x, other.origin.y), (1440.0, 0.0));
    }
}
