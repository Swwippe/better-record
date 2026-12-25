//! Makes a recorded voice pleasant to listen to: no rumble, less mud, clearer
//! consonants, an even loudness, and quiet pauses.

use crate::mix::{BLOCK, VOICE};

const RATE: f32 = 48_000.0;
/// The loudness it aims for while someone speaks (RMS, about -20 dB), and how
/// much it may change it.
const LOUDNESS: f32 = 0.1;
const MIN_GAIN: f32 = 0.25;
const MAX_GAIN: f32 = 6.0;
/// Share of the way to the right gain made per block (10 ms): lower quickly,
/// raise slowly.
const LOWER: f32 = 0.08;
const RAISE: f32 = 0.012;
/// What is left of the sound in pauses, how long after a word they begin
/// (blocks), and how fast it goes there and back.
const PAUSE: f32 = 0.25;
const PAUSE_AFTER: u32 = 25;
const CLOSE: f32 = 0.06;
const OPEN: f32 = 0.6;

/// A second-order filter.
#[derive(Debug, Clone, Copy)]
struct Filter {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Filter {
    /// From the coefficients of the Audio EQ Cookbook.
    fn new(b: [f32; 3], a: [f32; 3]) -> Self {
        Self {
            b: b.map(|v| v / a[0]),
            a: [a[1] / a[0], a[2] / a[0]],
            z: [0.0; 2],
        }
    }

    fn angle(frequency: f32, q: f32) -> (f32, f32) {
        let (sin, cos) = (std::f32::consts::TAU * frequency / RATE).sin_cos();
        (cos, sin / (2.0 * q))
    }

    fn high_pass(frequency: f32) -> Self {
        let (cos, alpha) = Self::angle(frequency, std::f32::consts::FRAC_1_SQRT_2);
        let half = f32::midpoint(1.0, cos);
        Self::new([half, -2.0 * half, half], [1.0 + alpha, -2.0 * cos, 1.0 - alpha])
    }

    /// `decibels` more (or less) around `frequency`.
    fn bell(frequency: f32, q: f32, decibels: f32) -> Self {
        let (cos, alpha) = Self::angle(frequency, q);
        let a = 10.0_f32.powf(decibels / 40.0);
        Self::new(
            [1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a],
        )
    }

    fn run(&mut self, x: f32) -> f32 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Enhancer {
    filters: [Filter; 4],
    gain: f32,
    open: f32,
    silent: u32,
}

impl Enhancer {
    pub(crate) fn new() -> Self {
        Self {
            filters: [
                Filter::high_pass(85.0),
                Filter::bell(280.0, 1.0, -2.5),
                Filter::bell(3_800.0, 0.8, 3.5),
                Filter::bell(9_500.0, 0.8, 2.0),
            ],
            gain: 1.0,
            open: 1.0,
            silent: 0,
        }
    }

    pub(crate) fn process(&mut self, block: &mut [f32; BLOCK]) {
        for s in block.iter_mut() {
            *s = self.filters.iter_mut().fold(*s, |s, f| f.run(s));
        }
        let level = (block.iter().map(|s| s * s).sum::<f32>() / BLOCK as f32).sqrt();
        let before = self.gain * self.open;
        if level > VOICE {
            self.silent = 0;
            let right = (LOUDNESS / level).clamp(MIN_GAIN, MAX_GAIN);
            self.gain += (right - self.gain) * if right < self.gain { LOWER } else { RAISE };
        } else {
            self.silent = self.silent.saturating_add(1);
        }
        let (target, share) = if self.silent > PAUSE_AFTER {
            (PAUSE, CLOSE)
        } else {
            (1.0, OPEN)
        };
        self.open += (target - self.open) * share;
        let after = self.gain * self.open;
        for (i, s) in block.iter_mut().enumerate() {
            *s *= before + (after - before) * (i + 1) as f32 / BLOCK as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loudness of the last of `blocks` of a sine of this loudness.
    fn after(enhancer: &mut Enhancer, frequency: f32, loudness: f32, blocks: usize) -> f32 {
        let mut level = 0.0;
        for b in 0..blocks {
            let mut block = std::array::from_fn(|i| {
                let t = (b * BLOCK + i) as f32 / RATE;
                (t * frequency * std::f32::consts::TAU).sin() * loudness * std::f32::consts::SQRT_2
            });
            enhancer.process(&mut block);
            level = (block.iter().map(|s| s * s).sum::<f32>() / BLOCK as f32).sqrt();
        }
        level
    }

    #[test]
    fn quiet_and_loud_voices_end_up_alike() {
        let [quiet, loud] = [0.03, 0.3].map(|l| after(&mut Enhancer::new(), 1000.0, l, 600));
        assert!(
            (quiet - LOUDNESS).abs() < 0.015 && (loud - LOUDNESS).abs() < 0.015,
            "{quiet} {loud}"
        );
    }

    #[test]
    fn rumble_and_pauses_are_quieter() {
        let rumble = after(&mut Enhancer::new(), 30.0, 0.05, 50);
        assert!(rumble < 0.05 * 0.2, "{rumble}");
        let mut e = Enhancer::new();
        after(&mut e, 1000.0, 0.1, 300);
        let pause = after(&mut e, 1000.0, 0.004, 200);
        assert!(pause < 0.004 * 0.4, "{pause}");
    }
}
