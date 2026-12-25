//! When and where text was typed, from the text caret's recorded places.

use br_core::MediaTime;
use br_project::input_log::{InputEvent, InputKind};

/// A pause longer than this ends a piece of typing.
const PAUSE: i64 = 2_500_000_000;
/// The text stays the centre of attention this long after the last letter.
const HOLD: i64 = 1_500_000_000;
/// Fewer places than this are a key pressed in passing, not typing.
const MIN_PLACES: usize = 3;

/// Text typed without a long pause or a click in between.
#[derive(Debug, Clone, PartialEq)]
pub struct Burst {
    /// The caret's places in time order (never empty): physical desktop pixels.
    places: Vec<(i64, f64, f64)>,
    /// Attention goes back to the pointer from here on.
    until: i64,
}

impl Burst {
    pub fn start(&self) -> MediaTime {
        MediaTime::from_nanos(self.places[0].0)
    }

    pub fn end(&self) -> MediaTime {
        MediaTime::from_nanos(self.places[self.places.len() - 1].0)
    }

    pub fn first_place(&self) -> (f64, f64) {
        (self.places[0].1, self.places[0].2)
    }
}

#[derive(Debug, Clone, Default)]
pub struct TypingTrack {
    bursts: Vec<Burst>,
}

impl TypingTrack {
    /// From the events of `input.bin`, in time order.
    pub fn new(events: &[InputEvent]) -> Self {
        let mut bursts: Vec<Burst> = Vec::new();
        let mut open = false;
        for e in events {
            let t = e.time.as_nanos();
            match e.kind {
                InputKind::Caret => {
                    let place = (t, f64::from(e.x), f64::from(e.y));
                    match bursts.last_mut() {
                        Some(b) if open && t - b.places[b.places.len() - 1].0 <= PAUSE => b.places.push(place),
                        _ => bursts.push(Burst {
                            places: vec![place],
                            until: 0,
                        }),
                    }
                    open = true;
                    if let Some(b) = bursts.last_mut() {
                        b.until = t + HOLD;
                    }
                }
                InputKind::Press => {
                    if let Some(b) = bursts.last_mut() {
                        b.until = b.until.min(t);
                    }
                    open = false;
                }
                _ => {}
            }
        }
        bursts.retain(|b| b.places.len() >= MIN_PLACES);
        Self { bursts }
    }

    pub fn bursts(&self) -> &[Burst] {
        &self.bursts
    }

    /// The caret at `time`, while text is being typed.
    pub fn at(&self, time: MediaTime) -> Option<(f64, f64)> {
        let t = time.as_nanos();
        let i = self.bursts.partition_point(|b| b.places[0].0 <= t);
        let burst = &self.bursts[i.checked_sub(1)?];
        if t >= burst.until {
            return None;
        }
        let i = burst.places.partition_point(|p| p.0 <= t);
        let place = burst.places[i.checked_sub(1)?];
        Some((place.1, place.2))
    }
}

#[cfg(test)]
mod tests {
    use br_project::input_log::{Buttons, Modifiers};

    use super::*;

    fn event(ms: i64, kind: InputKind, x: f32) -> InputEvent {
        InputEvent {
            time: MediaTime::from_nanos(ms * 1_000_000),
            kind,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 0,
            x,
            y: 10.0,
            data: 0,
        }
    }

    #[test]
    fn typing_is_split_by_pauses_and_clicks() {
        let mut events: Vec<_> = [100, 200, 300, 2000, 5000, 5100, 5200, 5300, 9000, 9100]
            .into_iter()
            .map(|t| event(t, InputKind::Caret, t as f32))
            .collect();
        events.insert(7, event(5250, InputKind::Press, 0.0));
        let track = TypingTrack::new(&events);
        let ms = |t: MediaTime| t.as_nanos() / 1_000_000;
        let spans: Vec<_> = track.bursts().iter().map(|b| (ms(b.start()), ms(b.end()))).collect();
        // The click at 5250 leaves a single place after it; 9000 has two.
        assert_eq!(spans, [(100, 2000), (5000, 5200)]);
        let at = |t: i64| track.at(MediaTime::from_nanos(t * 1_000_000)).map(|p| p.0);
        assert_eq!((at(99), at(250), at(1900)), (None, Some(200.0), Some(300.0)));
        assert_eq!((at(3400), at(3600)), (Some(2000.0), None));
        assert_eq!((at(5249), at(5250)), (Some(5200.0), None));
    }
}
