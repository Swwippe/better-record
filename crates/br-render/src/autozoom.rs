//! Where to zoom, from the clicks and the typing of a recording.

use br_core::MediaTime;

use crate::camera::ENTRY;

/// Moments closer than this share a zoom.
const JOIN: i64 = 2_500_000_000;
/// The zoom stays this long after the last moment, to show what it did.
const HOLD: i64 = 1_600_000_000;
/// Between two zooms the whole picture is shown at least this long;
/// otherwise they are one.
const MIN_GAP: i64 = 1_200_000_000;
/// What starts this close to the end is the click that stops the recording.
const STOP_CLICK: i64 = 1_000_000_000;

/// The enlargement of generated zooms.
pub const SCALE: f64 = 1.8;

/// Spans to zoom into, in order and apart, for `moments` (first and last time
/// of each, sorted) of a recording of length `duration`. The camera has
/// arrived when the first moment of a span begins.
pub fn spans(moments: &[(MediaTime, MediaTime)], duration: MediaTime) -> Vec<(MediaTime, MediaTime)> {
    let duration = duration.as_nanos();
    let mut spans: Vec<(i64, i64, i64)> = Vec::new();
    for (first, last) in moments.iter().map(|m| (m.0.as_nanos(), m.1.as_nanos())) {
        if first < 0 || first >= duration - STOP_CLICK {
            continue;
        }
        let start = (first - ENTRY.as_nanos()).max(0);
        let end = (last + HOLD).min(duration);
        match spans.last_mut() {
            Some((_, previous_end, previous)) if first - *previous <= JOIN || start - *previous_end < MIN_GAP => {
                *previous_end = end.max(*previous_end);
                *previous = last.max(*previous);
            }
            _ => spans.push((start, end, last)),
        }
    }
    spans
        .into_iter()
        .map(|(start, end, _)| (MediaTime::from_nanos(start), MediaTime::from_nanos(end)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(clicks: &[i64], duration: i64) -> Vec<(i64, i64)> {
        let moments: Vec<_> = clicks.iter().map(|&c| (c, c)).collect();
        found_long(&moments, duration)
    }

    fn found_long(moments: &[(i64, i64)], duration: i64) -> Vec<(i64, i64)> {
        let ms = |v: i64| MediaTime::from_nanos(v * 1_000_000);
        let moments: Vec<_> = moments.iter().map(|m| (ms(m.0), ms(m.1))).collect();
        spans(&moments, ms(duration))
            .into_iter()
            .map(|(a, b)| (a.as_nanos() / 1_000_000, b.as_nanos() / 1_000_000))
            .collect()
    }

    #[test]
    fn clicks_close_together_share_a_zoom() {
        assert_eq!(found(&[3000, 4000, 6000], 20_000), [(2200, 7600)]);
        assert_eq!(found(&[3000, 9000], 20_000), [(2200, 4600), (8200, 10_600)]);
        // Zooming out for less than the minimum gap would only flicker.
        assert_eq!(found(&[3000, 6000], 20_000), [(2200, 7600)]);
    }

    #[test]
    fn typing_is_shown_to_its_end() {
        // A click into a field, a long text, a click during its last word.
        assert_eq!(
            found_long(&[(3000, 3000), (4000, 12_000), (11_000, 11_000)], 20_000),
            [(2200, 13_600)]
        );
    }

    #[test]
    fn spans_stay_inside_and_skip_the_stop_click() {
        assert_eq!(found(&[100, 9500], 10_000), [(0, 1700)]);
        assert_eq!(found(&[8900], 10_000), [(8100, 10_000)]);
        assert_eq!(found(&[], 10_000), []);
        assert_eq!(found(&[200], 900), []);
    }
}
