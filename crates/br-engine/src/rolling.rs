//! Instant replay: a recording split into short files, keeping only the newest.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use br_audio::mix::{Mixer, Tracks};
use br_audio::{SAMPLE_RATE, wav};
use br_codec::EncodedPacket;
#[cfg(not(windows))]
use br_codec::aac::{AAC_PRIMING, AacEncoder};
#[cfg(windows)]
use br_codec::mf::{AAC_PRIMING, AacEncoder};
use br_core::MediaTime;
use br_mux::AudioTrackConfig;
use br_project::schema::AudioStyle;

use crate::EngineError;
use crate::replay::ReplayBuffer;
use crate::video_file::VideoFile;

/// The shortest piece. A new one starts at the first keyframe after this.
const PIECE_NANOS: i64 = 10_000_000_000;

/// Set by the clip hotkey, taken at the next keyframe.
static CLIP_WANTED: AtomicBool = AtomicBool::new(false);

/// The file name, without `.mp4`, for the clip asked for.
static CLIP_NAME: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// Told each time a clip has been written.
static ON_SAVED: std::sync::OnceLock<fn(&Path)> = std::sync::OnceLock::new();

/// The first one given stays.
pub fn on_clip_saved(told: fn(&Path)) {
    let _ = ON_SAVED.set(told);
}

/// Saves a clip of the running replay without stopping the recording.
pub fn save_clip_now(name: String) {
    if let Ok(mut wanted) = CLIP_NAME.lock() {
        *wanted = name;
    }
    CLIP_WANTED.store(true, Ordering::Release);
}

pub(crate) struct RollingVideo {
    folder: PathBuf,
    fps: u32,
    buffer: ReplayBuffer,
    /// The piece being written, its path and when it started.
    current: Option<(VideoFile, PathBuf, i64)>,
    next: u64,
    /// Time of the newest frame written.
    last: i64,
    tracks: Tracks,
    style: AudioStyle,
    clips: u32,
    /// Where clips go; beside the recording if not set.
    clips_folder: Option<PathBuf>,
}

impl RollingVideo {
    /// `folder` must exist.
    pub(crate) fn new(folder: PathBuf, fps: u32, buffer: ReplayBuffer, tracks: Tracks, style: AudioStyle) -> Self {
        Self {
            folder,
            fps,
            buffer,
            current: None,
            next: 0,
            last: 0,
            tracks,
            style,
            clips: 0,
            clips_folder: None,
        }
    }

    pub(crate) fn write(&mut self, packet: &EncodedPacket, avcc: Option<Vec<u8>>) -> Result<(), EngineError> {
        let now = packet.pts.as_nanos();
        let full = self
            .current
            .as_ref()
            .is_some_and(|(_, _, start)| now - start >= PIECE_NANOS);
        // Only a keyframe can start a file.
        let wanted = packet.keyframe && self.current.is_some() && CLIP_WANTED.swap(false, Ordering::AcqRel);
        if wanted {
            tracing::info!("replay: saving a clip");
        }
        if wanted || (packet.keyframe && full) {
            self.close(now)?;
        }
        if wanted && let Err(e) = self.clip_in_background(now) {
            tracing::warn!("the clip was not saved: {e}");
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

    /// Saves what is kept as `clip-NNN.mp4` beside the recording, on its own
    /// thread so that the capture never waits.
    fn clip_in_background(&mut self, end: i64) -> Result<(), EngineError> {
        self.clips += 1;
        let folder = self
            .clips_folder
            .clone()
            .or_else(|| self.folder.parent().map(Path::to_path_buf));
        let folder = folder.unwrap_or_default();
        std::fs::create_dir_all(&folder).map_err(|e| EngineError::io(&folder, e))?;
        let name = CLIP_NAME.lock().map(|n| n.clone()).unwrap_or_default();
        let name = if name.is_empty() { "clip".to_owned() } else { name };
        // Never over an earlier clip.
        let mut out = folder.join(format!("{name}.mp4"));
        let mut again = 2;
        while out.exists() {
            out = folder.join(format!("{name} ({again}).mp4"));
            again += 1;
        }
        // Links of its own: the originals go on being deleted as they age.
        let own = self.folder.with_file_name(format!("clip-pieces-{:03}", self.clips));
        std::fs::create_dir_all(&own).map_err(|e| EngineError::io(&own, e))?;
        let mut pieces = Vec::new();
        for (i, piece) in self.buffer.pieces().enumerate() {
            let link = own.join(format!("{i:06}.mp4"));
            std::fs::hard_link(piece, &link)
                .or_else(|_| std::fs::copy(piece, &link).map(drop))
                .map_err(|e| EngineError::io(&link, e))?;
            pieces.push(link);
        }
        let (tracks, style, fps) = (self.tracks.clone(), self.style, self.fps);
        std::thread::Builder::new()
            .name("replay-clip".into())
            .spawn(move || {
                match make_clip(&pieces, &out, tracks, style, fps, end) {
                    Ok(()) => {
                        tracing::info!("clip saved: {}", out.display());
                        crate::chime::play();
                        if let Some(told) = ON_SAVED.get() {
                            told(&out);
                        }
                    }
                    Err(e) => tracing::warn!("the clip was not saved: {e}"),
                }
                if let Err(e) = std::fs::remove_dir_all(&own) {
                    tracing::warn!("could not remove the clip pieces: {e}");
                }
            })
            .map_err(|e| EngineError::Internal(e.to_string()))?;
        Ok(())
    }

    /// Joins what is kept into `out` at the end of the recording, then removes
    /// the pieces.
    pub(crate) fn save(mut self, out: &Path) -> Result<(), EngineError> {
        self.close(self.last)?;
        let pieces: Vec<PathBuf> = self.buffer.pieces().map(Path::to_path_buf).collect();
        make_clip(&pieces, out, self.tracks.clone(), self.style, self.fps, self.last)?;
        if let Err(e) = std::fs::remove_dir_all(&self.folder) {
            tracing::warn!("could not remove the replay pieces: {e}");
        }
        Ok(())
    }

    /// Finishes the piece being written and deletes the ones now too old.
    fn close(&mut self, now: i64) -> Result<(), EngineError> {
        let Some((file, path, start)) = self.current.take() else {
            return Ok(());
        };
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

/// Keeps the last `minutes` of a recording, or nothing for 0.
pub(crate) fn start(
    minutes: u8,
    bundle: &Path,
    fps: u32,
    tracks: Tracks,
    style: AudioStyle,
    clips_folder: Option<PathBuf>,
) -> Option<RollingVideo> {
    let buffer = ReplayBuffer::new(u64::from(minutes))?;
    let folder = bundle.join("replay-pieces");
    if let Err(e) = std::fs::create_dir_all(&folder) {
        tracing::warn!("instant replay is off: {e}");
        return None;
    }
    tracing::info!("instant replay: keeping {minutes} minutes");
    // A press from before this recording does not count.
    CLIP_WANTED.store(false, Ordering::Release);
    let mut replay = RollingVideo::new(folder, fps, buffer, tracks, style);
    replay.clips_folder = clips_folder;
    Some(replay)
}

/// Gives a packet to the replay. A failure turns the replay off and leaves the
/// recording running.
pub(crate) fn feed(replay: &mut Option<RollingVideo>, packet: &EncodedPacket, avcc: Option<Vec<u8>>) {
    if let Some(Err(e)) = replay.as_mut().map(|r| r.write(packet, avcc)) {
        tracing::warn!("instant replay stopped: {e}");
        *replay = None;
    }
}

/// Pieces and the matching stretch of sound into one file.
fn make_clip(
    pieces: &[PathBuf],
    out: &Path,
    mut tracks: Tracks,
    style: AudioStyle,
    fps: u32,
    end: i64,
) -> Result<(), EngineError> {
    // The sound files run from the start of the recording, on the same clock
    // as the pictures: take the part the kept pictures cover.
    tracks.system = tracks.system.filter(|p| p.exists());
    tracks.microphone = tracks.microphone.filter(|p| p.exists());
    let from = match pieces.first() {
        Some(piece) => {
            let info = br_mux::read(piece)?;
            info.samples().next().map(|s| info.time_of(s))
        }
        None => None,
    };
    let sound = match from {
        Some(from) if !tracks.is_empty() => sound(&tracks, style, from, MediaTime::from_nanos(end))
            .inspect_err(|e| tracing::warn!("the clip has no sound: {e}"))
            .ok(),
        _ => None,
    };
    br_mux::join(pieces.iter().map(PathBuf::as_path), out, fps, sound)?;
    Ok(())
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
