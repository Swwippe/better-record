//! Opening a `.brec` bundle for the editor.

use std::path::{Path, PathBuf};

use br_audio::mix::Tracks;
use br_audio::wav::WavReader;
use br_core::{ErrorCode, MediaTime, PhysicalSize};
use br_engine::lock::BundleLock;
use br_project::input_log::{InputEvent, InputLog};
use br_project::schema::{AudioTrack, CaptureGeometry, CaptureSource, Edit, RecordingStatus};
use br_project::tracks::{CursorIndex, GeometryTrack};
use br_project::{Bundle, BundlePath, SegmentId};
use serde::de::DeserializeOwned;

use crate::dto::SourceKind;
use crate::error::AppError;

/// Everything the preview needs from a bundle, read on a worker thread and
/// handed to the render thread. Holds the bundle's lock while it is open, so
/// that no recording can write into it meanwhile.
pub struct LoadedProject {
    pub root: PathBuf,
    pub title: String,
    pub edit: Edit,
    pub segment: SegmentId,
    pub video: PathBuf,
    /// The webcam's video, if it is there.
    pub webcam: Option<PathBuf>,
    /// As the project file gives it.
    pub video_size: PhysicalSize,
    /// The segment's duration (0 when unknown: the video's end is used).
    pub duration: MediaTime,
    pub initial_geometry: CaptureGeometry,
    pub geometry: GeometryTrack,
    pub events: Vec<InputEvent>,
    pub cursors: CursorIndex,
    /// The sound files that are there.
    pub sounds: Tracks,
    pub recovered: bool,
    /// RFC 3339.
    pub created_at: String,
    pub source: String,
    pub source_kind: SourceKind,
    pub fps: u32,
    /// Released when the project is closed (dropped).
    pub lock: BundleLock,
}

impl std::fmt::Debug for LoadedProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedProject")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

pub fn load(path: &Path) -> Result<LoadedProject, AppError> {
    let root =
        std::path::absolute(path).map_err(|e| AppError::new(ErrorCode::Io, format!("{}: {e}", path.display())))?;
    // A bundle left recording by a crash is repaired first (idempotent).
    let (_, project) = Bundle::open(&root)?;
    let recovered = project.status == RecordingStatus::Recording;
    if recovered {
        let report = br_engine::recover(&root)?;
        tracing::warn!("{} was left recording; recovered: {report:?}", root.display());
    }
    let (lock, _) = BundleLock::acquire(&root)?;
    let (bundle, project) = Bundle::open(&root)?;
    let segment = project
        .segments
        .first()
        .ok_or_else(|| AppError::new(ErrorCode::InvalidData, "the recording holds no video"))?;
    let events = match InputLog::open(&bundle.resolve(&segment.input.events)) {
        Ok(log) => log.events,
        Err(e) => {
            tracing::warn!("no usable input log ({e}): the cursor will not be shown");
            Vec::new()
        }
    };
    let (source, source_kind) = match &segment.source {
        CaptureSource::Display { name, .. } => (name.clone(), SourceKind::Display),
        CaptureSource::Window { title, executable } => (
            executable
                .as_ref()
                .map_or_else(|| title.clone(), |exe| format!("{title} ({exe})")),
            SourceKind::Window,
        ),
    };
    let mut loaded = LoadedProject {
        title: crate::library::title_of(&root),
        created_at: project
            .created_at
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|e| AppError::internal(e.to_string()))?,
        source,
        source_kind,
        fps: segment.screen.nominal_fps,
        segment: segment.id,
        video: bundle.resolve(&segment.screen.path),
        webcam: segment
            .webcam
            .as_ref()
            .map(|t| bundle.resolve(&t.path))
            .filter(|p| p.is_file()),
        video_size: crate::zooms::video_size(&segment.screen),
        duration: segment.duration.unwrap_or(MediaTime::ZERO),
        initial_geometry: segment.initial_geometry,
        geometry: read_json(&bundle, &segment.input.geometry),
        cursors: read_json(&bundle, &segment.input.cursors),
        events,
        sounds: Tracks {
            system: sound_file(&bundle, segment.audio.system.as_ref()),
            microphone: sound_file(&bundle, segment.audio.microphone.as_ref()),
        },
        edit: project.edit.clone(),
        recovered,
        root,
        lock,
    };
    // A recording that ended normally got its zooms then.
    if recovered && loaded.edit.zooms.is_empty() {
        crate::zooms::first_zooms(&mut loaded);
        crate::appearance::save_edit(&loaded.root, loaded.edit.clone())?;
    }
    Ok(loaded)
}

/// A recorded sound, if it can be read: without it, the video still opens.
fn sound_file(bundle: &Bundle, track: Option<&AudioTrack>) -> Option<PathBuf> {
    let file = bundle.resolve(&track?.path);
    match WavReader::open(&file) {
        Ok(_) => Some(file),
        Err(e) => {
            tracing::warn!("a sound track is left out: {e}");
            None
        }
    }
}

/// A side file of the segment; missing or unreadable means empty (a short
/// recording may never have written it).
fn read_json<T: DeserializeOwned + Default>(bundle: &Bundle, path: &BundlePath) -> T {
    let file = bundle.resolve(path);
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            tracing::warn!("{}: {e}", file.display());
            T::default()
        }),
        Err(_) => T::default(),
    }
}
