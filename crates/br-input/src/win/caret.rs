//! The text caret on Windows: the one of the system, or the one that the
//! application publishes through its accessibility interfaces.

use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use br_core::PhysicalPoint;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Ole::SafeArrayDestroy;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    AccessibleObjectFromWindow, CUIAutomation, IAccessible, IUIAutomation, IUIAutomationElement,
    IUIAutomationTextPattern, IUIAutomationTextPattern2, IUIAutomationTextRange, TextUnit_Line, UIA_TextPattern2Id,
    UIA_TextPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, GA_ROOTOWNER, GUITHREADINFO, GWL_STYLE, GetAncestor, GetClassNameW, GetForegroundWindow,
    GetGUIThreadInfo, GetWindowLongPtrW, GetWindowThreadProcessId, IsHungAppWindow, OBJID_CARET,
};
use windows::core::Interface;

use crate::GeometrySource;
use crate::caret::{contains, follow};
use crate::raw::RawEvent;

/// A focused field without a readable caret stands for it up to this height.
const MAX_FIELD_HEIGHT: i32 = 120;

/// Runs until `stop`.
pub(crate) fn run(typed: &AtomicBool, stop: &AtomicBool, source: Option<&GeometrySource>, out: &Sender<RawEvent>) {
    // Physical coordinates, like the hooks report.
    let _ = br_platform::ensure_dpi_awareness();
    let mut finder = CaretFinder::new();
    follow(typed, stop, out, || finder.find(source));
}

/// Finds the text caret of the application in use.
#[derive(Debug)]
pub struct CaretFinder {
    com: bool,
    /// Created when first needed.
    automation: Option<IUIAutomation>,
}

impl Default for CaretFinder {
    fn default() -> Self {
        Self::new()
    }
}

impl CaretFinder {
    /// For use on the calling thread only.
    pub fn new() -> Self {
        // SAFETY: balanced in Drop when it succeeded.
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        Self { com, automation: None }
    }

    /// The caret's centre in physical desktop pixels, if it is in `source`
    /// (anywhere without one).
    pub fn find(&mut self, source: Option<&GeometrySource>) -> Option<PhysicalPoint> {
        // SAFETY: plain query.
        let window = unsafe { GetForegroundWindow() };
        // SAFETY: plain query; a null window is not hung.
        if window.is_invalid() || unsafe { IsHungAppWindow(window) }.as_bool() {
            return None;
        }
        let area = match source {
            Some(GeometrySource::Window(id)) => {
                // SAFETY: plain query.
                let owner = unsafe { GetAncestor(window, GA_ROOTOWNER) };
                if ![window, owner].iter().any(|w| w.0 as u64 == id.as_raw()) {
                    return None;
                }
                Some(br_platform::win32::window_geometry(*id)?.0)
            }
            Some(GeometrySource::Display(id)) => Some(br_platform::win32::display_geometry(id)?.0),
            // The recording may go there.
            Some(GeometrySource::Stage(_)) | None => None,
        };
        let centre = centre(self.locate(window)?);
        area.is_none_or(|a| contains(&a, centre)).then_some(centre)
    }

    fn locate(&mut self, window: HWND) -> Option<RECT> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: plain query.
        let thread = unsafe { GetWindowThreadProcessId(window, None) };
        // SAFETY: `info` has its size set; the call only writes into it.
        let known = unsafe { GetGUIThreadInfo(thread, &mut info) }.is_ok();
        let focus = if known && !info.hwndFocus.is_invalid() {
            info.hwndFocus
        } else {
            window
        };
        if is_password_edit(focus) {
            return None;
        }
        if known
            && !info.hwndCaret.is_invalid()
            && let Some(rect) = on_screen(info.hwndCaret, info.rcCaret)
        {
            return Some(rect);
        }
        accessible_caret(focus).or_else(|| self.automation_caret())
    }

    /// Through UI Automation: for applications that draw their own caret and
    /// do not report it any other way.
    fn automation_caret(&mut self) -> Option<RECT> {
        if self.automation.is_none() {
            // SAFETY: COM is initialized on this thread; standard in-process class.
            self.automation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
        }
        let automation = self.automation.as_ref()?;
        // SAFETY: COM call on a live interface.
        let element = unsafe { automation.GetFocusedElement() }.ok()?;
        // SAFETY: as above. Unknown counts as a password.
        if unsafe { element.CurrentIsPassword() }.map_or(true, windows::core::BOOL::as_bool) {
            return None;
        }
        if let Some(range) = caret_range(&element)
            && let Some(rect) = range_rect(automation, &range)
        {
            return Some(rect);
        }
        // SAFETY: as above.
        let field = unsafe { element.CurrentBoundingRectangle() }.ok()?;
        ((1..=MAX_FIELD_HEIGHT).contains(&(field.bottom - field.top))).then_some(field)
    }
}

impl Drop for CaretFinder {
    fn drop(&mut self) {
        // Released before COM goes away.
        self.automation = None;
        if self.com {
            // SAFETY: balances the successful CoInitializeEx of `new`, on the
            // same thread (the type holds a COM interface: it is not Send).
            unsafe { CoUninitialize() };
        }
    }
}

fn centre(r: RECT) -> PhysicalPoint {
    PhysicalPoint::new(r.left + (r.right - r.left) / 2, r.top + (r.bottom - r.top) / 2)
}

fn is_password_edit(window: HWND) -> bool {
    let mut name = [0u16; 32];
    // SAFETY: writes at most the slice's length.
    let length = unsafe { GetClassNameW(window, &mut name) };
    let name = String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or(0)]);
    // SAFETY: plain query.
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    name.to_ascii_lowercase().contains("edit") && style & ES_PASSWORD as isize != 0
}

/// A caret rectangle in client pixels of `window`, on the desktop. Some
/// applications keep an empty system caret: that says nothing.
fn on_screen(window: HWND, r: RECT) -> Option<RECT> {
    if r.bottom - r.top < 2 {
        return None;
    }
    let mut origin = POINT::default();
    // SAFETY: writes into `origin` only.
    unsafe { ClientToScreen(window, &mut origin) }
        .as_bool()
        .then_some(RECT {
            left: r.left + origin.x,
            top: r.top + origin.y,
            right: r.right + origin.x,
            bottom: r.bottom + origin.y,
        })
}

/// The caret an application publishes for magnifiers (browsers and
/// applications built on them do).
fn accessible_caret(window: HWND) -> Option<RECT> {
    let mut object = std::ptr::null_mut();
    // SAFETY: on success `object` receives an owned IAccessible pointer.
    unsafe { AccessibleObjectFromWindow(window, OBJID_CARET.0.cast_unsigned(), &IAccessible::IID, &mut object) }
        .ok()?;
    if object.is_null() {
        return None;
    }
    // SAFETY: as above: ownership of the reference passes to `caret`.
    let caret = unsafe { IAccessible::from_raw(object) };
    let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
    // SAFETY: valid out pointers; child 0 is the object itself.
    unsafe { caret.accLocation(&mut x, &mut y, &mut w, &mut h, &VARIANT::from(0i32)) }.ok()?;
    (h >= 2).then_some(RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    })
}

fn caret_range(element: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
    // SAFETY: COM calls on live interfaces.
    if let Ok(text) = unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id) } {
        let mut active = windows::core::BOOL::default();
        // SAFETY: as above, with a valid out pointer.
        if let Ok(range) = unsafe { text.GetCaretRange(&mut active) } {
            return Some(range);
        }
    }
    // SAFETY: as above.
    let text = unsafe { element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }.ok()?;
    // SAFETY: as above.
    let selection = unsafe { text.GetSelection() }.ok()?;
    // SAFETY: as above; an empty selection fails.
    unsafe { selection.GetElement(0) }.ok()
}

/// Where `range` is. An empty range often has no rectangle: then the end of
/// its line, which is where typing usually happens.
fn range_rect(automation: &IUIAutomation, range: &IUIAutomationTextRange) -> Option<RECT> {
    if let Some(rect) = first_rect(automation, range) {
        return Some(rect);
    }
    // SAFETY: COM call on a live interface; `range` is ours to change.
    unsafe { range.ExpandToEnclosingUnit(TextUnit_Line) }.ok()?;
    let line = first_rect(automation, range)?;
    Some(RECT {
        left: line.right,
        ..line
    })
}

fn first_rect(automation: &IUIAutomation, range: &IUIAutomationTextRange) -> Option<RECT> {
    // SAFETY: COM call on a live interface; returns an owned array.
    let array = unsafe { range.GetBoundingRectangles() }.ok()?;
    if array.is_null() {
        return None;
    }
    let mut rects: *mut RECT = std::ptr::null_mut();
    // SAFETY: `array` is the array of rectangles UI Automation just made.
    let count = unsafe { automation.SafeArrayToRectNativeArray(array, &mut rects) }.unwrap_or(0);
    // SAFETY: `rects` holds `count` rectangles when it is not null.
    let first = (count > 0 && !rects.is_null()).then(|| unsafe { *rects });
    // SAFETY: allocated by the call above for the caller to free (null is allowed).
    unsafe { CoTaskMemFree(Some(rects.cast())) };
    // SAFETY: owned by this function, and no longer used.
    let _ = unsafe { SafeArrayDestroy(array) };
    first.filter(|r| r.bottom - r.top >= 2)
}
