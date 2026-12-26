//! Instant replay: which pieces of a rolling recording to keep.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The replay lengths a person can choose, in minutes.
pub const LENGTHS_MINUTES: [u64; 4] = [2, 4, 5, 10];

/// The newest pieces of a recording, oldest first.
#[derive(Debug)]
pub struct ReplayBuffer {
    keep: Duration,
    total: Duration,
    pieces: VecDeque<(PathBuf, Duration)>,
}

impl ReplayBuffer {
    /// `None` if the length is not one of [`LENGTHS_MINUTES`].
    pub fn new(minutes: u64) -> Option<Self> {
        LENGTHS_MINUTES.contains(&minutes).then(|| Self {
            keep: Duration::from_secs(minutes * 60),
            total: Duration::ZERO,
            pieces: VecDeque::new(),
        })
    }

    /// Adds a finished piece and returns the files that are now too old,
    /// for the caller to delete.
    pub fn push(&mut self, path: PathBuf, length: Duration) -> Vec<PathBuf> {
        self.total += length;
        self.pieces.push_back((path, length));
        let mut old = Vec::new();
        // A piece goes only when the rest still covers the whole length.
        while self
            .pieces
            .front()
            .is_some_and(|(_, first)| self.total - *first >= self.keep)
        {
            if let Some((path, length)) = self.pieces.pop_front() {
                self.total -= length;
                old.push(path);
            }
        }
        old
    }

    /// The pieces to join into a clip, oldest first.
    pub fn pieces(&self) -> impl Iterator<Item = &Path> {
        self.pieces.iter().map(|(path, _)| path.as_path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_chosen_length() {
        for minutes in LENGTHS_MINUTES {
            let mut buffer = ReplayBuffer::new(minutes).unwrap();
            let mut deleted = 0;
            for i in 0..100 {
                deleted += buffer.push(format!("{i}").into(), Duration::from_secs(10)).len();
            }
            let kept = minutes as usize * 6;
            assert_eq!(buffer.pieces().count(), kept);
            assert_eq!(deleted, 100 - kept);
            assert_eq!(buffer.pieces().last(), Some(Path::new("99")));
        }
    }

    #[test]
    fn refuses_other_lengths() {
        assert!(ReplayBuffer::new(3).is_none());
    }
}
