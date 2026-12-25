//! Keeping the Mac awake, with a power assertion.

use objc2_core_foundation::CFString;

use crate::PlatformError;

type AssertionId = u32;
/// `kIOPMAssertionLevelOn`.
const LEVEL_ON: u32 = 255;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(kind: &CFString, level: u32, name: &CFString, id: *mut AssertionId) -> i32;
    fn IOPMAssertionRelease(id: AssertionId) -> i32;
}

#[derive(Debug)]
pub(crate) struct Assertion(AssertionId);

pub(crate) fn keep_awake(reason: &str, display: bool) -> Result<Assertion, PlatformError> {
    let kind = CFString::from_static_str(if display {
        "PreventUserIdleDisplaySleep"
    } else {
        "PreventUserIdleSystemSleep"
    });
    let reason = CFString::from_str(reason);
    let mut id = 0;
    // SAFETY: two strings that outlive the call, and a writable id.
    let status = unsafe { IOPMAssertionCreateWithName(&kind, LEVEL_ON, &reason, &raw mut id) };
    if status == 0 {
        Ok(Assertion(id))
    } else {
        Err(PlatformError::System {
            operation: "IOPMAssertionCreateWithName",
            detail: format!("status {status:#x}"),
        })
    }
}

impl Drop for Assertion {
    fn drop(&mut self) {
        // SAFETY: created above, released once.
        let _ = unsafe { IOPMAssertionRelease(self.0) };
    }
}
