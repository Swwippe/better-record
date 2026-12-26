//! Instant replay: a recording split into short files, keeping only the newest.

use std::path::PathBuf;
use std::time::Duration;

use br_audio::mix::{Mixer, Tracks};
use br_audio::{SAMPLE_RATE, wav};
#[cfg(not(windows))]
use br_codec::aac::{AAC_PRIMING, AacEncoder};
#[cfg(windows)]
use br_codec::mf::{AAC_PRIMING, AacEncoder};
use br_codec::EncodedPacket;
use br_core::MediaTime;
use br_mux::AudioTrackConfig;
use br_project::schema::AudioStyle;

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
    /// Time of the newest frame written.
    last: i64,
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
            last: 0,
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
            self.last = now;
        }
        Ok(())
    }

    /// Joins what is kept into `out`, then removes the pieces.
    pub(crate) fn save(mut self, out: &std::path::Path, mut tracks: Tracks, style: AudioStyle) -> Result<(), EngineError> {
        self.close(self.last)?;
        // The sound files run from the start of the recording, on the same
        // clock as the pictures: take the part the kept pictures cover.
        tracks.system = tracks.system.filter(|p| p.exists());
        tracks.microphone = tracks.microphone.filter(|p| p.exists());
        let from = match self.buffer.pieces().next() {
            Some(piece) => {
                let info = br_mux::read(piece)?;
                info.samples().next().map(|s| info.time_of(s))
            }
            None => None,
        };
        let sound = match from {
            Some(from) if !tracks.is_empty() => sound(&tracks, style, from, MediaTime::from_nanos(self.last))
                .inspect_err(|e| tracing::warn!("the replay clip has no sound: {e}"))
                .ok(),
            _ => None,
        };
        br_mux::join(self.buffer.pieces(), out, self.fps, sound)?;
        if let Err(e) = std::fs::remove_dir_all(&self.folder) {
            tracing::warn!("could not remove the replay pieces: {e}");
        }
        Ok(())
    }

    /// Finishes the piece being written and deletes the ones now too old.
    fn close(&mut self, now: i64) -> Result<(), EngineError> {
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

/// The test switch: `BR_REPLAY_MINUTES` set to 2, 4, 5 or 10 keeps that much
/// of each recording as `replay.mp4` in its folder.
pub(crate) fn from_environment(bundle: &std::path::Path, fps: u32) -> Option<RollingVideo> {
    let minutes = std::env::var("BR_REPLAY_MINUTES").ok()?.trim().parse().ok()?;
    let buffer = ReplayBuffer::new(minutes)?;
    let folder = bundle.join("replay-pieces");
    if let Err(e) = std::fs::create_dir_all(&folder) {
        tracing::warn!("instant replay is off: {e}");
        return None;
    }
    tracing::info!("instant replay test: keeping {minutes} minutes");
    Some(RollingVideo::new(folder, fps, buffer))
}

/// Gives a packet to the replay. A failure turns the replay off and leaves the
/// recording running.
pub(crate) fn feed(replay: &mut Option<RollingVideo>, packet: &EncodedPacket, avcc: Option<Vec<u8>>) {
    if let Some(Err(e)) = replay.as_mut().map(|r| r.write(packet, avcc)) {
        tracing::warn!("instant replay stopped: {e}");
        *replay = None;
    }
}

/// The computer's sound and the microphone between two times, mixed and encoded.
fn sound(
    tracks: &Tracks,
    style: AudioStyle,
    from: MediaTime,
    to: MediaTime,
) -> Result<(AudioTrackConfig, Vec<Vec<u8>>), EngineError> {
    const CHANNELS: u16 = 2;
    let mut mixer = Mixer::open(tracks, style)?;
    let start = br_audio::frame_of(from);
    let frames = usize::try_from(br_audio::frame_of(to) - start).unwrap_or(0);
    mixer.seek(start)?;
    let mut encoder = AacEncoder::new(SAMPLE_RATE, CHANNELS)?;
    let track = AudioTrackConfig {
        config: encoder.config().to_vec(),
        sample_rate: SAMPLE_RATE,
        channels: CHANNELS,
        bitrate: encoder.bitrate(),
        priming: AAC_PRIMING,
        samples: frames as u64,
    };
    let mut packets = Vec::new();
    let mut block = Vec::new();
    let mut left = frames * usize::from(CHANNELS);
    while left > 0 {
        block.clear();
        mixer.next_block(&mut block)?;
        block.truncate(left);
        if block.is_empty() {
            break;
        }
        left -= block.len();
        let pcm: Vec<i16> = block.iter().map(|s| wav::to_i16(*s)).collect();
        packets.extend(encoder.encode(&pcm)?);
    }
    packets.extend(encoder.finish()?);
    Ok((track, packets))
}
