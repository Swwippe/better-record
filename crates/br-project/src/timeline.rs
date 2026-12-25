//! The edited video as seen by a viewer: the clips one after the other, each
//! at its own speed, and how its times map to those of the recording.

use br_core::MediaTime;

use crate::ids::SegmentId;
use crate::schema::Clip;

/// A clip and where it plays.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    /// Times in the edited video.
    pub start: MediaTime,
    pub end: MediaTime,
    /// Times in the recording.
    pub src_in: MediaTime,
    pub src_out: MediaTime,
    pub speed: f64,
}

impl Span {
    fn source(&self, time: MediaTime) -> MediaTime {
        let t = self.src_in.as_nanos() + scale(time.as_nanos() - self.start.as_nanos(), self.speed);
        MediaTime::from_nanos(t.clamp(self.src_in.as_nanos(), self.src_out.as_nanos()))
    }

    fn output(&self, time: MediaTime) -> MediaTime {
        let t = self.start.as_nanos() + scale(time.as_nanos() - self.src_in.as_nanos(), 1.0 / self.speed);
        MediaTime::from_nanos(t.clamp(self.start.as_nanos(), self.end.as_nanos()))
    }
}

/// The clips of one segment. Never empty: without clips, all of it plays.
#[derive(Debug, Clone, PartialEq)]
pub struct Timeline {
    spans: Vec<Span>,
}

impl Timeline {
    /// `duration` is the segment's, which plays whole when it has no clip.
    pub fn new(clips: &[Clip], segment: SegmentId, duration: MediaTime) -> Self {
        let mut spans: Vec<Span> = Vec::new();
        let mut at = MediaTime::ZERO;
        let mut add = |src_in: MediaTime, src_out: MediaTime, speed: f64| {
            let length = scale(src_out.as_nanos() - src_in.as_nanos(), 1.0 / speed).max(1);
            let end = MediaTime::from_nanos(at.as_nanos() + length);
            spans.push(Span {
                start: at,
                end,
                src_in,
                src_out,
                speed,
            });
            at = end;
        };
        for c in clips {
            if c.segment == segment && c.src_in < c.src_out && c.speed.is_finite() && c.speed > 0.0 {
                add(c.src_in, c.src_out, c.speed);
            }
        }
        if spans.is_empty() {
            spans.push(Span {
                start: MediaTime::ZERO,
                end: duration.max(MediaTime::from_nanos(1)),
                src_in: MediaTime::ZERO,
                src_out: duration.max(MediaTime::from_nanos(1)),
                speed: 1.0,
            });
        }
        Self { spans }
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Of the edited video.
    pub fn duration(&self) -> MediaTime {
        self.spans.last().map_or(MediaTime::ZERO, |s| s.end)
    }

    /// Index of the span playing at `time`: the first before the start, the
    /// last at the end and after.
    pub fn index_at(&self, time: MediaTime) -> usize {
        self.spans
            .partition_point(|s| s.end <= time)
            .min(self.spans.len().saturating_sub(1))
    }

    /// The moment of the recording shown at `time` of the edited video.
    pub fn to_source(&self, time: MediaTime) -> MediaTime {
        self.spans
            .get(self.index_at(time))
            .map_or(MediaTime::ZERO, |s| s.source(time))
    }

    /// When `time` of the recording is shown. A moment that was cut out gives
    /// the start of what follows it (or the end of the video).
    pub fn to_output(&self, time: MediaTime) -> MediaTime {
        if let Some(s) = self.spans.iter().find(|s| s.src_in <= time && time < s.src_out) {
            return s.output(time);
        }
        self.spans
            .iter()
            .filter(|s| s.src_in > time)
            .min_by_key(|s| s.src_in)
            .map_or_else(|| self.duration(), |s| s.start)
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "exact to the nanosecond for recordings under 104 days"
)]
fn scale(nanos: i64, by: f64) -> i64 {
    if by == 1.0 {
        nanos
    } else {
        (nanos as f64 * by).round() as i64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ItemId;

    fn t(ms: i64) -> MediaTime {
        MediaTime::from_nanos(ms * 1_000_000)
    }

    fn clip(src_in: i64, src_out: i64, speed: f64) -> Clip {
        Clip {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            src_in: t(src_in),
            src_out: t(src_out),
            speed,
        }
    }

    fn timeline(clips: &[Clip]) -> Timeline {
        Timeline::new(clips, SegmentId::from_index(0), t(10_000))
    }

    #[test]
    fn without_clips_everything_plays() {
        let all = timeline(&[]);
        assert_eq!(all.duration(), t(10_000));
        assert_eq!(all.to_source(t(1234)), t(1234));
        assert_eq!(all.to_output(t(1234)), t(1234));
    }

    #[test]
    fn cuts_and_speeds_map_both_ways() {
        let edited = timeline(&[clip(1000, 3000, 1.0), clip(5000, 9000, 2.0), clip(9000, 9500, 0.5)]);
        assert_eq!(edited.duration(), t(2000 + 2000 + 1000));
        for (out, src) in [
            (0, 1000),
            (1999, 2999),
            (2000, 5000),
            (3000, 7000),
            (4000, 9000),
            (4500, 9250),
        ] {
            assert_eq!(edited.to_source(t(out)), t(src), "{out}");
            assert_eq!(edited.to_output(t(src)), t(out), "{src}");
        }
        // Cut out: what comes next.
        assert_eq!(edited.to_output(t(0)), t(0));
        assert_eq!(edited.to_output(t(4000)), t(2000));
        assert_eq!(edited.to_output(t(9800)), t(5000));
        // Outside.
        assert_eq!(edited.to_source(t(-5)), t(1000));
        assert_eq!(edited.to_source(t(99_000)), t(9500));
    }
}
