//! Where the webcam and the screen are on the canvas, and how they get from
//! one layout to the next.

use br_core::{MediaTime, PhysicalSize};
use br_project::ids::SegmentId;
use br_project::schema::{Corner, Frame, WebcamLayout, WebcamStyle};

use crate::layout::{Layout, Rect};

/// How long a change of layout takes (ns), half before its time.
const CHANGE: f64 = 650e6;
/// Distance of the corner picture from the edges, in parts of the canvas's
/// shorter side.
const MARGIN: f64 = 0.04;
/// What the webcam takes beside and under the screen.
const BESIDE: f64 = 0.31;
const UNDER: f64 = 0.38;

/// How much of each layout there is at one time; they add up to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mix {
    pub corner: f64,
    pub full: f64,
    pub split: f64,
    pub hidden: f64,
}

impl Mix {
    pub const NONE: Self = Self {
        corner: 0.0,
        full: 0.0,
        split: 0.0,
        hidden: 1.0,
    };

    pub fn at(style: &WebcamStyle, segment: SegmentId, time: MediaTime) -> Self {
        if !style.show {
            return Self::NONE;
        }
        // 0 before `at`, 1 after, in a smooth step.
        let passed = |at: MediaTime| {
            #[expect(clippy::cast_precision_loss, reason = "a fraction of an animation")]
            let x = ((time.as_nanos() - at.as_nanos()) as f64 / CHANGE + 0.5).clamp(0.0, 1.0);
            x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
        };
        let mut mix = Self {
            hidden: 0.0,
            ..Self::NONE
        };
        for span in style.layouts.iter().filter(|s| s.segment == segment) {
            // There from the first picture on: nothing to come from.
            let started = if span.start.as_nanos() <= 0 {
                1.0
            } else {
                passed(span.start)
            };
            let there = (started - passed(span.end)).max(0.0);
            *match span.layout {
                WebcamLayout::Full => &mut mix.full,
                WebcamLayout::Split => &mut mix.split,
                WebcamLayout::Hidden => &mut mix.hidden,
            } += there;
        }
        mix.corner = (1.0 - mix.full - mix.split - mix.hidden).max(0.0);
        mix
    }
}

/// The screen's and the webcam's parts of a split canvas.
pub fn split(canvas: PhysicalSize, frame: &Frame) -> [Rect; 2] {
    let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
    let margin = frame.padding.clamp(MARGIN, 0.12) * w.min(h);
    let (inner_w, inner_h) = (w - 2.0 * margin, h - 2.0 * margin);
    let rect = |x, y, width, height| Rect { x, y, width, height };
    if w > h * 1.2 {
        let webcam = (inner_w - margin) * BESIDE;
        let screen = inner_w - margin - webcam;
        [
            rect(margin, margin, screen, inner_h),
            rect(margin + screen + margin, margin, webcam, inner_h),
        ]
    } else {
        let webcam = (inner_h - margin) * UNDER;
        let screen = inner_h - margin - webcam;
        [
            rect(margin, margin, inner_w, screen),
            rect(margin, margin + screen + margin, inner_w, webcam),
        ]
    }
}

/// The webcam's picture on the canvas; `None` when nothing of it shows.
pub fn place(
    mix: &Mix,
    style: &WebcamStyle,
    canvas: PhysicalSize,
    webcam: PhysicalSize,
    frame: &Frame,
) -> Option<Layout> {
    let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
    let short = w.min(h);
    let side = style.size * short;
    let margin = MARGIN * short;
    let (right, bottom) = match style.corner {
        Corner::TopLeft => (false, false),
        Corner::TopRight => (true, false),
        Corner::BottomLeft => (false, true),
        Corner::BottomRight => (true, true),
    };
    let start = |far: bool, length: f64| if far { length - margin - side } else { margin };
    let (x, y) = (start(right, w), start(bottom, h));
    let places = [
        (
            mix.corner,
            Rect {
                x,
                y,
                width: side,
                height: side,
            },
            style.roundness * side / 2.0,
        ),
        (
            mix.full,
            Rect {
                x: 0.0,
                y: 0.0,
                width: w,
                height: h,
            },
            0.0,
        ),
        (
            mix.split,
            split(canvas, frame)[1],
            frame.corner_radius.max(0.02) * short,
        ),
        // It shrinks into its corner.
        (
            mix.hidden,
            Rect {
                x: x + side / 2.0,
                y: y + side / 2.0,
                width: 0.0,
                height: 0.0,
            },
            0.0,
        ),
    ];
    let sum = |f: &dyn Fn(&Rect) -> f64| places.iter().map(|(share, r, _)| share * f(r)).sum::<f64>();
    let rect = Rect {
        x: sum(&|r| r.x),
        y: sum(&|r| r.y),
        width: sum(&|r| r.width),
        height: sum(&|r| r.height),
    };
    if rect.width < 1.0 || rect.height < 1.0 {
        return None;
    }
    let radius = places.iter().map(|(share, _, r)| share * r).sum::<f64>();
    Some(Layout::filled(canvas, webcam, rect, radius, style.mirror))
}

#[cfg(test)]
mod tests {
    use br_project::ids::ItemId;
    use br_project::schema::WebcamSpan;

    use super::*;

    const CANVAS: PhysicalSize = PhysicalSize::new(1920, 1080);
    const WEBCAM: PhysicalSize = PhysicalSize::new(1280, 720);

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    fn style(spans: &[(i64, i64, WebcamLayout)]) -> WebcamStyle {
        WebcamStyle {
            layouts: spans
                .iter()
                .map(|&(start, end, layout)| WebcamSpan {
                    id: ItemId::new(),
                    segment: SegmentId::from_index(0),
                    start: ms(start),
                    end: ms(end),
                    layout,
                })
                .collect(),
            ..WebcamStyle::default()
        }
    }

    fn at(style: &WebcamStyle, t: i64) -> Option<Layout> {
        let mix = Mix::at(style, SegmentId::from_index(0), ms(t));
        assert!(
            (mix.corner + mix.full + mix.split + mix.hidden - 1.0).abs() < 1e-9,
            "{mix:?}"
        );
        place(&mix, style, CANVAS, WEBCAM, &Frame::default())
    }

    #[test]
    fn it_goes_from_one_layout_to_the_next_without_a_jump() {
        use WebcamLayout::{Full, Hidden, Split};
        let s = style(&[(0, 2000, Full), (2000, 4000, Split), (6000, 7000, Hidden)]);
        // Full from the very first picture.
        let first = at(&s, 0).unwrap().content;
        assert!((first.width - 1920.0).abs() < 1.0 && (first.height - 1080.0).abs() < 1.0);
        let split = at(&s, 3000).unwrap().content;
        assert!(split.x > 1200.0 && split.height > split.width);
        let corner = at(&s, 5000).unwrap().content;
        assert!((corner.width - corner.height).abs() < 1e-6 && corner.x > 1500.0 && corner.y > 700.0);
        assert!(at(&s, 6500).is_none());
        let mut last = first;
        for t in (0..6000).step_by(10) {
            let c = at(&s, t).unwrap().content;
            assert!((c.x - last.x).hypot(c.width - last.width) < 90.0, "{t}");
            last = c;
        }
    }

    #[test]
    fn the_picture_is_cut_to_its_place_not_stretched() {
        let mut s = style(&[]);
        for mirror in [false, true] {
            s.mirror = mirror;
            let l = at(&s, 0).unwrap();
            let shape = (l.crop.width.abs() * 1280.0) / (l.crop.height * 720.0);
            assert!((shape - 1.0).abs() < 1e-6, "{shape}");
            assert_eq!(l.crop.width < 0.0, mirror);
            // The middle of the webcam is in the middle.
            assert!((l.crop.x + l.crop.width / 2.0 - 0.5).abs() < 1e-9);
        }
        s.show = false;
        assert!(at(&s, 0).is_none());
    }
}
