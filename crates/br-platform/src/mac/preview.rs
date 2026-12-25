//! Small still pictures of a display or a window.

use std::sync::mpsc::sync_channel;

use block2::RcBlock;
use br_core::{DisplayId, PhysicalSize, WindowId};
use objc2::runtime::AnyClass;
use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCStreamConfiguration};

use super::Desktop;
use super::shareable::{Handed, Source, describe, find_source, wait_for};
use crate::{PlatformError, Preview};

/// `size`, at most `max_width` wide.
fn fitted(size: PhysicalSize, max_width: u32) -> (u32, u32) {
    let width = size.width.clamp(1, max_width.max(1));
    let height = u64::from(size.height) * u64::from(width) / u64::from(size.width.max(1));
    (width, u32::try_from(height.max(1)).unwrap_or(1))
}

pub(crate) fn display(id: &DisplayId, max_width: u32) -> Result<Preview, PlatformError> {
    let (rect, _) = Desktop::now()?
        .display_geometry(id)
        .ok_or_else(|| PlatformError::DisplayNotFound(id.clone()))?;
    let (filter, _) = find_source(&Source::Display(Some(id.clone())))?;
    picture(&filter, fitted(rect.size(), max_width))
}

pub(crate) fn window(id: WindowId, max_width: u32) -> Result<Preview, PlatformError> {
    let (rect, _) = Desktop::now()?
        .window_geometry(id)
        .ok_or(PlatformError::WindowNotFound(id))?;
    let (filter, _) = find_source(&Source::Window(id))?;
    picture(&filter, fitted(rect.size(), max_width))
}

fn picture(filter: &SCContentFilter, (width, height): (u32, u32)) -> Result<Preview, PlatformError> {
    if AnyClass::get(c"SCScreenshotManager").is_none() {
        return Err(PlatformError::Unsupported("previews before macOS 14"));
    }
    // SAFETY: a new object with its defaults.
    let config = unsafe { SCStreamConfiguration::new() };
    // SAFETY: plain setter.
    unsafe { config.setWidth(width as usize) };
    // SAFETY: the same.
    unsafe { config.setHeight(height as usize) };
    // SAFETY: the same.
    unsafe { config.setScalesToFit(true) };
    // SAFETY: the same.
    unsafe { config.setShowsCursor(false) };
    let (sender, answer) = sync_channel(1);
    let done = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let image = std::ptr::NonNull::new(image)
            // SAFETY: an image that is valid during the call; kept for later.
            .map(|i| Handed(unsafe { CFRetained::retain(i) }));
        // SAFETY: null, or an object that is valid during the call.
        let error = unsafe { error.as_ref() };
        let _ = sender.try_send(image.ok_or_else(|| describe(error)));
    });
    // SAFETY: the class exists, checked above, and the block takes the
    // documented arguments.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(filter, &config, Some(&done));
    }
    pixels(&wait_for(&answer, "SCScreenshotManager")?.0, width, height)
}

/// Draws `image` in memory of our own, in a layout that we know.
fn pixels(image: &CGImage, width: u32, height: u32) -> Result<Preview, PlatformError> {
    let (w, h) = (width as usize, height as usize);
    // Black behind the round corners of the windows.
    let mut rgba = vec![0; w * h * 4];
    let space = CGColorSpace::new_device_rgb();
    // SAFETY: `rgba` holds `h` rows of `w` pixels of 4 bytes, and outlives
    // the context.
    let context = unsafe {
        CGBitmapContextCreate(
            rgba.as_mut_ptr().cast(),
            w,
            h,
            8,
            w * 4,
            space.as_deref(),
            CGImageAlphaInfo::PremultipliedLast.0,
        )
    }
    .ok_or(PlatformError::System {
        operation: "CGBitmapContextCreate",
        detail: format!("{width} x {height}"),
    })?;
    let whole = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(f64::from(width), f64::from(height)));
    CGContext::draw_image(Some(&context), whole, Some(image));
    drop(context);
    for alpha in rgba.iter_mut().skip(3).step_by(4) {
        *alpha = 255;
    }
    Ok(Preview { width, height, rgba })
}
