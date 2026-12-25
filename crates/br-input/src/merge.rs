//! Bounded reordering of input events before they are written.
//!
//! `input.bin` requires non-decreasing times. On Windows every source (mouse
//! hook, keyboard hook, cursor poll) runs on one thread and is timestamped in
//! order, so this buffer normally passes events straight through. It exists
//! so that a source on another thread (or another OS backend) can never break
//! the log: events are held for a short window, released in time order, and
//! an event older than what was already released is moved to that time and
//! counted rather than rejected.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use br_core::MediaTime;
use br_project::input_log::InputEvent;

/// Heap entry ordered by time, then arrival order (stable for equal times).
#[derive(Debug, Clone, Copy)]
struct Entry {
    time: MediaTime,
    seq: u64,
    event: InputEvent,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        (self.time, self.seq) == (other.time, other.seq)
    }
}

impl Eq for Entry {}

impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Entry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.time, self.seq).cmp(&(other.time, other.seq))
    }
}

#[derive(Debug)]
pub struct Merger {
    heap: BinaryHeap<Reverse<Entry>>,
    window: MediaTime,
    capacity: usize,
    seq: u64,
    released: Option<MediaTime>,
    late: u64,
}

impl Merger {
    /// `window`: how long an event is held for older ones to arrive.
    /// `capacity`: beyond it the oldest events are released early.
    pub fn new(window: MediaTime, capacity: usize) -> Self {
        Self {
            heap: BinaryHeap::with_capacity(capacity.min(4_096)),
            window,
            capacity: capacity.max(1),
            seq: 0,
            released: None,
            late: 0,
        }
    }

    pub fn push(&mut self, mut event: InputEvent) {
        if let Some(released) = self.released
            && event.time < released
        {
            event.time = released;
            self.late += 1;
        }
        self.seq += 1;
        self.heap.push(Reverse(Entry {
            time: event.time,
            seq: self.seq,
            event,
        }));
    }

    /// Releases, in time order, every event older than `now - window`, and
    /// more if the buffer is over capacity.
    pub fn release(&mut self, now: MediaTime, out: &mut impl FnMut(InputEvent)) {
        let horizon = now.checked_sub(self.window).unwrap_or(MediaTime::ZERO);
        while let Some(Reverse(top)) = self.heap.peek() {
            if top.time > horizon && self.heap.len() <= self.capacity {
                break;
            }
            self.pop_into(out);
        }
    }

    /// Releases everything (end of recording).
    pub fn drain(&mut self, out: &mut impl FnMut(InputEvent)) {
        while !self.heap.is_empty() {
            self.pop_into(out);
        }
    }

    /// Events that arrived after a later one had been released.
    pub fn late_events(&self) -> u64 {
        self.late
    }

    pub fn buffered(&self) -> usize {
        self.heap.len()
    }

    fn pop_into(&mut self, out: &mut impl FnMut(InputEvent)) {
        if let Some(Reverse(e)) = self.heap.pop() {
            self.released = Some(self.released.map_or(e.time, |r| r.max(e.time)));
            out(e.event);
        }
    }
}

#[cfg(test)]
mod tests {
    use br_project::input_log::{Buttons, InputKind, Modifiers};

    use super::*;

    fn ev(ms: i64, data: i32) -> InputEvent {
        InputEvent {
            time: MediaTime::from_nanos(ms * 1_000_000),
            kind: InputKind::Move,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 1,
            x: 0.0,
            y: 0.0,
            data,
        }
    }

    fn ms(v: i64) -> MediaTime {
        MediaTime::from_nanos(v * 1_000_000)
    }

    #[test]
    fn reorders_within_the_window() {
        let mut m = Merger::new(ms(30), 1_000);
        let mut out = Vec::new();
        for (t, d) in [(10, 1), (12, 2), (11, 3), (40, 4), (39, 5)] {
            m.push(ev(t, d));
        }
        m.release(ms(45), &mut |e| out.push(e.data));
        assert_eq!(out, vec![1, 3, 2]); // up to 15 ms
        m.drain(&mut |e| out.push(e.data));
        assert_eq!(out, vec![1, 3, 2, 5, 4]);
        assert_eq!(m.late_events(), 0);
    }

    #[test]
    fn late_events_are_clamped_never_out_of_order() {
        let mut m = Merger::new(ms(5), 1_000);
        let mut times = Vec::new();
        m.push(ev(100, 1));
        m.release(ms(200), &mut |e| times.push(e.time));
        m.push(ev(50, 2)); // older than what was already written
        m.drain(&mut |e| times.push(e.time));
        assert_eq!(times, vec![ms(100), ms(100)]);
        assert_eq!(m.late_events(), 1);
    }

    #[test]
    fn capacity_bounds_memory() {
        let mut m = Merger::new(ms(1_000_000), 8);
        let mut out = Vec::new();
        for t in 0..20 {
            m.push(ev(t, i32::try_from(t).unwrap()));
        }
        m.release(ms(0), &mut |e| out.push(e.data));
        assert_eq!(m.buffered(), 8);
        assert_eq!(out, (0..12).collect::<Vec<_>>());
    }

    #[test]
    fn equal_times_keep_arrival_order() {
        let mut m = Merger::new(ms(0), 100);
        let mut out = Vec::new();
        for d in 0..5 {
            m.push(ev(7, d));
        }
        m.drain(&mut |e| out.push(e.data));
        assert_eq!(out, vec![0, 1, 2, 3, 4]);
    }
}
