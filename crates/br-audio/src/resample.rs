//! Plays samples very slightly faster or slower, to follow another clock.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// Samples on each side of the interpolated position.
pub const REACH: usize = 16;
const TAPS: usize = 2 * REACH;
const PHASES: usize = 256;

/// Windowed sinc, one row per fraction of a sample (and one more, to
/// interpolate towards).
fn kernel() -> &'static [[f32; TAPS]] {
    static KERNEL: OnceLock<Vec<[f32; TAPS]>> = OnceLock::new();
    KERNEL.get_or_init(|| {
        (0..=PHASES)
            .map(|p| {
                let fraction = p as f64 / PHASES as f64;
                let mut row = [0.0f64; TAPS];
                for (i, v) in row.iter_mut().enumerate() {
                    let x = i as f64 - (REACH as f64 - 1.0) - fraction;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (PI * x).sin() / (PI * x) };
                    let w = x / REACH as f64;
                    // Blackman.
                    let window = if w.abs() < 1.0 {
                        0.42 + 0.5 * (PI * w).cos() + 0.08 * (2.0 * PI * w).cos()
                    } else {
                        0.0
                    };
                    *v = sinc * window;
                }
                let sum: f64 = row.iter().sum();
                #[expect(clippy::cast_possible_truncation, reason = "f32 samples")]
                let row = row.map(|v| (v / sum) as f32);
                row
            })
            .collect()
    })
}

/// A stream of interleaved samples read at a varying step close to 1.
#[derive(Debug)]
pub struct Resampler {
    channels: usize,
    /// Starts `REACH - 1` samples before the position.
    input: Vec<f32>,
    /// Of the next output sample, after the first `REACH - 1` of `input`.
    position: f64,
}

impl Resampler {
    pub fn new(channels: usize) -> Self {
        let mut r = Self {
            channels: channels.max(1),
            input: Vec::new(),
            position: 0.0,
        };
        r.clear();
        r
    }

    /// Forgets everything pushed.
    pub fn clear(&mut self) {
        self.input.clear();
        self.input.resize((REACH - 1) * self.channels, 0.0);
        self.position = 0.0;
    }

    pub fn push(&mut self, samples: &[f32]) {
        self.input.extend_from_slice(samples);
    }

    /// Samples pushed and not reached yet.
    pub fn pending(&self) -> f64 {
        (self.input.len() / self.channels) as f64 - (REACH - 1) as f64 - self.position
    }

    /// Appends up to `limit` samples per channel, `step` input samples apart;
    /// returns how many there were enough input for.
    pub fn pull(&mut self, step: f64, limit: usize, out: &mut Vec<f32>) -> usize {
        let kernel = kernel();
        let frames = self.input.len() / self.channels;
        let mut made = 0;
        while made < limit {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a small positive position"
            )]
            let base = self.position as usize;
            if base + TAPS > frames {
                break;
            }
            let phase = (self.position - base as f64) * PHASES as f64;
            #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "0..PHASES")]
            let row = (phase as usize).min(PHASES - 1);
            #[expect(clippy::cast_possible_truncation, reason = "a fraction")]
            let blend = (phase - row as f64) as f32;
            for c in 0..self.channels {
                let mut sum = 0.0;
                for (i, (a, b)) in kernel[row].iter().zip(&kernel[row + 1]).enumerate() {
                    sum += self.input[(base + i) * self.channels + c] * (a + (b - a) * blend);
                }
                out.push(sum);
            }
            self.position += step;
            made += 1;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a small positive position"
        )]
        let used = (self.position as usize).min(frames);
        self.input.drain(..used * self.channels);
        self.position -= used as f64;
        made
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_of_one_changes_nothing_and_others_keep_the_shape() {
        let wave = |n: f64| (n * 0.3).sin();
        let input: Vec<f32> = (0..5000).map(|n| wave(f64::from(n)) as f32).collect();
        for step in [1.0, 1.001, 0.998] {
            let mut r = Resampler::new(1);
            let mut out = Vec::new();
            for block in input.chunks(480) {
                r.push(block);
                r.pull(step, usize::MAX, &mut out);
            }
            for (n, v) in out.iter().enumerate().skip(40) {
                let expected = wave(n as f64 * step) as f32;
                assert!((v - expected).abs() < 2e-3, "step {step}, {n}: {v} {expected}");
            }
            let consumed = out.len() as f64 * step + r.pending();
            assert!((consumed - 5000.0).abs() < 1e-6);
        }
    }
}
