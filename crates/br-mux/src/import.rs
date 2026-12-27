//! Turns an ordinary H.264 MP4 into the fragmented kind recordings use, without
//! re-encoding the pictures.

use std::path::Path;

use br_core::PhysicalSize;

use crate::boxes::{Cursor, find, find_path};
use crate::timing::ticks_to_time;
use crate::{Mp4Writer, MuxError, VideoSample, VideoTrackConfig};

/// What was brought in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Imported {
    pub size: PhysicalSize,
    pub fps: u32,
    /// Samples at the start of the sound that are not meant to be heard.
    pub sound_skip: u32,
}

/// The skip written in the edit list of the sound track, or 0.
fn sound_skip(moov: &[u8]) -> u32 {
    let mut boxes = Cursor::new(moov);
    while let Some(head) = boxes.bytes(8) {
        let size = u32_at(head, 0).map_or(0, index);
        let Some(body) = size.checked_sub(8).and_then(|n| boxes.bytes(n)) else {
            break;
        };
        let sound = head.get(4..) == Some(b"trak".as_slice())
            && find_path(body, &[b"mdia", b"hdlr"]).is_some_and(|h| h.get(8..12) == Some(b"soun".as_slice()));
        if sound
            && let Some(elst) = find_path(body, &[b"edts", b"elst"])
            && elst.first() == Some(&0)
            && let Ok(start) = u32_at(elst, 12)
            && start != u32::MAX
        {
            return start;
        }
    }
    0
}

fn bad(what: &'static str) -> MuxError {
    MuxError::Malformed(what, 0)
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, MuxError> {
    let bytes = data.get(at..at + 4).ok_or_else(|| bad("the file is cut short"))?;
    Ok(bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
}

fn index(n: u32) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The numbers of a table: after `head` bytes comes a count, then entries of
/// `width` numbers.
fn table(body: &[u8], head: usize, width: usize) -> Result<Vec<u32>, MuxError> {
    let count = index(u32_at(body, head)?);
    let total = count
        .checked_mul(width)
        .filter(|n| *n <= body.len() / 4)
        .ok_or_else(|| bad("a table is too long"))?;
    (0..total).map(|i| u32_at(body, head + 4 + i * 4)).collect()
}

/// Where each frame starts in the file, and how long it is.
fn places(stbl: &[u8]) -> Result<Vec<(usize, usize)>, MuxError> {
    let stsz = find(stbl, b"stsz").ok_or_else(|| bad("no frame sizes"))?;
    let fixed = u32_at(stsz, 4)?;
    let sizes = if fixed == 0 {
        table(stsz, 8, 1)?
    } else {
        let count = index(u32_at(stsz, 8)?);
        if count > 10_000_000 {
            return Err(bad("too many frames"));
        }
        vec![fixed; count]
    };
    let offsets: Vec<u64> = if let Some(stco) = find(stbl, b"stco") {
        table(stco, 4, 1)?.into_iter().map(u64::from).collect()
    } else {
        let co64 = find(stbl, b"co64").ok_or_else(|| bad("no frame positions"))?;
        table(co64, 4, 2)?
            .chunks(2)
            .map(|p| u64::from(p[0]) << 32 | u64::from(p[1]))
            .collect()
    };
    // Runs of chunks holding the same number of frames.
    let runs = table(find(stbl, b"stsc").ok_or_else(|| bad("no chunk table"))?, 4, 3)?;
    let mut out = Vec::with_capacity(sizes.len());
    let mut frame = sizes.iter();
    for (number, offset) in (1u32..).zip(&offsets) {
        let per = runs.chunks(3).take_while(|r| r[0] <= number).last().map_or(0, |r| r[1]);
        let mut at = usize::try_from(*offset).map_err(|_| bad("the file is too large"))?;
        for _ in 0..per {
            let Some(&size) = frame.next() else { break };
            out.push((at, index(size)));
            at = at.saturating_add(index(size));
        }
    }
    Ok(out)
}

/// Writes the pictures of `source` to `out`. Only H.264 with frames stored in
/// the order they are shown, which is what screen recorders usually make.
pub fn import(source: &Path, out: &Path) -> Result<Imported, MuxError> {
    let data = std::fs::read(source)?;
    let moov = find(&data, b"moov").ok_or_else(|| bad("this is not an ordinary MP4 file"))?;
    let mut boxes = Cursor::new(moov);
    let mdia = loop {
        let size = index(u32_at(boxes.bytes(4).ok_or_else(|| bad("no video in the file"))?, 0)?);
        let kind = boxes.bytes(4).ok_or_else(|| bad("the file is cut short"))?;
        let body = boxes.bytes(size.checked_sub(8).ok_or_else(|| bad("a part is too short"))?);
        let body = body.ok_or_else(|| bad("the file is cut short"))?;
        if kind == b"trak"
            && let Some(mdia) = find(body, b"mdia")
            && find(mdia, b"hdlr").is_some_and(|h| h.get(8..12) == Some(b"vide".as_slice()))
        {
            break mdia;
        }
    };
    let mdhd = find(mdia, b"mdhd").ok_or_else(|| bad("no video timing"))?;
    let timescale = u32_at(mdhd, if mdhd.first() == Some(&1) { 20 } else { 12 })?;
    let stbl = find_path(mdia, &[b"minf", b"stbl"]).ok_or_else(|| bad("no frame index"))?;
    if find(stbl, b"ctts").is_some() {
        return Err(bad(
            "this video stores frames out of order, which cannot be imported yet",
        ));
    }
    // `stsd` is a count, then `avc1`: its header, 78 bytes of fields, `avcC`.
    let stsd = find(stbl, b"stsd").ok_or_else(|| bad("no video format"))?;
    let entry = stsd
        .get(8..)
        .and_then(|b| find(b, b"avc1"))
        .ok_or_else(|| bad("only H.264 video can be imported"))?;
    let avcc = entry
        .get(78..)
        .and_then(|b| find(b, b"avcC"))
        .ok_or_else(|| bad("no video settings"))?;

    let places = places(stbl)?;
    let durations: Vec<u32> = table(find(stbl, b"stts").ok_or_else(|| bad("no frame times"))?, 4, 2)?
        .chunks(2)
        .flat_map(|run| std::iter::repeat_n(run[1], index(run[0].min(10_000_000))))
        .take(places.len())
        .collect();
    let total: u64 = durations.iter().map(|d| u64::from(*d)).sum();
    let fps = (places.len() as u64 * u64::from(timescale) + total / 2)
        .checked_div(total)
        .and_then(|f| u32::try_from(f).ok())
        .unwrap_or(30)
        .clamp(1, 240);
    let keys = find(stbl, b"stss").map(|s| table(s, 4, 1)).transpose()?;

    let track = VideoTrackConfig::new(avcc.to_vec(), fps);
    let mut writer = Mp4Writer::create(out, &track)?;
    let size = writer.size();
    let mut ticks = 0_u64;
    for (number, ((at, length), duration)) in (1u32..).zip(places.iter().zip(&durations)) {
        let mut rest = data
            .get(*at..at.saturating_add(*length))
            .ok_or_else(|| bad("the file is cut short"))?;
        // Length-prefixed units back to start codes.
        let mut annex_b = Vec::with_capacity(*length);
        while rest.len() >= 4 {
            let unit = index(u32_at(rest, 0)?);
            let body = rest
                .get(4..4_usize.saturating_add(unit))
                .ok_or_else(|| bad("a frame is cut short"))?;
            annex_b.extend_from_slice(&[0, 0, 0, 1]);
            annex_b.extend_from_slice(body);
            rest = &rest[4 + unit..];
        }
        let time = ticks_to_time(ticks, timescale);
        let keyframe = keys.as_ref().is_none_or(|k| k.binary_search(&number).is_ok());
        writer.write(&VideoSample {
            pts: time,
            dts: time,
            keyframe,
            annex_b: &annex_b,
        })?;
        ticks += u64::from(*duration);
    }
    writer.finish()?;
    Ok(Imported {
        size,
        fps,
        sound_skip: sound_skip(moov),
    })
}
