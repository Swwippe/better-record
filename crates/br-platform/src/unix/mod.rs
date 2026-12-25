//! What macOS and Linux do the same way.

pub(crate) mod clock;

use std::ffi::CString;
use std::mem::MaybeUninit;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use crate::PlatformError;

pub(crate) fn free_space(dir: &Path) -> Result<u64, PlatformError> {
    let failed = |e: std::io::Error| PlatformError::System {
        operation: "statvfs",
        detail: e.to_string(),
    };
    let path = CString::new(dir.as_os_str().as_bytes()).map_err(|e| failed(e.into()))?;
    let mut stat = MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: a NUL-terminated path and a writable `statvfs`.
    if unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) } != 0 {
        return Err(failed(std::io::Error::last_os_error()));
    }
    // SAFETY: zeroed, which is valid for these integers, then filled.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::useless_conversion, reason = "these types differ between systems")]
    Ok(u64::from(stat.f_bavail).saturating_mul(u64::from(stat.f_frsize)))
}
