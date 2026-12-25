//! Reading back what [`crate::Mp4Writer`] wrote, and repairing a file cut
//! short by a crash.
//!
//! The file is valid up to the end of its last complete `moof` + `mdat` pair.
//! Anything after it (a fragment partly written when the process died) is
//! reported as trailing bytes and removed by [`repair`].

use std::fs::{self, OpenOptions};
use std::ops::Range;
use std::path::Path;

use br_core::{MediaTime, PhysicalSize};

use crate::boxes::{Cursor, find, find_path};
use crate::timing::ticks_to_time;
use crate::{MuxError, Nclx};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mp4Info {
    pub size: PhysicalSize,
    pub timescale: u32,
    pub avcc: Vec<u8>,
    pub colour: Option<Nclx>,
    pub fragments: Vec<Fragment>,
    /// Bytes from the start of the file up to the end of the last complete fragment.
    pub valid_len: u64,
    /// Bytes after `valid_len`: an incomplete fragment.
    pub trailing_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    pub sequence: u32,
    /// `tfdt`: decode time of the first sample, in track ticks.
    pub base_decode_time: u64,
    pub samples: Vec<SampleInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleInfo {
    /// Decode (= presentation) time in ticks.
    pub time: u64,
    pub duration: u32,
    pub keyframe: bool,
    /// Byte range of the sample in the file.
    pub range: Range<u64>,
    /// Sizes of the length-prefixed NAL units the sample holds.
    pub nal_sizes: Vec<u32>,
}

impl Mp4Info {
    pub fn samples(&self) -> impl Iterator<Item = &SampleInfo> {
        self.fragments.iter().flat_map(|f| f.samples.iter())
    }

    pub fn sample_count(&self) -> usize {
        self.fragments.iter().map(|f| f.samples.len()).sum()
    }

    pub fn time_of(&self, sample: &SampleInfo) -> MediaTime {
        ticks_to_time(sample.time, self.timescale)
    }
}

/// Outcome of [`recover`] / [`repair`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub info: Mp4Info,
    /// True when trailing bytes were cut off the file.
    pub repaired: bool,
}

pub fn read(path: &Path) -> Result<Mp4Info, MuxError> {
    parse(&fs::read(path)?)
}

/// Reads a possibly crash-truncated file without modifying it.
pub fn recover(path: &Path) -> Result<Recovery, MuxError> {
    Ok(Recovery {
        info: read(path)?,
        repaired: false,
    })
}

/// Cuts an incomplete last fragment off the file, leaving a valid fragmented
/// MP4 with every complete fragment.
pub fn repair(path: &Path) -> Result<Recovery, MuxError> {
    let info = read(path)?;
    if info.trailing_bytes == 0 {
        return Ok(Recovery { info, repaired: false });
    }
    let file = OpenOptions::new().write(true).open(path)?;
    file.set_len(info.valid_len)?;
    file.sync_all()?;
    let info = Mp4Info {
        trailing_bytes: 0,
        ..info
    };
    Ok(Recovery { info, repaired: true })
}

/// Parses a whole file held in memory.
pub fn parse(data: &[u8]) -> Result<Mp4Info, MuxError> {
    let mut init: Option<Mp4Info> = None;
    let mut pos = 0usize;
    let mut valid_len = 0usize;
    let mut pending_moof: Option<(usize, &[u8])> = None;

    while let Some((kind, body, end)) = top_level_box(data, pos) {
        match &kind {
            b"moov" => {
                init = Some(parse_init(body)?);
                valid_len = end;
            }
            b"moof" => pending_moof = Some((pos, body)),
            b"mdat" => {
                let (moof_start, moof) = pending_moof
                    .take()
                    .ok_or(MuxError::Malformed("mdat without moof", pos))?;
                let info = init.as_mut().ok_or(MuxError::NoInit)?;
                let mdat_payload = (pos + 8)..end;
                info.fragments
                    .push(parse_fragment(data, moof, moof_start, mdat_payload)?);
                valid_len = end;
            }
            _ if pending_moof.is_none() => valid_len = end, // ftyp, free, ...
            _ => return Err(MuxError::Malformed("moof not followed by mdat", pos)),
        }
        pos = end;
    }

    let mut info = init.ok_or(MuxError::NoInit)?;
    info.valid_len = valid_len as u64;
    info.trailing_bytes = (data.len() - valid_len) as u64;
    Ok(info)
}

/// The box starting at `pos`: its type, body and end offset. `None` if it is
/// incomplete or not a box (the end of the valid part of the file).
fn top_level_box(data: &[u8], pos: usize) -> Option<([u8; 4], &[u8], usize)> {
    let mut c = Cursor::new(data.get(pos..)?);
    let size = c.u32()?;
    let kind: [u8; 4] = c.bytes(4)?.try_into().ok()?;
    let (header, total) = match size {
        1 => (16usize, usize::try_from(c.u64()?).ok()?),
        0 | 2..=7 => return None, // "to end of file" is never written by us; below 8 is invalid
        n => (8usize, n as usize),
    };
    let end = pos.checked_add(total)?;
    let body = data.get(pos + header..end)?;
    kind.iter().all(u8::is_ascii_graphic).then_some((kind, body, end))
}

fn parse_init(moov: &[u8]) -> Result<Mp4Info, MuxError> {
    let bad = |what| MuxError::Malformed(what, 0);
    let mdhd = find_path(moov, &[b"trak", b"mdia", b"mdhd"]).ok_or(bad("no mdhd"))?;
    let mut c = Cursor::new(mdhd);
    let version = c.u8().ok_or(bad("short mdhd"))?;
    c.skip(3 + if version == 1 { 16 } else { 8 }).ok_or(bad("short mdhd"))?;
    let timescale = c.u32().ok_or(bad("short mdhd"))?;

    let stsd = find_path(moov, &[b"trak", b"mdia", b"minf", b"stbl", b"stsd"]).ok_or(bad("no stsd"))?;
    let avc1 = find(stsd.get(8..).ok_or(bad("short stsd"))?, b"avc1").ok_or(bad("no avc1 sample entry"))?;
    let mut c = Cursor::new(avc1);
    c.skip(24).ok_or(bad("short avc1"))?;
    let width = u32::from(c.u16().ok_or(bad("short avc1"))?);
    let height = u32::from(c.u16().ok_or(bad("short avc1"))?);
    let extensions = avc1.get(78..).ok_or(bad("short avc1"))?;
    let avcc = find(extensions, b"avcC").ok_or(bad("no avcC"))?.to_vec();
    let colour = find(extensions, b"colr").and_then(|colr| {
        let mut c = Cursor::new(colr);
        (c.bytes(4)? == b"nclx").then_some(())?;
        Some(Nclx {
            primaries: c.u16()?,
            transfer: c.u16()?,
            matrix: c.u16()?,
            full_range: c.u8()? & 0x80 != 0,
        })
    });
    Ok(Mp4Info {
        size: PhysicalSize::new(width, height),
        timescale,
        avcc,
        colour,
        fragments: Vec::new(),
        valid_len: 0,
        trailing_bytes: 0,
    })
}

fn parse_fragment(data: &[u8], moof: &[u8], moof_start: usize, mdat: Range<usize>) -> Result<Fragment, MuxError> {
    let bad = |what| MuxError::Malformed(what, moof_start);
    let mut c = Cursor::new(find(moof, b"mfhd").ok_or(bad("no mfhd"))?);
    c.skip(4).ok_or(bad("short mfhd"))?;
    let sequence = c.u32().ok_or(bad("short mfhd"))?;

    let traf = find(moof, b"traf").ok_or(bad("no traf"))?;
    let mut c = Cursor::new(find(traf, b"tfdt").ok_or(bad("no tfdt"))?);
    let version = c.u8().ok_or(bad("short tfdt"))?;
    c.skip(3).ok_or(bad("short tfdt"))?;
    let base_decode_time = if version == 1 { c.u64() } else { c.u32().map(u64::from) }.ok_or(bad("short tfdt"))?;

    let mut c = Cursor::new(find(traf, b"trun").ok_or(bad("no trun"))?);
    c.skip(1).ok_or(bad("short trun"))?;
    let flags = c
        .bytes(3)
        .map(|b| u32::from_be_bytes([0, b[0], b[1], b[2]]))
        .ok_or(bad("short trun"))?;
    if flags & 0x701 != 0x701 {
        return Err(bad("trun without data offset, durations, sizes and flags"));
    }
    let count = c.u32().ok_or(bad("short trun"))? as usize;
    let data_offset = c.u32().ok_or(bad("short trun"))? as usize;
    if moof_start + data_offset != mdat.start {
        return Err(bad("trun data offset does not point at the mdat payload"));
    }

    let mut samples = Vec::with_capacity(count);
    let (mut offset, mut time) = (mdat.start, base_decode_time);
    for _ in 0..count {
        let duration = c.u32().ok_or(bad("short trun"))?;
        let size = c.u32().ok_or(bad("short trun"))? as usize;
        let sample_flags = c.u32().ok_or(bad("short trun"))?;
        let range = offset..offset + size;
        let payload = data
            .get(range.clone())
            .filter(|_| range.end <= mdat.end)
            .ok_or(bad("sample outside mdat"))?;
        samples.push(SampleInfo {
            time,
            duration,
            keyframe: sample_flags & 0x0001_0000 == 0,
            range: range.start as u64..range.end as u64,
            nal_sizes: nal_sizes(payload).ok_or(bad("sample is not length-prefixed NAL units"))?,
        });
        offset = range.end;
        time += u64::from(duration);
    }
    if offset != mdat.end {
        return Err(bad("trun sizes do not add up to the mdat payload"));
    }
    Ok(Fragment {
        sequence,
        base_decode_time,
        samples,
    })
}

/// Sizes of the 4-byte length-prefixed NAL units filling `payload` exactly.
fn nal_sizes(payload: &[u8]) -> Option<Vec<u32>> {
    let mut c = Cursor::new(payload);
    let mut sizes = Vec::new();
    while c.remaining() > 0 {
        let len = c.u32()?;
        if len == 0 {
            return None;
        }
        c.skip(len as usize)?;
        sizes.push(len);
    }
    (!sizes.is_empty()).then_some(sizes)
}
