//! Making a recording out of a video file, so that the editor can work on it.

use std::path::Path;

use br_core::{MediaTime, PhysicalRect, ScaleFactor};
use br_project::schema::{
    AudioTracks, CaptureGeometry, CaptureSource, ColorInfo, InputTrack, Project, Segment, VideoCodec, VideoTrack,
};
use br_project::{Bundle, BundlePath, SegmentId};

use crate::EngineError;

/// Creates the recording `bundle` from the pictures of the MP4 `source`. There
/// is no sound yet. Nothing is left behind if it fails.
pub fn import_video(source: &Path, bundle: &Path, app_version: &str) -> Result<(), EngineError> {
    build(source, bundle, app_version).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(bundle);
    })?;
    // Fills in the duration and the clip, as for any recording cut short.
    crate::recovery::recover(bundle)?;
    Ok(())
}

fn build(source: &Path, root: &Path, app_version: &str) -> Result<(), EngineError> {
    let bundle = Bundle::create(root, &Project::new(app_version))?;
    let mut project = bundle.read_project()?;
    let id = SegmentId::from_index(0);
    bundle.create_segment_dir(id)?;
    let path = |name: &str| BundlePath::new(format!("{id}/{name}")).map_err(|e| EngineError::Internal(e.to_string()));
    let video = path("screen.mp4")?;
    let imported = br_mux::import::import(source, &bundle.resolve(&video))?;
    let (width, height) = (imported.size.width, imported.size.height);
    let title = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    project.segments.push(Segment {
        id,
        duration: None,
        source: CaptureSource::Window {
            title,
            executable: None,
        },
        initial_geometry: CaptureGeometry {
            rect: PhysicalRect::new(0, 0, width, height),
            scale: ScaleFactor::IDENTITY,
        },
        screen: VideoTrack {
            path: video,
            codec: VideoCodec::H264,
            width,
            height,
            nominal_fps: imported.fps,
            color: ColorInfo::BT709_LIMITED,
            start_offset: MediaTime::ZERO,
        },
        webcam: None,
        input: InputTrack {
            events: path("input.bin")?,
            cursors: path("cursors/index.json")?,
            geometry: path("geometry.json")?,
        },
        audio: AudioTracks::default(),
    });
    bundle.write_project(&project)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use br_mux::{ProgressiveWriter, VideoTrackConfig};
    use br_project::Bundle;
    use br_project::schema::RecordingStatus;

    const SPS: &[u8] = &[0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x02, 0x80, 0xBF, 0xE5, 0x40];
    const PPS: &[u8] = &[0x68, 0xCE, 0x3C, 0x80];

    #[test]
    fn a_video_becomes_a_finished_recording() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("clip.mp4");
        let avcc = br_mux::h264::avc_decoder_configuration_record(SPS, PPS).unwrap();
        let file = std::fs::File::create(&source).unwrap();
        let mut writer = ProgressiveWriter::new(file, VideoTrackConfig::new(avcc, 10), 1_000_000, 20, None).unwrap();
        for i in 0..20u8 {
            let key = i % 10 == 0;
            writer
                .write(&[0, 0, 0, 1, if key { 0x65 } else { 0x41 }, i + 1], key)
                .unwrap();
        }
        writer.finish().unwrap();

        let out = dir.path().join("clip.brec");
        super::import_video(&source, &out, "test").unwrap();
        let (_, project) = Bundle::open(&out).unwrap();
        assert_eq!(project.status, RecordingStatus::Recovered);
        assert_eq!(project.segments[0].duration.unwrap().as_nanos(), 2_000_000_000);
        assert_eq!(project.edit.clips.len(), 1);
    }
}
