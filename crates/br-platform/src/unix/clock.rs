use br_core::MonoTime;

use crate::ClockInfo;

/// macOS: the host clock behind `mach_absolute_time`, `CMSampleBuffer` and `CGEvent`
/// timestamps. It does not advance during sleep, like those timestamps.
#[cfg(target_os = "macos")]
const CLOCK: (libc::clockid_t, &str) = (libc::CLOCK_UPTIME_RAW, "CLOCK_UPTIME_RAW");

/// Linux: the clock of PipeWire buffer timestamps.
#[cfg(not(target_os = "macos"))]
const CLOCK: (libc::clockid_t, &str) = (libc::CLOCK_MONOTONIC, "CLOCK_MONOTONIC");

pub(crate) fn now() -> MonoTime {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, writable timespec, and the clock id is supported on this OS.
    let _ = unsafe { libc::clock_gettime(CLOCK.0, &mut ts) };
    let secs = u64::try_from(ts.tv_sec).unwrap_or(0);
    let nanos = u64::try_from(ts.tv_nsec).unwrap_or(0);
    MonoTime::from_nanos(secs.saturating_mul(1_000_000_000).saturating_add(nanos))
}

pub(crate) fn info() -> ClockInfo {
    ClockInfo {
        source: CLOCK.1,
        frequency_hz: 1_000_000_000,
    }
}
