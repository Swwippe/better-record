//! The pointer over time, from a segment's input log: position (interpolated
//! between samples, or smoothed), shape, and whether it is in use.
//!
//! Smoothing averages the recorded path over a window centred on the frame's
//! time, so the pointer does not trail behind. What the average is off by at a
//! click is added back around it, fading in and out: the pointer glides
//! through the exact place of every click. While a button is held the recorded
//! path is shown, so a drag stays with what it drags.

use br_core::MediaTime;
use br_project::input_log::{InputEvent, InputKind};
use br_project::tracks::HIDDEN_CURSOR;

/// Positions are written only when they change (hook events, or the 8 ms
/// poll). Two samples further apart than a few poll periods mean the
/// pointer stood still in between: it is held, not interpolated, or it
/// would drift towards where it goes next before it moved.
pub const MAX_INTERPOLATION_GAP: MediaTime = MediaTime::from_nanos(25_000_000);

/// Half the smoothing window at full strength (ns).
const MAX_RADIUS: f64 = 380e6;
/// Half the window next to a click: enough to take the tremor out while the
/// pointer still slows down for the click as the hand did.
const CLICK_RADIUS: f64 = 60e6;
/// How far from a click its correction reaches.
const REACH: f64 = 350e6;
/// Samples of the path on each side of the window's centre: at most 4 ms
/// apart, closer than the recorded ones, so that none is skipped.
const TAPS: i32 = 95;

/// An unused pointer fades out in this time, and is back this long before it
/// moves again.
const FADE_OUT: i64 = 350_000_000;
const FADE_IN: i64 = 200_000_000;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Position {
    time: MediaTime,
    x: f64,
    y: f64,
}

/// The pointer at one time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerAt {
    /// Physical desktop pixels, continuous (the hotspot pixel's top-left).
    pub x: f64,
    pub y: f64,
    /// Index in the segment's cursor index; `None` while hidden or before
    /// any shape is known.
    pub shape: Option<u16>,
}

/// A button pressed at a place of the desktop (physical pixels).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Press {
    pub time: MediaTime,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Default)]
pub struct CursorTrack {
    positions: Vec<Position>,
    shapes: Vec<(MediaTime, u16)>,
    /// While a button is down (ns), in order and apart.
    held: Vec<(i64, i64)>,
    /// When the pointer moved, clicked or scrolled (ns).
    active: Vec<i64>,
    presses: Vec<Press>,
}

impl CursorTrack {
    /// From the events of `input.bin`, in time order.
    pub fn new(events: &[InputEvent]) -> Self {
        let mut track = Self::default();
        let mut presses: Vec<(i32, i64)> = Vec::new();
        for e in events {
            let t = e.time.as_nanos();
            match e.kind {
                InputKind::Press => {
                    track.held.push((t, t));
                    presses.push((e.data, t));
                    track.presses.push(Press {
                        time: e.time,
                        x: f64::from(e.x),
                        y: f64::from(e.y),
                    });
                }
                InputKind::Release => {
                    if let Some(i) = presses.iter().rposition(|p| p.0 == e.data) {
                        track.held.push((presses.remove(i).1, t));
                    }
                }
                _ => {}
            }
            if !matches!(e.kind, InputKind::CursorShape | InputKind::Shortcut | InputKind::Caret) {
                track.active.push(t);
            }
            match e.kind {
                InputKind::Move | InputKind::Press | InputKind::Release => track.positions.push(Position {
                    time: e.time,
                    x: f64::from(e.x),
                    y: f64::from(e.y),
                }),
                InputKind::CursorShape => track.shapes.push((e.time, e.cursor_id)),
                InputKind::Wheel | InputKind::HorizontalWheel | InputKind::Shortcut | InputKind::Caret => {}
            }
        }
        track.positions.sort_by_key(|p| p.time);
        track.shapes.sort_by_key(|s| s.0);
        track.active.sort_unstable();
        track.presses.sort_by_key(|p| p.time);
        track.held.sort_unstable();
        track.held.dedup_by(|next, kept| {
            let joined = next.0 <= kept.1;
            if joined {
                kept.1 = kept.1.max(next.1);
            }
            joined
        });
        track
    }

    /// The time of the last position.
    pub fn end(&self) -> MediaTime {
        self.positions.last().map_or(MediaTime::ZERO, |p| p.time)
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty()
    }

    /// Where the pointer is at `time`: linear between the samples around it,
    /// the first sample before them, the last one after them. `None` without
    /// any position.
    pub fn at(&self, time: MediaTime) -> Option<PointerAt> {
        let i = self.positions.partition_point(|p| p.time <= time);
        let (x, y) = match (
            i.checked_sub(1).and_then(|j| self.positions.get(j)),
            self.positions.get(i),
        ) {
            (Some(a), Some(b))
                if b.time > a.time && b.time.as_nanos() - a.time.as_nanos() <= MAX_INTERPOLATION_GAP.as_nanos() =>
            {
                #[expect(clippy::cast_precision_loss, reason = "interpolation weight")]
                let t = (time.as_nanos() - a.time.as_nanos()) as f64 / (b.time.as_nanos() - a.time.as_nanos()) as f64;
                (a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
            }
            (Some(a), _) => (a.x, a.y),
            (None, Some(b)) => (b.x, b.y),
            (None, None) => return None,
        };
        Some(PointerAt {
            x,
            y,
            shape: self.shape(time),
        })
    }

    /// Like [`at`](Self::at), with the position smoothed. `strength` 0 is the
    /// recorded path, 1 the smoothest.
    pub fn smoothed(&self, time: MediaTime, strength: f64) -> Option<PointerAt> {
        let mut pointer = self.at(time)?;
        let strength = strength.clamp(0.0, 1.0);
        let t = time.as_nanos();
        let i = self.held.partition_point(|h| h.0 <= t);
        let before = i.checked_sub(1).map(|i| self.held[i]);
        let after = self.held.get(i).copied();
        if strength <= 0.0 || before.is_some_and(|h| t <= h.1) {
            return Some(pointer);
        }
        let average = self.average(t, before, after, strength)?;
        (pointer.x, pointer.y) = average;
        // The corrections of both neighbours, each gone where the other rules.
        #[expect(clippy::cast_precision_loss, reason = "distances within a recording")]
        let distance = |a: i64, b: i64| (b - a) as f64;
        let reach = match (before, after) {
            (Some(b), Some(a)) => REACH.min(distance(b.1, a.0)),
            _ => REACH,
        };
        for (click, from) in [
            before.map(|h| (h.1, distance(h.1, t))),
            after.map(|h| (h.0, distance(t, h.0))),
        ]
        .into_iter()
        .flatten()
        {
            if from < reach {
                let exact = self.at(MediaTime::from_nanos(click))?;
                let drawn = self.average(click, before, after, strength)?;
                let weight = 1.0 - smoothstep(from / reach);
                pointer.x += (exact.x - drawn.0) * weight;
                pointer.y += (exact.y - drawn.1) * weight;
            }
        }
        Some(pointer)
    }

    /// The path averaged around `t`, which is between the holds `before` and
    /// `after`: less widely the closer it is to one of them.
    fn average(
        &self,
        t: i64,
        before: Option<(i64, i64)>,
        after: Option<(i64, i64)>,
        strength: f64,
    ) -> Option<(f64, f64)> {
        let to_click = before
            .map_or(i64::MAX, |h| t - h.1)
            .min(after.map_or(i64::MAX, |h| h.0 - t));
        let widest = strength * MAX_RADIUS;
        let narrowest = widest.min(CLICK_RADIUS);
        #[expect(clippy::cast_precision_loss, reason = "saturates far beyond the window")]
        let open = smoothstep(to_click as f64 / (1.5 * widest));
        let radius = narrowest + (widest - narrowest) * open;
        let (mut x, mut y, mut sum) = (0.0, 0.0, 0.0);
        for i in -TAPS..=TAPS {
            let u = f64::from(i) / f64::from(TAPS + 1);
            // Hann window: no step where a sample enters or leaves it.
            let weight = 1.0 + (std::f64::consts::PI * u).cos();
            #[expect(clippy::cast_possible_truncation, reason = "within the window")]
            let p = self.at(MediaTime::from_nanos(t + (u * radius) as i64))?;
            x += p.x * weight;
            y += p.y * weight;
            sum += weight;
        }
        Some((x / sum, y / sum))
    }

    /// The presses after `from`, up to `to`.
    pub fn presses(&self, from: MediaTime, to: MediaTime) -> &[Press] {
        let start = self.presses.partition_point(|p| p.time <= from);
        let end = self.presses.partition_point(|p| p.time <= to);
        &self.presses[start.min(end)..end]
    }

    /// How far a button looks pressed, 0 to 1. A short click takes a moment
    /// to be seen.
    pub fn pressed(&self, time: MediaTime) -> f64 {
        const DOWN: i64 = 90_000_000;
        const UP: i64 = 220_000_000;
        let t = time.as_nanos();
        let i = self.held.partition_point(|h| h.0 <= t + DOWN / 2);
        self.held[i.saturating_sub(2)..i]
            .iter()
            .map(|&(start, end)| {
                let from = start - DOWN / 2;
                let until = end.max(from + DOWN);
                #[expect(clippy::cast_precision_loss, reason = "a fraction of an animation")]
                let part = |since: i64, length: i64| smoothstep(since as f64 / length as f64);
                part(t - from, DOWN) * (1.0 - part(t - until, UP))
            })
            .fold(0.0, f64::max)
    }

    /// How visible the pointer is when it is hidden after `idle` without use.
    pub fn visibility(&self, time: MediaTime, idle: MediaTime) -> f32 {
        let t = time.as_nanos();
        let i = self.active.partition_point(|&a| a <= t);
        let last = i.checked_sub(1).map_or(0, |i| self.active[i]);
        let next = self.active.get(i).copied();
        let hidden_from = last.saturating_add(idle.as_nanos());
        // Too short to be worth fading out and in again.
        if next.is_some_and(|n| n - FADE_IN < hidden_from + FADE_OUT) {
            return 1.0;
        }
        #[expect(clippy::cast_precision_loss, reason = "a fraction of a fade")]
        let progress = |from: i64, length: i64| ((t - from) as f32 / length as f32).clamp(0.0, 1.0);
        let out = 1.0 - progress(hidden_from, FADE_OUT);
        out.max(next.map_or(0.0, |n| progress(n - FADE_IN, FADE_IN)))
    }

    fn shape(&self, time: MediaTime) -> Option<u16> {
        let s = self.shapes.partition_point(|s| s.0 <= time);
        s.checked_sub(1)
            .map(|j| self.shapes[j].1)
            .or_else(|| self.shapes.first().map(|s| s.1))
            .filter(|&id| id != HIDDEN_CURSOR)
    }
}

/// 0 to 1 with no slope at either end.
fn smoothstep(v: f64) -> f64 {
    let v = v.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

#[cfg(test)]
mod tests {
    use br_project::input_log::{Buttons, Modifiers};

    use super::*;

    fn event(ms: i64, kind: InputKind, x: f32, y: f32, cursor_id: u16) -> InputEvent {
        InputEvent {
            time: MediaTime::from_nanos(ms * 1_000_000),
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id,
            x,
            y,
            data: 0,
        }
    }

    fn at(track: &CursorTrack, ms: i64) -> PointerAt {
        track.at(MediaTime::from_nanos(ms * 1_000_000)).unwrap()
    }

    #[test]
    fn positions_are_interpolated_and_held_at_the_ends() {
        let track = CursorTrack::new(&[
            event(0, InputKind::CursorShape, 0.0, 0.0, 3),
            event(10, InputKind::Move, 100.0, 200.0, 3),
            event(20, InputKind::Move, 120.0, 180.0, 3),
            event(25, InputKind::Wheel, 999.0, 999.0, 3),
        ]);
        assert_eq!((at(&track, 0).x, at(&track, 0).y), (100.0, 200.0));
        assert_eq!((at(&track, 15).x, at(&track, 15).y), (110.0, 190.0));
        assert_eq!((at(&track, 99).x, at(&track, 99).y), (120.0, 180.0));
        assert_eq!(at(&track, 15).shape, Some(3));
    }

    #[test]
    fn a_still_pointer_is_held_until_it_moves() {
        // Still from 10 ms to 400 ms, then moving.
        let track = CursorTrack::new(&[
            event(10, InputKind::Move, 100.0, 100.0, 0),
            event(400, InputKind::Move, 104.0, 100.0, 0),
            event(408, InputKind::Move, 108.0, 100.0, 0),
        ]);
        assert_eq!(at(&track, 399).x, 100.0);
        assert_eq!(at(&track, 404).x, 106.0);
    }

    #[test]
    fn smoothing_is_exact_at_clicks_and_when_still() {
        // A jagged way to the right, a click at 800 ms, a drag from 1200 to
        // 1400 ms, then still.
        let x = |t: i64| t as f32 + if (t / 8) % 2 == 0 { 12.0 } else { -12.0 };
        let mut events: Vec<_> = (0..200)
            .map(|i| event(i * 8, InputKind::Move, x(i * 8), 50.0, 0))
            .collect();
        events.push(event(800, InputKind::Press, x(800), 50.0, 0));
        events.push(event(860, InputKind::Release, x(860), 50.0, 0));
        events.push(event(1200, InputKind::Press, x(1200), 50.0, 0));
        events.push(event(1400, InputKind::Release, x(1400), 50.0, 0));
        events.sort_by_key(|e| e.time);
        let track = CursorTrack::new(&events);
        let smooth = |t: i64| track.smoothed(MediaTime::from_nanos(t * 1_000_000), 1.0).unwrap();
        for t in [800, 830, 860, 1200, 1304, 1400] {
            assert_eq!(smooth(t), at(&track, t), "{t} ms");
        }
        assert!((smooth(2000).x - at(&track, 2000).x).abs() < 1e-9);
        // Between clicks: on the way, without the jags and without delay.
        for t in 400..450 {
            assert!((smooth(t).x - t as f64).abs() < 1.0, "{t} ms: {}", smooth(t).x);
        }
        // Never a jump, nor a tremor on the way to a click (the recorded path
        // turns by 6 px per ms and more).
        for t in 500..799 {
            let turn = smooth(t + 1).x - 2.0 * smooth(t).x + smooth(t - 1).x;
            // Half a pixel cannot be seen.
            assert!(turn.abs() < 0.5, "{t} ms: {turn}");
        }
        for t in 200..1800 {
            let step = (smooth(t).x - smooth(t - 1).x).abs();
            // The recorded path itself moves by up to 7 px per ms.
            assert!(step < 7.5, "{t} ms: {step}");
        }
        let raw = track.smoothed(MediaTime::from_nanos(404_000_000), 0.0).unwrap();
        assert_eq!(raw, at(&track, 404));
    }

    #[test]
    fn an_unused_pointer_fades_out_and_is_back_before_it_moves() {
        let track = CursorTrack::new(&[
            event(0, InputKind::Move, 1.0, 1.0, 0),
            event(1000, InputKind::Wheel, 1.0, 1.0, 0),
            event(6000, InputKind::Move, 5.0, 1.0, 0),
            event(8300, InputKind::Move, 6.0, 1.0, 0),
        ]);
        let seen = |t: i64| {
            track.visibility(
                MediaTime::from_nanos(t * 1_000_000),
                MediaTime::from_nanos(2_000_000_000),
            )
        };
        assert_eq!((seen(500), seen(2999)), (1.0, 1.0));
        assert!((seen(3175) - 0.5).abs() < 0.01);
        assert_eq!((seen(3400), seen(5700)), (0.0, 0.0));
        assert_eq!((seen(6000), seen(8200)), (1.0, 1.0));
        assert_eq!(seen(20_000), 0.0);
    }

    #[test]
    fn shapes_change_in_steps_and_hide() {
        let track = CursorTrack::new(&[
            event(0, InputKind::Move, 1.0, 1.0, 0),
            event(5, InputKind::CursorShape, 1.0, 1.0, 2),
            event(9, InputKind::CursorShape, 1.0, 1.0, HIDDEN_CURSOR),
        ]);
        // Before the first shape event, the first known shape.
        assert_eq!(at(&track, 1).shape, Some(2));
        assert_eq!(at(&track, 7).shape, Some(2));
        assert_eq!(at(&track, 9).shape, None);
        assert!(CursorTrack::new(&[]).at(MediaTime::ZERO).is_none());
    }
}
