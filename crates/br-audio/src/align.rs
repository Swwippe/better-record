//! Puts what a sound device delivers on the recording's timeline.
//!
//! A device has its own clock, a little faster or slower than the computer's
//! (seconds per day, a tenth of a second per hour), stops delivering while
//! nothing plays, and may be unplugged. Its packets carry the computer's
//! time, so each one says where it belongs.

use crate::resample::{REACH, Resampler};
use crate::signed;

/// A packet further than this from where the previous one ended (20 ms) is
/// placed exactly, with silence before it or its start dropped.
const GAP: f64 = 960.0;
/// Smaller differences are corrected over about this many samples (2 s)...
const CORRECTION: f64 = 96_000.0;
/// ...by changing the speed by less than what can be heard.
const MAX_CHANGE: f64 = 0.002;
/// Share of a new packet in the measured difference: packet times jitter.
const SMOOTHING: f64 = 0.05;

#[derive(Debug)]
pub struct Aligner {
    channels: usize,
    resampler: Resampler,
    /// Samples per channel given out: the next one's position.
    written: i64,
    /// Whether the next packet should continue the previous one.
    flowing: bool,
    /// Measured lateness of the output, in samples.
    error: f64,
}

impl Aligner {
    pub fn new(channels: usize) -> Self {
        Self {
            channels: channels.max(1),
            resampler: Resampler::new(channels),
            written: 0,
            flowing: false,
            error: 0.0,
        }
    }

    pub fn written(&self) -> i64 {
        self.written
    }

    /// Where the next packet starts if the device misses nothing.
    fn expected(&self) -> f64 {
        self.written as f64 + if self.flowing { self.resampler.pending() } else { 0.0 }
    }

    /// Adds a packet whose first sample is at `position` (negative before the
    /// recording; `None` when the device does not know), and appends what can
    /// be written to `out`.
    pub fn push(&mut self, position: Option<f64>, mut samples: &[f32], out: &mut Vec<f32>) {
        let off = position.map_or(0.0, |p| p - self.expected());
        if !self.flowing || off.abs() > GAP {
            // (Re)start exactly at the packet.
            self.end_flow(out);
            #[expect(clippy::cast_possible_truncation, reason = "a sample position")]
            let gap = position.map_or(0, |p| p.round() as i64 - self.written);
            if gap > 0 {
                self.silence(gap, out);
            } else {
                let late = usize::try_from(gap.unsigned_abs()).unwrap_or(usize::MAX);
                let skip = late.saturating_mul(self.channels).min(samples.len());
                samples = &samples[skip..];
                if samples.is_empty() {
                    return;
                }
            }
            self.flowing = true;
            self.error = 0.0;
        } else {
            self.error += (off - self.error) * SMOOTHING;
        }
        self.resampler.push(samples);
        let step = 1.0 - (self.error / CORRECTION).clamp(-MAX_CHANGE, MAX_CHANGE);
        self.written += signed(self.resampler.pull(step, usize::MAX, out));
    }

    /// The device delivers nothing: silence up to `position`.
    pub fn fill_to(&mut self, position: i64, out: &mut Vec<f32>) {
        if position > self.written {
            self.end_flow(out);
            self.silence(position - self.written, out);
        }
    }

    /// Gives out the samples still held for interpolation.
    fn end_flow(&mut self, out: &mut Vec<f32>) {
        if std::mem::take(&mut self.flowing) {
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a few samples")]
            let held = self.resampler.pending().round().max(0.0) as usize;
            self.resampler.push(&vec![0.0; (REACH + 1) * self.channels]);
            self.written += signed(self.resampler.pull(1.0, held, out));
        }
        self.resampler.clear();
    }

    fn silence(&mut self, frames: i64, out: &mut Vec<f32>) {
        let count = usize::try_from(frames.max(0)).unwrap_or(0);
        out.resize(out.len() + count * self.channels, 0.0);
        self.written += frames.max(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tone as the timeline should have it.
    fn tone(position: f64) -> f64 {
        (position * 0.05).sin() * 0.5
    }

    #[test]
    fn a_drifting_device_stays_aligned() {
        // Its samples are 300 ppm too close: 1 s per hour, far worse than real.
        let rate = 1.0003;
        let mut a = Aligner::new(1);
        let mut out = Vec::new();
        let packets = 6000; // one minute
        for p in 0..packets {
            let first = f64::from(p * 480);
            let samples: Vec<f32> = (0..480).map(|i| tone((first + f64::from(i)) / rate) as f32).collect();
            // Packet times shake by a millisecond.
            let jitter = f64::from((p * 7919) % 97 - 48);
            a.push(Some(first / rate + jitter), &samples, &mut out);
        }
        let end = f64::from(packets * 480) / rate;
        assert!((a.expected() - end).abs() < 200.0, "{} {end}", a.expected());
        assert_eq!(signed(out.len()), a.written());
        // The lag of the end of the output, by comparing with the tone.
        let from = out.len() - 20_000;
        let best = (-200..=200)
            .min_by_key(|lag| {
                let e: f64 = (from..from + 5000)
                    .map(|n| (f64::from(out[n]) - tone(n as f64 + f64::from(*lag))).powi(2))
                    .sum();
                (e * 1e6) as i64
            })
            .unwrap();
        assert!(best < 130 && best > -130, "{best} samples off");
        // No clicks: a sample never jumps.
        let jump = out
            .windows(2)
            .skip(100)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.03, "{jump}");
    }

    #[test]
    fn silence_fills_gaps_and_early_samples_are_dropped() {
        let mut a = Aligner::new(2);
        let mut out = Vec::new();
        // Starts 100 samples before the recording.
        a.push(Some(-100.0), &[0.5; 2 * 480], &mut out);
        // Nothing plays for a while.
        a.fill_to(5000, &mut out);
        assert_eq!((a.written(), out.len()), (5000, 10_000));
        assert!((out[2 * 200] - 0.5).abs() < 1e-3);
        assert!(out[2 * 400..].iter().all(|s| s.abs() < 1e-6));
        a.push(Some(9000.0), &[0.25; 2 * 4800], &mut out);
        a.fill_to(20_000, &mut out);
        assert_eq!(out.len(), 40_000);
        assert!(out[2 * 5000..2 * 8980].iter().all(|s| *s == 0.0));
        assert!((out[2 * 9100] - 0.25).abs() < 1e-3);
        assert!((out[2 * 13_700 + 1] - 0.25).abs() < 1e-3);
        assert!(out[2 * 13_840..].iter().all(|s| s.abs() < 1e-6));
        // What overlaps what is written already is dropped.
        a.push(Some(10_000.0), &[1.0; 2 * 480], &mut out);
        assert_eq!(a.written(), 20_000);
    }
}
