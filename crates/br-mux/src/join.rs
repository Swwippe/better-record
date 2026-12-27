//! Joins the pieces of a rolling recording into one clip.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use crate::{AudioTrackConfig, MuxError, ProgressiveStats, ProgressiveWriter, VideoTrackConfig};

/// Units per second in the clip: fine enough for any frame rate, and ten
/// minutes still fit in the 32 bits the index has.
const TIMESCALE: u32 = 90_000;

/// Writes the pictures of `pieces`, oldest first, into one ordinary MP4 that
/// players can seek in. The pieces must come from one encoder and share one
/// clock. `None` if there is nothing to join.
pub fn join<'a>(
    pieces: impl IntoIterator<Item = &'a Path>,
    out: &Path,
    fps: u32,
    sound: Option<(AudioTrackConfig, Vec<Vec<u8>>)>,
) -> Result<Option<ProgressiveStats>, MuxError> {
    let pieces: Vec<&Path> = pieces.into_iter().collect();
    let mut frames = 0;
    for piece in &pieces {
        frames += crate::read(piece)?.sample_count();
    }
    let usual = TIMESCALE / fps.max(1);
    let mut writer: Option<ProgressiveWriter<BufWriter<File>>> = None;
    // A frame is written once the next one says how long it was shown.
    let mut held: Option<(Vec<u8>, bool, u64)> = None;
    let mut origin = 0;
    let (track_of_sound, packets) = sound.unzip();
    // How long one AAC packet (1024 samples) lasts, in the clip's units.
    let per_packet = track_of_sound
        .as_ref()
        .map_or(0, |t| 1024 * u64::from(TIMESCALE) / u64::from(t.sample_rate.max(1)));
    let mut packets = packets.unwrap_or_default().into_iter();
    let mut heard = 0;
    for piece in &pieces {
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
                let mut track = VideoTrackConfig::new(info.avcc.clone(), fps);
                track.timescale = TIMESCALE;
                // Three times the room: frames of differing length need more index.
                let room = u32::try_from(frames.saturating_mul(3)).unwrap_or(u32::MAX);
                let file = BufWriter::new(File::create(out)?);
                writer = Some(ProgressiveWriter::new(
                    file,
                    track,
                    usual,
                    room,
                    track_of_sound.clone(),
                )?);
            }
            let ticks = u128::from(sample.time.saturating_sub(origin)) * u128::from(TIMESCALE)
                / u128::from(info.timescale.max(1));
            let time = u64::try_from(ticks).unwrap_or(u64::MAX);
            if let (Some(writer), Some((previous, keyframe, start))) = (writer.as_mut(), held.take()) {
                let shown = u32::try_from(time.saturating_sub(start)).unwrap_or(u32::MAX);
                writer.write_timed(&previous, keyframe, shown)?;
                // The sound follows alongside the pictures.
                while heard < time {
                    let Some(packet) = packets.next() else { break };
                    writer.write_audio(&packet)?;
                    heard += per_packet;
                }
            }
            held = Some((annex_b, sample.keyframe, time));
        }
    }
    let Some(mut writer) = writer else { return Ok(None) };
    if let Some((last, keyframe, _)) = held {
        writer.write_timed(&last, keyframe, usual)?;
    }
    for packet in packets {
        writer.write_audio(&packet)?;
    }
    let (file, stats) = writer.finish()?;
    let file = file.into_inner().map_err(std::io::IntoInnerError::into_error)?;
    file.sync_all()?;
    Ok(Some(stats))
}
