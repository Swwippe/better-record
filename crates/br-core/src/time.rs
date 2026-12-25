//! Time base shared by every producer (video, audio, input).
//!
//! Each OS clock is projected onto [`MonoTime`], nanoseconds on one monotonic
//! clock. Recorded data is stored as [`MediaTime`], nanoseconds relative to the
//! origin of its segment (the start gate).

use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

use serde::{Deserialize, Serialize};

const NANOS_PER_SEC: u64 = 1_000_000_000;

/// An instant on the process-wide monotonic clock, in nanoseconds since an
/// unspecified origin (system boot on every supported OS).
///
/// It is only meaningful when compared with other `MonoTime` values from the
/// same boot. It never goes backwards and does not follow wall-clock changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MonoTime(u64);

impl MonoTime {
    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// Time elapsed since `earlier`, or `None` if `earlier` is later than `self`.
    pub fn checked_duration_since(self, earlier: Self) -> Option<Duration> {
        self.0.checked_sub(earlier.0).map(Duration::from_nanos)
    }

    /// Time elapsed since `earlier`, or zero if `earlier` is later than `self`.
    pub fn saturating_duration_since(self, earlier: Self) -> Duration {
        Duration::from_nanos(self.0.saturating_sub(earlier.0))
    }

    pub fn checked_add(self, d: Duration) -> Option<Self> {
        let nanos = u64::try_from(d.as_nanos()).ok()?;
        self.0.checked_add(nanos).map(Self)
    }

    /// Position of `self` on the timeline of a segment that starts at `origin`.
    /// Negative when `self` precedes the origin. Saturates at the `i64` range
    /// (about 292 years), which no real recording reaches.
    pub fn media_time_since(self, origin: Self) -> MediaTime {
        let diff = i128::from(self.0) - i128::from(origin.0);
        MediaTime(i64::try_from(diff).unwrap_or(if diff < 0 { i64::MIN } else { i64::MAX }))
    }
}

/// A position on a segment timeline, in nanoseconds from the segment origin.
///
/// Signed so that a sample captured just before the start gate can be
/// represented (and then discarded) rather than wrapping around.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MediaTime(i64);

impl MediaTime {
    pub const ZERO: Self = Self(0);

    pub const fn from_nanos(nanos: i64) -> Self {
        Self(nanos)
    }

    pub const fn as_nanos(self) -> i64 {
        self.0
    }

    pub const fn is_negative(self) -> bool {
        self.0 < 0
    }

    pub fn as_secs_f64(self) -> f64 {
        // Exact for any recording shorter than ~104 days (2^53 ns).
        self.0 as f64 / NANOS_PER_SEC as f64
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        self.0.checked_add(other.0).map(Self)
    }

    pub fn checked_sub(self, other: Self) -> Option<Self> {
        self.0.checked_sub(other.0).map(Self)
    }
}

impl fmt::Display for MediaTime {
    /// `[-]h:mm:ss.mmm`, for logs and the CLI.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let total_ms = self.0.unsigned_abs() / 1_000_000;
        let (h, rem) = (total_ms / 3_600_000, total_ms % 3_600_000);
        let (m, rem) = (rem / 60_000, rem % 60_000);
        let (s, ms) = (rem / 1_000, rem % 1_000);
        write!(f, "{sign}{h}:{m:02}:{s:02}.{ms:03}")
    }
}

/// Source of [`MonoTime`]. Implemented per OS in `br-platform`.
pub trait MonotonicClock: Send + Sync + fmt::Debug {
    fn now(&self) -> MonoTime;
}

/// Converts a tick count at `frequency_hz` to nanoseconds without intermediate
/// overflow. Saturates at `u64::MAX` (about 584 years).
pub fn ticks_to_nanos(ticks: u64, frequency_hz: NonZeroU64) -> u64 {
    let nanos = u128::from(ticks) * u128::from(NANOS_PER_SEC) / u128::from(frequency_hz.get());
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(v: u64) -> NonZeroU64 {
        NonZeroU64::new(v).unwrap()
    }

    #[test]
    fn ticks_to_nanos_common_frequencies() {
        // Windows 10+ QPC is usually 10 MHz (100 ns ticks).
        assert_eq!(ticks_to_nanos(1, hz(10_000_000)), 100);
        assert_eq!(ticks_to_nanos(10_000_000, hz(10_000_000)), NANOS_PER_SEC);
        // Legacy ACPI PM timer frequency: not a divisor of 1e9.
        assert_eq!(ticks_to_nanos(3_579_545, hz(3_579_545)), NANOS_PER_SEC);
        // Apple Silicon mach timebase is 24 MHz.
        assert_eq!(ticks_to_nanos(24, hz(24_000_000)), 1_000);
    }

    #[test]
    fn ticks_to_nanos_does_not_overflow() {
        // A 64-bit multiply would overflow after ~58 years at 10 MHz; u128 does not.
        let ten_years = 10 * 365 * 24 * 3_600 * 10_000_000_u64;
        assert_eq!(ticks_to_nanos(ten_years, hz(10_000_000)), ten_years * 100);
        assert_eq!(ticks_to_nanos(u64::MAX, hz(1)), u64::MAX);
    }

    #[test]
    fn media_time_relative_to_origin() {
        let origin = MonoTime::from_nanos(5_000);
        assert_eq!(
            MonoTime::from_nanos(7_500).media_time_since(origin),
            MediaTime::from_nanos(2_500)
        );
        assert_eq!(
            MonoTime::from_nanos(4_000).media_time_since(origin),
            MediaTime::from_nanos(-1_000)
        );
        assert_eq!(
            MonoTime::from_nanos(u64::MAX)
                .media_time_since(MonoTime::from_nanos(0))
                .as_nanos(),
            i64::MAX
        );
    }

    #[test]
    fn mono_durations() {
        let a = MonoTime::from_nanos(1_000);
        let b = MonoTime::from_nanos(4_000);
        assert_eq!(b.checked_duration_since(a), Some(Duration::from_nanos(3_000)));
        assert_eq!(a.checked_duration_since(b), None);
        assert_eq!(a.saturating_duration_since(b), Duration::ZERO);
        assert_eq!(
            a.checked_add(Duration::from_micros(1)),
            Some(MonoTime::from_nanos(2_000))
        );
        assert_eq!(
            MonoTime::from_nanos(u64::MAX).checked_add(Duration::from_nanos(1)),
            None
        );
    }

    #[test]
    fn media_time_display() {
        assert_eq!(MediaTime::from_nanos(3_723_456_000_000).to_string(), "1:02:03.456");
        assert_eq!(MediaTime::from_nanos(-1_500_000_000).to_string(), "-0:00:01.500");
        assert_eq!(MediaTime::ZERO.to_string(), "0:00:00.000");
    }
}
