//! Windows implementation.

pub(crate) mod clock;
pub(crate) mod displays;
pub(crate) mod dpi;
pub(crate) mod ink;
pub(crate) mod preview;
pub mod qpc;
pub(crate) mod system;
pub(crate) mod windows;

use ::windows::Win32::Foundation::{CloseHandle, HANDLE};

use crate::PlatformError;

/// Wraps a failed Win32 call with the name of the operation.
pub(crate) fn win32(operation: &'static str) -> impl FnOnce(::windows::core::Error) -> PlatformError {
    move |source| PlatformError::Win32 { operation, source }
}

/// Decodes a NUL-terminated UTF-16 buffer, replacing invalid code units.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

/// Kernel handle closed on drop.
pub(crate) struct OwnedHandle(pub(crate) HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned by a successful open call and is closed exactly once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}
