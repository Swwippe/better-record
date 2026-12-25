//! The text caret on macOS, told by the focused application through the
//! accessibility interface. It needs the permission of that name, which is
//! asked for in the settings: without it, the rest is recorded.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use br_platform::macos::Desktop;
use objc2::rc::autoreleasepool;
use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement, AXValue, AXValueType,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRange, CFRetained, CFString, CFType, CGPoint, CGRect};

use crate::GeometrySource;
use crate::caret::{follow, is_recorded};
use crate::raw::RawEvent;

/// An application that takes longer to answer is left alone (seconds).
const PATIENCE: f32 = 0.3;
/// A field without a readable caret stands for it up to this height.
const MAX_FIELD_HEIGHT: f64 = 120.0;

pub(crate) fn allowed() -> bool {
    // SAFETY: a plain question.
    unsafe { AXIsProcessTrusted() }
}

/// Shows the dialog that leads to the setting, if it is not on yet.
pub(crate) fn ask() {
    // SAFETY: a constant of the system.
    let prompt = unsafe { kAXTrustedCheckOptionPrompt };
    let options = CFDictionary::from_slices(&[prompt], &[CFBoolean::new(true)]);
    // SAFETY: the documented key, with a boolean.
    let _ = unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) };
}

/// Runs until `stop`.
pub(crate) fn run(typed: &AtomicBool, stop: &AtomicBool, source: Option<&GeometrySource>, out: &Sender<RawEvent>) {
    if !allowed() {
        tracing::info!(
            "the place of typed text is not recorded: allow Better Record in System Settings > Privacy & Security > Accessibility"
        );
        return;
    }
    // SAFETY: plain constructor.
    let system = unsafe { AXUIElement::new_system_wide() };
    // SAFETY: a valid element; for it, the time holds for every application.
    let _ = unsafe { system.set_messaging_timeout(PATIENCE) };
    follow(typed, stop, out, || {
        autoreleasepool(|_| {
            let at = locate(&system)?;
            let at = Desktop::now().ok()?.point(at);
            is_recorded(source, at).then_some(at)
        })
    });
}

fn attribute(element: &AXUIElement, name: &'static str) -> Option<CFRetained<CFType>> {
    let mut value = std::ptr::null();
    // SAFETY: a valid element and place for the answer.
    let status = unsafe { element.copy_attribute_value(&CFString::from_static_str(name), NonNull::from(&mut value)) };
    owned(status, value)
}

fn owned(status: AXError, value: *const CFType) -> Option<CFRetained<CFType>> {
    let value = NonNull::new(value.cast_mut()).filter(|_| status == AXError::Success)?;
    // SAFETY: a successful copy gives a reference to its caller.
    Some(unsafe { CFRetained::from_raw(value) })
}

/// The middle of the caret, in points of the desktop.
fn locate(system: &AXUIElement) -> Option<CGPoint> {
    let focused = attribute(system, "AXFocusedUIElement")?
        .downcast::<AXUIElement>()
        .ok()?;
    let secure = attribute(&focused, "AXSubrole")
        .and_then(|s| s.downcast::<CFString>().ok())
        .is_some_and(|s| s.to_string() == "AXSecureTextField");
    if secure {
        return None;
    }
    if let Some(selected) = attribute(&focused, "AXSelectedTextRange") {
        let range: CFRange = read(&selected, AXValueType::CFRange)?;
        let end = range.location + range.length;
        let caret = CFRange {
            location: end,
            length: 0,
        };
        if let Some(r) = bounds(&focused, caret) {
            return Some(CGPoint::new(r.origin.x, r.origin.y + r.size.height / 2.0));
        }
        // Some applications only know the place of characters.
        let before = CFRange {
            location: end - 1,
            length: 1,
        };
        if end > 0
            && let Some(r) = bounds(&focused, before)
        {
            return Some(CGPoint::new(
                r.origin.x + r.size.width,
                r.origin.y + r.size.height / 2.0,
            ));
        }
        let frame: CGRect = read(&*attribute(&focused, "AXFrame")?, AXValueType::CGRect)?;
        if (2.0..=MAX_FIELD_HEIGHT).contains(&frame.size.height) {
            return Some(CGPoint::new(
                frame.origin.x + frame.size.width / 2.0,
                frame.origin.y + frame.size.height / 2.0,
            ));
        }
    }
    None
}

fn bounds(element: &AXUIElement, mut range: CFRange) -> Option<CGRect> {
    // SAFETY: the kind is that of the value, which is copied.
    let parameter = unsafe { AXValue::new(AXValueType::CFRange, NonNull::from(&mut range).cast::<c_void>()) }?;
    let mut value = std::ptr::null();
    // SAFETY: a valid element, a range as documented, and a place for the answer.
    let status = unsafe {
        element.copy_parameterized_attribute_value(
            &CFString::from_static_str("AXBoundsForRange"),
            &parameter,
            NonNull::from(&mut value),
        )
    };
    let rect: CGRect = read(&*owned(status, value)?, AXValueType::CGRect)?;
    (rect.size.height >= 2.0).then_some(rect)
}

/// What an [`AXValue`] holds, if it is of this kind.
trait Held {
    const EMPTY: Self;
}

impl Held for CGRect {
    const EMPTY: Self = Self::ZERO;
}

impl Held for CFRange {
    const EMPTY: Self = Self { location: 0, length: 0 };
}

fn read<T: Held>(value: &CFType, kind: AXValueType) -> Option<T> {
    let value = value.downcast_ref::<AXValue>()?;
    let mut held = T::EMPTY;
    // SAFETY: both types are plain structures as large as their kind; another
    // kind is refused.
    unsafe { value.value(kind, NonNull::from(&mut held).cast::<c_void>()) }.then_some(held)
}
