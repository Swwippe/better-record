//! The web view that draws the page, kept small in memory.

use tauri::WebviewWindow;
#[cfg(windows)]
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_19,
};
#[cfg(windows)]
use windows::core::Interface;

/// The first ones are what the web view library sets when nothing is given.
/// The others turn off parts of the browser a local page never uses.
const ARGUMENTS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --renderer-process-limit=1 --disable-background-networking --disable-component-update \
     --disable-sync --disable-extensions \
     --autoplay-policy=no-user-gesture-required";

/// Whether this run of the app draws its page with the GPU.
#[derive(Debug, Clone, Copy)]
pub struct Gpu(pub bool);

/// What the browser is started with (on Windows; the web views of the other
/// systems take nothing). The same for every window: they share it.
/// Without the GPU it needs about 70 MB less, and leaves the GPU to the
/// recording and the preview, which do not go through it.
pub fn arguments(gpu: bool) -> String {
    if gpu {
        ARGUMENTS.to_owned()
    } else {
        format!("{ARGUMENTS} --disable-gpu")
    }
}

/// Asks the browser to give back what it can while nobody uses the window
/// (`low`), and to draw nothing while it is not on the screen.
#[cfg(windows)]
pub fn set_low_memory(window: &WebviewWindow, low: bool) {
    let hidden = low && window.is_minimized().unwrap_or(false);
    let asked = window.with_webview(move |webview| {
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        // SAFETY: called on the thread of the web view, with its live controller.
        if let Err(e) = unsafe { webview.controller().SetIsVisible(!hidden) } {
            tracing::debug!("visibility of the web view: {e}");
        }
        // SAFETY: as above.
        let view = unsafe { webview.controller().CoreWebView2() };
        let set = view.and_then(|v| v.cast::<ICoreWebView2_19>()).and_then(|v| {
            // SAFETY: as above.
            unsafe { v.SetMemoryUsageTargetLevel(level) }
        });
        if let Err(e) = set {
            // Older versions of WebView2 do not have it.
            tracing::debug!("memory level of the web view: {e}");
        }
    });
    if let Err(e) = asked {
        tracing::debug!("memory level of the web view: {e}");
    }
}

/// Only the web view of Windows can be asked.
#[cfg(not(windows))]
pub fn set_low_memory(_window: &WebviewWindow, _low: bool) {}
