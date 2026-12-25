//! What the pointer looks like now.
//!
//! macOS gives a picture, without a name: it is drawn and compared with the
//! standard ones.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use br_core::ScaleFactor;
use br_project::tracks::CursorKind;
use objc2::rc::Retained;
use objc2::{ClassType, msg_send};
use objc2_app_kit::NSCursor;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};

use crate::cursors::{CursorImage, straight};

/// The handle of a pointer that cannot be read: it is recorded as an arrow.
pub(super) const UNKNOWN: usize = 1;
/// The accessibility settings can make the pointer very large.
const LARGEST: f64 = 1024.0;

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    safe fn NSApplicationLoad() -> bool;
}

/// Connects a program without windows to the desktop, which knows the
/// pointers. Does nothing in an application.
pub(crate) fn connect() {
    if !NSApplicationLoad() {
        tracing::warn!("no connection to the desktop: the shape of the pointer is not recorded");
    }
}

#[derive(Default)]
pub(super) struct Cursors {
    /// The standard pointers at this scale, by their handle.
    standard: HashMap<usize, CursorKind>,
    scale: Option<ScaleFactor>,
    seen: HashSet<usize>,
}

impl Cursors {
    /// The handle of the pointer shown now, with its picture the first time.
    pub(super) fn current(&mut self, scale: ScaleFactor) -> Option<(usize, Option<(CursorKind, CursorImage)>)> {
        if self.scale != Some(scale) {
            self.scale = Some(scale);
            self.standard = standard(scale);
        }
        #[expect(deprecated, reason = "nothing else gives the pointer of other applications")]
        let cursor = NSCursor::currentSystemCursor()?;
        let image = draw(&cursor, scale)?;
        let handle = identify(&image);
        let new = self.seen.insert(handle).then(|| {
            let kind = self.standard.get(&handle).copied().unwrap_or(CursorKind::Custom);
            (kind, image)
        });
        Some((handle, new))
    }
}

/// The standard pointers that the system has: it gives none to a program that
/// is not connected to the desktop.
macro_rules! system_cursors {
    ($($name:ident => $kind:ident),* $(,)?) => {
        [$({
            // SAFETY: a method of the class, without arguments, that gives a
            // pointer or nothing.
            let cursor: Option<Retained<NSCursor>> = unsafe { msg_send![NSCursor::class(), $name] };
            (cursor, CursorKind::$kind)
        }),*]
    };
}

fn standard(scale: ScaleFactor) -> HashMap<usize, CursorKind> {
    system_cursors![
        arrowCursor => Arrow,
        IBeamCursor => Text,
        pointingHandCursor => Pointer,
        crosshairCursor => Crosshair,
        openHandCursor => Move,
        closedHandCursor => Move,
        operationNotAllowedCursor => NotAllowed,
        resizeLeftCursor => ResizeEw,
        resizeRightCursor => ResizeEw,
        resizeLeftRightCursor => ResizeEw,
        resizeUpCursor => ResizeNs,
        resizeDownCursor => ResizeNs,
        resizeUpDownCursor => ResizeNs,
    ]
    .into_iter()
    .filter_map(|(cursor, kind)| Some((identify(&draw(cursor.as_deref()?, scale)?), kind)))
    .collect()
}

/// Never 0, which means hidden, nor [`UNKNOWN`].
fn identify(image: &CursorImage) -> usize {
    let mut hasher = DefaultHasher::new();
    (image.width, image.height, image.hotspot, &image.rgba).hash(&mut hasher);
    #[expect(clippy::cast_possible_truncation, reason = "a hash")]
    let hash = hasher.finish() as usize;
    hash | 2
}

fn draw(cursor: &NSCursor, scale: ScaleFactor) -> Option<CursorImage> {
    let picture = cursor.image();
    let points = picture.size();
    let (width, height) = (points.width * scale.get(), points.height * scale.get());
    if !(1.0..=LARGEST).contains(&width) || !(1.0..=LARGEST).contains(&height) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "between 1 and LARGEST"
    )]
    let (columns, rows) = (width.round() as u32, height.round() as u32);
    let whole = CGRect::new(CGPoint::ZERO, CGSize::new(columns.into(), rows.into()));
    let mut asked = whole;
    // SAFETY: a valid rectangle, no context and no hint.
    let drawn = unsafe { picture.CGImageForProposedRect_context_hints(&raw mut asked, None, None) }?;
    let stride = columns as usize * 4;
    let mut rgba = vec![0u8; stride * rows as usize];
    let colours = CGColorSpace::new_device_rgb()?;
    // SAFETY: the memory is large enough, and outlives the context.
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            columns as usize,
            rows as usize,
            8,
            stride,
            Some(&colours),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }?;
    CGContext::draw_image(Some(&context), whole, Some(&drawn));
    CGContext::flush(Some(&context));
    drop(context);
    for pixel in rgba.as_chunks_mut::<4>().0 {
        *pixel = straight(*pixel);
    }
    let hot = cursor.hotSpot();
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "inside the picture"
    )]
    let at = |v: f64, end: u32| ((v * scale.get()).round().max(0.0) as u32).min(end - 1);
    Some(CursorImage {
        width: columns,
        height: rows,
        hotspot: [at(hot.x, columns), at(hot.y, rows)],
        rgba,
    })
}
