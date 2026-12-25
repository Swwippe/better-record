//! The zooms of the open recording, as the timeline edits them, and the ones
//! made from its clicks and its typing.

use std::path::Path;

use br_core::{ErrorCode, MediaTime, PhysicalSize};
use br_project::input_log::{InputEvent, InputKind};
use br_project::schema::{Edit, SpringParams, Zoom, ZoomOrigin, ZoomStyle, ZoomTarget};
use br_project::{ItemId, SegmentId};
use br_render::autozoom;
use br_render::mapping::CaptureMapping;
use br_render::typing::TypingTrack;

use crate::dto::{ZoomBlock, ZoomFocus, ZoomLook, ms};
use crate::error::AppError;
use crate::project::LoadedProject;

/// Percent. Below, a zoom would hardly show; above, the video is mush.
const SCALES: std::ops::RangeInclusive<u32> = 110..=500;
/// Percent of the shorter side.
const SIZES: std::ops::RangeInclusive<u32> = 30..=120;
const MAX_ZOOMS: usize = 2000;

/// What zooms are placed on: the recorded segment.
#[derive(Debug, Clone)]
pub struct Track {
    pub segment: SegmentId,
    pub duration: MediaTime,
    /// Clicks and typing inside the picture: first and last time, in order.
    pub moments: Vec<(MediaTime, MediaTime)>,
}

impl Track {
    pub fn new(segment: SegmentId, duration: MediaTime, events: &[InputEvent], mapping: &CaptureMapping) -> Self {
        let mut moments: Vec<_> = events
            .iter()
            .filter(|e| e.kind == InputKind::Press)
            .filter(|e| mapping.to_video(e.time, f64::from(e.x), f64::from(e.y)).inside)
            .map(|e| (e.time, e.time))
            .collect();
        moments.extend(typing_in(events, mapping));
        moments.sort_unstable();
        Self {
            segment,
            duration,
            moments,
        }
    }

    /// The zooms of `edit` on this segment, in time order.
    pub fn blocks(&self, edit: &Edit) -> Vec<ZoomBlock> {
        let mut zooms: Vec<&Zoom> = edit.zooms.iter().filter(|z| z.segment == self.segment).collect();
        zooms.sort_by_key(|z| z.start);
        zooms.into_iter().map(block).collect()
    }

    /// Replaces the zooms of this segment. `edit` is unchanged on error.
    /// What a block does not say (the springs, times below a millisecond) is
    /// kept from the zoom with the same id.
    pub fn apply(&self, blocks: &[ZoomBlock], edit: &mut Edit) -> Result<(), AppError> {
        if blocks.len() > MAX_ZOOMS {
            return Err(invalid("too many zooms"));
        }
        let mut zooms: Vec<Zoom> = Vec::with_capacity(blocks.len());
        for b in blocks {
            let id: ItemId = b.id.parse().map_err(|_| invalid("a zoom has an invalid id"))?;
            if zooms.iter().any(|z| z.id == id) {
                return Err(invalid("two zooms have the same id"));
            }
            if !SCALES.contains(&b.scale) {
                return Err(invalid("a zoom's scale is out of range"));
            }
            if !SIZES.contains(&b.size) {
                return Err(invalid("the size of a magnifying glass is out of range"));
            }
            let old = edit.zooms.iter().find(|z| z.id == id);
            let time = |value: u32, old: Option<MediaTime>| {
                old.filter(|t| ms(*t) == value)
                    .unwrap_or(MediaTime::from_nanos(i64::from(value) * 1_000_000))
            };
            let start = time(b.start_ms, old.map(|z| z.start));
            let end = time(b.end_ms, old.map(|z| z.end)).min(self.duration);
            if start >= end {
                return Err(invalid("a zoom must end after it starts"));
            }
            if zooms.last().is_some_and(|z| start < z.end) {
                return Err(invalid("zooms must follow each other"));
            }
            let target = match b.focus {
                ZoomFocus::Cursor => ZoomTarget::FollowCursor,
                ZoomFocus::Point { x, y } if x <= 1000 && y <= 1000 => ZoomTarget::Fixed {
                    center: [f64::from(x) / 1000.0, f64::from(y) / 1000.0],
                },
                ZoomFocus::Point { .. } => return Err(invalid("a zoom's centre is outside the picture")),
            };
            zooms.push(Zoom {
                id,
                segment: self.segment,
                start,
                end,
                scale: f64::from(b.scale) / 100.0,
                target,
                style: match b.style {
                    ZoomLook::Camera => ZoomStyle::Camera,
                    ZoomLook::Lens => ZoomStyle::Lens,
                },
                glass: f64::from(b.size) / 100.0,
                motion: old.map_or_else(SpringParams::default, |z| z.motion),
                origin: if b.auto { ZoomOrigin::Auto } else { ZoomOrigin::Manual },
            });
        }
        edit.zooms.retain(|z| z.segment != self.segment);
        edit.zooms.append(&mut zooms);
        Ok(())
    }

    /// Replaces the generated zooms by new ones made from the clicks and
    /// the typing. Those
    /// the user made or changed stay, and no other overlaps them.
    pub fn suggest(&self, edit: &mut Edit) {
        edit.zooms
            .retain(|z| z.segment != self.segment || z.origin == ZoomOrigin::Manual);
        for (start, end) in autozoom::spans(&self.moments, self.duration) {
            let taken = edit
                .zooms
                .iter()
                .any(|z| z.segment == self.segment && z.start < end && start < z.end);
            if !taken {
                edit.zooms.push(Zoom {
                    id: ItemId::new(),
                    segment: self.segment,
                    start,
                    end,
                    scale: autozoom::SCALE,
                    target: ZoomTarget::FollowCursor,
                    style: ZoomStyle::Camera,
                    glass: br_project::schema::GLASS,
                    motion: SpringParams::default(),
                    origin: ZoomOrigin::Auto,
                });
            }
        }
        edit.zooms.sort_by_key(|z| (z.segment, z.start));
    }
}

/// First and last time of each text typed inside the picture.
pub fn typing_in(events: &[InputEvent], mapping: &CaptureMapping) -> Vec<(MediaTime, MediaTime)> {
    TypingTrack::new(events)
        .bursts()
        .iter()
        .filter(|b| {
            let (x, y) = b.first_place();
            mapping.to_video(b.start(), x, y).inside
        })
        .map(|b| (b.start(), b.end()))
        .collect()
}

fn block(z: &Zoom) -> ZoomBlock {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped to small positive ranges"
    )]
    let int = |v: f64, low: f64, high: f64| v.round().clamp(low, high) as u32;
    ZoomBlock {
        id: z.id.to_string(),
        start_ms: ms(z.start),
        end_ms: ms(z.end),
        scale: int(z.scale * 100.0, f64::from(*SCALES.start()), f64::from(*SCALES.end())),
        focus: match z.target {
            ZoomTarget::FollowCursor => ZoomFocus::Cursor,
            ZoomTarget::Fixed { center } => ZoomFocus::Point {
                x: int(center[0] * 1000.0, 0.0, 1000.0),
                y: int(center[1] * 1000.0, 0.0, 1000.0),
            },
        },
        style: match z.style {
            ZoomStyle::Camera => ZoomLook::Camera,
            ZoomStyle::Lens => ZoomLook::Lens,
        },
        size: int(z.glass * 100.0, f64::from(*SIZES.start()), f64::from(*SIZES.end())),
        auto: z.origin == ZoomOrigin::Auto,
    }
}

fn invalid(message: &str) -> AppError {
    AppError::new(ErrorCode::InvalidData, message)
}

/// Gives `project` its first zooms, from its clicks and typing.
pub fn first_zooms(project: &mut LoadedProject) {
    let mapping = CaptureMapping::new(project.initial_geometry, &project.geometry, project.video_size);
    Track::new(project.segment, project.duration, &project.events, &mapping).suggest(&mut project.edit);
}

/// Gives the recording at `root`, which has just ended, its first zooms. The
/// clicks of the last `stopping` are the ones that ended it.
pub fn generate(root: &Path, stopping: MediaTime) -> Result<(), AppError> {
    let mut project = crate::project::load(root)?;
    let end = project.duration.as_nanos() - stopping.as_nanos();
    project
        .events
        .retain(|e| e.kind != InputKind::Press || e.time.as_nanos() < end);
    first_zooms(&mut project);
    crate::appearance::save_edit(root, project.edit.clone())
}

/// The video size `CaptureMapping` needs, from the project file.
pub(crate) fn video_size(track: &br_project::schema::VideoTrack) -> PhysicalSize {
    PhysicalSize::new(track.width, track.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track() -> Track {
        Track {
            segment: SegmentId::from_index(0),
            duration: MediaTime::from_nanos(20_000_400_000),
            moments: [3_000_000_123, 12_000_000_000]
                .map(|t| (MediaTime::from_nanos(t), MediaTime::from_nanos(t)))
                .to_vec(),
        }
    }

    #[test]
    fn suggested_zooms_round_trip_exactly() {
        let track = track();
        let mut edit = Edit::default();
        track.suggest(&mut edit);
        assert_eq!(edit.zooms.len(), 2);
        let mut back = edit.clone();
        track.apply(&track.blocks(&edit), &mut back).unwrap();
        assert_eq!(back, edit);
    }

    #[test]
    fn suggesting_again_keeps_the_users_zooms() {
        let track = track();
        let mut edit = Edit::default();
        track.suggest(&mut edit);
        let mut blocks = track.blocks(&edit);
        blocks[0].auto = false;
        blocks[0].scale = 300;
        track.apply(&blocks, &mut edit).unwrap();
        let (mine, auto) = (edit.zooms[0], edit.zooms[1]);
        track.suggest(&mut edit);
        assert_eq!(edit.zooms.len(), 2);
        assert_eq!(edit.zooms[0], mine);
        assert_eq!((edit.zooms[1].start, edit.zooms[1].end), (auto.start, auto.end));
        assert_ne!(edit.zooms[1].id, auto.id);
    }

    #[test]
    fn invalid_zooms_change_nothing() {
        let track = track();
        let mut edit = Edit::default();
        track.suggest(&mut edit);
        let before = edit.clone();
        let good = track.blocks(&edit);
        let changes: [fn(&mut Vec<ZoomBlock>); 8] = [
            |b| b[0].size = 121,
            |b| b[0].id = "x".into(),
            |b| b[1].id = b[0].id.clone(),
            |b| b[0].scale = 100,
            |b| b[0].end_ms = b[0].start_ms,
            |b| b[0].end_ms = b[1].start_ms + 1,
            |b| b.swap(0, 1),
            |b| b[0].focus = ZoomFocus::Point { x: 1001, y: 0 },
        ];
        for change in changes {
            let mut blocks = good.clone();
            change(&mut blocks);
            track.apply(&blocks, &mut edit).unwrap_err();
            assert_eq!(edit, before);
        }
        // Past the end (the page rounds): cut there.
        let mut blocks = good;
        blocks[1].end_ms = 20_001;
        track.apply(&blocks, &mut edit).unwrap();
        assert_eq!(edit.zooms[1].end, track.duration);
    }
}
