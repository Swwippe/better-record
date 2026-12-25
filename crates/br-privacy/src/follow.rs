//! Where private information is over time, from pictures looked at now and
//! then. What is between two of them is not known: the places cover it.

use br_core::MediaTime;

use crate::Area;
use crate::find::{Hit, Kind};

/// Text that is not read this many times is still there if it is read again
/// in the same place.
const MISSES: u32 = 3;

/// Something private, from when it is first seen until it is gone.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub kind: Kind,
    pub text: String,
    /// One after the other in time.
    pub spots: Vec<Spot>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub start: MediaTime,
    pub end: MediaTime,
    pub area: Area,
}

#[derive(Debug)]
struct Track {
    finding: Finding,
    area: Area,
    /// The time of the next picture after it was last seen, once there is one.
    left: Option<MediaTime>,
    misses: u32,
}

/// Takes what each picture has, in order.
#[derive(Debug, Default)]
pub struct Follower {
    open: Vec<Track>,
    closed: Vec<Finding>,
    last: MediaTime,
}

impl Follower {
    /// The picture at `time` has these.
    pub fn see(&mut self, time: MediaTime, hits: &[Hit]) {
        let before = self.last;
        self.last = time;
        let mut known: Vec<bool> = vec![false; self.open.len()];
        for hit in hits {
            // The same text, or something else read in the same place.
            let same = |t: &Track| t.finding.kind == hit.kind && plain(&t.finding.text) == plain(&hit.text);
            let there = |t: &Track| t.finding.kind == hit.kind && t.area.touches(hit.area);
            let free = |i: usize| !known.get(i).copied().unwrap_or(true);
            let track = (0..known.len())
                .filter(|i| free(*i) && same(&self.open[*i]))
                .min_by(|a, b| away(self.open[*a].area, hit.area).total_cmp(&away(self.open[*b].area, hit.area)))
                .or_else(|| (0..known.len()).find(|i| free(*i) && there(&self.open[*i])));
            if let Some(i) = track {
                known[i] = true;
                self.open[i].goes_on(before, time, hit.area);
            } else {
                self.open.push(Track::new(before, time, hit));
            }
        }
        for (track, known) in self.open.iter_mut().zip(&known) {
            if !known {
                track.left.get_or_insert(time);
                track.misses += 1;
            }
        }
        let (gone, open) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|t| t.misses > MISSES);
        self.open = open;
        self.closed.extend(gone.into_iter().map(|t: Track| t.close(time)));
    }

    /// From `time` on, another display is shown: nothing stays from one to the
    /// other, not even in the same place.
    pub fn cut(&mut self, time: MediaTime) {
        self.closed.extend(self.open.drain(..).map(|t| t.close(time)));
        self.last = time;
    }

    /// Everything that was found, by when it is first seen.
    pub fn finish(mut self, end: MediaTime) -> Vec<Finding> {
        self.closed.extend(self.open.into_iter().map(|t| t.close(end)));
        self.closed.sort_by_key(|f| f.spots.first().map(|s| s.start));
        self.closed
    }
}

impl Track {
    fn new(before: MediaTime, time: MediaTime, hit: &Hit) -> Self {
        Self {
            finding: Finding {
                kind: hit.kind,
                text: hit.text.clone(),
                spots: vec![Spot {
                    start: before,
                    end: time,
                    area: hit.area,
                }],
            },
            area: hit.area,
            left: None,
            misses: 0,
        }
    }

    fn goes_on(&mut self, before: MediaTime, time: MediaTime, area: Area) {
        self.misses = 0;
        self.left = None;
        let spots = &mut self.finding.spots;
        let Some(last) = spots.last_mut() else { return };
        if last.area.is_near(area) {
            last.end = time;
            last.area = last.area.with(area);
        } else {
            // On its way since the last picture where it was seen.
            let way = Spot {
                start: before.min(last.end),
                end: time,
                area: self.area.with(area),
            };
            last.end = way.start;
            spots.push(way);
            spots.push(Spot {
                start: time,
                end: time,
                area,
            });
        }
        self.area = area;
    }

    fn close(mut self, end: MediaTime) -> Finding {
        if let Some(last) = self.finding.spots.last_mut() {
            last.end = self.left.unwrap_or(end).max(last.end);
        }
        self.finding.spots.retain(|s| s.start < s.end);
        self.finding
    }
}

/// Without what is read differently from one time to the next.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn away(a: Area, b: Area) -> f64 {
    a.0.iter().zip(b.0).map(|(a, b)| (a - b).abs()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(half_seconds: i64) -> MediaTime {
        MediaTime::from_nanos(half_seconds * 500_000_000)
    }

    fn hit(text: &str, y: f64) -> Hit {
        Hit {
            kind: Kind::Email,
            text: text.into(),
            area: Area([0.1, y, 0.3, y + 0.02]),
        }
    }

    #[test]
    fn what_stays_is_one_spot_from_before_to_after() {
        let mut f = Follower::default();
        f.see(at(0), &[]);
        for i in 1..=6 {
            // Missed twice, and read a little differently.
            let seen = [hit(if i == 2 { "a@b.com," } else { "A@b.com" }, 0.5)];
            f.see(at(i), if i == 3 || i == 4 { &[] } else { &seen });
        }
        for i in 7..15 {
            f.see(at(i), &[]);
        }
        let found = f.finish(at(20));
        assert_eq!(found.len(), 1);
        let spots: Vec<_> = found[0].spots.iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(spots, [(at(0), at(7))]);
    }

    #[test]
    fn what_scrolls_is_covered_on_its_way() {
        let mut f = Follower::default();
        for (i, y) in (0..).zip([0.8, 0.8, 0.4, 0.4]) {
            f.see(at(i), &[hit("a@b.com", y)]);
        }
        let found = f.finish(at(10));
        let spots = &found[0].spots;
        assert_eq!(spots.len(), 3, "{spots:?}");
        assert_eq!((spots[1].start, spots[1].end), (at(1), at(2)));
        assert!(spots[1].area.is_near(Area([0.1, 0.4, 0.3, 0.82])));
        assert_eq!((spots[2].start, spots[2].end), (at(2), at(10)));
        // Nothing is left out in between.
        assert!(spots.windows(2).all(|s| s[0].end == s[1].start));
    }

    #[test]
    fn nothing_goes_over_to_another_display() {
        let mut f = Follower::default();
        f.see(at(0), &[hit("a@b.com", 0.5)]);
        f.see(at(2), &[hit("a@b.com", 0.5)]);
        f.cut(at(3));
        f.see(at(4), &[]);
        f.cut(at(7));
        f.see(at(8), &[hit("a@b.com", 0.5)]);
        let found = f.finish(at(10));
        let spots: Vec<_> = found.iter().flat_map(|f| &f.spots).map(|s| (s.start, s.end)).collect();
        assert_eq!(spots, [(at(0), at(3)), (at(7), at(10))]);
    }

    #[test]
    fn two_things_are_followed_apart() {
        let mut f = Follower::default();
        f.see(at(0), &[hit("a@b.com", 0.1), hit("c@d.com", 0.5)]);
        f.see(at(1), &[hit("c@d.com", 0.5), hit("a@b.com", 0.1)]);
        let found = f.finish(at(2));
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|f| f.spots.len() == 1 && f.spots[0].end == at(2)));
    }
}
