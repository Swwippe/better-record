//! 16-bit PCM WAV files that survive a crash.
//!
//! The samples are the last thing in the file, so the file's own length says
//! how many there are: the sizes in the header, which other programs read,
//! are only brought up to date from time to time.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{AudioError, SAMPLE_RATE};

const HEADER: u64 = 44;

/// A file named `*.ring.wav` keeps only its newest samples, writing over the
/// oldest: 12 minutes, more than the longest replay. Small in tests.
const RING: u64 = if cfg!(test) { 100 } else { 12 * 60 * SAMPLE_RATE as u64 };

fn is_ring(path: &Path) -> bool {
    path.to_str().is_some_and(|p| p.ends_with(".ring.wav"))
}

fn header(channels: u16, data: u64) -> [u8; HEADER as usize] {
    // Longer than a WAV can say (6 hours of stereo): as long as it can.
    let data = u32::try_from(data).unwrap_or(u32::MAX - 36);
    let frame = channels * 2;
    let mut h = [0; HEADER as usize];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data.saturating_add(36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&SAMPLE_RATE.to_le_bytes());
    h[28..32].copy_from_slice(&(SAMPLE_RATE * u32::from(frame)).to_le_bytes());
    h[32..34].copy_from_slice(&frame.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

#[derive(Debug)]
pub struct WavWriter {
    path: PathBuf,
    file: File,
    channels: u16,
    data: u64,
    bytes: Vec<u8>,
}

impl WavWriter {
    pub fn create(path: &Path, channels: u16) -> Result<Self, AudioError> {
        let mut file = File::create(path).map_err(AudioError::io(path))?;
        file.write_all(&header(channels, 0)).map_err(AudioError::io(path))?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
            channels,
            data: 0,
            bytes: Vec::new(),
        })
    }

    /// Appends interleaved samples (-1.0 to 1.0).
    pub fn write(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        self.bytes.clear();
        for s in samples {
            self.bytes.extend_from_slice(&to_i16(*s).to_le_bytes());
        }
        if is_ring(&self.path) {
            let size = RING * u64::from(self.channels) * 2;
            let mut rest = self.bytes.as_slice();
            let mut at = self.data % size;
            while !rest.is_empty() {
                let room = usize::try_from(size - at).unwrap_or(usize::MAX).min(rest.len());
                self.file
                    .seek(SeekFrom::Start(HEADER + at))
                    .and_then(|_| self.file.write_all(&rest[..room]))
                    .map_err(AudioError::io(&self.path))?;
                rest = &rest[room..];
                at = 0;
            }
        } else {
            self.file.write_all(&self.bytes).map_err(AudioError::io(&self.path))?;
        }
        self.data += self.bytes.len() as u64;
        Ok(())
    }

    /// Updates the header and makes everything written durable.
    pub fn sync(&mut self) -> Result<(), AudioError> {
        let held = if is_ring(&self.path) {
            self.data.min(RING * u64::from(self.channels) * 2)
        } else {
            self.data
        };
        let head = header(self.channels, held);
        self.file
            .seek(SeekFrom::Start(0))
            .and_then(|_| self.file.write_all(&head))
            .and_then(|()| self.file.seek(SeekFrom::End(0)))
            .and_then(|_| self.file.sync_data())
            .map_err(AudioError::io(&self.path))
    }
}

pub fn to_i16(sample: f32) -> i16 {
    #[expect(clippy::cast_possible_truncation, reason = "clamped to the range of i16")]
    let v = (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
    v
}

/// Repairs the header of a file whose recording was interrupted, and drops a
/// torn last sample. Returns the number of samples per channel; `None` for a
/// file that holds none (it was never written).
pub fn repair(path: &Path) -> Result<Option<u64>, AudioError> {
    let length = std::fs::metadata(path).map_err(AudioError::io(path))?.len();
    if length <= HEADER {
        return Ok(None);
    }
    let reader = WavReader::open(path)?;
    let (frames, channels) = (reader.frames(), reader.channels());
    drop(reader);
    let data = frames * u64::from(channels) * 2;
    let mut file = OpenOptions::new()
        .write(true)
        .open(path)
        .map_err(AudioError::io(path))?;
    file.set_len(HEADER + data)
        .and_then(|()| file.write_all(&header(channels, data)))
        .and_then(|()| file.sync_all())
        .map_err(AudioError::io(path))?;
    Ok(Some(frames))
}

/// Reads any part of a file written by [`WavWriter`].
#[derive(Debug)]
pub struct WavReader {
    path: PathBuf,
    file: File,
    channels: u16,
    frames: u64,
    /// Where the file is, in frames.
    at: Option<u64>,
    bytes: Vec<u8>,
}

impl WavReader {
    pub fn open(path: &Path) -> Result<Self, AudioError> {
        let mut file = File::open(path).map_err(AudioError::io(path))?;
        let length = file.metadata().map_err(AudioError::io(path))?.len();
        let mut head = [0; HEADER as usize];
        let bad = || AudioError::Format(path.to_path_buf());
        file.read_exact(&mut head).map_err(|_| bad())?;
        let channels = u16::from_le_bytes([head[22], head[23]]);
        // Only what the writer makes, whatever the sizes say.
        let expected = header(channels, 0);
        let same = |r: std::ops::Range<usize>| head[r.clone()] == expected[r];
        if !(1..=2).contains(&channels) || !same(0..4) || !same(8..40) {
            return Err(bad());
        }
        Ok(Self {
            path: path.to_path_buf(),
            file,
            channels,
            frames: (length - HEADER) / (u64::from(channels) * 2),
            at: Some(0),
            bytes: Vec::new(),
        })
    }

    pub fn channels(&self) -> u16 {
        self.channels
    }

    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Fills `out` (interleaved) from frame `start`; silence before the
    /// beginning and after the end.
    pub fn read(&mut self, start: i64, out: &mut [f32]) -> Result<(), AudioError> {
        out.fill(0.0);
        let channels = usize::from(self.channels);
        let wanted = out.len() / channels;
        let skip = usize::try_from(start.min(0).unsigned_abs()).unwrap_or(usize::MAX);
        let first = start.max(0).unsigned_abs();
        // Once a ring is full, every later place is somewhere inside it.
        let wrapped = is_ring(&self.path) && self.frames >= RING;
        let left = if wrapped {
            usize::MAX
        } else {
            usize::try_from(self.frames.saturating_sub(first)).unwrap_or(usize::MAX)
        };
        let count = wanted.saturating_sub(skip).min(left);
        if count == 0 {
            return Ok(());
        }
        if wrapped {
            self.at = None;
            self.bytes.resize(count * channels * 2, 0);
            let mut done = 0;
            let mut at = first % RING;
            while done < self.bytes.len() {
                let room = usize::try_from((RING - at) * channels as u64 * 2)
                    .unwrap_or(usize::MAX)
                    .min(self.bytes.len() - done);
                self.file
                    .seek(SeekFrom::Start(HEADER + at * channels as u64 * 2))
                    .and_then(|_| self.file.read_exact(&mut self.bytes[done..done + room]))
                    .map_err(AudioError::io(&self.path))?;
                done += room;
                at = 0;
            }
            for (o, b) in out[skip * channels..].iter_mut().zip(self.bytes.chunks_exact(2)) {
                *o = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0;
            }
            return Ok(());
        }
        if self.at != Some(first) {
            self.at = None;
            self.file
                .seek(SeekFrom::Start(HEADER + first * channels as u64 * 2))
                .map_err(AudioError::io(&self.path))?;
        }
        self.bytes.resize(count * channels * 2, 0);
        self.at = None;
        self.file
            .read_exact(&mut self.bytes)
            .map_err(AudioError::io(&self.path))?;
        self.at = Some(first + count as u64);
        for (o, b) in out[skip * channels..].iter_mut().zip(self.bytes.chunks_exact(2)) {
            *o = f32::from(i16::from_le_bytes([b[0], b[1]])) / 32_768.0;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_stays_one_size_and_keeps_the_newest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sound.ring.wav");
        let mut writer = WavWriter::create(&path, 1).unwrap();
        // Each sample says which one it is, written in uneven lots.
        let all: Vec<f32> = (0..350u16).map(|i| f32::from(i) / 32_768.0).collect();
        for (n, lot) in all.chunks(33).enumerate() {
            writer.write(lot).unwrap();
            if n == 4 {
                writer.sync().unwrap();
            }
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), HEADER + RING * 2);
        let mut out = [0.0; 90];
        WavReader::open(&path).unwrap().read(260, &mut out).unwrap();
        assert_eq!(out.as_slice(), &all[260..350]);
    }

    #[test]
    fn a_file_cut_anywhere_is_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        let mut w = WavWriter::create(&path, 2).unwrap();
        let samples: Vec<f32> = (0..2000i16).map(|i| f32::from(i) / 32_768.0).collect();
        w.write(&samples).unwrap();
        // Never synced, and torn in the middle of a sample.
        drop(w);
        let file = OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(44 + 401).unwrap();
        assert_eq!(repair(&path).unwrap(), Some(100));
        assert_eq!(repair(&path).unwrap(), Some(100));
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 44 + 400);
        assert_eq!(bytes[40..44], 400u32.to_le_bytes());

        let mut r = WavReader::open(&path).unwrap();
        let mut out = [9.0; 12];
        r.read(-2, &mut out).unwrap();
        assert_eq!(out[..4], [0.0; 4]);
        assert_eq!(out[4..], samples[..8]);
        r.read(98, &mut out).unwrap();
        assert_eq!(out[..4], samples[196..200]);
        assert_eq!(out[4..], [0.0; 8]);
    }

    #[test]
    fn other_files_are_refused_and_empty_ones_hold_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        std::fs::write(&path, [7; 200]).unwrap();
        assert!(matches!(WavReader::open(&path), Err(AudioError::Format(_))));
        WavWriter::create(&path, 1).unwrap();
        assert_eq!(repair(&path).unwrap(), None);
    }
}
