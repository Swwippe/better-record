//! Bringing a bundle left in the `recording` state (the app crashed or was
//! killed) back to a consistent, playable project.
//!
//! Idempotent: a bundle that is not `recording` is left untouched, and every
//! repair step can run again on its own output.

use std::fs::OpenOptions;
use std::path::Path;

use br_core::MediaTime;
use br_mux::timing::ticks_to_time;
use br_project::input_log::InputLog;
use br_project::schema::{AudioTracks, Clip, RecordingStatus, VideoTrack};
use br_project::{Bundle, ItemId, Project, SegmentId};
use serde::Serialize;

use crate::EngineError;
use crate::lock::{BundleLock, LockOutcome, LockOwner};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegmentRecovery {
    pub id: SegmentId,
    pub video_samples: usize,
    /// Bytes of an incomplete last fragment cut off the MP4.
    pub video_trimmed_bytes: u64,
    pub input_events: usize,
    /// Bytes of a torn last record cut off `input.bin`.
    pub input_trimmed_bytes: u64,
    pub start_offset: MediaTime,
    pub duration: MediaTime,
    /// Removed from the project: no complete video fragment was written.
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryReport {
    pub previous_status: RecordingStatus,
    /// False when the bundle needed nothing (already complete or recovered).
    pub changed: bool,
    pub segments: Vec<SegmentRecovery>,
    /// The previous owner died holding the bundle (and who it was, if known).
    pub orphaned_lock: Option<Option<LockOwner>>,
}

/// Locks the bundle, repairs it if it was left recording, and unlocks it.
pub fn recover(path: &Path) -> Result<RecoveryReport, EngineError> {
    let root = std::path::absolute(path).map_err(|e| EngineError::io(path, e))?;
    let (lock, outcome) = BundleLock::acquire(&root)?;
    let (bundle, mut project) = Bundle::open(&root)?;
    let previous_status = project.status;
    let orphaned_lock = match outcome {
        LockOutcome::Orphaned(owner) => Some(owner),
        LockOutcome::Fresh => None,
    };
    let segments = if previous_status == RecordingStatus::Recording {
        let segments = repair_segments(&bundle, &mut project)?;
        project.status = RecordingStatus::Recovered;
        bundle.write_project(&project)?;
        segments
    } else {
        Vec::new()
    };
    lock.release();
    Ok(RecoveryReport {
        previous_status,
        changed: previous_status == RecordingStatus::Recording,
        segments,
        orphaned_lock,
    })
}

/// Repairs the sound files, and forgets those that hold nothing.
fn repair_sounds(bundle: &Bundle, audio: &mut AudioTracks) -> Result<(), EngineError> {
    for track in [&mut audio.system, &mut audio.microphone] {
        let Some(path) = track.as_ref().map(|t| bundle.resolve(&t.path)) else {
            continue;
        };
        if !path.is_file() || br_audio::wav::repair(&path)?.is_none() {
            tracing::warn!("{} holds no sound", path.display());
            *track = None;
        }
    }
    Ok(())
}

/// Repairs a webcam track, and forgets it if it holds nothing: the recording
/// is whole without it.
fn repair_webcam(bundle: &Bundle, webcam: &mut Option<VideoTrack>) {
    let Some(track) = webcam else {
        return;
    };
    let path = bundle.resolve(&track.path);
    let repaired = if path.is_file() {
        br_mux::repair(&path)
            .inspect_err(|e| tracing::warn!("{}: {e}", path.display()))
            .ok()
    } else {
        None
    };
    let first = repaired
        .as_ref()
        .and_then(|r| Some((&r.info, r.info.samples().next()?.time)));
    if let Some((info, time)) = first {
        track.width = info.size.width;
        track.height = info.size.height;
        track.start_offset = ticks_to_time(time, info.timescale);
    } else {
        tracing::warn!("{} holds no video", path.display());
        *webcam = None;
    }
}

/// Repairs every segment's files and fills in what a finished recording has:
/// durations, start offsets, and one clip per segment.
pub(crate) fn repair_segments(bundle: &Bundle, project: &mut Project) -> Result<Vec<SegmentRecovery>, EngineError> {
    let mut report = Vec::new();
    for segment in &mut project.segments {
        let mut r = SegmentRecovery {
            id: segment.id,
            video_samples: 0,
            video_trimmed_bytes: 0,
            input_events: 0,
            input_trimmed_bytes: 0,
            start_offset: MediaTime::ZERO,
            duration: MediaTime::ZERO,
            removed: false,
        };
        let mut end = MediaTime::ZERO;

        let video = bundle.resolve(&segment.screen.path);
        if video.is_file() {
            r.video_trimmed_bytes = br_mux::recover(&video)?.info.trailing_bytes;
            let repaired = br_mux::repair(&video)?;
            let info = &repaired.info;
            r.video_samples = info.sample_count();
            if let Some(first) = info.samples().next() {
                r.start_offset = ticks_to_time(first.time, info.timescale);
            }
            if let Some(last) = info.samples().last() {
                end = end.max(ticks_to_time(last.time + u64::from(last.duration), info.timescale));
            }
            segment.screen.width = info.size.width;
            segment.screen.height = info.size.height;
        }

        let input = bundle.resolve(&segment.input.events);
        if input.is_file() {
            let log = InputLog::open(&input)?;
            if log.truncated_bytes > 0 {
                let len = std::fs::metadata(&input).map_err(|e| EngineError::io(&input, e))?.len();
                let file = OpenOptions::new()
                    .write(true)
                    .open(&input)
                    .map_err(|e| EngineError::io(&input, e))?;
                file.set_len(len - log.truncated_bytes as u64)
                    .and_then(|()| file.sync_all())
                    .map_err(|e| EngineError::io(&input, e))?;
                r.input_trimmed_bytes = log.truncated_bytes as u64;
            }
            r.input_events = log.events.len();
            if let Some(last) = log.events.last() {
                end = end.max(last.time);
            }
        }

        repair_sounds(bundle, &mut segment.audio)?;
        repair_webcam(bundle, &mut segment.webcam);

        r.removed = r.video_samples == 0;
        r.duration = end;
        segment.duration = Some(end);
        segment.screen.start_offset = r.start_offset;
        report.push(r);
    }

    // A segment without any complete video fragment cannot be edited: drop it
    // from the project (its files stay in the bundle).
    let removed: Vec<SegmentId> = report.iter().filter(|r| r.removed).map(|r| r.id).collect();
    project.segments.retain(|s| !removed.contains(&s.id));
    project.edit.clips.retain(|c| !removed.contains(&c.segment));
    // A recording that was paused ends its last clip where its files do.
    for clip in &mut project.edit.clips {
        if let Some(end) = project
            .segments
            .iter()
            .find(|s| s.id == clip.segment)
            .and_then(|s| s.duration)
        {
            clip.src_out = clip.src_out.min(end);
        }
    }
    project.edit.clips.retain(|c| c.src_in < c.src_out);
    project.edit.zooms.retain(|z| !removed.contains(&z.segment));
    project.edit.blurs.retain(|b| !removed.contains(&b.segment));
    project.edit.webcam.layouts.retain(|l| !removed.contains(&l.segment));
    if project.edit.clips.is_empty() {
        project.edit.clips = project
            .segments
            .iter()
            .filter_map(|s| {
                let end = s.duration?;
                (!end.is_negative() && end > MediaTime::ZERO).then(|| Clip {
                    id: ItemId::new(),
                    segment: s.id,
                    src_in: MediaTime::ZERO,
                    src_out: end,
                    speed: 1.0,
                })
            })
            .collect();
    }
    Ok(report)
}
