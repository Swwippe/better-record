//! Zooms drawn as a round magnifying glass that opens over the video and
//! follows the pointer.

use br_core::MediaTime;
use br_project::ids::SegmentId;
use br_project::schema::{Zoom, ZoomStyle, ZoomTarget};

use crate::camera::{STEP, Spring, Watched};

/// How fast it follows (rad/s); it aims this long ahead (ns), to be there
/// with the pointer.
const FREQUENCY: f64 = 9.0;
const LEAD: i64 = 200_000_000;
/// Movements it ignores, in fractions of the video.
const ZONE: f64 = 0.012;
/// It opens with a slight bounce and closes without.
const OPENING: (f64, f64) = (13.0, 0.72);
const CLOSING: (f64, f64) = (15.0, 1.0);
/// Smaller, it cannot be seen.
const CLOSED: f64 = 0.004;

/// A glass at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glass {
    /// Fractions of the video.
    pub at: [f64; 2],
    /// 0 closed, 1 open; a little more while it bounces.
    pub open: f64,
    /// Enlargement when open.
    pub scale: f64,
    /// Diameter when open, in parts of the shorter side of the canvas.
    pub size: f64,
}

#[derive(Debug, Clone)]
struct Span {
    start: i64,
    scale: f64,
    size: f64,
    /// Place and opening, `STEP` apart.
    steps: Vec<[f32; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct Lenses {
    spans: Vec<Span>,
}

impl Lenses {
    /// `shot_end` is when the display shown at a time gives way to another.
    pub(crate) fn new(
        zooms: &[Zoom],
        segment: SegmentId,
        watched: impl Fn(MediaTime) -> Option<Watched>,
        shot_end: impl Fn(MediaTime) -> i64,
    ) -> Self {
        let mut zooms: Vec<&Zoom> = zooms
            .iter()
            .filter(|z| z.style == ZoomStyle::Lens)
            .filter(|z| z.segment == segment && z.start < z.end && z.scale > 1.0)
            .collect();
        zooms.sort_by_key(|z| z.start);
        let place = |zoom: &Zoom, t: i64| match zoom.target {
            ZoomTarget::Fixed { center } => Some(center),
            ZoomTarget::FollowCursor => watched(MediaTime::from_nanos(t.min(zoom.end.as_nanos()))).map(|w| w.at),
        };
        let spans = zooms.into_iter().map(|zoom| {
            let (start, end) = (zoom.start.as_nanos(), zoom.end.as_nanos());
            let mut shot = shot_end(zoom.start);
            let mut focus = place(zoom, (start + LEAD).min(shot - 1)).unwrap_or([0.5; 2]);
            let mut at = focus.map(Spring::at);
            let mut open = Spring::at(0.0);
            let mut steps = Vec::new();
            let mut t = start;
            while t < end || open.value > CLOSED {
                let cut = t >= shot;
                if cut {
                    shot = shot_end(MediaTime::from_nanos(t));
                }
                if let Some(p) = place(zoom, (t + LEAD).min(shot - 1)) {
                    for (focus, p) in focus.iter_mut().zip(p) {
                        *focus = focus.clamp(p - ZONE, p + ZONE);
                    }
                }
                if cut {
                    at = focus.map(Spring::at);
                }
                #[expect(clippy::cast_possible_truncation, reason = "fractions")]
                steps.push([at[0].value as f32, at[1].value as f32, open.value.max(0.0) as f32]);
                for (at, focus) in at.iter_mut().zip(focus) {
                    at.step(focus, FREQUENCY, 1.0);
                }
                let (target, (frequency, damping)) = if t < end { (1.0, OPENING) } else { (0.0, CLOSING) };
                open.step(target, frequency, damping);
                t += STEP;
            }
            Span {
                start,
                scale: zoom.scale,
                size: zoom.glass,
                steps,
            }
        });
        Self { spans: spans.collect() }
    }

    /// The last one opened, if it is still to be seen.
    pub fn at(&self, time: MediaTime) -> Option<Glass> {
        let i = self.spans.partition_point(|s| s.start <= time.as_nanos());
        let span = &self.spans[i.checked_sub(1)?];
        let since = time.as_nanos() - span.start;
        let step = usize::try_from(since / STEP).ok()?;
        let a = span.steps.get(step)?;
        let b = span.steps.get(step + 1).unwrap_or(a);
        #[expect(clippy::cast_precision_loss, reason = "below one step")]
        let w = (since % STEP) as f64 / STEP as f64;
        let [x, y, open] = [0, 1, 2].map(|i| f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * w);
        (open > CLOSED).then_some(Glass {
            at: [x, y],
            open,
            scale: span.scale,
            size: span.size,
        })
    }
}

#[cfg(test)]
mod tests {
    use br_project::ids::ItemId;
    use br_project::schema::{SpringParams, ZoomOrigin};

    use super::*;

    #[test]
    fn a_glass_opens_follows_and_closes() {
        let ms = |v: i64| MediaTime::from_nanos(v * 1_000_000);
        let zoom = Zoom {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            start: ms(1000),
            end: ms(4000),
            scale: 2.0,
            target: ZoomTarget::FollowCursor,
            style: ZoomStyle::Lens,
            glass: br_project::schema::GLASS,
            motion: SpringParams::default(),
            origin: ZoomOrigin::Manual,
        };
        // At 0.2, then from 2 s on at 0.8.
        let watched = |t: MediaTime| {
            Some(Watched {
                at: [if t < ms(2000) { 0.2 } else { 0.8 }, 0.5],
                text: false,
            })
        };
        let lenses = Lenses::new(&[zoom], SegmentId::from_index(0), watched, |_| i64::MAX);
        assert_eq!(lenses.at(ms(999)), None);
        let open = lenses.at(ms(1900)).unwrap();
        // It already leaves for the next place.
        assert!((open.open - 1.0).abs() < 0.05 && open.at[0] < 0.4, "{open:?}");
        assert!((lenses.at(ms(3500)).unwrap().at[0] - 0.8).abs() < 0.02);
        assert!(lenses.at(ms(4080)).unwrap().open < 1.0);
        assert_eq!(lenses.at(ms(5000)), None);
        let camera = Zoom {
            style: ZoomStyle::Camera,
            glass: br_project::schema::GLASS,
            ..zoom
        };
        assert_eq!(
            Lenses::new(&[camera], zoom.segment, watched, |_| i64::MAX).at(ms(1900)),
            None
        );
    }
}
