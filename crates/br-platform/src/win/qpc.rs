//! Conversions from `QueryPerformanceCounter` based timestamps to
//! [`MonoTime`]. Capture and input backends use these to put OS timestamps on
//! the shared clock.

use std::num::NonZeroU64;
use std::sync::OnceLock;

use br_core::MonoTime;
use br_core::time::ticks_to_nanos;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

/// `QueryPerformanceFrequency` "will always succeed" and is fixed at boot on
/// Windows XP and later. This value is only used if that contract is broken.
const DOCUMENTED_FREQUENCY: NonZeroU64 = match NonZeroU64::new(10_000_000) {
    Some(f) => f,
    None => NonZeroU64::MIN,
};

pub fn frequency() -> NonZeroU64 {
    static FREQUENCY: OnceLock<NonZeroU64> = OnceLock::new();
    *FREQUENCY.get_or_init(|| {
        let mut freq = 0i64;
        // SAFETY: `freq` is a valid, writable i64.
        let ok = unsafe { QueryPerformanceFrequency(&mut freq) }.is_ok();
        ok.then(|| u64::try_from(freq).ok().and_then(NonZeroU64::new))
            .flatten()
            .unwrap_or(DOCUMENTED_FREQUENCY)
    })
}

/// Current raw counter value.
pub fn ticks() -> i64 {
    let mut ticks = 0i64;
    // SAFETY: `ticks` is a valid, writable i64. The call cannot fail on Windows XP and later.
    let _ = unsafe { QueryPerformanceCounter(&mut ticks) };
    ticks
}

/// A raw QPC value (raw input hooks, `LARGE_INTEGER` timestamps).
pub fn ticks_to_mono(ticks: i64) -> MonoTime {
    MonoTime::from_nanos(ticks_to_nanos(u64::try_from(ticks).unwrap_or(0), frequency()))
}

/// A QPC-based time in 100 ns units, such as WGC `SystemRelativeTime`
/// (a `TimeSpan`) or Media Foundation sample times.
pub fn hundred_nanos_to_mono(hns: i64) -> MonoTime {
    MonoTime::from_nanos(u64::try_from(hns).unwrap_or(0).saturating_mul(100))
}
