//! The camera: how the video is enlarged and moved over time, from the
//! edit's zooms (ADR 0012).
//!
//! The view is simulated by three springs (scale, horizontal and vertical
//! pan) in fixed steps from the start of each zoom, once, when the zooms
//! change. A frame only samples the result: seeking, playing and exporting
//! show the same picture at the same time.
//!
//! The pan is stored as a fraction of the room the enlargement gives
//! (-1 to 1), not as a position: whatever the springs do, the video's edges
//! never come further in than where they are without a zoom. Only a camera
//! that keeps the pointer centred ([`Follow::Centered`]) goes beyond, by at
//! most a quarter of the view.

use br_core::MediaTime;
use br_project::ids::SegmentId;
use br_project::schema::{CameraStyle, Follow, SpringParams, Zoom, ZoomStyle, ZoomTarget};

use crate::cursor::CursorTrack;
use crate::mapping::CaptureMapping;
use crate::reframe::Reframe;
use crate::typing::TypingTrack;

pub(crate) const STEP: i64 = 1_000_000_000 / 120;
const STEP_S: f64 = 1.0 / 120.0;
/// How long a zoom takes to arrive: it opens on where the pointer is then,
/// and follows it only from there.
pub const ENTRY: MediaTime = MediaTime::from_nanos(800_000_000);
/// The camera keeps the pointer in the middle; this part of the view is the
/// slack that spares it the smallest movements.
const POINTER_ZONE: f64 = 0.08;
/// The same for a camera that keeps the pointer centred, which also moves
/// faster by `CENTERED_SPEED`.
const CENTERED_ZONE: f64 = 0.02;
const CENTERED_SPEED: f64 = 1.7;
/// How close to the edge of the recording such a camera's middle may come, as
/// a part of what is usual: a pointer in the corner is a quarter into the view.
const CENTERED_EDGE: f64 = 0.5;
/// The text caret moves freely in this part of the view before the camera
/// follows it: a line can be read while it is written.
const TEXT_ZONE: f64 = 0.5;
/// A zoom on text opens with the caret this far left of the middle (in
/// fractions of the view), leaving room for what is about to be typed.
const TEXT_ROOM: f64 = 0.2;
/// While text is typed the camera goes this much closer, to at least the
/// second, and holds the caret in a smaller part of the view.
const CLOSE_TEXT: f64 = 1.35;
const CLOSE_TEXT_LEAST: f64 = 2.3;
const CLOSE_TEXT_ZONE: f64 = 0.14;
/// However early the camera leaves for the next line, the caret stays this
/// close to the middle.
const TEXT_REACH: f64 = 0.3;
/// The speed of the picture, in its widths per second, that tilts it by three
/// quarters.
const TILT_SPEED: f64 = 0.9;
/// How fast the tilt follows the speed (rad/s).
const TILT_FREQUENCY: f64 = 7.0;
/// Enlargements below this cannot be seen: the camera is at rest.
const REST: f64 = 1e-4;
/// A camera that has not come to rest this long after its last zoom is cut.
const MAX_TAIL: i64 = 20_000_000_000;

/// How the video is shown at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// 1.0 is the whole video, as laid out.
    pub scale: f64,
    /// Which part is shown: -1 (left, top) to 1 (right, bottom). Beyond that,
    /// the background shows at the edge.
    pub pan: [f64; 2],
    /// How the camera's movement tilts the picture, horizontally and
    /// vertically: -1 to 1, 0 at rest.
    pub tilt: [f64; 2],
}

impl View {
    pub const WHOLE: Self = Self {
        scale: 1.0,
        pan: [0.0, 0.0],
        tilt: [0.0, 0.0],
    };
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Spring {
    pub value: f64,
    pub velocity: f64,
}

impl Spring {
    pub(crate) fn at(value: f64) -> Self {
        Self { value, velocity: 0.0 }
    }

    /// One step towards a constant `target`: the exact solution of the
    /// damped oscillator (natural frequency `omega`), so any stiffness is
    /// stable.
    pub(crate) fn step(&mut self, target: f64, omega: f64, damping_ratio: f64) {
        let (x, v, t) = (self.value - target, self.velocity, STEP_S);
        let decay = damping_ratio * omega;
        let (x, v) = if (damping_ratio - 1.0).abs() < 1e-4 {
            let e = (-omega * t).exp();
            let c = v + omega * x;
            ((x + c * t) * e, (v - omega * c * t) * e)
        } else if damping_ratio < 1.0 {
            let w = omega * (1.0 - damping_ratio * damping_ratio).sqrt();
            let e = (-decay * t).exp();
            let b = (v + decay * x) / w;
            let (sin, cos) = (w * t).sin_cos();
            (
                e * (x * cos + b * sin),
                e * ((b * w - decay * x) * cos - (x * w + decay * b) * sin),
            )
        } else {
            let s = omega * (damping_ratio * damping_ratio - 1.0).sqrt();
            let (r1, r2) = (s - decay, -s - decay);
            let c2 = (v - r1 * x) / (r2 - r1);
            let c1 = x - c2;
            let (e1, e2) = ((r1 * t).exp(), (r2 * t).exp());
            (c1 * e1 + c2 * e2, c1 * r1 * e1 + c2 * r2 * e2)
        };
        self.value = target + x;
        self.velocity = v;
    }
}

/// Consecutive views, `STEP` apart, from `start` until the camera is at rest.
#[derive(Debug, Clone)]
struct Span {
    start: i64,
    views: Vec<View>,
}

#[derive(Debug, Clone, Default)]
pub struct Camera {
    spans: Vec<Span>,
}

impl Camera {
    /// The camera of `segment`. It follows the pointer of `track`, or the text
    /// of `typing` while there is some, both seen through `mapping` and
    /// `reframe`. Zooms that are lenses are not the camera's.
    pub fn new(
        zooms: &[Zoom],
        segment: SegmentId,
        track: &CursorTrack,
        typing: &TypingTrack,
        mapping: &CaptureMapping,
        reframe: &Reframe,
        style: CameraStyle,
    ) -> Self {
        let mut zooms: Vec<Zoom> = zooms
            .iter()
            .filter(|z| z.style == ZoomStyle::Camera)
            .filter(|z| z.segment == segment && z.start < z.end && z.scale > 1.0)
            .copied()
            .map(|mut z| {
                if let ZoomTarget::Fixed { center } = &mut z.target {
                    *center = reframe.fixed(*center);
                }
                z
            })
            .collect();
        zooms.sort_by_key(|z| z.start);
        let watched = |time| {
            watched(track, typing, mapping, time).map(|w| Watched {
                at: reframe.seen(time, w.at),
                ..w
            })
        };
        let mut spans: Vec<Span> = Vec::new();
        let mut rest_from = i64::MIN;
        for (i, zoom) in zooms.iter().enumerate() {
            // Otherwise the previous span went on into this zoom.
            if zoom.start.as_nanos() >= rest_from {
                let span = simulate(&zooms[i..], &watched, &|t| mapping.shot(t).1, style);
                rest_from = span.start + STEP * i64::try_from(span.views.len()).unwrap_or(i64::MAX / STEP);
                spans.push(span);
            }
        }
        Self { spans }
    }

    pub fn view(&self, time: MediaTime) -> View {
        let t = time.as_nanos();
        let i = self.spans.partition_point(|s| s.start <= t);
        let Some(span) = i.checked_sub(1).map(|i| &self.spans[i]) else {
            return View::WHOLE;
        };
        let since = t - span.start;
        let Ok(step) = usize::try_from(since / STEP) else {
            return View::WHOLE;
        };
        let Some(a) = span.views.get(step) else {
            return View::WHOLE;
        };
        let b = span.views.get(step + 1).unwrap_or(&View::WHOLE);
        #[expect(clippy::cast_precision_loss, reason = "below one step")]
        let w = (since % STEP) as f64 / STEP as f64;
        let mix = |a: f64, b: f64| a + (b - a) * w;
        View {
            scale: mix(a.scale, b.scale),
            pan: [mix(a.pan[0], b.pan[0]), mix(a.pan[1], b.pan[1])],
            tilt: [mix(a.tilt[0], b.tilt[0]), mix(a.tilt[1], b.tilt[1])],
        }
    }
}

/// What the camera looks at.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Watched {
    /// Fractions of the video.
    pub at: [f64; 2],
    pub text: bool,
}

/// The text being typed, else the pointer; `None` outside the video.
pub(crate) fn watched(
    track: &CursorTrack,
    typing: &TypingTrack,
    mapping: &CaptureMapping,
    time: MediaTime,
) -> Option<Watched> {
    let size = mapping.encoded_size();
    let in_video = |(x, y): (f64, f64), text| {
        let v = mapping.to_video(time, x, y);
        v.inside.then(|| Watched {
            at: [v.x / f64::from(size.width.max(1)), v.y / f64::from(size.height.max(1))],
            text,
        })
    };
    typing
        .at(time)
        .and_then(|caret| in_video(caret, true))
        .or_else(|| track.at(time).and_then(|p| in_video((p.x, p.y), false)))
}

/// The focus closest to `focus` for which an enlarged view stays in the
/// video, or goes beyond it as far as `edge` (1 to 0) allows.
fn inside(focus: f64, scale: f64, edge: f64) -> f64 {
    let half = 0.5 / scale * edge;
    focus.clamp(half, 1.0 - half)
}

/// The largest pan [`inside`] allows at `scale`.
fn pan_limit(scale: f64, edge: f64) -> f64 {
    if edge >= 1.0 {
        return 1.0;
    }
    (scale - edge) / (scale - 1.0).max(1e-9)
}

fn frequencies(motion: &SpringParams) -> (f64, f64) {
    let zoom = motion.stiffness.max(0.0).sqrt();
    (zoom, zoom * motion.pan_stiffness_ratio.max(0.0).sqrt())
}

/// Runs the springs from the start of `zooms[0]` through every zoom that
/// begins before they are at rest.
/// `shot_end` is when the display shown at a time gives way to another.
fn simulate(
    zooms: &[Zoom],
    watched: &impl Fn(MediaTime) -> Option<Watched>,
    shot_end: &impl Fn(MediaTime) -> i64,
    style: CameraStyle,
) -> Span {
    let follow = style.follow;
    let (pointer_zone, pan_speed) = match follow {
        Follow::Natural => (POINTER_ZONE, 1.0),
        Follow::Centered => (CENTERED_ZONE, CENTERED_SPEED),
    };
    let edge_of = |zoom: &Zoom| match (follow, zoom.target) {
        (Follow::Centered, ZoomTarget::FollowCursor) => CENTERED_EDGE,
        _ => 1.0,
    };
    // One limit for the whole span: it must not change between two zooms.
    let widest = zooms.iter().map(edge_of).fold(1.0, f64::min);
    let start = zooms[0].start.as_nanos();
    let mut views = Vec::new();
    let mut scale = Spring::at(1.0);
    let mut pan = [Spring::default(); 2];
    let mut tilt = [Spring::default(); 2];
    let mut centre = [0.5; 2];
    let mut current = 0;
    let mut shot = shot_end(zooms[0].start);
    let mut focus = opening_focus(&zooms[0], watched, shot, edge_of(&zooms[0]));
    let mut pan_target = [0.0; 2];
    let mut aim = zooms[0].scale;
    let mut t = start;
    loop {
        while zooms.get(current + 1).is_some_and(|z| z.start.as_nanos() <= t) {
            current += 1;
            let opened = shot_end(zooms[current].start);
            focus = opening_focus(&zooms[current], watched, opened, edge_of(&zooms[current]));
        }
        let cut = t >= shot;
        if cut {
            shot = shot_end(MediaTime::from_nanos(t));
        }
        let zoom = &zooms[current];
        let active = t < zoom.end.as_nanos();
        let (scale_frequency, pan_frequency) = frequencies(&zoom.motion);
        let pan_frequency = pan_frequency * pan_speed;
        let edge = edge_of(zoom);
        if active {
            aim = zoom.scale;
            if matches!(zoom.target, ZoomTarget::FollowCursor) {
                // The springs trail a moving target by about 2 / frequency:
                // aim at where the pointer will be by then.
                #[expect(clippy::cast_possible_truncation, reason = "at most 0.4 s")]
                let lead = ((2.0 / pan_frequency).min(0.4) * 1e9) as i64;
                // Not yet what the next display shows.
                let ahead = (t + lead).min(shot - 1);
                if cut && let Some(p) = watched(MediaTime::from_nanos(t)) {
                    focus = p.at.map(|at| inside(at, aim, edge));
                }
                // From the first letter on, or already when the zoom opens on it.
                let looks_at = MediaTime::from_nanos(
                    ahead
                        .max(zoom.start.as_nanos() + ENTRY.as_nanos())
                        .min(zoom.end.as_nanos())
                        .min(shot - 1),
                );
                let close = style.close_text && watched(looks_at).is_some_and(|w| w.text);
                if close {
                    aim = (zoom.scale * CLOSE_TEXT).max(CLOSE_TEXT_LEAST);
                }
                if ahead >= zoom.start.as_nanos() + ENTRY.as_nanos()
                    && let Some(p) = watched(MediaTime::from_nanos(ahead))
                {
                    let zone = match (p.text, close) {
                        (true, true) => CLOSE_TEXT_ZONE,
                        (true, false) => TEXT_ZONE,
                        _ => pointer_zone,
                    };
                    let free = zone * 0.5 / aim;
                    for (focus, at) in focus.iter_mut().zip(p.at) {
                        *focus = inside(focus.clamp(at - free, at + free), aim, edge);
                    }
                    if let Some(now) = watched(MediaTime::from_nanos(t)).filter(|w| w.text) {
                        let reach = TEXT_REACH / aim;
                        for (focus, at) in focus.iter_mut().zip(now.at) {
                            *focus = inside(focus.clamp(at - reach, at + reach), aim, edge);
                        }
                    }
                }
            }
            let limit = pan_limit(aim, edge);
            pan_target = focus.map(|f| (aim * (2.0 * f - 1.0) / (aim - 1.0)).clamp(-limit, limit));
            if cut {
                // Another display: there at once, while it is out of sight.
                pan = pan_target.map(Spring::at);
                tilt = [Spring::default(); 2];
            }
            if scale.value - 1.0 < REST {
                // Nothing is enlarged yet: aim straight at the place.
                pan = pan_target.map(Spring::at);
            }
        } else {
            let at_rest = (scale.value - 1.0).abs() < REST
                && scale.velocity.abs() < 1e-3
                && tilt.iter().all(|t| t.value.abs() < 1e-3);
            if at_rest || t - zoom.end.as_nanos() > MAX_TAIL {
                break;
            }
        }
        let shown = scale.value.max(1.0);
        let limit = pan_limit(shown, widest);
        let shown_pan = pan.map(|p| p.value.clamp(-limit, limit));
        for axis in 0..2 {
            // The place of the video in the middle of the view.
            let now = 0.5 + shown_pan[axis] * (shown - 1.0) / (2.0 * shown);
            let speed = if cut {
                0.0
            } else {
                (now - centre[axis]) / STEP_S * shown
            };
            centre[axis] = now;
            tilt[axis].step((speed / TILT_SPEED).tanh(), TILT_FREQUENCY, 1.0);
        }
        views.push(View {
            scale: shown,
            pan: shown_pan,
            tilt: tilt.map(|t| t.value),
        });
        scale.step(
            if active { aim } else { 1.0 },
            scale_frequency,
            zoom.motion.damping_ratio,
        );
        for (p, target) in pan.iter_mut().zip(pan_target) {
            p.step(target, pan_frequency, zoom.motion.damping_ratio);
        }
        t += STEP;
    }
    Span { start, views }
}

fn opening_focus(zoom: &Zoom, watched: &impl Fn(MediaTime) -> Option<Watched>, shot_end: i64, edge: f64) -> [f64; 2] {
    let focus = match zoom.target {
        ZoomTarget::Fixed { center } => center,
        ZoomTarget::FollowCursor => {
            let arrival = zoom.start.as_nanos() + ENTRY.as_nanos();
            match watched(MediaTime::from_nanos(
                arrival.min(zoom.end.as_nanos()).min(shot_end - 1),
            )) {
                Some(Watched { at: [x, y], text: true }) => [x + TEXT_ROOM / zoom.scale, y],
                Some(w) => w.at,
                None => [0.5, 0.5],
            }
        }
    };
    focus.map(|f| inside(f, zoom.scale, edge))
}

#[cfg(test)]
mod tests {
    use br_core::{PhysicalRect, PhysicalSize, ScaleFactor};
    use br_project::ids::ItemId;
    use br_project::input_log::{Buttons, InputEvent, InputKind, Modifiers};
    use br_project::schema::{CaptureGeometry, Frame, ZoomOrigin};
    use br_project::tracks::GeometryTrack;

    use super::*;
    use crate::layout::Layout;

    const VIDEO: PhysicalSize = PhysicalSize::new(1000, 500);

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    fn zoom(start: i64, end: i64, scale: f64, target: ZoomTarget) -> Zoom {
        Zoom {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            start: ms(start),
            end: ms(end),
            scale,
            target,
            style: ZoomStyle::Camera,
            glass: br_project::schema::GLASS,
            motion: SpringParams::default(),
            origin: ZoomOrigin::Manual,
        }
    }

    fn track(path: impl Iterator<Item = (i64, f32, f32)>) -> CursorTrack {
        let events: Vec<_> = path
            .map(|(t, x, y)| InputEvent {
                time: ms(t),
                kind: InputKind::Move,
                buttons: Buttons::default(),
                modifiers: Modifiers::default(),
                cursor_id: 0,
                x,
                y,
                data: 0,
            })
            .collect();
        CursorTrack::new(&events)
    }

    fn camera(zooms: &[Zoom], track: &CursorTrack) -> Camera {
        camera_with_text(zooms, track, &TypingTrack::default())
    }

    fn camera_with_text(zooms: &[Zoom], track: &CursorTrack, typing: &TypingTrack) -> Camera {
        camera_near_text(zooms, track, typing, false)
    }

    fn camera_near_text(zooms: &[Zoom], track: &CursorTrack, typing: &TypingTrack, close_text: bool) -> Camera {
        let mapping = CaptureMapping::new(
            CaptureGeometry {
                rect: PhysicalRect::new(0, 0, VIDEO.width, VIDEO.height),
                scale: ScaleFactor::new(1.0).unwrap(),
            },
            &GeometryTrack::default(),
            VIDEO,
        );
        Camera::new(
            zooms,
            SegmentId::from_index(0),
            track,
            typing,
            &mapping,
            &Reframe::default(),
            CameraStyle {
                follow: Follow::Natural,
                close_text,
            },
        )
    }

    fn layout() -> Layout {
        let frame = Frame {
            padding: 0.1,
            ..Frame::default()
        };
        Layout::new(PhysicalSize::new(1200, 600), VIDEO, &frame)
    }

    #[test]
    fn whole_without_zooms_and_away_from_them() {
        let t = track([(0, 10.0, 10.0)].into_iter());
        assert_eq!(camera(&[], &t).view(ms(500)), View::WHOLE);
        let c = camera(&[zoom(2000, 4000, 2.0, ZoomTarget::FollowCursor)], &t);
        assert_eq!(c.view(ms(1999)), View::WHOLE);
        assert_eq!(c.view(ms(2000)).scale, 1.0);
        assert_eq!(c.view(ms(9000)), View::WHOLE);
        assert_eq!(c.view(ms(-5)), View::WHOLE);
    }

    #[test]
    fn a_zoom_arrives_on_time_without_overshoot_or_jumps() {
        let t = track([(0, 700.0, 200.0)].into_iter());
        let c = camera(&[zoom(1000, 4000, 2.0, ZoomTarget::FollowCursor)], &t);
        let arrived = c.view(ms(1800));
        assert!(arrived.scale > 1.98, "{arrived:?}");
        // The pointer is in the middle of the picture.
        let l = layout();
        let (x, y) = l.with_view(&c.view(ms(3500))).video_to_canvas(700.0, 200.0);
        assert!((x - 600.0).abs() < 2.0 && (y - 300.0).abs() < 2.0, "({x}, {y})");
        let mut last = c.view(ms(900));
        for t in 900..7000 {
            let v = c.view(ms(t));
            assert!((1.0..=2.0 + 1e-9).contains(&v.scale), "{t} ms: {v:?}");
            assert!((v.scale - last.scale).abs() < 0.01, "{t} ms: {last:?} -> {v:?}");
            last = v;
        }
        assert_eq!(last, View::WHOLE);
    }

    #[test]
    fn the_video_never_leaves_its_frame() {
        // The pointer runs around, into the corners; two zooms follow each
        // other before the first has ended its way back.
        let path = (0..1000).map(|i| {
            let a = f64::from(i) * 0.02;
            #[expect(clippy::cast_possible_truncation, reason = "test path")]
            let at = |v: f64, size: f64| ((0.5 + v * 0.6).clamp(0.0, 0.999) * size) as f32;
            (i64::from(i) * 8, at(a.cos(), 1000.0), at((a * 1.7).sin(), 500.0))
        });
        let t = track(path);
        let c = camera(
            &[
                zoom(500, 3000, 3.0, ZoomTarget::FollowCursor),
                zoom(3200, 6000, 1.5, ZoomTarget::Fixed { center: [0.0, 1.0] }),
            ],
            &t,
        );
        let l = layout();
        for t in 0..9000 {
            let z = l.with_view(&c.view(ms(t)));
            let (a, b) = (l.content, z.content);
            assert!(b.x <= a.x + 1e-6 && b.y <= a.y + 1e-6, "{t} ms: {b:?}");
            assert!(b.x + b.width >= a.x + a.width - 1e-6, "{t} ms: {b:?}");
            assert!(b.y + b.height >= a.y + a.height - 1e-6, "{t} ms: {b:?}");
        }
    }

    #[test]
    fn a_centred_camera_keeps_the_pointer_central_even_in_the_corner() {
        let mapping = CaptureMapping::new(
            CaptureGeometry {
                rect: PhysicalRect::new(0, 0, VIDEO.width, VIDEO.height),
                scale: ScaleFactor::new(1.0).unwrap(),
            },
            &GeometryTrack::default(),
            VIDEO,
        );
        // From the middle to the top right corner in 0.8 s.
        let path = |t: i64| {
            let f = ((t - 2000) as f64 / 800.0).clamp(0.0, 1.0);
            (500.0 + 499.0 * f, 250.0 - 249.0 * f)
        };
        let track = track((0..600).map(|i| {
            let (x, y) = path(i * 10);
            (i * 10, x as f32, y as f32)
        }));
        let zooms = [zoom(0, 5500, 2.0, ZoomTarget::FollowCursor)];
        let plain = Frame {
            padding: 0.0,
            tilt: 0.0,
            ..Frame::default()
        };
        let still = Layout::new(VIDEO, VIDEO, &plain);
        let place = |follow, t: i64| {
            let camera = Camera::new(
                &zooms,
                SegmentId::from_index(0),
                &track,
                &TypingTrack::default(),
                &mapping,
                &Reframe::default(),
                CameraStyle {
                    follow,
                    close_text: false,
                },
            );
            let (x, y) = path(t);
            let (x, y) = still.with_view(&camera.view(ms(t))).video_to_canvas(x, y);
            (x / 1000.0, y / 500.0)
        };
        for t in [1500, 2200, 2400] {
            let (x, y) = place(Follow::Centered, t);
            assert!((x - 0.5).abs() < 0.12 && (y - 0.5).abs() < 0.12, "{t} ms: {x} {y}");
        }
        let (x, y) = place(Follow::Centered, 4500);
        assert!((x - 0.75).abs() < 0.02 && (y - 0.25).abs() < 0.02, "{x} {y}");
        let (x, y) = place(Follow::Natural, 4500);
        assert!(x > 0.98 && y < 0.02, "{x} {y}");
    }

    #[test]
    fn the_pointer_stays_in_the_middle_and_tiny_moves_do_not_move_the_camera() {
        // Still at the left until 2.5 s, a small move, then across in 0.8 s.
        let at = |t: i64| match t {
            ..2500 => 300.0,
            2500..3000 => 300.0 + (t - 2500) as f32 * 0.02,
            3000..3800 => 310.0 + (t - 3000) as f32 * 0.5,
            _ => 710.0,
        };
        let t = track((0..600).map(|i| (i * 8, at(i * 8), 250.0)));
        let c = camera(&[zoom(500, 6000, 2.0, ZoomTarget::FollowCursor)], &t);
        let settled = c.view(ms(2400));
        assert!((c.view(ms(2600)).pan[0] - settled.pan[0]).abs() < 1e-3);
        let l = layout();
        for t in 1400..6000 {
            let (x, _) = l.with_view(&c.view(ms(t))).video_to_canvas(f64::from(at(t)), 250.0);
            // The canvas is 1200 px wide.
            assert!((x - 600.0).abs() < 260.0, "{t} ms: pointer at {x}");
            if !(2600..4600).contains(&t) {
                assert!((x - 600.0).abs() < 50.0, "{t} ms: pointer at {x}");
            }
        }
        // It leans into the movement, and is straight again after it.
        assert!(c.view(ms(3400)).tilt[0] > 0.2, "{:?}", c.view(ms(3400)));
        assert!(c.view(ms(5900)).tilt[0].abs() < 0.01);
    }

    #[test]
    fn typed_text_stays_in_view_with_room_for_more() {
        // Two lines typed from left to right, the pointer resting elsewhere.
        let place = |t: i64| match t {
            ..4000 => (100.0 + (t - 1000) as f32 * 0.25, 200.0),
            _ => (100.0 + (t - 4000) as f32 * 0.25, 230.0),
        };
        let events: Vec<_> = (0..50)
            .map(|i| 1000 + i * 120)
            .map(|t| InputEvent {
                time: ms(t),
                kind: InputKind::Caret,
                buttons: Buttons::default(),
                modifiers: Modifiers::default(),
                cursor_id: 0,
                x: place(t).0,
                y: place(t).1,
                data: 0,
            })
            .collect();
        let pointer = track([(0, 900.0, 450.0)].into_iter());
        let c = camera_with_text(
            &[zoom(200, 8000, 2.0, ZoomTarget::FollowCursor)],
            &pointer,
            &TypingTrack::new(&events),
        );
        let l = layout();
        // The canvas is 1200 px wide, the picture in it from 120 to 1080.
        let caret = |t: i64| {
            let (x, y) = place(t);
            l.with_view(&c.view(ms(t))).video_to_canvas(f64::from(x), f64::from(y))
        };
        assert!(caret(1100).0 < 600.0, "no room to the right: {:?}", caret(1100));
        for t in 1100..6900 {
            // The caret has 0.4 s to come back after a new line.
            if (4000..4400).contains(&t) {
                continue;
            }
            let (x, y) = caret(t);
            assert!(
                (120.0..1080.0).contains(&x) && (60.0..540.0).contains(&y),
                "{t} ms: ({x}, {y})"
            );
        }
        // Once the typing is over, the pointer counts again.
        let (x, _) = l.with_view(&c.view(ms(7990))).video_to_canvas(900.0, 450.0);
        assert!(x < 1140.0, "pointer at {x}");
    }

    #[test]
    fn every_damping_settles_on_the_target() {
        for damping in [0.05, 0.5, 1.0, 1.0001, 2.0, 4.0] {
            for stiffness in [30.0, 180.0, 10_000.0] {
                let mut s = Spring::at(1.0);
                for _ in 0..120 * 60 {
                    s.step(3.0, f64::sqrt(stiffness), damping);
                    assert!(s.value.is_finite() && s.value < 5.0);
                }
                assert!((s.value - 3.0).abs() < 1e-3, "{damping} {stiffness}: {s:?}");
            }
        }
    }

    #[test]
    fn typed_text_is_seen_from_closer() {
        // The pointer rests far away while a line is typed, 25 px per letter.
        let t = track([(0, 900.0, 450.0)].into_iter());
        let events: Vec<_> = (0..24)
            .map(|i| InputEvent {
                time: ms(2000 + i * 120),
                kind: InputKind::Caret,
                buttons: Buttons::default(),
                modifiers: Modifiers::default(),
                cursor_id: 0,
                x: 200.0 + i as f32 * 25.0,
                y: 100.0,
                data: 0,
            })
            .collect();
        let typing = TypingTrack::new(&events);
        let zooms = [zoom(1200, 6000, 1.8, ZoomTarget::FollowCursor)];
        let far = camera_near_text(&zooms, &t, &typing, false);
        let close = camera_near_text(&zooms, &t, &typing, true);
        let at = ms(4000);
        assert!((far.view(at).scale - 1.8).abs() < 0.02);
        assert!(
            (close.view(at).scale - 1.8 * CLOSE_TEXT).abs() < 0.03,
            "{}",
            close.view(at).scale
        );
        for time in (2600..4700).step_by(100) {
            let caret = typing.at(ms(time)).unwrap();
            let (x, y) = layout()
                .with_view(&close.view(ms(time)))
                .video_to_canvas(caret.0, caret.1);
            assert!(
                (200.0..1000.0).contains(&x) && (0.0..600.0).contains(&y),
                "{time}: {x} {y}"
            );
        }
    }
}
