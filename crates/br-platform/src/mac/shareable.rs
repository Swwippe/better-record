//! What ScreenCaptureKit can record.

use std::sync::mpsc::{Receiver, sync_channel};
use std::time::Duration;

use block2::RcBlock;
use br_core::{DisplayId, WindowId};
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_core_graphics::{CGMainDisplayID, CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{SCContentFilter, SCShareableContent};

use super::desktop::display_number;
use crate::PlatformError;

/// How long the system may take to answer.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The main display when `None`.
    Display(Option<DisplayId>),
    Window(WindowId),
}

/// Whether the user lets the app record the screen. Asks once if not known
/// yet; the answer then counts from the next start of the app.
pub fn allow_screen_recording() -> Result<(), PlatformError> {
    if CGPreflightScreenCaptureAccess() || CGRequestScreenCaptureAccess() {
        Ok(())
    } else {
        Err(PlatformError::ScreenRecordingDenied)
    }
}

/// Waits for the answer to a request made to `operation`.
pub fn wait_for<T>(answer: &Receiver<Result<T, String>>, operation: &'static str) -> Result<T, PlatformError> {
    answer
        .recv_timeout(PATIENCE)
        .unwrap_or_else(|_| Err("no answer".into()))
        .map_err(|detail| PlatformError::System { operation, detail })
}

/// Lets an object that is given up by one thread go to another.
pub(super) struct Handed<T>(pub(super) T);
// SAFETY: only used for the immutable descriptions and images of
// ScreenCaptureKit, handed over once by the thread that answers.
unsafe impl<T> Send for Handed<T> {}

fn content() -> Result<Retained<SCShareableContent>, PlatformError> {
    // Core Graphics must be connected first: ScreenCaptureKit stops programs
    // without a window otherwise.
    let _ = CGMainDisplayID();
    let (sender, answer) = sync_channel(1);
    let done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
        // SAFETY: null, or an object that is valid during the call.
        let content = unsafe { Retained::retain(content) };
        // SAFETY: the same.
        let error = unsafe { error.as_ref() };
        let _ = sender.try_send(content.map(Handed).ok_or_else(|| describe(error)));
    });
    // SAFETY: the block takes the documented arguments.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, false, &done,
        );
    }
    Ok(wait_for(&answer, "SCShareableContent")?.0)
}

pub(super) fn describe(error: Option<&NSError>) -> String {
    error.map_or_else(
        || "unknown error".into(),
        |e| format!("{} ({})", e.localizedDescription(), e.code()),
    )
}

/// What to give to a stream to record `source`, and its title.
pub fn find_source(source: &Source) -> Result<(Retained<SCContentFilter>, String), PlatformError> {
    allow_screen_recording()?;
    let content = content()?;
    match source {
        Source::Display(id) => {
            let number = match id {
                Some(id) => display_number(id).ok_or_else(|| PlatformError::DisplayNotFound(id.clone()))?,
                None => CGMainDisplayID(),
            };
            // SAFETY: plain accessors of an immutable object.
            let displays = unsafe { content.displays() };
            let display = displays
                .iter()
                // SAFETY: the same.
                .find(|d| unsafe { d.displayID() } == number)
                .ok_or(PlatformError::System {
                    operation: "SCShareableContent",
                    detail: format!("display {number} is missing"),
                })?;
            // Not our own windows, the ones to come included: the controls of
            // the recording are over the display.
            // SAFETY: plain accessors of immutable objects.
            let ours: Vec<_> = unsafe { content.applications() }
                .iter()
                // SAFETY: the same.
                .filter(|a| u32::try_from(unsafe { a.processID() }).is_ok_and(|id| id == std::process::id()))
                .collect();
            // SAFETY: a display and applications that were just listed.
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &NSArray::from_retained_slice(&ours),
                    &NSArray::new(),
                )
            };
            Ok((
                filter,
                id.as_ref().map_or_else(|| "display".into(), ToString::to_string),
            ))
        }
        Source::Window(id) => {
            // SAFETY: plain accessors of an immutable object.
            let windows = unsafe { content.windows() };
            let window = windows
                .iter()
                // SAFETY: the same.
                .find(|w| u64::from(unsafe { w.windowID() }) == id.as_raw())
                .ok_or(PlatformError::WindowNotFound(*id))?;
            // SAFETY: the same.
            let title = unsafe { window.title() }.map_or_else(String::new, |t| t.to_string());
            // SAFETY: a window that was just listed.
            let filter =
                unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window) };
            Ok((filter, title))
        }
    }
}
