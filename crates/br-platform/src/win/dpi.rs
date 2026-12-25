use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::HiDpi::{
    AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    DPI_AWARENESS_PER_MONITOR_AWARE, DPI_AWARENESS_SYSTEM_AWARE, DPI_AWARENESS_UNAWARE,
    GetAwarenessFromDpiAwarenessContext, GetDpiAwarenessContextForProcess, SetProcessDpiAwarenessContext,
    SetThreadDpiAwarenessContext,
};

use crate::{DpiAwareness, DpiStatus, PlatformError};

fn classify(ctx: DPI_AWARENESS_CONTEXT) -> DpiAwareness {
    // SAFETY: both arguments are DPI awareness contexts; no other precondition.
    if unsafe { AreDpiAwarenessContextsEqual(ctx, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.as_bool() {
        return DpiAwareness::PerMonitorV2;
    }
    // SAFETY: `ctx` is a context returned by the OS.
    match unsafe { GetAwarenessFromDpiAwarenessContext(ctx) } {
        DPI_AWARENESS_PER_MONITOR_AWARE => DpiAwareness::PerMonitor,
        DPI_AWARENESS_SYSTEM_AWARE => DpiAwareness::System,
        DPI_AWARENESS_UNAWARE => DpiAwareness::Unaware,
        _ => DpiAwareness::Unaware,
    }
}

fn process_awareness() -> DpiAwareness {
    // SAFETY: a null handle designates the current process.
    classify(unsafe { GetDpiAwarenessContextForProcess(HANDLE::default()) })
}

pub(crate) fn ensure_per_monitor_v2() -> Result<DpiStatus, PlatformError> {
    if process_awareness() == DpiAwareness::PerMonitorV2 {
        return Ok(DpiStatus {
            awareness: DpiAwareness::PerMonitorV2,
            changed_at_runtime: false,
        });
    }
    // Fails if the awareness was already fixed (manifest or earlier call) to something else.
    // SAFETY: no preconditions.
    match unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        Ok(()) => Ok(DpiStatus {
            awareness: DpiAwareness::PerMonitorV2,
            changed_at_runtime: true,
        }),
        // Another thread may have set it in the meantime: only the outcome matters.
        Err(_) => match process_awareness() {
            DpiAwareness::PerMonitorV2 => Ok(DpiStatus {
                awareness: DpiAwareness::PerMonitorV2,
                changed_at_runtime: false,
            }),
            other => Err(PlatformError::DpiAwarenessUnavailable(other)),
        },
    }
}

/// Makes the current thread per-monitor v2 aware until dropped, so that
/// enumeration returns physical coordinates even in a process that is not.
pub(crate) struct ThreadDpiScope(DPI_AWARENESS_CONTEXT);

impl ThreadDpiScope {
    pub(crate) fn per_monitor_v2() -> Self {
        // SAFETY: no preconditions; returns the previous context, or null on failure.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}

impl Drop for ThreadDpiScope {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            // SAFETY: restores the context that was current when the scope was created.
            unsafe { SetThreadDpiAwarenessContext(self.0) };
        }
    }
}
