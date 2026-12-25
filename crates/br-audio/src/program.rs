//! The sound of the edited video: the mix, cut and sped up like the picture.

use br_project::Timeline;
use br_project::schema::AudioStyle;
use br_project::timeline::Span;

use crate::mix::{Mixer, Tracks};
use crate::stretch::Stretcher;
use crate::{AudioError, frame_of, signed};

/// Each side of a cut is faded over this many samples (5 ms), so that it does
/// not click.
const FADE: i64 = 240;

/// A clip being played.
#[derive(Debug)]
struct Playing {
    /// Where it starts and ends in the edited video.
    start: i64,
    end: i64,
    /// Whether the sound is interrupted at each end.
    cut: (bool, bool),
    stretcher: Option<Stretcher>,
}

/// Reads the edited video's sound forward from a position.
#[derive(Debug)]
pub struct Program {
    spans: Vec<Span>,
    mixer: Mixer,
    playing: Option<Playing>,
    /// Of the next sample, in the edited video.
    position: i64,
    /// Samples made and not read yet, from `position`.
    ready: Vec<f32>,
}

impl Program {
    pub fn open(tracks: &Tracks, style: AudioStyle, timeline: &Timeline) -> Result<Self, AudioError> {
        Ok(Self {
            mixer: Mixer::open(tracks, style)?,
            spans: joined(timeline),
            playing: None,
            position: 0,
            ready: Vec::new(),
        })
    }

    pub fn set_style(&mut self, style: AudioStyle) {
        self.mixer.set_style(style);
    }

    pub fn position(&self) -> i64 {
        self.position
    }

    /// The next sample read is the one at `position` of the edited video.
    pub fn seek(&mut self, position: i64) {
        self.position = position.max(0);
        self.playing = None;
        self.ready.clear();
    }

    /// Fills `out` (interleaved stereo); silence after the end.
    pub fn read(&mut self, out: &mut [f32]) -> Result<(), AudioError> {
        while self.ready.len() < out.len() {
            self.make()?;
        }
        out.copy_from_slice(&self.ready[..out.len()]);
        self.ready.drain(..out.len());
        self.position += signed(out.len() / 2);
        Ok(())
    }

    /// Adds some samples to `ready`.
    fn make(&mut self) -> Result<(), AudioError> {
        let at = self.position + signed(self.ready.len() / 2);
        if self.playing.as_ref().is_none_or(|p| at >= p.end) && !self.enter(at)? {
            self.ready.resize(self.ready.len() + 960, 0.0);
            return Ok(());
        }
        let Some(p) = &mut self.playing else { return Ok(()) };
        let from = self.ready.len();
        match &mut p.stretcher {
            Some(s) => s.next(&mut self.mixer, &mut self.ready)?,
            None => self.mixer.next_block(&mut self.ready)?,
        }
        // Not past the clip's end.
        let keep = usize::try_from(p.end - at).unwrap_or(0) * 2;
        self.ready.truncate((from + keep).min(self.ready.len()));
        for (i, frame) in self.ready[from..].chunks_exact_mut(2).enumerate() {
            let t = at + signed(i);
            let left = if p.cut.0 { t - p.start } else { FADE };
            let right = if p.cut.1 { p.end - 1 - t } else { FADE };
            let edge = left.min(right);
            if edge < FADE {
                let gain = edge as f32 / FADE as f32;
                frame[0] *= gain;
                frame[1] *= gain;
            }
        }
        Ok(())
    }

    /// Starts the clip that plays at `at`. `false` after the last one.
    fn enter(&mut self, at: i64) -> Result<bool, AudioError> {
        let Some(index) = self.spans.iter().position(|s| at < frame_of(s.end)) else {
            self.playing = None;
            return Ok(false);
        };
        let span = self.spans[index];
        let start = frame_of(span.start);
        #[expect(clippy::cast_possible_truncation, reason = "a sample position")]
        let source = frame_of(span.src_in) + ((at - start) as f64 * span.speed).round() as i64;
        self.mixer.seek(source)?;
        self.playing = Some(Playing {
            start,
            end: frame_of(span.end),
            cut: (index > 0, index + 1 < self.spans.len()),
            stretcher: (span.speed != 1.0).then(|| Stretcher::new(span.speed, source)),
        });
        Ok(true)
    }

    /// Samples of the whole edited video.
    pub fn frames(&self) -> i64 {
        self.spans.last().map_or(0, |s| frame_of(s.end))
    }
}

/// The spans of `timeline`; those that only a split separates are one, so
/// that the split is not heard.
fn joined(timeline: &Timeline) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    for s in timeline.spans() {
        match spans.last_mut() {
            Some(last) if last.src_out == s.src_in && last.speed == s.speed => {
                last.src_out = s.src_out;
                last.end = s.end;
            }
            _ => spans.push(*s),
        }
    }
    spans
}
