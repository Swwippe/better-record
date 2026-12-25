//! What was drawn on the recording with the mouse (`br_project::drawing`).

use br_core::MediaTime;
use br_project::color::Color;
use br_project::drawing::{GOES, Pen, STAYS, Step, WIDTH};
use br_project::input_log::InputEvent;

use crate::layout::Layout;
use crate::mapping::CaptureMapping;

/// Points drawn at the same time at most.
pub const MAX_POINTS: usize = 1000;
/// Points of one line at most, and how far apart they are (unscaled pixels).
const LINE_POINTS: f64 = 400.0;
const SPACING: f64 = 3.0;

/// Lines on the canvas.
#[derive(Debug, Clone, PartialEq)]
pub struct InkDraw {
    /// Where the lines go, and their width there; a line starts after a point
    /// of width 0. The first [`MAX_POINTS`] are drawn.
    pub points: Vec<[f32; 3]>,
    pub color: Color,
}

#[derive(Debug, Clone, Copy)]
struct Point {
    time: i64,
    /// In the video.
    x: f64,
    y: f64,
}

#[derive(Debug)]
struct Line {
    points: Vec<Point>,
    width: f64,
    /// When it starts to go; with those drawn right after it.
    goes: i64,
    /// The display it was drawn on (`CaptureMapping::shot`).
    shot: i64,
}

/// The lines of a segment.
#[derive(Debug, Default)]
pub struct Ink(Vec<Line>);

impl Ink {
    pub fn new(events: &[InputEvent], mapping: &CaptureMapping) -> Self {
        let mut lines = Vec::new();
        let mut pen = Pen::default();
        let mut line: Vec<Point> = Vec::new();
        let mut width = 0.0;
        let mut finish = |line: &mut Vec<Point>, width: f64, end: i64| {
            let points = even(&std::mem::take(line), width / WIDTH * SPACING);
            if let Some(first) = points.first() {
                lines.push(Line {
                    shot: mapping.shot(MediaTime::from_nanos(first.time)).0,
                    points,
                    width,
                    goes: end + STAYS,
                });
            }
        };
        let mut last = 0;
        for event in events {
            let step = pen.see(event);
            let time = event.time.as_nanos();
            match step {
                Step::Up => continue,
                Step::Cancel => {
                    line.clear();
                    continue;
                }
                Step::Lift => {
                    finish(&mut line, width, time);
                    continue;
                }
                Step::Start(..) | Step::Draw => {}
            }
            if !matches!(event.kind, br_project::input_log::InputKind::Caret) {
                let at = mapping.to_video(event.time, f64::from(event.x), f64::from(event.y));
                // It went out of the picture, or to another display.
                let left = line
                    .last()
                    .is_some_and(|p| mapping.shot(MediaTime::from_nanos(p.time)).0 != mapping.shot(event.time).0);
                if left || !at.inside {
                    finish(&mut line, width, time);
                }
                if at.inside {
                    width = WIDTH * mapping.area_at(event.time).scale.get() * at.scale;
                    if let Step::Start(x, y) = step {
                        let from = mapping.to_video(event.time, f64::from(x), f64::from(y));
                        line.push(Point {
                            time,
                            x: from.x,
                            y: from.y,
                        });
                    }
                    line.push(Point { time, x: at.x, y: at.y });
                }
            }
            last = time;
        }
        // The keys were still held at the end.
        finish(&mut line, width, last);
        // An arrow made of three lines goes in one piece.
        for i in (1..lines.len()).rev() {
            let (first, next) = lines.split_at_mut(i);
            if let (Some(line), Some(next)) = (first.last_mut(), next.first())
                && next.points.first().is_some_and(|p| p.time < line.goes)
            {
                line.goes = next.goes;
            }
        }
        Self(lines)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The lines at `time`, on the canvas laid out by `layout`.
    pub fn at(&self, time: MediaTime, layout: &Layout, mapping: &CaptureMapping, color: Color) -> Option<InkDraw> {
        let t = time.as_nanos();
        let shot = mapping.shot(time).0;
        let mut points: Vec<[f32; 3]> = Vec::new();
        // The newest are kept when there are too many.
        for line in self.0.iter().rev() {
            let started = line.points.partition_point(|p| p.time <= t);
            if started < 2 || t >= line.goes + GOES || line.shot != shot {
                continue;
            }
            #[expect(clippy::cast_precision_loss, reason = "a fraction of an animation")]
            let gone = ((t - line.goes) as f64 / GOES as f64).clamp(0.0, 1.0);
            // It goes from its start, faster and faster, and gets thinner.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                clippy::cast_precision_loss,
                reason = "a part of the points"
            )]
            let from = (gone * gone * started as f64) as usize;
            let width = line.width * layout.scale() * (1.0 - 0.6 * gone);
            let shown = &line.points[from.min(started)..started];
            if points.len() + shown.len() + 1 > MAX_POINTS {
                break;
            }
            points.push([0.0; 3]);
            points.extend(shown.iter().map(|p| {
                let (x, y) = layout.video_to_canvas(p.x, p.y);
                [x as f32, y as f32, width as f32]
            }));
        }
        (!points.is_empty()).then_some(InkDraw { points, color })
    }
}

/// The same line with its points evenly spaced and the hand's shaking gone.
fn even(line: &[Point], spacing: f64) -> Vec<Point> {
    let far = |a: &Point, b: &Point| (b.x - a.x).hypot(b.y - a.y);
    let length: f64 = line.windows(2).map(|w| far(&w[0], &w[1])).sum();
    let spacing = spacing.max(length / LINE_POINTS);
    let (Some(first), Some(last)) = (line.first(), line.last()) else {
        return Vec::new();
    };
    if spacing <= 0.0 || length <= 0.0 {
        return Vec::new();
    }
    let mut points = vec![*first];
    // How far the next point is from the start of the piece looked at.
    let mut next = spacing;
    for pair in line.windows(2) {
        let long = far(&pair[0], &pair[1]);
        while next <= long {
            let part = next / long;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_precision_loss,
                reason = "a part of a few milliseconds"
            )]
            let time = pair[0].time + ((pair[1].time - pair[0].time) as f64 * part) as i64;
            points.push(Point {
                time,
                x: pair[0].x + (pair[1].x - pair[0].x) * part,
                y: pair[0].y + (pair[1].y - pair[0].y) * part,
            });
            next += spacing;
        }
        next -= long;
    }
    points.push(*last);
    for _ in 0..3 {
        let before = points.clone();
        for (point, around) in points.iter_mut().skip(1).zip(before.windows(3)) {
            point.x = (around[0].x + around[1].x * 2.0 + around[2].x) / 4.0;
            point.y = (around[0].y + around[1].y * 2.0 + around[2].y) / 4.0;
        }
    }
    points
}
