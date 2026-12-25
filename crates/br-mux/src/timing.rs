//! Conversion of segment times to track ticks.
//!
//! Every time is converted from its absolute value in nanoseconds, never by
//! adding converted durations, so the rounding error of each sample stays
//! within half a tick and does not accumulate. Durations are the differences
//! of converted times, so they always add up to the converted span exactly.

use br_core::MediaTime;

/// 10 MHz (100 ns): the unit of capture timestamps and of Media Foundation.
/// The default for recorded tracks: capture times map onto it exactly.
///
/// Measured: Windows' MP4 source rebuilds sample times by adding durations
/// converted to 100 ns and truncated. At 90 kHz that lost about 0.8 x 100 ns
/// per frame (107 x 100 ns over 140 frames, roughly 20 ms per hour at 72 fps,
/// an audio/video drift in native playback). At 10 MHz it is exact.
pub const CAPTURE_TIMESCALE: u32 = 10_000_000;

/// 90 kHz, the MPEG system clock, for consumers that expect it.
pub const MPEG_TIMESCALE: u32 = 90_000;

const NANOS_PER_SECOND: i128 = 1_000_000_000;

/// `time` in ticks of `timescale`, rounded to the nearest tick (half up).
/// `None` for negative times, which a track cannot hold.
pub fn to_ticks(time: MediaTime, timescale: u32) -> Option<u64> {
    let ns = i128::from(time.as_nanos());
    if ns < 0 {
        return None;
    }
    let ticks = (ns * i128::from(timescale) + NANOS_PER_SECOND / 2) / NANOS_PER_SECOND;
    u64::try_from(ticks).ok()
}

/// Ticks back to nanoseconds (exact for the tick, not for the original time).
pub fn ticks_to_time(ticks: u64, timescale: u32) -> MediaTime {
    let ns = i128::from(ticks) * NANOS_PER_SECOND / i128::from(timescale.max(1));
    MediaTime::from_nanos(i64::try_from(ns).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ns(v: i64) -> MediaTime {
        MediaTime::from_nanos(v)
    }

    #[test]
    fn rounding_to_nearest_tick() {
        assert_eq!(to_ticks(ns(0), MPEG_TIMESCALE), Some(0));
        assert_eq!(to_ticks(ns(1_000_000_000), MPEG_TIMESCALE), Some(90_000));
        // 16.666 667 ms is 1500.0000 ticks.
        assert_eq!(to_ticks(ns(16_666_667), MPEG_TIMESCALE), Some(1_500));
        // Half a tick (5555.5 ns) rounds up, just below rounds down.
        assert_eq!(to_ticks(ns(5_556), MPEG_TIMESCALE), Some(1));
        assert_eq!(to_ticks(ns(5_555), MPEG_TIMESCALE), Some(0));
        assert_eq!(to_ticks(ns(-1), MPEG_TIMESCALE), None);
        assert_eq!(ticks_to_time(90_000, MPEG_TIMESCALE), ns(1_000_000_000));
    }

    #[test]
    fn capture_timescale_is_exact_for_capture_times() {
        for hns in [0u64, 1, 138_889, 36_000_000_000] {
            let t = ns(i64::try_from(hns * 100).unwrap());
            assert_eq!(to_ticks(t, CAPTURE_TIMESCALE), Some(hns));
            assert_eq!(ticks_to_time(hns, CAPTURE_TIMESCALE), t);
        }
    }

    #[test]
    fn no_drift_over_an_hour_of_variable_frame_rate() {
        // An hour of capture times on 100 ns steps with irregular spacing.
        let deltas_hns = [166_667_i64, 138_889, 333_333, 166_666, 500_000, 208_333, 1];
        let mut t_hns = 0i64;
        let mut previous = None;
        let mut sum_of_durations = 0u64;
        let mut first = None;
        let mut n = 0usize;
        while t_hns < 36_000_000_000 {
            let time = ns(t_hns * 100);
            let ticks = to_ticks(time, MPEG_TIMESCALE).unwrap();
            // Each time within half a tick of the truth, whatever came before.
            let error_ns = (ticks_to_time(ticks, MPEG_TIMESCALE).as_nanos() - time.as_nanos()).abs();
            assert!(error_ns <= 5_556, "error {error_ns} ns at {time}");
            if let Some(p) = previous {
                sum_of_durations += ticks - p;
            }
            first.get_or_insert(ticks);
            previous = Some(ticks);
            t_hns += deltas_hns[n % deltas_hns.len()];
            n += 1;
        }
        assert_eq!(sum_of_durations, previous.unwrap() - first.unwrap());
    }
}
