//! Which part of the recording is seen on a canvas of another shape that it
//! covers (9:16 for example): a window that follows the pointer.

use br_core::MediaTime;
use br_project::ids::SegmentId;
use br_project::schema::{Zoom, ZoomTarget};

use crate::camera::{STEP, Spring, watched};
use crate::cursor::CursorTrack;
use crate::mapping::CaptureMapping;
use crate::typing::TypingTrack;

/// The pointer moves freely in this part of the window before it follows.
const ZONE: f64 = 0.3;
const FREQUENCY: f64 = 6.0;
/// The spring trails by about 2 / `FREQUENCY`: it aims at where the pointer
/// will be (ns).
const LEAD: i64 = 320_000_000;

#[derive(Debug, Clone, Default)]
pub struct Reframe {
    /// Width and height of the window, in fractions of the video; `None`
    /// when all of it is seen.
    part: Option<[f64; 2]>,
    /// The window's centre every `STEP` from 0 on.
    centres: Vec<[f32; 2]>,
}

impl Reframe {
    pub fn new(
        part: [f64; 2],
        zooms: &[Zoom],
        segment: SegmentId,
        track: &CursorTrack,
        typing: &TypingTrack,
        mapping: &CaptureMapping,
    ) -> Self {
        let fixed: Vec<_> = zooms
            .iter()
            .filter(|z| z.segment == segment)
            .filter_map(|z| match z.target {
                ZoomTarget::Fixed { center } => Some((z.start.as_nanos(), z.end.as_nanos(), center)),
                ZoomTarget::FollowCursor => None,
            })
            .collect();
        // The window goes where a zoom on a fixed place is about to be.
        let place = |t: i64| {
            fixed
                .iter()
                .find(|z| (z.0..z.1).contains(&t))
                .map(|z| (z.2, 0.0))
                .or_else(|| watched(track, typing, mapping, MediaTime::from_nanos(t)).map(|w| (w.at, ZONE)))
        };
        let end = track.end().as_nanos().max(fixed.iter().map(|z| z.1).max().unwrap_or(0));
        let keep = |focus: [f64; 2]| [inside(focus[0], part[0]), inside(focus[1], part[1])];
        let mut focus = keep(place(0).map_or([0.5; 2], |p| p.0));
        let mut springs = focus.map(Spring::at);
        let steps = usize::try_from(end / STEP + 1).unwrap_or(1);
        let mut centres = Vec::with_capacity(steps);
        let mut t = 0;
        let mut shot = mapping.shot(MediaTime::ZERO).1;
        for _ in 0..steps {
            let cut = t >= shot;
            if cut {
                shot = mapping.shot(MediaTime::from_nanos(t)).1;
            }
            // Not yet what the next display shows.
            if let Some((at, zone)) = place((t + LEAD).min(shot - 1)) {
                for ((focus, at), part) in focus.iter_mut().zip(at).zip(part) {
                    let free = zone * part / 2.0;
                    *focus = focus.clamp(at - free, at + free);
                }
                focus = keep(focus);
            }
            if cut {
                springs = focus.map(Spring::at);
            }
            #[expect(clippy::cast_possible_truncation, reason = "a fraction of the picture")]
            centres.push(springs.map(|s| s.value as f32));
            for (spring, target) in springs.iter_mut().zip(focus) {
                spring.step(target, FREQUENCY, 1.0);
            }
            t += STEP;
        }
        Self {
            part: Some(part),
            centres,
        }
    }

    pub fn centre(&self, time: MediaTime) -> [f64; 2] {
        let t = time.as_nanos().max(0);
        let last = self.centres.len().saturating_sub(1);
        let step = usize::try_from(t / STEP).unwrap_or(last).min(last);
        let Some(a) = self.centres.get(step) else {
            return [0.5; 2];
        };
        let b = self.centres[(step + 1).min(last)];
        #[expect(clippy::cast_precision_loss, reason = "below one step")]
        let w = (t % STEP) as f64 / STEP as f64;
        [0, 1].map(|i| f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * w)
    }

    /// Where a place of the video is in the window at `time`, in fractions of
    /// the window (0 to 1: the closest one if it is outside).
    pub(crate) fn seen(&self, time: MediaTime, at: [f64; 2]) -> [f64; 2] {
        match self.part {
            None => at,
            Some(part) => within(at, self.centre(time), part),
        }
    }

    /// Like [`seen`](Self::seen), for a place the window stays on.
    pub(crate) fn fixed(&self, at: [f64; 2]) -> [f64; 2] {
        match self.part {
            None => at,
            Some(part) => within(at, [inside(at[0], part[0]), inside(at[1], part[1])], part),
        }
    }
}

fn inside(focus: f64, part: f64) -> f64 {
    focus.clamp(part / 2.0, 1.0 - part / 2.0)
}

fn within(at: [f64; 2], centre: [f64; 2], part: [f64; 2]) -> [f64; 2] {
    [0, 1].map(|i| ((at[i] - centre[i]) / part[i] + 0.5).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_seen_in_the_window() {
        let whole = Reframe::default();
        assert_eq!(whole.seen(MediaTime::ZERO, [0.2, 0.7]), [0.2, 0.7]);
        let r = Reframe {
            part: Some([0.4, 1.0]),
            centres: vec![[0.5, 0.5], [0.6, 0.5]],
        };
        assert_eq!(r.seen(MediaTime::ZERO, [0.5, 0.25]), [0.5, 0.25]);
        assert_eq!(r.seen(MediaTime::ZERO, [0.0, 0.25])[0], 0.0);
        // At the edge, the window cannot be centred on the place.
        assert!((r.fixed([0.1, 0.5])[0] - 0.25).abs() < 1e-9);
        let late = r.centre(MediaTime::from_nanos(i64::MAX));
        assert!((late[0] - 0.6).abs() < 1e-6);
    }
}
