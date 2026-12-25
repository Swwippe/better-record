//! The clips and the sound of the open recording, as the editor changes them.

use br_core::{ErrorCode, MediaTime};
use br_project::schema::{
    AudioStyle, Blur, CaptionLine, Captions, Clip, Corner, Edit, WebcamLayout, WebcamSpan, WebcamStyle,
};
use br_project::{ItemId, SegmentId, Timeline};

use crate::dto::{
    BlurBlock, CaptionBlock, CaptionSettings, ClipBlock, SoundSettings, WebcamBlock, WebcamCorner, WebcamPlace,
    WebcamSettings, ms,
};
use crate::error::AppError;

/// Percent.
const SPEEDS: std::ops::RangeInclusive<u32> = 25..=1600;
const VOLUMES: std::ops::RangeInclusive<u32> = 0..=200;
const MAX_CLIPS: usize = 2000;
/// All of them may be drawn in the same frame.
pub const MAX_BLURS: usize = 300;

fn invalid(message: &str) -> AppError {
    AppError::new(ErrorCode::InvalidData, message)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a small positive range"
)]
fn percent(v: f64, range: &std::ops::RangeInclusive<u32>) -> u32 {
    (v * 100.0)
        .round()
        .clamp(f64::from(*range.start()), f64::from(*range.end())) as u32
}

/// The clips of `edit`; the whole recording as one when it has none.
pub fn clips(edit: &Edit, segment: SegmentId, duration: MediaTime) -> Vec<ClipBlock> {
    let blocks: Vec<ClipBlock> = edit
        .clips
        .iter()
        .filter(|c| c.segment == segment)
        .map(|c| ClipBlock {
            id: c.id.to_string(),
            start_ms: ms(c.src_in),
            end_ms: ms(c.src_out),
            speed: percent(c.speed, &SPEEDS),
        })
        .collect();
    if blocks.is_empty() {
        return vec![ClipBlock {
            id: ItemId::new().to_string(),
            start_ms: 0,
            end_ms: ms(duration),
            speed: 100,
        }];
    }
    blocks
}

/// Replaces the clips of `segment`: at least one, in the order of the
/// recording, without overlap. `edit` is unchanged on error. Times that did
/// not change to the millisecond keep their exact value.
pub fn set_clips(
    blocks: &[ClipBlock],
    edit: &mut Edit,
    segment: SegmentId,
    duration: MediaTime,
) -> Result<(), AppError> {
    if blocks.is_empty() {
        return Err(invalid("the video needs at least one clip"));
    }
    if blocks.len() > MAX_CLIPS {
        return Err(invalid("too many clips"));
    }
    // A split keeps an end in one clip and a start in another.
    let exact: Vec<MediaTime> = edit
        .clips
        .iter()
        .filter(|c| c.segment == segment)
        .flat_map(|c| [c.src_in, c.src_out])
        .chain([MediaTime::ZERO, duration])
        .collect();
    let time = |value: u32| {
        exact
            .iter()
            .copied()
            .find(|t| ms(*t) == value)
            .unwrap_or(MediaTime::from_nanos(i64::from(value) * 1_000_000))
            .min(duration)
    };
    let mut clips: Vec<Clip> = Vec::with_capacity(blocks.len());
    for b in blocks {
        let id: ItemId = b.id.parse().map_err(|_| invalid("a clip has an invalid id"))?;
        if clips.iter().any(|c| c.id == id) || edit.zooms.iter().any(|z| z.id == id) {
            return Err(invalid("a clip's id is already used"));
        }
        if !SPEEDS.contains(&b.speed) {
            return Err(invalid("a clip's speed is out of range"));
        }
        let (src_in, src_out) = (time(b.start_ms), time(b.end_ms));
        if src_in >= src_out {
            return Err(invalid("a clip must end after it starts"));
        }
        if clips.last().is_some_and(|c| src_in < c.src_out) {
            return Err(invalid("clips must follow each other"));
        }
        let old = edit.clips.iter().find(|c| c.id == id);
        clips.push(Clip {
            id,
            segment,
            src_in,
            src_out,
            speed: old
                .map(|c| c.speed)
                .filter(|s| percent(*s, &SPEEDS) == b.speed)
                .unwrap_or(f64::from(b.speed) / 100.0),
        });
    }
    edit.clips.retain(|c| c.segment != segment);
    edit.clips.append(&mut clips);
    Ok(())
}

pub fn timeline(edit: &Edit, segment: SegmentId, duration: MediaTime) -> Timeline {
    Timeline::new(&edit.clips, segment, duration)
}

/// The blurred areas of `edit`, in time order.
pub fn blurs(edit: &Edit, segment: SegmentId) -> Vec<BlurBlock> {
    let mut blurs: Vec<&Blur> = edit.blurs.iter().filter(|b| b.segment == segment).collect();
    blurs.sort_by_key(|b| b.start);
    let mille = |v: f64| percent(v * 10.0, &(0..=1000));
    blurs
        .into_iter()
        .map(|b| BlurBlock {
            id: b.id.to_string(),
            start_ms: ms(b.start),
            end_ms: ms(b.end),
            x: mille(b.area[0]),
            y: mille(b.area[1]),
            width: mille(b.area[2]),
            height: mille(b.area[3]),
            strength: percent(b.strength, &(0..=100)),
        })
        .collect()
}

/// Replaces the blurred areas of `segment`. `edit` is unchanged on error.
pub fn set_blurs(
    blocks: &[BlurBlock],
    edit: &mut Edit,
    segment: SegmentId,
    duration: MediaTime,
) -> Result<(), AppError> {
    if blocks.len() > MAX_BLURS {
        return Err(invalid("too many blurred areas"));
    }
    let mut blurs: Vec<Blur> = Vec::with_capacity(blocks.len());
    for b in blocks {
        let id: ItemId = b.id.parse().map_err(|_| invalid("a blurred area has an invalid id"))?;
        if blurs.iter().any(|o| o.id == id) {
            return Err(invalid("two blurred areas have the same id"));
        }
        let time = |value: u32| MediaTime::from_nanos(i64::from(value) * 1_000_000).min(duration);
        // Up to the end, including what is below a millisecond.
        let end = if b.end_ms >= ms(duration) {
            duration
        } else {
            time(b.end_ms)
        };
        let start = time(b.start_ms);
        if start >= end {
            return Err(invalid("a blurred area must end after it starts"));
        }
        let inside = |start: u32, length: u32| length > 0 && start.checked_add(length).is_some_and(|end| end <= 1000);
        if !inside(b.x, b.width) || !inside(b.y, b.height) || b.strength > 100 {
            return Err(invalid("a blurred area is outside the picture"));
        }
        blurs.push(Blur {
            id,
            segment,
            start,
            end,
            area: [b.x, b.y, b.width, b.height].map(|v| f64::from(v) / 1000.0),
            strength: f64::from(b.strength) / 100.0,
        });
    }
    edit.blurs.retain(|b| b.segment != segment);
    edit.blurs.append(&mut blurs);
    Ok(())
}

const WEBCAM_SIZES: std::ops::RangeInclusive<u32> = 10..=70;
const MAX_LAYOUTS: usize = 500;

impl WebcamSettings {
    pub fn of(edit: &Edit, segment: SegmentId) -> Self {
        let w = &edit.webcam;
        let mut layouts: Vec<&WebcamSpan> = w.layouts.iter().filter(|l| l.segment == segment).collect();
        layouts.sort_by_key(|l| l.start);
        Self {
            show: w.show,
            corner: match w.corner {
                Corner::TopLeft => WebcamCorner::TopLeft,
                Corner::TopRight => WebcamCorner::TopRight,
                Corner::BottomLeft => WebcamCorner::BottomLeft,
                Corner::BottomRight => WebcamCorner::BottomRight,
            },
            size: percent(w.size, &WEBCAM_SIZES),
            roundness: percent(w.roundness, &(0..=100)),
            mirror: w.mirror,
            layouts: layouts
                .into_iter()
                .map(|l| WebcamBlock {
                    id: l.id.to_string(),
                    start_ms: ms(l.start),
                    end_ms: ms(l.end),
                    layout: match l.layout {
                        WebcamLayout::Full => WebcamPlace::Full,
                        WebcamLayout::Split => WebcamPlace::Split,
                        WebcamLayout::Hidden => WebcamPlace::Hidden,
                    },
                })
                .collect(),
        }
    }

    /// `edit` is unchanged on error.
    pub fn apply(&self, edit: &mut Edit, segment: SegmentId, duration: MediaTime) -> Result<(), AppError> {
        if !WEBCAM_SIZES.contains(&self.size) || self.roundness > 100 {
            return Err(invalid("a webcam setting is out of range"));
        }
        if self.layouts.len() > MAX_LAYOUTS {
            return Err(invalid("too many webcam layouts"));
        }
        let mut layouts: Vec<WebcamSpan> = Vec::with_capacity(self.layouts.len());
        for b in &self.layouts {
            let id: ItemId = b.id.parse().map_err(|_| invalid("a webcam layout has an invalid id"))?;
            if layouts.iter().any(|l| l.id == id) {
                return Err(invalid("two webcam layouts have the same id"));
            }
            let time = |value: u32| MediaTime::from_nanos(i64::from(value) * 1_000_000).min(duration);
            let start = time(b.start_ms);
            let end = if b.end_ms >= ms(duration) {
                duration
            } else {
                time(b.end_ms)
            };
            if start >= end {
                return Err(invalid("a webcam layout must end after it starts"));
            }
            if layouts.last().is_some_and(|l| start < l.end) {
                return Err(invalid("webcam layouts must follow each other"));
            }
            layouts.push(WebcamSpan {
                id,
                segment,
                start,
                end,
                layout: match b.layout {
                    WebcamPlace::Full => WebcamLayout::Full,
                    WebcamPlace::Split => WebcamLayout::Split,
                    WebcamPlace::Hidden => WebcamLayout::Hidden,
                },
            });
        }
        let others = edit.webcam.layouts.iter().filter(|l| l.segment != segment).cloned();
        let layouts = others.chain(layouts).collect();
        edit.webcam = WebcamStyle {
            show: self.show,
            corner: match self.corner {
                WebcamCorner::TopLeft => Corner::TopLeft,
                WebcamCorner::TopRight => Corner::TopRight,
                WebcamCorner::BottomLeft => Corner::BottomLeft,
                WebcamCorner::BottomRight => Corner::BottomRight,
            },
            size: f64::from(self.size) / 100.0,
            roundness: f64::from(self.roundness) / 100.0,
            mirror: self.mirror,
            layouts,
        };
        Ok(())
    }
}

/// Thousandths.
const CAPTION_SIZES: std::ops::RangeInclusive<u32> = 25..=100;
const MAX_LINES: usize = 20_000;
/// Letters.
const MAX_LINE: usize = 300;

impl CaptionSettings {
    pub fn of(edit: &Edit, segment: SegmentId) -> Self {
        let c = &edit.captions;
        let mut lines: Vec<&CaptionLine> = c.lines.iter().filter(|l| l.segment == segment).collect();
        lines.sort_by_key(|l| l.start);
        Self {
            show: c.show,
            size: percent(c.size * 10.0, &CAPTION_SIZES),
            follow: c.follow,
            lines: lines
                .into_iter()
                .map(|l| CaptionBlock {
                    id: l.id.to_string(),
                    start_ms: ms(l.start),
                    end_ms: ms(l.end),
                    text: l.text.clone(),
                })
                .collect(),
        }
    }

    /// `edit` is unchanged on error.
    pub fn apply(&self, edit: &mut Edit, segment: SegmentId, duration: MediaTime) -> Result<(), AppError> {
        if !CAPTION_SIZES.contains(&self.size) {
            return Err(invalid("a caption setting is out of range"));
        }
        if self.lines.len() > MAX_LINES {
            return Err(invalid("too many captions"));
        }
        let mut ids = std::collections::HashSet::new();
        let mut lines: Vec<CaptionLine> = Vec::with_capacity(self.lines.len());
        for b in &self.lines {
            let id: ItemId = b.id.parse().map_err(|_| invalid("a caption has an invalid id"))?;
            if !ids.insert(id) {
                return Err(invalid("two captions have the same id"));
            }
            if b.text.chars().count() > MAX_LINE {
                return Err(invalid("a caption is too long"));
            }
            let time = |value: u32| MediaTime::from_nanos(i64::from(value) * 1_000_000).min(duration);
            let (start, end) = (time(b.start_ms), time(b.end_ms));
            if start >= end {
                return Err(invalid("a caption must end after it starts"));
            }
            if lines.last().is_some_and(|l| start < l.end) {
                return Err(invalid("captions must follow each other"));
            }
            lines.push(CaptionLine {
                id,
                segment,
                start,
                end,
                text: b.text.clone(),
            });
        }
        let others = edit.captions.lines.iter().filter(|l| l.segment != segment).cloned();
        let lines = others.chain(lines).collect();
        edit.captions = Captions {
            show: self.show,
            size: f64::from(self.size) / 1000.0,
            follow: self.follow,
            lines,
        };
        Ok(())
    }
}

impl SoundSettings {
    pub fn of(edit: &Edit) -> Self {
        let a = &edit.audio;
        Self {
            system_volume: percent(a.system_volume, &VOLUMES),
            microphone_volume: percent(a.microphone_volume, &VOLUMES),
            noise_reduction: a.noise_reduction,
            ducking: percent(a.ducking, &(0..=100)),
            enhance_voice: a.enhance_voice,
        }
    }

    /// `edit` is unchanged on error.
    pub fn apply(&self, edit: &mut Edit) -> Result<(), AppError> {
        if !VOLUMES.contains(&self.system_volume) || !VOLUMES.contains(&self.microphone_volume) || self.ducking > 100 {
            return Err(invalid("a sound setting is out of range"));
        }
        edit.audio = AudioStyle {
            system_volume: f64::from(self.system_volume) / 100.0,
            microphone_volume: f64::from(self.microphone_volume) / 100.0,
            noise_reduction: self.noise_reduction,
            ducking: f64::from(self.ducking) / 100.0,
            enhance_voice: self.enhance_voice,
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEGMENT: SegmentId = SegmentId::from_index(0);
    const DURATION: MediaTime = MediaTime::from_nanos(10_000_400_123);

    fn block(start_ms: u32, end_ms: u32, speed: u32) -> ClipBlock {
        ClipBlock {
            id: ItemId::new().to_string(),
            start_ms,
            end_ms,
            speed,
        }
    }

    #[test]
    fn splitting_and_cutting_keep_exact_times() {
        let mut edit = Edit::default();
        let whole = clips(&edit, SEGMENT, DURATION);
        set_clips(&whole, &mut edit, SEGMENT, DURATION).unwrap();
        assert_eq!(timeline(&edit, SEGMENT, DURATION).duration(), DURATION);
        let first = ClipBlock {
            end_ms: 4000,
            ..whole[0].clone()
        };
        let cut = [first, block(4000, 6000, 200), block(7000, 10_000, 100)];
        set_clips(&cut, &mut edit, SEGMENT, DURATION).unwrap();
        assert_eq!(edit.clips[2].src_out, DURATION);
        assert_eq!(clips(&edit, SEGMENT, DURATION), cut);
        assert_eq!(
            timeline(&edit, SEGMENT, DURATION).duration(),
            MediaTime::from_nanos(8_000_400_123)
        );
    }

    #[test]
    fn webcam_settings_go_there_and_back() {
        let mut edit = Edit::default();
        let span = |start_ms, end_ms, layout| WebcamBlock {
            id: ItemId::new().to_string(),
            start_ms,
            end_ms,
            layout,
        };
        let mut settings = WebcamSettings {
            show: true,
            corner: WebcamCorner::TopLeft,
            size: 35,
            roundness: 100,
            mirror: false,
            layouts: vec![span(0, 2000, WebcamPlace::Full), span(2000, 10_000, WebcamPlace::Split)],
        };
        settings.apply(&mut edit, SEGMENT, DURATION).unwrap();
        assert_eq!(WebcamSettings::of(&edit, SEGMENT), settings);
        assert_eq!(edit.webcam.layouts[1].end, DURATION);
        let before = edit.clone();
        settings.layouts[1].start_ms = 1500;
        settings.apply(&mut edit, SEGMENT, DURATION).unwrap_err();
        settings.layouts.clear();
        settings.size = 200;
        settings.apply(&mut edit, SEGMENT, DURATION).unwrap_err();
        assert_eq!(edit, before);
    }

    #[test]
    fn captions_go_there_and_back() {
        let mut edit = Edit::default();
        let line = |start_ms, end_ms| CaptionBlock {
            id: ItemId::new().to_string(),
            start_ms,
            end_ms,
            text: "Hello".into(),
        };
        let mut captions = CaptionSettings {
            show: true,
            size: 45,
            follow: false,
            lines: vec![line(0, 1500), line(1500, 2000)],
        };
        captions.apply(&mut edit, SEGMENT, DURATION).unwrap();
        assert_eq!(CaptionSettings::of(&edit, SEGMENT), captions);
        let before = edit.clone();
        captions.lines[1].start_ms = 1499;
        captions.apply(&mut edit, SEGMENT, DURATION).unwrap_err();
        captions.lines = vec![line(20_000, 30_000)];
        captions.apply(&mut edit, SEGMENT, DURATION).unwrap_err();
        assert_eq!(edit, before);
    }

    #[test]
    fn invalid_changes_do_nothing() {
        let mut edit = Edit::default();
        set_clips(&[block(0, 5000, 100)], &mut edit, SEGMENT, DURATION).unwrap();
        let before = edit.clone();
        let same = block(0, 1000, 100);
        for bad in [
            vec![],
            vec![block(3000, 3000, 100)],
            vec![block(0, 3000, 10)],
            vec![block(0, 3000, 100), block(2999, 5000, 100)],
            vec![block(20_000, 30_000, 100)],
            vec![
                same.clone(),
                ClipBlock {
                    start_ms: 1000,
                    end_ms: 2000,
                    ..same
                },
            ],
        ] {
            set_clips(&bad, &mut edit, SEGMENT, DURATION).unwrap_err();
            assert_eq!(edit, before);
        }
        let loud = SoundSettings {
            system_volume: 201,
            ..SoundSettings::of(&edit)
        };
        loud.apply(&mut edit).unwrap_err();
        assert_eq!(edit, before);
        let mut back = edit.clone();
        SoundSettings::of(&edit).apply(&mut back).unwrap();
        assert_eq!(back, edit);
    }

    #[test]
    fn blurred_areas_are_replaced_or_refused() {
        let mut edit = Edit::default();
        let block = BlurBlock {
            id: ItemId::new().to_string(),
            start_ms: 1000,
            end_ms: 99_999,
            x: 100,
            y: 200,
            width: 300,
            height: 800,
            strength: 60,
        };
        set_blurs(std::slice::from_ref(&block), &mut edit, SEGMENT, DURATION).unwrap();
        assert_eq!(edit.blurs[0].end, DURATION);
        let shown = blurs(&edit, SEGMENT);
        assert_eq!((shown[0].x, shown[0].height, shown[0].end_ms), (100, 800, ms(DURATION)));
        let before = edit.clone();
        for wrong in [
            BlurBlock {
                x: 701,
                ..block.clone()
            },
            BlurBlock {
                width: 0,
                ..block.clone()
            },
            BlurBlock {
                end_ms: 1000,
                ..block.clone()
            },
            BlurBlock {
                strength: 101,
                ..block.clone()
            },
        ] {
            set_blurs(&[wrong], &mut edit, SEGMENT, DURATION).unwrap_err();
            assert_eq!(edit, before);
        }
        set_blurs(&[], &mut edit, SEGMENT, DURATION).unwrap();
        assert!(edit.blurs.is_empty());
    }
}
