//! Instant replay: a recording split into short files, keeping only the newest.

// Not used until the replay session is added.
#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Duration;

use br_codec::EncodedPacket;

use crate::EngineError;
use crate::replay::ReplayBuffer;
use crate::video_file::VideoFile;

/// The shortest piece. A new one starts at the first keyframe after this.
const PIECE_NANOS: i64 = 10_000_000_000;

pub(crate) struct RollingVideo {
    folder: PathBuf,
    fps: u32,
    buffer: ReplayBuffer,
    /// The piece being written, its path and when it started.
    current: Option<(VideoFile, PathBuf, i64)>,
    next: u64,
}

impl RollingVideo {
    /// `folder` must exist.
    pub(crate) fn new(folder: PathBuf, fps: u32, buffer: ReplayBuffer) -> Self {
        Self {
            folder,
            fps,
            buffer,
            current: None,
            next: 0,
        }
    }

    pub(crate) fn write(&mut self, packet: &EncodedPacket, avcc: Option<Vec<u8>>) -> Result<(), EngineError> {
        let now = packet.pts.as_nanos();
        let full = self
            .current
            .as_ref()
            .is_some_and(|(_, _, start)| now - start >= PIECE_NANOS);
        // Only a keyframe can start a file.
        if packet.keyframe && full {
            self.close(now)?;
        }
        if self.current.is_none() {
            if !packet.keyframe {
                return Ok(());
            }
            let path = self.folder.join(format!("replay-{:06}.mp4", self.next));
            self.next += 1;
            self.current = Some((VideoFile::new(path.clone(), self.fps), path, now));
        }
        if let Some((file, _, _)) = self.current.as_mut() {
            file.write(packet, || avcc)?;
        }
        Ok(())
    }

    /// Finishes the piece being written and deletes the ones now too old.
    pub(crate) fn close(&mut self, now: i64) -> Result<(), EngineError> {
        let Some((file, path, start)) = self.current.take() else { return Ok(()) };
        file.finish()?;
        let length = Duration::from_nanos(u64::try_from(now - start).unwrap_or(0));
        for old in self.buffer.push(path, length) {
            if let Err(e) = std::fs::remove_file(&old) {
                tracing::warn!("could not delete old replay piece {}: {e}", old.display());
            }
        }
        Ok(())
    }
}
