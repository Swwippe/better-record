//! What a recording looks like at one time: where the video is, how it and
//! the cursor move, and the clicks. The preview and the export both draw it.

use br_core::{MediaTime, PhysicalSize};
use br_project::ids::SegmentId;
use br_project::input_log::{InputEvent, InputKind};
use br_project::schema::{CameraStyle, Captions, ClickEffect, CursorStyle, Edit, Fit, Zoom};

use crate::camera::{Camera, watched};
use crate::compositor::{BlurDraw, ClickDraw, CursorDraw, Extras, LabelDraw, LensDraw, MAX_CLICKS, WebcamDraw};
use crate::cursor::CursorTrack;
use crate::cursors::{CursorSet, cursor_at};
use crate::ink::{Ink, InkDraw};
use crate::keys::shortcut_keys;
use crate::label::Typesetter;
use crate::layout::Layout;
use crate::lens::{Glass, Lenses};
use crate::mapping::CaptureMapping;
use crate::reframe::Reframe;
use crate::switch::slide;
use crate::typing::TypingTrack;
use crate::webcam::{Mix, place, split};

/// How long the shutter is open at full motion blur (ns).
const SHUTTER: f64 = 1e9 / 30.0;
/// How long a click's ring lives (ns).
const RING: i64 = 480_000_000;
/// The ring's final radius, in unscaled pixels for a cursor of size 1.
const RING_RADIUS: f64 = 24.0;
/// How much smaller the cursor gets while a button is pressed.
const PRESS_SHRINK: f64 = 0.18;
/// How far the cursor turns while pressed with [`ClickEffect::Tilt`], about
/// each axis (radians).
const PRESS_TILT: [f64; 2] = [0.32, 0.88];
/// The second ring of a ripple comes this much later (ns).
const RIPPLE_DELAY: i64 = 140_000_000;

/// How long a shortcut stays on screen, and how long it takes to come and to
/// go (ns).
const SHORTCUT: i64 = 1_500_000_000;
const SHORTCUT_IN: i64 = 160_000_000;
const SHORTCUT_OUT: i64 = 260_000_000;
/// Its text and its distance from the bottom, in parts of the canvas's
/// shorter side.
const SHORTCUT_SIZE: f64 = 0.034;
const SHORTCUT_BOTTOM: f64 = 0.06;
/// The widest a caption gets, in parts of the canvas's width.
const CAPTION_WIDTH: f64 = 0.8;
/// Opacity of the words that are still to be said (percent).
const UNSAID: u8 = 45;

/// One frame, but for the video itself and the background.
#[derive(Debug, Clone)]
pub struct Picture {
    pub layout: Layout,
    /// Where the video is when the shutter opens and closes.
    pub shutter: Option<[Layout; 2]>,
    pub cursor: Option<CursorDraw>,
    pub clicks: Vec<ClickDraw>,
    pub extras: Extras,
}

/// A recorded segment's movements.
#[derive(Debug)]
pub struct Recording {
    segment: SegmentId,
    track: CursorTrack,
    typing: TypingTrack,
    mapping: CaptureMapping,
    cursors: CursorSet,
    /// The shortcuts used, by the names of their keys.
    shortcuts: Vec<(i64, Vec<String>)>,
    ink: Ink,
    typesetter: Typesetter,
    /// The size of the webcam's pictures, if there is one.
    webcam: Option<PhysicalSize>,
    /// What the movements were made from.
    zooms: Vec<Zoom>,
    style: CameraStyle,
    part: Option<[f64; 2]>,
    camera: Camera,
    lenses: Lenses,
    reframe: Reframe,
}

impl Recording {
    pub fn new(segment: SegmentId, events: &[InputEvent], mapping: CaptureMapping, cursors: CursorSet) -> Self {
        Self {
            segment,
            track: CursorTrack::new(events),
            typing: TypingTrack::new(events),
            ink: Ink::new(events, &mapping),
            mapping,
            cursors,
            shortcuts: events
                .iter()
                .filter(|e| e.kind == InputKind::Shortcut)
                .map(|e| (e.time.as_nanos(), shortcut_keys(e.modifiers, e.data)))
                .collect(),
            typesetter: Typesetter::default(),
            webcam: None,
            zooms: Vec::new(),
            style: CameraStyle::default(),
            part: None,
            camera: Camera::default(),
            lenses: Lenses::default(),
            reframe: Reframe::default(),
        }
    }

    /// With a webcam whose pictures have this size.
    #[must_use]
    pub fn with_webcam(mut self, size: Option<PhysicalSize>) -> Self {
        self.webcam = size;
        self
    }

    pub fn picture(&mut self, time: MediaTime, canvas: PhysicalSize, edit: &Edit) -> Picture {
        let (video, frame) = (self.mapping.encoded_size(), &edit.canvas.shown_frame());
        let webcam = self.webcam.filter(|_| !edit.canvas.screen_only);
        let part = (edit.canvas.fit == Fit::Cover)
            .then(|| Layout::cover_part(canvas, video, frame))
            .filter(|p| p.iter().any(|v| *v < 1.0));
        self.update(edit, part);
        let fitted = Layout::new(canvas, video, frame);
        let mix_at = |t| webcam.map_or(Mix::NONE, |_| Mix::at(&edit.webcam, self.segment, t));
        let [beside, _] = split(canvas, frame);
        let layout_at = |t| {
            let still = match part {
                Some(_) => Layout::cover(canvas, video, frame, self.reframe.centre(t)),
                None => fitted,
            };
            let view = self.camera.view(t);
            let seen = still.with_view(&view);
            let share = mix_at(t).split;
            let seen = if share > 0.0 {
                seen.towards(&still.in_area(beside, &view, part.is_some(), frame), share)
            } else {
                seen
            };
            slide(&self.mapping, t).map_or(seen, |by| seen.slid(by))
        };
        let layout = layout_at(time);
        let shutter = self
            .shutter(time, frame.motion_blur)
            .map(|times| times.map(layout_at))
            .filter(|[open, close]| open != close);

        let style = &edit.cursor;
        let lens = self.lenses.at(time).map(|glass| {
            let through = |t: MediaTime| {
                let glass = self.lenses.at(t).unwrap_or(glass);
                magnify(&layout_at(t), &glass)
            };
            let (layout, at) = through(time);
            let shutter = self
                .shutter(time, frame.motion_blur)
                .map(|times| times.map(|t| through(t).0))
                .filter(|[open, close]| open != close);
            LensDraw {
                ink: self.ink(time, &layout, edit),
                x: at.0,
                y: at.1,
                radius: glass.size / 2.0 * f64::from(canvas.width.min(canvas.height)) * glass.open,
                layout,
                shutter,
                cursor: self.cursor(time, &|t| through(t).0, style),
                clicks: self.clicks(time, &layout, style.click_effect, style.scale),
            }
        });
        let cursor = self.cursor(time, &layout_at, style);
        let clicks = self.clicks(time, &layout, style.click_effect, style.scale);
        let blurs = edit
            .blurs
            .iter()
            .filter(|b| b.segment == self.segment && b.start <= time && time < b.end)
            .map(|b| BlurDraw {
                area: b.area,
                strength: b.strength,
            })
            .collect();
        let webcam = webcam.and_then(|size| {
            let at = |t| place(&mix_at(t), &edit.webcam, canvas, size, frame);
            let layout = at(time)?;
            let shutter = around(time, frame.motion_blur)
                .and_then(|[open, close]| Some([at(open)?, at(close)?]))
                .filter(|[open, close]| open != close);
            Some(WebcamDraw {
                layout,
                shutter,
                view: None,
            })
        });
        let mut labels: Vec<LabelDraw> = self.caption(time, canvas, &edit.captions).into_iter().collect();
        if edit.shortcuts.show {
            // Above the caption.
            let taken = labels.first().map_or(0.0, |l| f64::from(l.image.height) * 1.2);
            labels.extend(
                self.shortcut(time, canvas, &edit.shortcuts.hidden_ms)
                    .map(|l| LabelDraw { y: l.y - taken, ..l }),
            );
        }
        Picture {
            layout,
            shutter,
            cursor,
            clicks,
            extras: Extras {
                blurs,
                ink: self.ink(time, &layout, edit),
                lens,
                webcam,
                labels,
            },
        }
    }

    /// What was drawn with the mouse, on the canvas laid out by `layout`.
    fn ink(&self, time: MediaTime, layout: &Layout, edit: &Edit) -> Option<InkDraw> {
        let style = &edit.drawings;
        style
            .show
            .then(|| self.ink.at(time, layout, &self.mapping, style.color))?
    }

    /// Computes the movements again if what they depend on changed.
    fn update(&mut self, edit: &Edit, part: Option<[f64; 2]>) {
        if self.zooms == edit.zooms && self.style == edit.camera && self.part == part {
            return;
        }
        let (segment, track, typing, mapping) = (self.segment, &self.track, &self.typing, &self.mapping);
        if self.part != part || self.zooms != edit.zooms {
            self.reframe = part.map_or_else(Reframe::default, |part| {
                Reframe::new(part, &edit.zooms, segment, track, typing, mapping)
            });
        }
        self.camera = Camera::new(&edit.zooms, segment, track, typing, mapping, &self.reframe, edit.camera);
        self.lenses = Lenses::new(
            &edit.zooms,
            segment,
            |t| watched(track, typing, mapping, t),
            |t| mapping.shot(t).1,
        );
        self.style = edit.camera;
        self.part = part;
        self.zooms.clone_from(&edit.zooms);
    }

    /// When the shutter opens and closes for the frame at `time`: a frame
    /// never shows two displays.
    fn shutter(&self, time: MediaTime, blur: f64) -> Option<[MediaTime; 2]> {
        let (first, end) = self.mapping.shot(time);
        around(time, blur).map(|times| times.map(|t| MediaTime::from_nanos(t.as_nanos().clamp(first, end - 1))))
    }

    /// The cursor at `time` on the canvas laid out by `layout_at`.
    fn cursor(
        &self,
        time: MediaTime,
        layout_at: &dyn Fn(MediaTime) -> Layout,
        style: &CursorStyle,
    ) -> Option<CursorDraw> {
        let layout = layout_at(time);
        let mut cursor = cursor_at(time, &self.track, &self.mapping, &layout, &self.cursors, style)?;
        // Cut off by the frame: it would hang over the background.
        let c = &layout.content;
        let (x, y, _) = layout.canvas_to_flat().apply(cursor.x, cursor.y);
        if !(c.x - 1.0..=c.x + c.width + 1.0).contains(&x) || !(c.y - 1.0..=c.y + c.height + 1.0).contains(&y) {
            return None;
        }
        let place = |t| {
            let p = self.track.smoothed(t, style.smoothing)?;
            let v = self.mapping.to_video(t, p.x, p.y);
            Some(layout_at(t).video_to_canvas(v.x, v.y))
        };
        if let Some([open, close]) = self.shutter(time, style.motion_blur)
            && let (Some(a), Some(b)) = (place(open), place(close))
        {
            cursor.motion = [b.0 - a.0, b.1 - a.1];
        }
        let pressed = self.track.pressed(time);
        match style.click_effect {
            ClickEffect::None => {}
            ClickEffect::Tilt => cursor.tilt = PRESS_TILT.map(|t| t * pressed),
            _ => cursor.scale *= 1.0 - PRESS_SHRINK * pressed,
        }
        Some(cursor)
    }

    /// What is being said at `time`.
    fn caption(&mut self, time: MediaTime, canvas: PhysicalSize, captions: &Captions) -> Option<LabelDraw> {
        let line = captions
            .lines
            .iter()
            .filter(|l| captions.show && l.segment == self.segment)
            .find(|l| l.start <= time && time < l.end)?;
        let words: Vec<&str> = line.text.split_whitespace().collect();
        let letters: usize = words.iter().map(|w| w.chars().count()).sum();
        if letters == 0 {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "a fraction of a line")]
        let said =
            (time.as_nanos() - line.start.as_nanos()) as f64 / (line.end.as_nanos() - line.start.as_nanos()) as f64;
        let mut before = 0;
        let words: Vec<(String, u8)> = words
            .into_iter()
            .map(|word| {
                #[expect(clippy::cast_precision_loss, reason = "a few letters")]
                let begun = before as f64 / letters as f64 <= said;
                before += word.chars().count();
                (word.to_owned(), if begun || !captions.follow { 100 } else { UNSAID })
            })
            .collect();
        let short = f64::from(canvas.width.min(canvas.height));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a part of the canvas"
        )]
        let [size, widest] = [
            (captions.size * short).max(8.0),
            CAPTION_WIDTH * f64::from(canvas.width),
        ]
        .map(|v| v.round() as u32);
        let image = self.typesetter.caption(&words, size, widest);
        Some(LabelDraw {
            x: ((f64::from(canvas.width) - f64::from(image.width)) / 2.0).round(),
            y: (f64::from(canvas.height) - SHORTCUT_BOTTOM * short - f64::from(image.height)).round(),
            image,
            scale: 1.0,
            opacity: 1.0,
        })
    }

    /// The last shortcut used that is not hidden, while it is shown.
    fn shortcut(&mut self, time: MediaTime, canvas: PhysicalSize, hidden_ms: &[u32]) -> Option<LabelDraw> {
        let t = time.as_nanos();
        let i = self.shortcuts.partition_point(|s| s.0 <= t);
        let hidden = |used: i64| hidden_ms.iter().any(|&ms| i64::from(ms) == used / 1_000_000);
        let (used, keys) = self.shortcuts[..i].iter().rfind(|s| !hidden(s.0))?;
        let age = t - used;
        if age >= SHORTCUT {
            return None;
        }
        #[expect(clippy::cast_precision_loss, reason = "a fraction of an animation")]
        let part = |since: i64, length: i64| (since as f64 / length as f64).clamp(0.0, 1.0);
        let shown = part(age, SHORTCUT_IN).min(part(SHORTCUT - age, SHORTCUT_OUT));
        let shown = shown * shown * (3.0 - 2.0 * shown);
        let short = f64::from(canvas.width.min(canvas.height));
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a part of the canvas"
        )]
        let size = (SHORTCUT_SIZE * short).round().max(8.0) as u32;
        let image = self.typesetter.key_caps(keys, size);
        let scale = if shown < 1.0 { 0.9 + 0.1 * shown } else { 1.0 };
        let (w, h) = (f64::from(image.width) * scale, f64::from(image.height) * scale);
        Some(LabelDraw {
            x: (f64::from(canvas.width) - w) / 2.0,
            y: f64::from(canvas.height) - SHORTCUT_BOTTOM * short - (f64::from(image.height) + h) / 2.0,
            image,
            scale,
            #[expect(clippy::cast_possible_truncation, reason = "0 to 1")]
            opacity: shown as f32,
        })
    }

    /// What is drawn for the clicks before `time`, for a cursor of `size`.
    fn clicks(&self, time: MediaTime, layout: &Layout, effect: ClickEffect, size: f64) -> Vec<ClickDraw> {
        let delays: &[i64] = match effect {
            ClickEffect::None | ClickEffect::Press | ClickEffect::Tilt => &[],
            ClickEffect::Ring | ClickEffect::Pulse => &[0],
            ClickEffect::Ripple => &[0, RIPPLE_DELAY],
        };
        let Some(longest) = delays.last() else {
            return Vec::new();
        };
        let since = MediaTime::from_nanos(time.as_nanos() - RING - longest);
        // Those on the previous display left with it.
        let shot = self.mapping.shot(time).0;
        let mut draws: Vec<ClickDraw> = self
            .track
            .presses(since, time)
            .iter()
            .rev()
            .filter(|press| press.time.as_nanos() >= shot)
            .filter_map(|press| {
                let place = self.mapping.to_video(press.time, press.x, press.y);
                place.inside.then(|| {
                    let full = RING_RADIUS
                        * self.mapping.area_at(press.time).scale.get()
                        * size
                        * place.scale
                        * layout.scale();
                    (press.time, layout.video_to_canvas(place.x, place.y), full)
                })
            })
            .flat_map(|(pressed, at, full)| {
                delays.iter().filter_map(move |delay| {
                    let since = time.as_nanos() - pressed.as_nanos() - delay;
                    #[expect(clippy::cast_precision_loss, reason = "below a second")]
                    let age = since as f64 / RING as f64;
                    (0.0..1.0).contains(&age).then(|| click(effect, age, at, full))
                })
            })
            .take(MAX_CLICKS)
            .collect();
        draws.reverse();
        draws
    }
}

/// When the shutter opens and closes for the frame at `time`.
fn around(time: MediaTime, blur: f64) -> Option<[MediaTime; 2]> {
    #[expect(clippy::cast_possible_truncation, reason = "at most 17 ms")]
    let half = (blur.clamp(0.0, 1.0) * SHUTTER / 2.0) as i64;
    (half > 0).then(|| [-half, half].map(|d| MediaTime::from_nanos(time.as_nanos() + d)))
}

/// What `glass` shows of `layout`, and where it is on the canvas.
fn magnify(layout: &Layout, glass: &Glass) -> (Layout, (f64, f64)) {
    let video = layout.video;
    let (x, y) = (
        glass.at[0] * f64::from(video.width),
        glass.at[1] * f64::from(video.height),
    );
    let at = layout.video_to_canvas(x, y);
    // Without the tilt the place would be elsewhere: move it back there.
    let flat = layout.magnified(1.0, (0.0, 0.0));
    let straight = flat.video_to_canvas(x, y);
    let mut shown = flat.magnified(1.0 + (glass.scale - 1.0) * glass.open.min(1.0), straight);
    shown.content.x += at.0 - straight.0;
    shown.content.y += at.1 - straight.1;
    (shown, at)
}

/// A click `age` (0 to 1) into its animation; `full` is the final radius.
fn click(effect: ClickEffect, age: f64, (x, y): (f64, f64), full: f64) -> ClickDraw {
    let left = 1.0 - age;
    // Fast at first, then slowing down.
    let grown = 1.0 - left * left * left;
    let (radius, width, opacity, fill) = if effect == ClickEffect::Pulse {
        (0.45 + 0.4 * grown, 0.0, 0.6 * left, 1.0)
    } else {
        (0.25 + 0.75 * grown, 0.05 + 0.13 * left, 0.9 * left.powf(1.4), 0.22)
    };
    ClickDraw {
        x,
        y,
        radius: full * radius,
        width: full * width,
        #[expect(clippy::cast_possible_truncation, reason = "0 to 1")]
        opacity: opacity as f32,
        fill,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use br_core::{PhysicalRect, ScaleFactor};
    use br_project::input_log::{Buttons, InputKind, Modifiers};
    use br_project::schema::{CaptionLine, CaptureGeometry};
    use br_project::tracks::{CursorIndex, CursorKind, CursorShape, GeometryTrack};

    use super::*;

    const VIDEO: PhysicalSize = PhysicalSize::new(1000, 500);

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    fn event(t: i64, kind: InputKind, x: f32) -> InputEvent {
        InputEvent {
            time: ms(t),
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 0,
            x,
            y: 250.0,
            data: 0,
        }
    }

    /// To the right at 1 px per ms until 500 ms, a click at 1000 ms.
    fn recording() -> Recording {
        let mut events = vec![event(0, InputKind::CursorShape, 0.0)];
        events.extend((0..63).map(|i| event(i * 8, InputKind::Move, i as f32 * 8.0)));
        events.push(event(1000, InputKind::Press, 496.0));
        events.push(event(1060, InputKind::Release, 496.0));
        let mapping = CaptureMapping::new(
            CaptureGeometry {
                rect: PhysicalRect::new(0, 0, VIDEO.width, VIDEO.height),
                scale: ScaleFactor::new(1.0).unwrap(),
            },
            &GeometryTrack::default(),
            VIDEO,
        );
        let index = CursorIndex {
            cursors: vec![CursorShape {
                id: 0,
                kind: CursorKind::Arrow,
                hotspot: [0, 0],
                image: None,
                scale: ScaleFactor::new(1.0).unwrap(),
            }],
        };
        let set = CursorSet::load(&index, std::path::Path::new("."));
        Recording::new(SegmentId::from_index(0), &events, mapping, set)
    }

    #[test]
    fn a_drawing_follows_the_mouse_and_goes_after_a_while() {
        const PEN: Modifiers = Modifiers(Modifiers::LEFT_CTRL | Modifiers::LEFT_ALT);
        let mut r = recording();
        let events: Vec<_> = (0..125)
            .map(|i| InputEvent {
                modifiers: if (50..100).contains(&i) {
                    PEN
                } else {
                    Modifiers::default()
                },
                ..event(i * 8, InputKind::Move, i as f32 * 4.0)
            })
            .collect();
        r.ink = Ink::new(&events, &r.mapping);
        let mut edit = Edit::default();
        let mut ink = |t, edit: &Edit| r.picture(ms(t), VIDEO, edit).extras.ink;
        assert_eq!(ink(700, &edit), None, "not shown unless asked for");
        edit.drawings.show = true;
        assert_eq!(ink(390, &edit), None);
        let ends = |t: i64, edit: &Edit, ink: &mut dyn FnMut(i64, &Edit) -> Option<crate::ink::InkDraw>| {
            let points = ink(t, edit).unwrap().points;
            assert_eq!(points[0][2], 0.0);
            (points[1][0], points[points.len() - 1][0])
        };
        // From where the keys went down, to where the mouse is.
        let (start, middle) = ends(600, &edit, &mut ink);
        let (_, end) = ends(900, &edit, &mut ink);
        assert!(start < middle && middle < end, "{start} {middle} {end}");
        // It goes from its start.
        let (left, _) = ends(800 + 1600 + 300, &edit, &mut ink);
        assert!(left > start + 20.0, "{start} {left}");
        assert_eq!(ink(800 + 1600 + 460, &edit), None);
    }

    #[test]
    fn captions_are_shown_while_they_are_said() {
        let mut r = recording();
        let mut edit = Edit::default();
        edit.captions.lines.push(CaptionLine {
            id: br_project::ItemId::new(),
            segment: SegmentId::from_index(0),
            start: ms(100),
            end: ms(900),
            text: "one two".into(),
        });
        let mut labels = |t, edit: &Edit| r.picture(ms(t), VIDEO, edit).extras.labels;
        assert!(labels(99, &edit).is_empty() && labels(900, &edit).is_empty());
        let (first, second) = (labels(100, &edit), labels(800, &edit));
        // The image changes only when a word begins.
        assert!(!Arc::ptr_eq(&first[0].image, &second[0].image));
        assert!(Arc::ptr_eq(&first[0].image, &labels(200, &edit)[0].image));
        let l = &first[0];
        assert!(l.x > 0.0 && l.y + f64::from(l.image.height) < 500.0);
        edit.captions.show = false;
        assert!(labels(500, &edit).is_empty());
    }

    #[test]
    fn blur_follows_the_speed_and_the_setting() {
        let mut r = recording();
        let mut edit = Edit::default();
        edit.cursor.motion_blur = 1.0;
        let mut motion = |t, edit: &Edit| {
            let p = r.picture(ms(t), VIDEO, edit);
            (p.cursor.unwrap().motion, p.layout.scale())
        };
        let (moving, scale) = motion(250, &edit);
        // 1 px per ms for a thirtieth of a second.
        assert!((moving[0] / scale - 33.3).abs() < 1.0, "{moving:?}");
        assert!(moving[1].abs() < 1e-6);
        assert!(motion(1700, &edit).0[0].abs() < 1e-6);
        edit.cursor.motion_blur = 0.0;
        assert_eq!(motion(250, &edit).0, [0.0, 0.0]);
    }

    #[test]
    fn a_click_shows_a_ring_that_grows_and_fades() {
        let mut r = recording();
        let mut edit = Edit::default();
        let mut at = |t, edit: &Edit| r.picture(ms(t), VIDEO, edit);
        assert!(at(999, &edit).clicks.is_empty());
        let (early, late) = (at(1020, &edit), at(1300, &edit));
        assert_eq!((early.clicks.len(), late.clicks.len()), (1, 1));
        assert!(early.clicks[0].radius < late.clicks[0].radius);
        assert!(early.clicks[0].opacity > late.clicks[0].opacity);
        assert!(at(1481, &edit).clicks.is_empty());
        let (pressed, rested) = (at(1050, &edit).cursor.unwrap(), at(1600, &edit).cursor.unwrap());
        assert!(pressed.scale < rested.scale * 0.85);
        edit.cursor.click_effect = ClickEffect::Ripple;
        assert_eq!(at(1100, &edit).clicks.len(), 1);
        assert_eq!(at(1200, &edit).clicks.len(), 2);
        assert_eq!(at(1550, &edit).clicks.len(), 1);
        edit.cursor.click_effect = ClickEffect::Tilt;
        let tipped = at(1050, &edit);
        assert!(tipped.clicks.is_empty() && tipped.cursor.unwrap().tilt[1] > 0.5);
        assert_eq!(at(1600, &edit).cursor.unwrap().tilt, [0.0; 2]);
        edit.cursor.click_effect = ClickEffect::Press;
        let simple = at(1050, &edit);
        assert!(simple.clicks.is_empty() && simple.cursor.unwrap().scale < rested.scale * 0.85);
        edit.cursor.click_effect = ClickEffect::None;
        assert!(at(1020, &edit).clicks.is_empty());
        assert_eq!(at(1050, &edit).cursor.unwrap().scale, rested.scale);
    }

    #[test]
    fn the_cursor_leans_into_fast_movements() {
        let mut r = recording();
        let mut edit = Edit::default();
        // A video width per second to the right: clockwise.
        let lean = r.picture(ms(250), VIDEO, &edit).cursor.unwrap().lean;
        assert!((0.1..0.62).contains(&lean), "{lean}");
        assert_eq!(r.picture(ms(1700), VIDEO, &edit).cursor.unwrap().lean, 0.0);
        edit.cursor.lean = 0.0;
        assert_eq!(r.picture(ms(250), VIDEO, &edit).cursor.unwrap().lean, 0.0);
    }

    #[test]
    fn a_lens_magnifies_around_the_cursor() {
        use br_project::ids::ItemId;
        use br_project::schema::{SpringParams, ZoomOrigin, ZoomStyle, ZoomTarget};
        let mut r = recording();
        let mut edit = Edit::default();
        edit.zooms.push(Zoom {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            start: ms(800),
            end: ms(5000),
            scale: 2.0,
            target: ZoomTarget::FollowCursor,
            style: ZoomStyle::Lens,
            glass: br_project::schema::GLASS,
            motion: SpringParams::default(),
            origin: ZoomOrigin::Manual,
        });
        let p = r.picture(ms(3000), VIDEO, &edit);
        let lens = p.extras.lens.unwrap();
        assert_eq!(p.layout.zoom, 1.0);
        assert!((lens.layout.scale() / p.layout.scale() - 2.0).abs() < 0.01);
        assert!((lens.radius - 235.0).abs() < 3.0, "{}", lens.radius);
        let (outside, inside) = (p.cursor.unwrap(), lens.cursor.unwrap());
        // The glass is on the cursor, up to the movements it ignores.
        assert!((outside.x - inside.x).hypot(outside.y - inside.y) < 14.0);
    }

    #[test]
    fn only_the_screen_fills_everything_and_hides_the_webcam() {
        let mut r = recording().with_webcam(Some(PhysicalSize::new(640, 480)));
        let mut edit = Edit::default();
        assert!(r.picture(ms(0), VIDEO, &edit).extras.webcam.is_some());
        edit.canvas.screen_only = true;
        let p = r.picture(ms(0), VIDEO, &edit);
        assert!(p.extras.webcam.is_none());
        let (all, content) = (VIDEO, p.layout.content);
        assert!((content.width - f64::from(all.width)).abs() < 0.01 && content.x.abs() < 0.01);
        assert!((content.height - f64::from(all.height)).abs() < 0.01 && content.y.abs() < 0.01);
        assert_eq!(edit.canvas.shown_aspect(), br_project::schema::Aspect::Source);
        edit.canvas.fit = Fit::Cover;
        assert_eq!(edit.canvas.shown_aspect(), br_project::schema::Aspect::Landscape);
    }

    #[test]
    fn a_covered_portrait_canvas_keeps_the_cursor_in_sight() {
        let mut r = recording();
        let mut edit = Edit::default();
        edit.canvas.fit = Fit::Cover;
        let canvas = PhysicalSize::new(540, 960);
        for t in (0..2000).step_by(100) {
            let p = r.picture(ms(t), canvas, &edit);
            let c = p.cursor.unwrap_or_else(|| panic!("no cursor at {t}"));
            assert!((0.0..540.0).contains(&c.x), "{t}: {}", c.x);
            assert!(p.layout.content.height > 850.0);
        }
    }

    #[test]
    fn shortcuts_and_blurs_are_shown_in_their_time() {
        use br_project::ids::ItemId;
        use br_project::schema::Blur;
        let mut r = recording();
        r.shortcuts = vec![(ms(500).as_nanos(), vec!["Ctrl".into(), "S".into()])];
        let mut edit = Edit::default();
        edit.blurs.push(Blur {
            id: ItemId::new(),
            segment: SegmentId::from_index(0),
            start: ms(100),
            end: ms(200),
            area: [0.1, 0.1, 0.2, 0.2],
            strength: 0.5,
        });
        assert!(r.picture(ms(1000), VIDEO, &edit).extras.labels.is_empty());
        edit.shortcuts.show = true;
        let label = r.picture(ms(1000), VIDEO, &edit).extras.labels.remove(0);
        assert!((label.x + f64::from(label.image.width) / 2.0 - 500.0).abs() < 1.0 && label.opacity == 1.0);
        assert!(r.picture(ms(2001), VIDEO, &edit).extras.labels.is_empty());
        // One that is left out shows the one before it, or nothing.
        r.shortcuts.push((ms(900).as_nanos() + 400_000, vec!["F12".into()]));
        let width = |r: &mut Recording, edit: &Edit| {
            let labels = r.picture(ms(1000), VIDEO, edit).extras.labels;
            labels.first().map(|l| l.image.width)
        };
        assert_ne!(width(&mut r, &edit), Some(label.image.width));
        edit.shortcuts.hidden_ms = vec![900];
        assert_eq!(width(&mut r, &edit), Some(label.image.width));
        edit.shortcuts.hidden_ms.push(500);
        assert_eq!(width(&mut r, &edit), None);
        let blurs = |r: &mut Recording, t| r.picture(ms(t), VIDEO, &edit).extras.blurs.len();
        assert_eq!((blurs(&mut r, 99), blurs(&mut r, 150), blurs(&mut r, 200)), (0, 1, 0));
    }
}
