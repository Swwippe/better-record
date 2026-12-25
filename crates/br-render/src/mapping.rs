//! From where the pointer was on the desktop to where it is in the video.
//!
//! Input positions are physical pixels of the virtual desktop (ADR 0006).
//! The video shows the captured area, whose geometry over time is the
//! segment's initial geometry plus `geometry.json`. The encoder placed every
//! captured picture into the fixed encoded size with
//! [`br_codec::nv12::Placement`] (odd edge cropped; a resized window
//! letterboxed), so the same placement maps positions here.
//!
//! Positions are continuous: physical pixel `i` spans `i..i+1`, and a cursor
//! at `(x, y)` covers pixel `(x, y)` with its hotspot pixel.
//!
//! Geometry is sampled (every 8 ms). Between two samples of a window that
//! only moved, the position is interpolated, which follows a drag much more
//! closely than holding the last sample; sizes and scales change in steps.

use br_codec::nv12::Placement;
use br_core::{MediaTime, PhysicalSize, ScaleFactor};
use br_project::schema::CaptureGeometry;
use br_project::tracks::GeometryTrack;

/// Geometry is sampled every 8 ms and written only on change: samples
/// further apart than a few periods mean the window stood still (or jumped)
/// in between, and it is held rather than interpolated.
const MAX_INTERPOLATION_GAP: MediaTime = crate::cursor::MAX_INTERPOLATION_GAP;

/// A geometry sample: the captured area from `time` on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Sample {
    time: MediaTime,
    x: f64,
    y: f64,
    size: PhysicalSize,
    scale: ScaleFactor,
    cut: bool,
}

/// The recording goes on with another display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    pub time: MediaTime,
    /// Where the new display is from the previous one: right or left (1 or
    /// -1), or else below or above.
    pub towards: [f64; 2],
}

/// The captured area at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AreaAt {
    /// Top-left corner, physical desktop pixels (fractional while a move is
    /// interpolated).
    pub x: f64,
    pub y: f64,
    pub size: PhysicalSize,
    pub scale: ScaleFactor,
}

/// A position in the video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoPoint {
    /// Encoded pixels, continuous.
    pub x: f64,
    pub y: f64,
    /// Encoded pixels per physical pixel at this time (below 1 while a
    /// larger window is letterboxed into the stream's size).
    pub scale: f64,
    /// Inside the captured area.
    pub inside: bool,
}

#[derive(Debug, Clone)]
pub struct CaptureMapping {
    encoded: PhysicalSize,
    samples: Vec<Sample>,
    cuts: Vec<Cut>,
}

impl CaptureMapping {
    /// `encoded` is the video's size (`br_codec::nv12::encoded_size` of the
    /// initial geometry, as the MP4 records it).
    pub fn new(initial: CaptureGeometry, track: &GeometryTrack, encoded: PhysicalSize) -> Self {
        let sample = |time, rect: br_core::PhysicalRect, scale, cut| Sample {
            time,
            x: f64::from(rect.x),
            y: f64::from(rect.y),
            size: PhysicalSize::new(rect.width, rect.height),
            scale,
            cut,
        };
        let mut samples = vec![sample(MediaTime::ZERO, initial.rect, initial.scale, false)];
        samples.extend(track.changes.iter().map(|c| sample(c.time, c.rect, c.scale, c.cut)));
        // A track that fails validation (out of order) is used in time order.
        samples.sort_by_key(|s| s.time);
        let cuts = samples
            .windows(2)
            .filter(|pair| pair[1].cut)
            .map(|pair| Cut {
                time: pair[1].time,
                towards: direction(&pair[0], &pair[1]),
            })
            .collect();
        Self { encoded, samples, cuts }
    }

    /// When another display starts to be recorded, in time order.
    pub fn cuts(&self) -> &[Cut] {
        &self.cuts
    }

    /// The time around `time` without a change of display: its first
    /// nanosecond, and the one after its last.
    pub fn shot(&self, time: MediaTime) -> (i64, i64) {
        let next = self.cuts.partition_point(|c| c.time <= time);
        let at = |i: usize| self.cuts.get(i).map(|c| c.time.as_nanos());
        (
            next.checked_sub(1).and_then(at).unwrap_or(i64::MIN),
            at(next).unwrap_or(i64::MAX),
        )
    }

    pub fn encoded_size(&self) -> PhysicalSize {
        self.encoded
    }

    pub fn area_at(&self, time: MediaTime) -> AreaAt {
        let i = self.samples.partition_point(|s| s.time <= time).saturating_sub(1);
        let a = self.samples[i];
        let mut area = AreaAt {
            x: a.x,
            y: a.y,
            size: a.size,
            scale: a.scale,
        };
        if let Some(b) = self.samples.get(i + 1)
            && !b.cut
            && a.size == b.size
            && a.scale == b.scale
            && time > a.time
            && b.time.as_nanos() - a.time.as_nanos() <= MAX_INTERPOLATION_GAP.as_nanos()
        {
            #[expect(clippy::cast_precision_loss, reason = "gaps of at most 100 ms in ns")]
            let t = (time.as_nanos() - a.time.as_nanos()) as f64 / (b.time.as_nanos() - a.time.as_nanos()) as f64;
            area.x = a.x + (b.x - a.x) * t;
            area.y = a.y + (b.y - a.y) * t;
        }
        area
    }

    /// Where the desktop position `(x, y)` (physical pixels) is in the video
    /// at `time`.
    pub fn to_video(&self, time: MediaTime, x: f64, y: f64) -> VideoPoint {
        let area = self.area_at(time);
        let placement = Placement::new(area.size, self.encoded);
        let (sx, sy) = (x - area.x, y - area.y);
        let (vx, vy) = placement.to_encoded(sx, sy);
        let (scale_x, scale_y) = placement.scale();
        VideoPoint {
            x: vx,
            y: vy,
            scale: scale_x.min(scale_y),
            inside: sx >= 0.0
                && sy >= 0.0
                && sx < f64::from(placement.source.width)
                && sy < f64::from(placement.source.height),
        }
    }
}

fn direction(from: &Sample, to: &Sample) -> [f64; 2] {
    let middle = |s: &Sample| {
        [
            s.x + f64::from(s.size.width) / 2.0,
            s.y + f64::from(s.size.height) / 2.0,
        ]
    };
    let (a, b) = (middle(from), middle(to));
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    if x.abs() >= y.abs() {
        [1.0_f64.copysign(x), 0.0]
    } else {
        [0.0, 1.0_f64.copysign(y)]
    }
}

#[cfg(test)]
mod tests {
    use br_core::PhysicalRect;
    use br_project::tracks::GeometryChange;

    use super::*;

    fn geometry(x: i32, y: i32, w: u32, h: u32, scale: f64) -> CaptureGeometry {
        CaptureGeometry {
            rect: PhysicalRect::new(x, y, w, h),
            scale: ScaleFactor::new(scale).unwrap(),
        }
    }

    fn change(ms: i64, x: i32, y: i32, w: u32, h: u32, scale: f64) -> GeometryChange {
        let g = geometry(x, y, w, h, scale);
        GeometryChange {
            time: MediaTime::from_nanos(ms * 1_000_000),
            rect: g.rect,
            scale: g.scale,
            cut: false,
        }
    }

    #[test]
    fn another_display_is_a_cut() {
        let cut = |ms, x, y| GeometryChange {
            cut: true,
            ..change(ms, x, y, 1920, 1080, 1.0)
        };
        let track = GeometryTrack {
            changes: vec![cut(50, 1920, 200), cut(5000, 0, 0), cut(9000, 100, -1080)],
        };
        let m = CaptureMapping::new(geometry(0, 0, 1920, 1080, 1.0), &track, PhysicalSize::new(1920, 1080));
        let towards: Vec<_> = m.cuts().iter().map(|c| c.towards).collect();
        assert_eq!(towards, [[1.0, 0.0], [-1.0, 0.0], [0.0, -1.0]]);
        // Held until the cut: the picture never slides from one to the other.
        assert_eq!(m.area_at(ms(49)).x, 0.0);
        assert_eq!(m.area_at(ms(50)).x, 1920.0);
        assert!(!m.to_video(ms(49), 2000.0, 300.0).inside);
        assert_eq!(m.to_video(ms(50), 2000.0, 300.0).x, 80.0);
        assert_eq!(m.shot(ms(49)), (i64::MIN, 50_000_000));
        assert_eq!(m.shot(ms(50)), (50_000_000, 5_000_000_000));
        assert_eq!(m.shot(ms(9000)), (9_000_000_000, i64::MAX));
    }

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    #[test]
    fn display_at_150_percent_left_of_the_primary() {
        // A 2880x1620 display at 150 %, left of the primary: negative x.
        let m = CaptureMapping::new(
            geometry(-2880, 0, 2880, 1620, 1.5),
            &GeometryTrack::default(),
            PhysicalSize::new(2880, 1620),
        );
        let p = m.to_video(ms(500), -2880.0 + 1234.0, 567.0);
        assert_eq!((p.x, p.y, p.scale, p.inside), (1234.0, 567.0, 1.0, true));
        assert!(!m.to_video(ms(0), 10.0, 10.0).inside);
    }

    #[test]
    fn odd_window_loses_its_last_column_not_its_scale() {
        let m = CaptureMapping::new(
            geometry(100, 50, 641, 361, 1.0),
            &GeometryTrack::default(),
            PhysicalSize::new(640, 360),
        );
        let p = m.to_video(ms(0), 100.0 + 639.0, 50.0 + 359.0);
        assert_eq!((p.x, p.y, p.scale, p.inside), (639.0, 359.0, 1.0, true));
        // The cropped last column is outside the video.
        assert!(!m.to_video(ms(0), 100.0 + 640.0, 60.0).inside);
    }

    #[test]
    fn resized_window_is_letterboxed_like_the_encoder() {
        // 640x360 at the start, 960x360 from 1 s: scaled by 2/3 to 640x240 at y = 60.
        let track = GeometryTrack {
            changes: vec![change(1_000, 100, 50, 960, 360, 1.0)],
        };
        let m = CaptureMapping::new(geometry(100, 50, 640, 360, 1.0), &track, PhysicalSize::new(640, 360));
        assert_eq!(m.to_video(ms(999), 400.0, 200.0).x, 300.0);
        let p = m.to_video(ms(1_000), 100.0 + 300.0, 50.0 + 150.0);
        assert_eq!((p.x, p.y), (200.0, 160.0));
        assert!((p.scale - 2.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn window_moves_are_interpolated_between_samples() {
        // Dragged right at 1 px/ms, sampled every 8 ms.
        let track = GeometryTrack {
            changes: (1..=10)
                .map(|i| change(i * 8, 100 + i as i32 * 8, 50, 640, 360, 1.0))
                .collect(),
        };
        let m = CaptureMapping::new(geometry(100, 50, 640, 360, 1.0), &track, PhysicalSize::new(640, 360));
        // The pointer drags the title bar: it stays 20 px into the window.
        for t in 0..=80 {
            let p = m.to_video(ms(t), 100.0 + t as f64 + 20.0, 60.0);
            assert!((p.x - 20.0).abs() < 1e-9, "t = {t} ms: {}", p.x);
        }
        // After the last sample the window stays where it was last seen.
        assert_eq!(m.area_at(ms(500)).x, 180.0);
    }

    #[test]
    fn jumps_and_resizes_are_not_interpolated() {
        let track = GeometryTrack {
            changes: vec![
                change(200, 500, 50, 640, 360, 1.0),  // 200 ms after the start: a jump
                change(208, 508, 50, 700, 360, 1.0),  // resized
                change(216, 508, 50, 700, 360, 1.25), // moved to a 125 % monitor
            ],
        };
        let m = CaptureMapping::new(geometry(100, 50, 640, 360, 1.0), &track, PhysicalSize::new(640, 360));
        assert_eq!(m.area_at(ms(100)).x, 100.0);
        assert_eq!(m.area_at(ms(204)).x, 500.0);
        assert_eq!(m.area_at(ms(212)).size, PhysicalSize::new(700, 360));
        assert_eq!(m.area_at(ms(216)).scale.get(), 1.25);
    }
}
