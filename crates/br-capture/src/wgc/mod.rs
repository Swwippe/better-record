//! Windows Graphics Capture backend (Windows 10 1903+).

mod device;
mod session;
mod watchdog;

use std::sync::Once;

pub use device::{AdapterInfo, AdapterLuid, AdapterSelection, D3D11Device, graphics_cards};
pub use session::{CaptureInfo, Frame, WgcCapture};

use crate::CaptureError;

/// Wraps a failed Win32 / WinRT call with the name of the operation.
fn win32(operation: &'static str) -> impl FnOnce(windows::core::Error) -> CaptureError {
    move |source| CaptureError::Win32 { operation, source }
}

fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// WinRT capture objects are agile and their callbacks run on the MTA. Keep
/// an MTA alive for the whole process without changing the apartment of the
/// calling thread (which may be a UI thread).
fn ensure_mta() {
    static MTA: Once = Once::new();
    MTA.call_once(|| {
        // SAFETY: no preconditions; the cookie is intentionally never released.
        if let Err(e) = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() } {
            tracing::warn!("CoIncrementMTAUsage failed: {e}");
        }
    });
}
