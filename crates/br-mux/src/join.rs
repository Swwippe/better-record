//! Joins the pieces of a rolling recording into one clip.

use std::path::Path;

use br_core::MediaTime;

use crate::timing::ticks_to_time;
use crate::{Mp4Writer, MuxError, MuxStats, VideoSample, VideoTrackConfig};

/// Writes the pictures of `pieces`, oldest first, into one file that starts at
/// time zero. The pieces must come from one encoder and share one clock.
/// `None` if there is nothing to join.
pub fn join<'a>(
    pieces: impl IntoIterator<Item = &'a Path>,
    out: &Path,
    fps: u32,
) -> Result<Option<MuxStats>, MuxError> {
    let mut writer = None;
    let mut origin = 0;
    for piece in pieces {
        let data = std::fs::read(piece)?;
        let info = crate::parse(&data)?;
        for sample in info.samples() {
            // Back from length-prefixed units to the start codes the writer takes.
            let mut annex_b = Vec::new();
            let mut at = sample.range.start as usize;
            for &size in &sample.nal_sizes {
                at += 4;
                let end = at + size as usize;
                let unit = data.get(at..end).ok_or(MuxError::Malformed("short sample", at))?;
                annex_b.extend_from_slice(&[0, 0, 0, 1]);
                annex_b.extend_from_slice(unit);
                at = end;
            }
            if writer.is_none() {
                origin = sample.time;
                writer = Some(Mp4Writer::create(out, &VideoTrackConfig::new(info.avcc.clone(), fps))?);
            }
            let time: MediaTime = ticks_to_time(sample.time.saturating_sub(origin), info.timescale);
            if let Some(writer) = writer.as_mut() {
                writer.write(&VideoSample {
                    pts: time,
                    dts: time,
                    keyframe: sample.keyframe,
                    annex_b: &annex_b,
                })?;
            }
        }
    }
    writer.map(Mp4Writer::finish).transpose()
}
