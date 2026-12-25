//! Frame cadence analysis, independent of the capture API.
//!
//! Screen capture APIs deliver frames only when the content changes (variable
//! frame rate), so a long interval between two frames is usually *not* a
//! problem. It is one only when frames were produced but reached us late. The
//! two cases are told apart by the frame that ends the interval:
//!
//! - it arrived promptly after it was composed: nothing was waiting, the
//!   screen was simply static. This is an **idle gap**.
//! - it arrived late, or the frame pool had run out of buffers just before:
//!   frames were held up somewhere in the pipeline. This is a **stall**.
//!
//! Latency is `arrival - pts`, both on the shared monotonic clock. On
//! Windows the pts is the vsync the compositor targets, and composition runs
//! ahead of that vsync: a frame can reach us up to about one refresh period
//! *before* its pts. Such frames are expected and counted as "ahead".
//! Anything further off means the two clocks do not share an epoch.

use std::time::Duration;

use br_core::MonoTime;
use serde::Serialize;

/// When one frame was composed (`pts`) and when our callback received it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTiming {
    pub pts: MonoTime,
    pub arrival: MonoTime,
    /// The frame pool had no free buffer before this frame: frames may have
    /// been skipped by the OS.
    pub after_pool_starvation: bool,
}

#[derive(Debug, Clone)]
pub struct CadenceAnalyzer {
    /// One refresh period of the captured display (or of the fps cap).
    nominal: Duration,
    long_interval: Duration,
    late: Duration,
    last_pts: Option<MonoTime>,
    first_pts: Option<MonoTime>,
    intervals_ns: Vec<u64>,
    latencies_ns: Vec<i64>,
    idle: GapStats,
    stalls: GapStats,
    late_frames: u64,
    out_of_order: u64,
}

impl CadenceAnalyzer {
    /// `nominal` is the expected interval between frames when the content changes continuously.
    pub fn new(nominal: Duration) -> Self {
        let nominal = nominal.max(Duration::from_micros(500));
        Self {
            nominal,
            // Half a period of slack absorbs normal compositor jitter.
            long_interval: nominal.mul_f64(1.5),
            // Two periods behind, with a floor for very high refresh rates.
            late: (nominal * 2).max(Duration::from_millis(8)),
            last_pts: None,
            first_pts: None,
            intervals_ns: Vec::new(),
            latencies_ns: Vec::new(),
            idle: GapStats::default(),
            stalls: GapStats::default(),
            late_frames: 0,
            out_of_order: 0,
        }
    }

    pub fn nominal_interval(&self) -> Duration {
        self.nominal
    }

    /// How early a frame may arrive relative to its pts: one refresh period,
    /// plus scheduling slack.
    fn ahead_tolerance_ns(&self) -> i64 {
        i64::try_from(nanos(self.nominal + Duration::from_millis(1))).unwrap_or(i64::MAX)
    }

    pub fn record(&mut self, t: FrameTiming) {
        let latency = signed_diff(t.arrival, t.pts);
        self.latencies_ns.push(latency);
        let is_late = latency > i64::try_from(nanos(self.late)).unwrap_or(i64::MAX);
        if is_late {
            self.late_frames += 1;
        }

        self.first_pts.get_or_insert(t.pts);
        if let Some(prev) = self.last_pts {
            match t.pts.checked_duration_since(prev) {
                Some(interval) => {
                    self.intervals_ns.push(nanos(interval));
                    if interval > self.long_interval {
                        // Time beyond the expected period is what the gap cost.
                        let excess = interval.saturating_sub(self.nominal);
                        if is_late || t.after_pool_starvation {
                            self.stalls.add(excess);
                        } else {
                            self.idle.add(excess);
                        }
                    }
                }
                None => self.out_of_order += 1,
            }
        }
        if self.last_pts.is_none_or(|prev| t.pts > prev) {
            self.last_pts = Some(t.pts);
        }
    }

    pub fn report(&self) -> CadenceReport {
        let mut intervals = self.intervals_ns.clone();
        intervals.sort_unstable();
        let mut latencies = self.latencies_ns.clone();
        latencies.sort_unstable();

        let span = match (self.first_pts, self.last_pts) {
            (Some(a), Some(b)) => b.saturating_duration_since(a),
            _ => Duration::ZERO,
        };
        let frames = self.latencies_ns.len() as u64;
        CadenceReport {
            frames,
            span_ms: ms(nanos(span)),
            average_fps: if span.is_zero() {
                0.0
            } else {
                (frames.saturating_sub(1)) as f64 / span.as_secs_f64()
            },
            nominal_interval_ms: ms(nanos(self.nominal)),
            interval_ms: Percentiles::of(&intervals).map(|p| p.map(ms)),
            idle_gaps: self.idle,
            stalls: self.stalls,
            late_frames: self.late_frames,
            late_threshold_ms: ms(nanos(self.late)),
            latency_ms: Percentiles::of(&latencies).map(|p| p.map(|v| v as f64 / 1e6)),
            ahead_of_pts: latencies
                .iter()
                .filter(|&&l| l < 0 && l >= -self.ahead_tolerance_ns())
                .count() as u64,
            clock_mismatches: latencies
                .iter()
                .filter(|&&l| l < -self.ahead_tolerance_ns() || l > CLOCK_MISMATCH_NS)
                .count() as u64,
            out_of_order: self.out_of_order,
        }
    }
}

/// Long intervals of one kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GapStats {
    pub count: u64,
    /// Time lost beyond one nominal period, summed over all gaps.
    pub total_ms: f64,
    pub longest_ms: f64,
}

impl GapStats {
    fn add(&mut self, excess: Duration) {
        let excess_ms = excess.as_secs_f64() * 1e3;
        self.count += 1;
        self.total_ms += excess_ms;
        self.longest_ms = self.longest_ms.max(excess_ms);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Percentiles<T> {
    pub min: T,
    pub p50: T,
    pub p95: T,
    pub p99: T,
    pub max: T,
}

impl<T: Copy> Percentiles<T> {
    /// Nearest-rank percentiles of an ascending slice.
    fn of(sorted: &[T]) -> Option<Self> {
        let at = |percent: usize| {
            let rank = (sorted.len() * percent).div_ceil(100);
            sorted[rank.clamp(1, sorted.len()) - 1]
        };
        Some(Self {
            min: *sorted.first()?,
            p50: at(50),
            p95: at(95),
            p99: at(99),
            max: *sorted.last()?,
        })
    }

    fn map<U>(self, f: impl Fn(T) -> U) -> Percentiles<U> {
        Percentiles {
            min: f(self.min),
            p50: f(self.p50),
            p95: f(self.p95),
            p99: f(self.p99),
            max: f(self.max),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CadenceReport {
    pub frames: u64,
    pub span_ms: f64,
    pub average_fps: f64,
    pub nominal_interval_ms: f64,
    pub interval_ms: Option<Percentiles<f64>>,
    /// Long intervals caused by static content: normal.
    pub idle_gaps: GapStats,
    /// Long intervals caused by the pipeline: frames held up or skipped.
    pub stalls: GapStats,
    pub late_frames: u64,
    pub late_threshold_ms: f64,
    /// `arrival - pts`, the capture-to-callback latency.
    pub latency_ms: Option<Percentiles<f64>>,
    /// Frames received before their pts, by less than one refresh period:
    /// expected, the compositor works ahead of the vsync it targets.
    pub ahead_of_pts: u64,
    /// Frames whose latency cannot come from one shared clock (more than a
    /// refresh period early, or more than a second late).
    pub clock_mismatches: u64,
    /// Frames whose pts was not after the previous one.
    pub out_of_order: u64,
}

/// A latency beyond this is a clock problem, not a slow pipeline.
const CLOCK_MISMATCH_NS: i64 = 1_000_000_000;

fn signed_diff(a: MonoTime, b: MonoTime) -> i64 {
    let d = i128::from(a.as_nanos()) - i128::from(b.as_nanos());
    i64::try_from(d).unwrap_or(if d < 0 { i64::MIN } else { i64::MAX })
}

fn nanos(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD_NS: u64 = 16_666_667;
    const PERIOD: i64 = 16_666_667;

    fn frame(pts_ns: u64, latency_ns: u64) -> FrameTiming {
        FrameTiming {
            pts: MonoTime::from_nanos(pts_ns),
            arrival: MonoTime::from_nanos(pts_ns + latency_ns),
            after_pool_starvation: false,
        }
    }

    fn analyzer() -> CadenceAnalyzer {
        CadenceAnalyzer::new(Duration::from_nanos(PERIOD_NS))
    }

    #[test]
    fn steady_stream_has_no_gaps() {
        let mut a = analyzer();
        for i in 0..121 {
            a.record(frame(i * PERIOD_NS, 2_000_000));
        }
        let r = a.report();
        assert_eq!(r.frames, 121);
        assert!((r.average_fps - 60.0).abs() < 0.01, "{}", r.average_fps);
        assert_eq!((r.idle_gaps.count, r.stalls.count, r.late_frames), (0, 0, 0));
        assert_eq!(r.latency_ms.unwrap().p50, 2.0);
    }

    #[test]
    fn static_screen_is_idle_not_a_stall() {
        let mut a = analyzer();
        a.record(frame(0, 1_000_000));
        // Nothing changed for 2 s, then a fresh frame.
        a.record(frame(2_000_000_000, 1_000_000));
        let r = a.report();
        assert_eq!(r.idle_gaps.count, 1);
        assert_eq!(r.stalls.count, 0);
        assert!((r.idle_gaps.total_ms - (2_000.0 - PERIOD_NS as f64 / 1e6)).abs() < 1e-6);
    }

    #[test]
    fn late_frame_after_gap_is_a_stall() {
        let mut a = analyzer();
        a.record(frame(0, 1_000_000));
        // Composed 100 ms later but delivered 80 ms after that: held up.
        a.record(frame(100_000_000, 80_000_000));
        let r = a.report();
        assert_eq!((r.idle_gaps.count, r.stalls.count, r.late_frames), (0, 1, 1));
    }

    #[test]
    fn pool_starvation_turns_a_gap_into_a_stall() {
        let mut a = analyzer();
        a.record(frame(0, 1_000_000));
        a.record(FrameTiming {
            after_pool_starvation: true,
            ..frame(50_000_000, 1_000_000)
        });
        assert_eq!(a.report().stalls.count, 1);
    }

    fn arriving(pts_ns: u64, latency_ns: i64) -> FrameTiming {
        FrameTiming {
            pts: MonoTime::from_nanos(pts_ns),
            arrival: MonoTime::from_nanos(pts_ns.saturating_add_signed(latency_ns)),
            after_pool_starvation: false,
        }
    }

    #[test]
    fn early_arrival_within_one_period_is_expected() {
        let mut a = analyzer();
        a.record(arriving(10 * PERIOD_NS, -5_000_000));
        a.record(arriving(11 * PERIOD_NS, -PERIOD));
        a.record(arriving(12 * PERIOD_NS, 1_000_000));
        let r = a.report();
        assert_eq!((r.ahead_of_pts, r.clock_mismatches), (2, 0));
        assert!(r.latency_ms.unwrap().min < 0.0);
    }

    #[test]
    fn clock_mismatch_and_reordering_are_visible() {
        let mut a = analyzer();
        a.record(arriving(100 * PERIOD_NS, -3 * PERIOD)); // three periods early
        a.record(arriving(101 * PERIOD_NS, 2_000_000_000)); // two seconds late
        a.record(arriving(99 * PERIOD_NS, 0));
        let r = a.report();
        assert_eq!((r.ahead_of_pts, r.clock_mismatches, r.out_of_order), (0, 2, 1));
    }

    #[test]
    fn empty_report() {
        let r = analyzer().report();
        assert_eq!(r.frames, 0);
        assert!(r.latency_ms.is_none() && r.interval_ms.is_none());
        assert_eq!(r.average_fps, 0.0);
    }
}
