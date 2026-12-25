//! Recovery of bundles left `recording` by a killed process, on synthetic
//! files cut the way a crash cuts them.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::Write;
use std::path::Path;

use br_core::{DisplayId, MediaTime, MonoTime, PhysicalRect, ScaleFactor};
use br_engine::{EngineError, recover};
use br_mux::{Mp4Writer, VideoSample, VideoTrackConfig, h264};
use br_project::input_log::{Buttons, ClockKind, Header, InputEvent, InputKind, InputLogWriter, Modifiers};
use br_project::schema::{
    AudioTracks, CaptureGeometry, CaptureSource, ColorInfo, InputTrack, RecordingStatus, Segment, VideoCodec,
    VideoTrack,
};
use br_project::{Bundle, BundlePath, Project, SegmentId};

/// SPS and PPS written by ffmpeg/libx264 for a 1920x1080 High profile stream.
const SPS: &[u8] = &[
    0x67, 0x64, 0x00, 0x28, 0xAC, 0xB2, 0x00, 0xF0, 0x04, 0x4F, 0xCB, 0x80, 0xB5, 0x02, 0x02, 0x01, 0x40, 0x00, 0x00,
    0x03, 0x00, 0x40, 0x00, 0x00, 0x1E, 0x03, 0xC6, 0x0C, 0x92,
];
const PPS: &[u8] = &[0x68, 0xEB, 0xC3, 0xCB, 0x22, 0xC0];

const MS: i64 = 1_000_000;
/// The first frame arrived 100 ms after the start gate.
const FIRST_FRAME: i64 = 100 * MS;
const FRAME: i64 = 16_666_667;
/// A torn record at the end of `input.bin`.
const TORN_INPUT: usize = 13;

fn path(s: &str) -> BundlePath {
    BundlePath::new(s).unwrap()
}

fn segment(id: SegmentId) -> Segment {
    Segment {
        id,
        duration: None,
        source: CaptureSource::Display {
            display_id: DisplayId::new(r"\\.\DISPLAY1"),
            name: "Test".into(),
        },
        initial_geometry: CaptureGeometry {
            rect: PhysicalRect::new(0, 0, 1920, 1080),
            scale: ScaleFactor::new(1.0).unwrap(),
        },
        screen: VideoTrack {
            path: path(&format!("{id}/screen.mp4")),
            codec: VideoCodec::H264,
            width: 1920,
            height: 1080,
            nominal_fps: 60,
            color: ColorInfo::BT709_LIMITED,
            start_offset: MediaTime::ZERO,
        },
        input: InputTrack {
            events: path(&format!("{id}/input.bin")),
            cursors: path(&format!("{id}/cursors/index.json")),
            geometry: path(&format!("{id}/geometry.json")),
        },
        webcam: None,
        audio: AudioTracks::default(),
    }
}

fn access_unit(keyframe: bool) -> Vec<u8> {
    let mut au = Vec::new();
    if keyframe {
        for ps in [SPS, PPS] {
            au.extend_from_slice(&[0, 0, 0, 1]);
            au.extend_from_slice(ps);
        }
    }
    au.extend_from_slice(&[0, 0, 1, if keyframe { 0x65 } else { 0x41 }]);
    au.extend(std::iter::repeat_n(0xAB, 32));
    au
}

/// What a killed recording leaves: two complete fragments (20 frames), the
/// third GOP lost in memory, half a fragment header on disk.
fn write_killed_video(file: &Path) -> u64 {
    let avcc = h264::avc_decoder_configuration_record(SPS, PPS).unwrap();
    let mut w = Mp4Writer::create(file, &VideoTrackConfig::new(avcc, 60)).unwrap();
    for i in 0..25 {
        let t = MediaTime::from_nanos(FIRST_FRAME + i * FRAME);
        w.write(&VideoSample {
            pts: t,
            dts: t,
            keyframe: i % 10 == 0,
            annex_b: &access_unit(i % 10 == 0),
        })
        .unwrap();
    }
    drop(w);
    let torn = [0, 0, 0x04, 0, b'm', b'o', b'o', b'f', 0, 0, 0, 0x10];
    fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .write_all(&torn)
        .unwrap();
    torn.len() as u64
}

fn write_killed_input(file: &Path) {
    let header = Header {
        clock: ClockKind::QueryPerformanceCounter,
        origin: MonoTime::from_nanos(1),
    };
    let mut w = InputLogWriter::create(file, header).unwrap();
    for i in 0..100_i64 {
        w.append(&InputEvent {
            time: MediaTime::from_nanos(i * 10 * MS),
            kind: InputKind::Move,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 0,
            x: 1.0,
            y: 2.0,
            data: 0,
        })
        .unwrap();
    }
    w.sync().unwrap();
    drop(w);
    fs::OpenOptions::new()
        .append(true)
        .open(file)
        .unwrap()
        .write_all(&[0x55; TORN_INPUT])
        .unwrap();
}

fn killed_bundle(root: &Path) -> u64 {
    let bundle = Bundle::create(root, &Project::new("test")).unwrap();
    let mut project = bundle.read_project().unwrap();
    let id = SegmentId::from_index(0);
    bundle.create_segment_dir(id).unwrap();
    project.segments.push(segment(id));
    bundle.write_project(&project).unwrap();
    let torn = write_killed_video(&root.join("seg_000/screen.mp4"));
    write_killed_input(&root.join("seg_000/input.bin"));
    // The dead owner's lock files, without the OS lock.
    fs::write(root.join(".lock"), b"").unwrap();
    torn
}

#[test]
fn a_killed_recording_is_recovered_once() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("killed recording.brec");
    let torn_video = killed_bundle(&root);

    let report = recover(&root).unwrap();
    assert_eq!(report.previous_status, RecordingStatus::Recording);
    assert!(report.changed);
    assert_eq!(report.orphaned_lock, Some(None));
    let [seg] = report.segments.as_slice() else {
        panic!("one segment expected: {report:?}")
    };
    assert_eq!(seg.video_samples, 20);
    assert_eq!(seg.video_trimmed_bytes, torn_video);
    assert_eq!(seg.input_events, 100);
    assert_eq!(seg.input_trimmed_bytes, TORN_INPUT as u64);
    assert!(!seg.removed);
    // Within one 10 MHz tick of the written times.
    assert!((seg.start_offset.as_nanos() - FIRST_FRAME).abs() <= 100);
    // The segment lasts until its last video frame or input event, whichever
    // is later: here the input, which kept running after the last fragment.
    const { assert!(FIRST_FRAME + 20 * FRAME < 990 * MS) };
    assert_eq!(seg.duration, MediaTime::from_nanos(990 * MS));

    let (_, project) = Bundle::open(&root).unwrap();
    assert_eq!(project.status, RecordingStatus::Recovered);
    assert_eq!(project.segments[0].screen.start_offset, seg.start_offset);
    assert_eq!(project.segments[0].duration, Some(seg.duration));
    assert_eq!(project.edit.clips.len(), 1);
    assert_eq!(project.edit.clips[0].src_out, seg.duration);
    assert!(!root.join(".lock").exists());

    // The repaired files are clean, and a second run changes nothing.
    let sizes = |r: &Path| {
        (
            fs::metadata(r.join("seg_000/screen.mp4")).unwrap().len(),
            fs::metadata(r.join("seg_000/input.bin")).unwrap().len(),
            fs::read(r.join("project.json")).unwrap(),
        )
    };
    let before = sizes(&root);
    let again = recover(&root).unwrap();
    assert!(!again.changed);
    assert_eq!(again.previous_status, RecordingStatus::Recovered);
    assert_eq!(again.orphaned_lock, None);
    assert_eq!(sizes(&root), before);
    assert!(br_mux::read(&root.join("seg_000/screen.mp4")).is_ok());
}

#[test]
fn a_recording_killed_before_its_first_fragment_keeps_no_segment() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("early.brec");
    let bundle = Bundle::create(&root, &Project::new("test")).unwrap();
    let mut project = bundle.read_project().unwrap();
    let id = SegmentId::from_index(0);
    bundle.create_segment_dir(id).unwrap();
    project.segments.push(segment(id));
    bundle.write_project(&project).unwrap();
    write_killed_input(&root.join("seg_000/input.bin"));

    let report = recover(&root).unwrap();
    assert!(report.segments[0].removed);
    let (_, project) = Bundle::open(&root).unwrap();
    assert_eq!(project.status, RecordingStatus::Recovered);
    assert!(project.segments.is_empty());
    assert!(project.edit.clips.is_empty());
    // The files stay for inspection.
    assert!(root.join("seg_000/input.bin").is_file());
}

#[test]
fn a_held_bundle_is_not_recovered() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("held.brec");
    killed_bundle(&root);
    fs::remove_file(root.join(".lock")).unwrap();
    let (lock, _) = br_engine::BundleLock::acquire(&root).unwrap();
    assert!(matches!(recover(&root), Err(EngineError::Locked(Some(_)))));
    lock.release();
    assert!(recover(&root).unwrap().changed);
}
