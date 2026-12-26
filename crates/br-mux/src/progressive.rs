//! Classic ("progressive") MP4 writer for exported videos: one index for the
//! whole file, in front of the media, as editors and web sites expect.
//!
//! ```text
//! ftyp  moov  free  mdat
//! ```
//!
//! The number of frames is known beforehand, so room for the index is kept at
//! the start of the file and filled in at the end: nothing is copied twice.
//! Should the index not fit, it goes after the media, which is also valid.
//!
//! The file is only playable once finished. A recording, which must survive a
//! crash, uses [`crate::Mp4Writer`].

use std::io::{Seek, SeekFrom, Write};

use br_core::PhysicalSize;

use crate::audio::{AudioTrackConfig, write_trak};
use crate::boxes::{u32_be, u64_be, write_box, write_full_box};
use crate::writer::{ParameterSets, SecondTrack, Tables, write_moov};
use crate::{MuxError, VideoTrackConfig};

/// `mdat` with a 64-bit size.
const MDAT_HEADER: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressiveStats {
    pub frames: u32,
    pub bytes: u64,
    /// The index is in front of the media.
    pub index_first: bool,
}

/// Samples of one track stored one after the other.
#[derive(Debug, Clone, Copy)]
struct Chunk {
    offset: u64,
    samples: u32,
}

/// The sound written so far.
#[derive(Debug)]
struct Audio {
    track: AudioTrackConfig,
    sizes: Vec<u32>,
    chunks: Vec<Chunk>,
}

/// Which track the last sample belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    None,
    Video,
    Audio,
}

/// Writes frames of equal duration.
#[derive(Debug)]
pub struct ProgressiveWriter<W: Write + Seek> {
    out: W,
    track: VideoTrackConfig,
    sets: ParameterSets,
    size: PhysicalSize,
    /// In units of the track's timescale.
    frame_duration: u32,
    /// One per frame when they differ; empty when all are `frame_duration`.
    durations: Vec<u32>,
    /// Where the room for the index starts, and its length.
    reserved: (u64, u64),
    media_start: u64,
    position: u64,
    sizes: Vec<u32>,
    keyframes: Vec<u32>,
    chunks: Vec<Chunk>,
    audio: Option<Audio>,
    last: Last,
}

impl<W: Write + Seek> ProgressiveWriter<W> {
    /// `frames` is how many are expected (a wrong number only moves the index).
    pub fn new(
        mut out: W,
        track: VideoTrackConfig,
        frame_duration: u32,
        frames: u32,
        audio: Option<AudioTrackConfig>,
    ) -> Result<Self, MuxError> {
        if let Some(audio) = &audio {
            audio.validate()?;
        }
        if track.timescale == 0 || frame_duration == 0 {
            return Err(MuxError::InvalidTrack("timescale and frame duration must not be zero"));
        }
        let (sets, size) = ParameterSets::of(&track.avcc)?;
        let mut head = Vec::new();
        write_box(&mut head, b"ftyp", |o| {
            o.extend_from_slice(b"isom");
            u32_be(o, 0x200);
            for brand in [b"isom", b"iso2", b"avc1", b"mp41"] {
                o.extend_from_slice(brand);
            }
            Ok(())
        })?;
        // 4 bytes per frame, 24 per keyframe or chunk (a few a second), and
        // the same for the sound.
        let (n, second) = (u64::from(frames), u64::from(track.nominal_fps.max(2)));
        let mut room = 4 * n + 48 * (n / (second / 2) + 64) + 2048 + track.avcc.len() as u64;
        if audio.is_some() {
            let seconds = n * u64::from(frame_duration) / u64::from(track.timescale) + 1;
            room += 1024 + seconds * (4 * 48 + 20 * 4);
        }
        let start = head.len() as u64;
        out.write_all(&head)?;
        write_free(&mut out, room)?;
        let media_start = start + room;
        out.write_all(&mdat_header(0))?;
        Ok(Self {
            out,
            track,
            sets,
            size,
            frame_duration,
            durations: Vec::new(),
            reserved: (start, room),
            media_start,
            position: media_start + MDAT_HEADER as u64,
            sizes: Vec::new(),
            keyframes: Vec::new(),
            chunks: Vec::new(),
            audio: audio.map(|track| Audio {
                track,
                sizes: Vec::new(),
                chunks: Vec::new(),
            }),
            last: Last::None,
        })
    }

    /// Coded size, from the SPS.
    pub fn size(&self) -> PhysicalSize {
        self.size
    }

    /// Adds the next frame (Annex B, no B-frames).
    pub fn write(&mut self, annex_b: &[u8], keyframe: bool) -> Result<(), MuxError> {
        if self.sizes.is_empty() && !keyframe {
            return Err(MuxError::NotStartingWithKeyframe);
        }
        let data = self.sets.length_prefixed(annex_b)?;
        self.out.write_all(&data)?;
        self.sizes
            .push(u32::try_from(data.len()).map_err(|_| MuxError::BoxTooLarge(*b"mdat"))?);
        let number = self.frames()?;
        if keyframe {
            self.keyframes.push(number);
        }
        if keyframe || self.last != Last::Video {
            self.chunks.push(Chunk {
                offset: self.position,
                samples: 0,
            });
        }
        if let Some(chunk) = self.chunks.last_mut() {
            chunk.samples += 1;
        }
        self.last = Last::Video;
        self.position += data.len() as u64;
        Ok(())
    }

    /// Like [`write`](Self::write), for a frame shown for its own length of
    /// time. Use it for every frame of a file, or for none.
    pub fn write_timed(&mut self, annex_b: &[u8], keyframe: bool, duration: u32) -> Result<(), MuxError> {
        self.write(annex_b, keyframe)?;
        self.durations.push(duration);
        Ok(())
    }

    /// Adds the next AAC packet. Alternate with the video (about twice a
    /// second), so that players read both without jumping around.
    pub fn write_audio(&mut self, packet: &[u8]) -> Result<(), MuxError> {
        let audio = self
            .audio
            .as_mut()
            .ok_or(MuxError::InvalidTrack("the file has no sound track"))?;
        self.out.write_all(packet)?;
        audio
            .sizes
            .push(u32::try_from(packet.len()).map_err(|_| MuxError::BoxTooLarge(*b"mdat"))?);
        if self.last != Last::Audio {
            audio.chunks.push(Chunk {
                offset: self.position,
                samples: 0,
            });
        }
        if let Some(chunk) = audio.chunks.last_mut() {
            chunk.samples += 1;
        }
        self.last = Last::Audio;
        self.position += packet.len() as u64;
        Ok(())
    }

    fn frames(&self) -> Result<u32, MuxError> {
        u32::try_from(self.sizes.len()).map_err(|_| MuxError::BoxTooLarge(*b"stsz"))
    }

    /// Writes the index and hands the output back.
    pub fn finish(mut self) -> Result<(W, ProgressiveStats), MuxError> {
        let frames = self.frames()?;
        let duration = if self.durations.is_empty() {
            u64::from(frames) * u64::from(self.frame_duration)
        } else {
            self.durations.iter().map(|d| u64::from(*d)).sum()
        };
        let write_audio = |o: &mut Vec<u8>| match &self.audio {
            Some(a) => write_trak(o, &a.track, a.sizes.len(), &|o| {
                write_sizes_and_chunks(o, &a.sizes, &a.chunks)
            }),
            None => Ok(()),
        };
        let second = self
            .audio
            .as_ref()
            .map(|a| {
                a.track.duration_ms().map(|duration| SecondTrack {
                    duration,
                    write: &write_audio,
                })
            })
            .transpose()?;
        let mut moov = Vec::new();
        write_moov(
            &mut moov,
            &self.track,
            self.size,
            duration,
            &Tables::Samples(&|o| self.tables(o, frames)),
            second.as_ref(),
        )?;

        self.out.seek(SeekFrom::Start(self.media_start))?;
        self.out.write_all(&mdat_header(self.position - self.media_start))?;
        let (start, room) = self.reserved;
        let left = room.checked_sub(moov.len() as u64);
        let mut bytes = self.position;
        // What is left must hold a `free` box, or nothing.
        let index_first = left.is_some_and(|l| l == 0 || l >= 8);
        if index_first {
            self.out.seek(SeekFrom::Start(start))?;
            self.out.write_all(&moov)?;
            if let Some(left) = left.filter(|l| *l > 0) {
                write_free(&mut self.out, left)?;
            }
        } else {
            self.out.seek(SeekFrom::Start(self.position))?;
            self.out.write_all(&moov)?;
            bytes += moov.len() as u64;
        }
        self.out.flush()?;
        Ok((
            self.out,
            ProgressiveStats {
                frames,
                bytes,
                index_first,
            },
        ))
    }

    fn tables(&self, o: &mut Vec<u8>, frames: u32) -> Result<(), MuxError> {
        write_full_box(o, b"stts", 0, 0, |o| {
            // Runs of frames of the same length.
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for &d in &self.durations {
                match runs.last_mut() {
                    Some(run) if run.1 == d => run.0 += 1,
                    _ => runs.push((1, d)),
                }
            }
            if runs.is_empty() {
                runs.push((frames, self.frame_duration));
            }
            u32_be(o, count(runs.len())?);
            for (samples, d) in runs {
                u32_be(o, samples);
                u32_be(o, d);
            }
            Ok(())
        })?;
        write_full_box(o, b"stss", 0, 0, |o| {
            u32_be(o, count(self.keyframes.len())?);
            for k in &self.keyframes {
                u32_be(o, *k);
            }
            Ok(())
        })?;
        write_sizes_and_chunks(o, &self.sizes, &self.chunks)
    }
}

fn count(n: usize) -> Result<u32, MuxError> {
    u32::try_from(n).map_err(|_| MuxError::BoxTooLarge(*b"stbl"))
}

/// `stsc`, `stsz` and `co64`: where each sample is.
fn write_sizes_and_chunks(o: &mut Vec<u8>, sizes: &[u32], chunks: &[Chunk]) -> Result<(), MuxError> {
    write_full_box(o, b"stsc", 0, 0, |o| {
        // Runs of chunks with the same number of samples.
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for (i, chunk) in chunks.iter().enumerate() {
            if runs.last().is_none_or(|r| r.1 != chunk.samples) {
                runs.push((count(i + 1)?, chunk.samples));
            }
        }
        u32_be(o, count(runs.len())?);
        for (first, samples) in runs {
            u32_be(o, first);
            u32_be(o, samples);
            u32_be(o, 1); // sample description
        }
        Ok(())
    })?;
    write_full_box(o, b"stsz", 0, 0, |o| {
        u32_be(o, 0);
        u32_be(o, count(sizes.len())?);
        for size in sizes {
            u32_be(o, *size);
        }
        Ok(())
    })?;
    write_full_box(o, b"co64", 0, 0, |o| {
        u32_be(o, count(chunks.len())?);
        for chunk in chunks {
            u64_be(o, chunk.offset);
        }
        Ok(())
    })
}

fn mdat_header(size: u64) -> [u8; MDAT_HEADER] {
    let mut h = [0; MDAT_HEADER];
    h[3] = 1; // 64-bit size follows
    h[4..8].copy_from_slice(b"mdat");
    h[8..].copy_from_slice(&size.to_be_bytes());
    h
}

/// A box of `size` bytes (at least 8) that readers skip.
fn write_free(out: &mut impl Write, size: u64) -> Result<(), MuxError> {
    let length = u32::try_from(size).map_err(|_| MuxError::BoxTooLarge(*b"free"))?;
    out.write_all(&length.to_be_bytes())?;
    out.write_all(b"free")?;
    std::io::copy(
        &mut std::io::Read::take(std::io::repeat(0), size.saturating_sub(8)),
        out,
    )?;
    Ok(())
}
