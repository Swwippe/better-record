//! From one display to another: the picture leaves on one side, and the other
//! display comes from the side where it is.
//!
//! The recording has one display at a time, so nothing shows both.

use br_core::MediaTime;

use crate::mapping::CaptureMapping;

/// How long the previous display takes to leave, and the next one to come (ns).
const LEAVING: i64 = 200_000_000;
const COMING: i64 = 360_000_000;

/// How far out of the canvas the picture is at `time`, for
/// [`crate::layout::Layout::slid`]. `None` when it is in its place.
pub(crate) fn slide(mapping: &CaptureMapping, time: MediaTime) -> Option<[f64; 2]> {
    let t = time.as_nanos();
    let cuts = mapping.cuts();
    let next = cuts.partition_point(|c| c.time <= time);
    let (start, end) = mapping.shot(time);
    // A short stay on a display is shared between coming and leaving.
    let half = end.saturating_sub(start) / 2;
    #[expect(clippy::cast_precision_loss, reason = "a fraction of an animation")]
    let part = |since: i64, length: i64| since as f64 / length.max(1) as f64;
    let (coming, leaving) = (COMING.min(half), LEAVING.min(half));
    if let Some(cut) = next.checked_sub(1).and_then(|i| cuts.get(i))
        && t - start < coming
    {
        // Fast at first, then slowing down.
        let left = (1.0 - part(t - start, coming)).powi(3);
        return Some(cut.towards.map(|d| d * left));
    }
    let cut = cuts.get(next).filter(|_| end - t < leaving)?;
    let gone = (1.0 - part(end - t, leaving)).powi(3);
    Some(cut.towards.map(|d| -d * gone))
}

#[cfg(test)]
mod tests {
    use br_core::{PhysicalRect, PhysicalSize, ScaleFactor};
    use br_project::schema::CaptureGeometry;
    use br_project::tracks::{GeometryChange, GeometryTrack};

    use super::*;

    fn mapping(cuts: &[(i64, i32)]) -> CaptureMapping {
        let rect = |x| PhysicalRect::new(x, 0, 1920, 1080);
        CaptureMapping::new(
            CaptureGeometry {
                rect: rect(0),
                scale: ScaleFactor::IDENTITY,
            },
            &GeometryTrack {
                changes: cuts
                    .iter()
                    .map(|&(at, x)| GeometryChange {
                        time: ms(at),
                        rect: rect(x),
                        scale: ScaleFactor::IDENTITY,
                        cut: true,
                    })
                    .collect(),
            },
            PhysicalSize::new(1920, 1080),
        )
    }

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    #[test]
    fn the_picture_leaves_away_from_the_display_that_comes() {
        let m = mapping(&[(1000, 1920)]);
        let x = |t| slide(&m, ms(t)).map(|s| s[0]);
        assert_eq!(x(700), None);
        assert!(x(900).is_some_and(|x| (-0.2..0.0).contains(&x)));
        assert!(x(999).is_some_and(|x| x < -0.98));
        assert_eq!(x(1000), Some(1.0));
        assert!(x(1200).is_some_and(|x| (0.0..0.2).contains(&x)));
        assert_eq!(x(1360), None);
    }

    #[test]
    fn a_short_stay_still_arrives() {
        let m = mapping(&[(1000, 1920), (1200, 0)]);
        let x = |t| slide(&m, ms(t)).map_or(0.0, |s| s[0]);
        assert!(x(1099).abs() < 1e-3 && x(1101).abs() < 1e-3);
        // Back to the left one: this one leaves to the right.
        assert!(x(1199) > 0.9);
        assert_eq!(x(1200), -1.0);
    }
}
