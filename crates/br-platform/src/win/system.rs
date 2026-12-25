//! Sleep, disk space and the end of the process.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use ::windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use ::windows::Win32::System::Power::{
    PowerCreateRequest, PowerRequestDisplayRequired, PowerRequestSystemRequired, PowerSetRequest,
};
use ::windows::Win32::System::Threading::{
    GetCurrentProcess, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0, TerminateProcess,
};
use ::windows::core::{PCWSTR, PWSTR};

use super::{OwnedHandle, win32};
use crate::PlatformError;

/// A power request: closing its handle ends it.
pub(crate) struct PowerRequest {
    _handle: OwnedHandle,
}

// SAFETY: a kernel handle, which any thread may use and close.
unsafe impl Send for PowerRequest {}
// SAFETY: as above; nothing is done through a shared reference.
unsafe impl Sync for PowerRequest {}

pub(crate) fn keep_awake(reason: &str, display: bool) -> Result<PowerRequest, PlatformError> {
    let mut text: Vec<u16> = reason.encode_utf16().chain([0]).collect();
    let context = REASON_CONTEXT {
        Version: 0,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: PWSTR(text.as_mut_ptr()),
        },
    };
    // SAFETY: the context and its NUL-terminated string live through the
    // call, which copies them.
    let handle = unsafe { PowerCreateRequest(&raw const context) }.map_err(win32("PowerCreateRequest"))?;
    let handle = OwnedHandle(handle);
    // SAFETY: a valid power request.
    unsafe { PowerSetRequest(handle.0, PowerRequestSystemRequired) }.map_err(win32("PowerSetRequest (system)"))?;
    if display {
        // SAFETY: as above.
        unsafe { PowerSetRequest(handle.0, PowerRequestDisplayRequired) }
            .map_err(win32("PowerSetRequest (display)"))?;
    }
    Ok(PowerRequest { _handle: handle })
}

pub(crate) fn free_space(dir: &Path) -> Result<u64, PlatformError> {
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: a NUL-terminated path and a valid out pointer.
    unsafe { GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&raw mut free), None, None) }
        .map_err(win32("GetDiskFreeSpaceExW"))?;
    Ok(free)
}

pub(crate) fn terminate(code: u32) {
    // SAFETY: a pseudo-handle, always valid.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: ends this process; nothing runs after it.
    let _ = unsafe { TerminateProcess(process, code) };
}
