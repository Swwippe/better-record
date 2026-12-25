use std::time::{Duration, Instant};

use serde::Serialize;

const REPORT_PERIOD: Duration = Duration::from_millis(500);
/// A frame interval longer than this multiple of the median counts as a hitch.
const HITCH_FACTOR: f32 = 1.5;

/// Snapshot sent to the frontend every [`REPORT_PERIOD`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsReport {
    pub fps: f32,
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
    pub max_ms: f32,
    pub hitches: u32,
    /// Frames presented with a size that had already been superseded by a resize.
    pub stale_frames: u32,
    /// Synchronous resizes where the render thread missed the deadline.
    pub sync_timeouts: u32,
    pub configures: u32,
    pub device_recoveries: u32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub adapter: String,
    pub present_mode: String,
}

#[derive(Debug, Clone, Default)]
pub struct StaticInfo {
    pub adapter: String,
    pub present_mode: String,
}

pub struct FrameStats {
    window_start: Instant,
    last_present: Option<Instant>,
    intervals_ms: Vec<f32>,
    stale_frames: u32,
    configures: u32,
}

impl FrameStats {
    pub fn new(now: Instant) -> Self {
        Self {
            window_start: now,
            last_present: None,
            intervals_ms: Vec::with_capacity(256),
            stale_frames: 0,
            configures: 0,
        }
    }

    pub fn on_present(&mut self, now: Instant, stale: bool) {
        if let Some(prev) = self.last_present {
            self.intervals_ms.push((now - prev).as_secs_f32() * 1_000.0);
        }
        self.last_present = Some(now);
        if stale {
            self.stale_frames += 1;
        }
    }

    pub fn on_configure(&mut self) {
        self.configures += 1;
    }

    /// Forget the last present time so that an intentional pause (hidden,
    /// minimized, occluded) is not reported as a hitch.
    pub fn break_cadence(&mut self) {
        self.last_present = None;
    }

    pub fn due(&self, now: Instant) -> bool {
        now - self.window_start >= REPORT_PERIOD
    }

    /// Builds the report for the elapsed window and starts a new one.
    /// `sync_timeouts` and `device_recoveries` are owned by other threads and passed in.
    pub fn take_report(
        &mut self,
        now: Instant,
        info: &StaticInfo,
        size: (u32, u32),
        scale: f64,
        sync_timeouts: u32,
        device_recoveries: u32,
    ) -> StatsReport {
        let mut sorted = std::mem::take(&mut self.intervals_ms);
        sorted.sort_by(f32::total_cmp);
        let total_ms: f32 = sorted.iter().sum();
        let p50 = percentile(&sorted, 0.50);
        let report = StatsReport {
            fps: if total_ms > 0.0 { sorted.len() as f32 * 1_000.0 / total_ms } else { 0.0 },
            p50_ms: p50,
            p95_ms: percentile(&sorted, 0.95),
            p99_ms: percentile(&sorted, 0.99),
            max_ms: sorted.last().copied().unwrap_or(0.0),
            hitches: sorted.iter().filter(|&&v| v > p50 * HITCH_FACTOR).count() as u32,
            stale_frames: std::mem::take(&mut self.stale_frames),
            sync_timeouts,
            configures: std::mem::take(&mut self.configures),
            device_recoveries,
            width: size.0,
            height: size.1,
            scale,
            adapter: info.adapter.clone(),
            present_mode: info.present_mode.clone(),
        };
        sorted.clear();
        self.intervals_ms = sorted;
        self.window_start = now;
        report
    }
}

/// Nearest-rank percentile over an ascending slice.
fn percentile(sorted: &[f32], q: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (q * sorted.len() as f32).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentile_nearest_rank() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(percentile(&v, 0.50), 5.0);
        assert_eq!(percentile(&v, 0.95), 10.0);
        assert_eq!(percentile(&[], 0.5), 0.0);
    }

    #[test]
    fn report_counts_hitches_and_resets() {
        let t0 = Instant::now();
        let mut s = FrameStats::new(t0);
        let mut t = t0;
        for i in 0..10 {
            t += Duration::from_micros(if i == 5 { 50_000 } else { 16_667 });
            s.on_present(t, i == 3);
        }
        let r = s.take_report(t, &StaticInfo::default(), (1, 1), 1.0, 0, 0);
        assert_eq!(r.hitches, 1);
        assert_eq!(r.stale_frames, 1);
        let r2 = s.take_report(t, &StaticInfo::default(), (1, 1), 1.0, 0, 0);
        assert_eq!(r2.stale_frames, 0);
        assert_eq!(r2.fps, 0.0);
    }
}
