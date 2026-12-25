//! Faster or slower sound at the same pitch (WSOLA: overlapping pieces of
//! the original, each shifted a little to continue the previous one).

use crate::mix::{BLOCK, Mixer};
use crate::{AudioError, signed};

/// Pieces overlap by half: 20 ms of every 40 ms.
const HOP: usize = 960;
/// How far a piece may be moved, each way (10 ms): a period of a low voice.
const SEARCH: i64 = 480;

/// The mixed sound, kept around the position being read.
#[derive(Debug)]
struct Window {
    start: i64,
    samples: Vec<f32>,
}

impl Window {
    /// Drops what is before `from`, and reads up to `to`.
    fn cover(&mut self, mixer: &mut Mixer, from: i64, to: i64) -> Result<(), AudioError> {
        while self.end() < to {
            mixer.next_block(&mut self.samples)?;
        }
        let old = usize::try_from(from - self.start).unwrap_or(0) * 2;
        // In large steps: each moves what is kept.
        if old > 32 * BLOCK {
            self.samples.drain(..old.min(self.samples.len()));
            self.start = from;
        }
        Ok(())
    }

    fn end(&self) -> i64 {
        self.start + signed(self.samples.len() / 2)
    }

    fn slice(&self, from: i64, frames: usize) -> &[f32] {
        let at = usize::try_from(from - self.start).unwrap_or(0) * 2;
        self.samples.get(at..at + frames * 2).unwrap_or(&[])
    }
}

#[derive(Debug)]
pub(crate) struct Stretcher {
    speed: f64,
    /// Where the clip starts in the recording.
    origin: i64,
    window: Window,
    /// Pieces made since `origin`.
    pieces: i64,
    /// Where the last piece was taken from.
    last: Option<i64>,
}

impl Stretcher {
    /// Starts at `origin`, where `mixer` is.
    pub(crate) fn new(speed: f64, origin: i64) -> Self {
        Self {
            speed,
            origin,
            window: Window {
                start: origin,
                samples: Vec::new(),
            },
            pieces: 0,
            last: None,
        }
    }

    /// Appends [`HOP`] stereo samples.
    pub(crate) fn next(&mut self, mixer: &mut Mixer, out: &mut Vec<f32>) -> Result<(), AudioError> {
        #[expect(clippy::cast_possible_truncation, reason = "a sample position")]
        let ideal = self.origin + (self.pieces as f64 * HOP as f64 * self.speed).round() as i64;
        let hop = signed(HOP);
        let earliest = self.last.map_or(ideal, |l| l.min(ideal - SEARCH));
        let latest = self.last.map_or(ideal, |l| (l + hop).max(ideal + SEARCH)) + 2 * hop;
        self.window.cover(mixer, earliest, latest)?;
        let Some(last) = self.last else {
            out.extend_from_slice(self.window.slice(ideal, HOP));
            self.last = Some(ideal);
            self.pieces += 1;
            return Ok(());
        };
        // What followed the last piece in the original: fades out while the
        // new piece, chosen to look like it, fades in.
        let natural = last + hop;
        let chosen = self.best(natural, ideal);
        let (a, b) = (self.window.slice(natural, HOP), self.window.slice(chosen, HOP));
        for (i, (a, b)) in a.chunks_exact(2).zip(b.chunks_exact(2)).enumerate() {
            let t = (i as f32 + 0.5) / HOP as f32;
            let fade = 0.5 - 0.5 * (t * std::f32::consts::PI).cos();
            out.push(a[0] + (b[0] - a[0]) * fade);
            out.push(a[1] + (b[1] - a[1]) * fade);
        }
        self.last = Some(chosen);
        self.pieces += 1;
        Ok(())
    }

    /// The position within `SEARCH` of `ideal` that looks most like `natural`.
    fn best(&self, natural: i64, ideal: i64) -> i64 {
        if (natural - ideal).abs() <= SEARCH {
            return natural;
        }
        let score = |at: i64, every: usize| {
            let (a, b) = (self.window.slice(natural, HOP), self.window.slice(at, HOP));
            let (mut product, mut energy) = (0.0f32, 1e-6f32);
            for (a, b) in a.chunks_exact(2).zip(b.chunks_exact(2)).step_by(every) {
                let (a, b) = (a[0] + a[1], b[0] + b[1]);
                product += a * b;
                energy += b * b;
            }
            product / energy.sqrt()
        };
        let find = |range: std::ops::RangeInclusive<i64>, step: usize, every: usize| {
            range
                .step_by(step)
                .map(|at| (score(at, every), at))
                .fold((f32::MIN, ideal), |best, s| if s.0 > best.0 { s } else { best })
                .1
        };
        // Roughly, then precisely.
        let rough = find(ideal - SEARCH..=ideal + SEARCH, 8, 8);
        find((rough - 8).max(ideal - SEARCH)..=(rough + 8).min(ideal + SEARCH), 1, 2)
    }
}
