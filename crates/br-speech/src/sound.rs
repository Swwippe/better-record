//! What the model listens to: 16 kHz, one channel, in pieces cut where
//! nobody speaks.

use br_audio::wav::WavReader;
use br_audio::{AudioError, SAMPLE_RATE};

/// Of the model.
pub(crate) const RATE: usize = 16_000;
const STEP: usize = SAMPLE_RATE as usize / RATE;
/// A piece holds this long at most: an hour of sound would fill the memory.
const PIECE: usize = 300 * RATE;
/// It is cut at the quietest moment of its last seconds.
const SEARCH: usize = 25 * RATE;
/// Loudness is measured over 30 ms.
const FRAME: usize = 480;
/// Quieter than this, nobody speaks (about -52 dB).
const FLOOR: f32 = 0.0025;
/// How much louder than the background a voice is.
const OVER_NOISE: f32 = 2.5;
/// Frames without a voice that separate two sentences (0.6 s).
const APART: usize = 20;
/// Fewer frames with a voice than this belong to another line (0.4 s).
const LEFTOVER: usize = 13;
/// Low-pass before one sample in three is kept.
const TAPS: usize = 48;

/// A part of the track.
pub(crate) struct Piece {
    /// Its first sample, at [`RATE`].
    pub(crate) start: usize,
    pub(crate) samples: Vec<f32>,
}

pub(crate) struct Pieces {
    wav: WavReader,
    filter: [f32; TAPS],
    /// Samples at [`RATE`] in the track.
    pub(crate) length: usize,
    at: usize,
}

impl Pieces {
    pub(crate) fn new(wav: WavReader) -> Self {
        let length = usize::try_from(wav.frames()).unwrap_or(usize::MAX) / STEP;
        Self {
            wav,
            filter: low_pass(),
            length,
            at: 0,
        }
    }

    pub(crate) fn next(&mut self) -> Result<Option<Piece>, AudioError> {
        if self.at >= self.length {
            return Ok(None);
        }
        let start = self.at;
        let mut samples = self.read(start, PIECE.min(self.length - start))?;
        if start + samples.len() < self.length {
            let from = samples.len().saturating_sub(SEARCH);
            let quietest = levels(&samples[from..])
                .into_iter()
                .enumerate()
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((frame, _)) = quietest {
                samples.truncate(from + frame * FRAME + FRAME / 2);
            }
        }
        self.at = start + samples.len();
        Ok(Some(Piece { start, samples }))
    }

    fn read(&mut self, start: usize, count: usize) -> Result<Vec<f32>, AudioError> {
        const BLOCK: usize = 16_000;
        let channels = usize::from(self.wav.channels());
        let mut out = Vec::with_capacity(count);
        let mut raw = Vec::new();
        let mut mono = Vec::new();
        while out.len() < count {
            let n = BLOCK.min(count - out.len());
            let middle = i64::try_from((start + out.len()) * STEP).unwrap_or(i64::MAX);
            let first = middle.saturating_sub_unsigned((TAPS / 2) as u64);
            raw.resize((n * STEP + TAPS) * channels, 0.0);
            self.wav.read(first, &mut raw)?;
            mono.clear();
            mono.extend(
                raw.chunks_exact(channels)
                    .map(|c| c.iter().sum::<f32>() / channels as f32),
            );
            out.extend((0..n).map(|i| {
                let window = &mono[i * STEP..i * STEP + TAPS];
                window.iter().zip(&self.filter).map(|(s, f)| s * f).sum::<f32>()
            }));
        }
        Ok(out)
    }
}

/// A windowed sinc that keeps what is below 7 kHz.
fn low_pass() -> [f32; TAPS] {
    let cutoff = 7_000.0 / SAMPLE_RATE as f32;
    let mut taps: [f32; TAPS] = std::array::from_fn(|i| {
        let t = i as f32 - TAPS as f32 / 2.0;
        let x = std::f32::consts::TAU * cutoff * t;
        let sinc = if t == 0.0 { 1.0 } else { x.sin() / x };
        let w = std::f32::consts::TAU * i as f32 / TAPS as f32;
        sinc * (0.42 - 0.5 * w.cos() + 0.08 * (2.0 * w).cos())
    });
    let sum: f32 = taps.iter().sum();
    for t in &mut taps {
        *t /= sum;
    }
    taps
}

fn levels(samples: &[f32]) -> Vec<f32> {
    samples
        .chunks(FRAME)
        .map(|f| (f.iter().map(|s| s * s).sum::<f32>() / f.len() as f32).sqrt())
        .collect()
}

/// Where someone may be speaking.
pub(crate) struct Voices(Vec<bool>);

impl Voices {
    pub(crate) fn new(samples: &[f32]) -> Self {
        let levels = levels(samples);
        let mut sorted = levels.clone();
        sorted.sort_by(f32::total_cmp);
        let noise = sorted.get(sorted.len() / 10).copied().unwrap_or(0.0);
        // A track that is loud throughout has no background to compare with.
        let threshold = (noise * OVER_NOISE).clamp(FLOOR, 0.03);
        Self(levels.iter().map(|l| *l > threshold).collect())
    }

    /// The model makes up sentences for silences: there must be some voice
    /// (a tenth of a second) between these samples.
    pub(crate) fn between(&self, start: usize, end: usize) -> bool {
        let (from, to) = (start / FRAME, end.div_ceil(FRAME).min(self.0.len()));
        self.0
            .get(from..to)
            .is_some_and(|f| f.iter().filter(|v| **v).count() >= 4)
    }

    /// The first and last voice between these samples. The end of the words
    /// before, or the start of those after, is left out when a silence
    /// separates it from the rest.
    pub(crate) fn trim(&self, start: usize, end: usize) -> (usize, usize) {
        let (from, to) = (start / FRAME, end.div_ceil(FRAME).min(self.0.len()));
        // Stretches of voice (first and last frame, frames with a voice).
        let mut parts: Vec<(usize, usize, usize)> = Vec::new();
        for frame in (from..to).filter(|f| self.0[*f]) {
            match parts.last_mut() {
                Some((_, last, count)) if frame - *last < APART => (*last, *count) = (frame, *count + 1),
                _ => parts.push((frame, frame, 1)),
            }
        }
        let mut parts = &parts[..];
        while let [(.., first), rest @ ..] = parts
            && !rest.is_empty()
            && *first < LEFTOVER
        {
            parts = rest;
        }
        while let [rest @ .., (.., last)] = parts
            && !rest.is_empty()
            && *last < LEFTOVER
        {
            parts = rest;
        }
        match (parts.first(), parts.last()) {
            (Some((first, ..)), Some((_, last, _))) => (first * FRAME, (last + 1) * FRAME),
            _ => (start, end),
        }
    }
}

#[cfg(test)]
mod tests {
    use br_audio::wav::WavWriter;

    use super::*;

    fn tone(hz: f32, seconds: usize) -> Vec<f32> {
        (0..seconds * SAMPLE_RATE as usize)
            .flat_map(|n| [(n as f32 / SAMPLE_RATE as f32 * hz * std::f32::consts::TAU).sin() * 0.5; 2])
            .collect()
    }

    #[test]
    fn a_voice_passes_and_what_would_fold_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let heard = |hz| {
            let path = dir.path().join(format!("{hz}.wav"));
            let mut w = WavWriter::create(&path, 2).unwrap();
            w.write(&tone(hz, 1)).unwrap();
            drop(w);
            let piece = Pieces::new(WavReader::open(&path).unwrap()).next().unwrap().unwrap();
            assert_eq!((piece.start, piece.samples.len()), (0, RATE));
            levels(&piece.samples[2000..14_000])[3]
        };
        assert!((heard(1000.0) - 0.3535).abs() < 0.01, "{}", heard(1000.0));
        assert!(heard(12_000.0) < 0.001, "{}", heard(12_000.0));
    }

    #[test]
    fn the_end_of_the_sentence_before_is_left_out() {
        let tenth = |tenths: usize| tenths * RATE / 10 / FRAME;
        let voices = Voices(
            (0..tenth(80))
                .map(|f| f < tenth(2) || (tenth(40)..tenth(60)).contains(&f) || f == tenth(70))
                .collect(),
        );
        let (start, end) = voices.trim(0, 8 * RATE);
        assert_eq!((start / FRAME, end / FRAME), (tenth(40), tenth(60)));
        // Alone, it is what is said.
        assert_eq!(voices.trim(0, 2 * RATE), (0, tenth(2) * FRAME));
    }

    #[test]
    fn a_long_track_is_cut_in_a_silence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.wav");
        let mut w = WavWriter::create(&path, 2).unwrap();
        for part in 0..32 {
            // Silent from 290 s to 300 s.
            let sound = tone(if part == 29 { 0.0 } else { 440.0 }, 10);
            w.write(&sound).unwrap();
        }
        drop(w);
        let mut pieces = Pieces::new(WavReader::open(&path).unwrap());
        let first = pieces.next().unwrap().unwrap();
        assert!(
            (290 * RATE..=300 * RATE).contains(&first.samples.len()),
            "{}",
            first.samples.len()
        );
        let second = pieces.next().unwrap().unwrap();
        assert_eq!(second.start, first.samples.len());
        assert_eq!(second.start + second.samples.len(), 320 * RATE);
        assert!(pieces.next().unwrap().is_none());

        let voices = Voices::new(&first.samples);
        assert!(voices.between(0, RATE));
        assert!(!voices.between(291 * RATE, first.samples.len()));
        let (_, end) = voices.trim(289 * RATE, first.samples.len());
        assert!(end.abs_diff(290 * RATE) <= 2 * FRAME, "{end}");
    }
}
