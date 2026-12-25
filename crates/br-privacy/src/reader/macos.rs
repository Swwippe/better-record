//! The Vision framework, part of macOS.

use objc2::rc::{Retained, autoreleasepool};
use objc2::{AnyThread, msg_send};
use objc2_core_foundation::{CFData, CFRetained, CGRect};
use objc2_core_graphics::{
    CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider, CGImage, CGImageAlphaInfo,
};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSRange};
use objc2_vision::{
    VNImageRequestHandler, VNRecognizeTextRequest, VNRecognizedText, VNRectangleObservation, VNRequest,
    VNRequestTextRecognitionLevel,
};

use crate::{Area, Line, PrivacyError, Word};

#[derive(Debug)]
pub(super) struct Engine;

impl Engine {
    #[expect(clippy::unnecessary_wraps, reason = "the other systems can fail")]
    pub(super) fn new() -> Result<Self, PrivacyError> {
        Ok(Self)
    }

    #[expect(clippy::unused_self, reason = "the other systems keep something")]
    pub(super) fn read(&self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<Line>, PrivacyError> {
        // The thread has no pool of its own.
        autoreleasepool(|_| {
            let image = picture(rgba, width as usize, height as usize)
                .ok_or_else(|| PrivacyError::Os("the picture could not be made".into()))?;
            let request = VNRecognizeTextRequest::new();
            request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
            // It would change addresses and passwords into words.
            request.setUsesLanguageCorrection(false);
            // SAFETY: a picture, and no options.
            let handler = unsafe {
                VNImageRequestHandler::initWithCGImage_options(
                    VNImageRequestHandler::alloc(),
                    &image,
                    &NSDictionary::new(),
                )
            };
            let asked: Retained<VNRequest> = Retained::into_super(Retained::into_super(request.clone()));
            handler
                .performRequests_error(&NSArray::from_retained_slice(&[asked]))
                .map_err(|e| PrivacyError::Os(e.localizedDescription().to_string()))?;
            let found = request.results().map(|r| r.to_vec()).unwrap_or_default();
            Ok(found
                .iter()
                .filter_map(|line| line.topCandidates(1).firstObject())
                .map(|text| words(&text))
                .filter(|line| !line.is_empty())
                .collect())
        })
    }
}

fn picture(rgba: &[u8], width: usize, height: usize) -> Option<CFRetained<CGImage>> {
    let data = CFData::from_bytes(rgba);
    let provider = CGDataProvider::with_cf_data(Some(&data))?;
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `data` has four bytes for each pixel, and there is no `decode`.
    unsafe {
        CGImage::new(
            width,
            height,
            8,
            32,
            width * 4,
            Some(&space),
            CGBitmapInfo(CGImageAlphaInfo::NoneSkipLast.0),
            Some(&provider),
            std::ptr::null(),
            false,
            CGColorRenderingIntent::RenderingIntentDefault,
        )
    }
}

fn words(text: &VNRecognizedText) -> Line {
    super::split(&text.string().to_string())
        .into_iter()
        .filter_map(|(word, start, length)| {
            // SAFETY: a range of the string, in its units; the error is an
            // `NSError`.
            let place: Result<Retained<VNRectangleObservation>, Retained<NSError>> =
                unsafe { msg_send![text, boundingBoxForRange: NSRange::new(start, length), error: _] };
            // SAFETY: a plain accessor.
            let area = area(unsafe { place.ok()?.boundingBox() });
            Some(Word { text: word, area })
        })
        .collect()
}

/// Vision counts from the bottom.
fn area(r: CGRect) -> Area {
    let top = 1.0 - r.origin.y - r.size.height;
    Area([r.origin.x, top, r.origin.x + r.size.width, top + r.size.height].map(|v| v.clamp(0.0, 1.0)))
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CGPoint, CGSize};

    use super::*;

    #[test]
    fn places_are_from_the_top() {
        let Area([left, top, right, bottom]) = area(CGRect::new(CGPoint::new(0.1, 0.7), CGSize::new(0.2, 0.1)));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(left, 0.1) && near(top, 0.2) && near(right, 0.3) && near(bottom, 0.3));
    }

    #[test]
    fn an_empty_picture_has_no_words() {
        let engine = Engine::new().unwrap();
        assert!(engine.read(&vec![255; 320 * 200 * 4], 320, 200).unwrap().is_empty());
    }
}
