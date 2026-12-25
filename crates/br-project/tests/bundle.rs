//! Bundle, schema and input log against the real file system.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use br_core::{DisplayId, ErrorCode, MediaTime, MonoTime, PhysicalRect, ScaleFactor};
use br_project::input_log::{
    Buttons, ClockKind, Header, InputEvent, InputKind, InputLog, InputLogWriter, Modifiers, RECORD_SIZE,
};
use br_project::schema::{
    AudioTrack, AudioTracks, CaptureGeometry, CaptureSource, Clip, ColorInfo, InputTrack, RecordingStatus, Segment,
    SpringParams, VideoCodec, VideoTrack, Zoom, ZoomOrigin, ZoomTarget,
};
use br_project::{Bundle, BundlePath, ItemId, Project, ProjectError, SegmentId, parse_project};

const SECOND: i64 = 1_000_000_000;

fn path(s: &str) -> BundlePath {
    BundlePath::new(s).unwrap()
}

fn sample_project() -> Project {
    let seg = SegmentId::from_index(0);
    let mut p = Project::new("0.1.0-test");
    p.status = RecordingStatus::Complete;
    p.segments.push(Segment {
        id: seg,
        duration: Some(MediaTime::from_nanos(45 * SECOND)),
        source: CaptureSource::Display {
            display_id: DisplayId::new(r"\\.\DISPLAY1"),
            name: "DELL U2723QE".into(),
        },
        initial_geometry: CaptureGeometry {
            rect: PhysicalRect::new(-3840, 0, 3840, 2160),
            scale: ScaleFactor::new(1.5).unwrap(),
        },
        screen: VideoTrack {
            path: path("seg_000/screen.mp4"),
            codec: VideoCodec::H264,
            width: 3840,
            height: 2160,
            nominal_fps: 60,
            color: ColorInfo::BT709_LIMITED,
            start_offset: MediaTime::from_nanos(4_210_000),
        },
        input: InputTrack {
            events: path("seg_000/input.bin"),
            cursors: path("seg_000/cursors/index.json"),
            geometry: path("seg_000/geometry.json"),
        },
        webcam: None,
        audio: AudioTracks {
            system: Some(AudioTrack {
                path: path("seg_000/system.wav"),
                sample_rate: 48_000,
                channels: 2,
            }),
            microphone: None,
        },
    });
    p.edit.clips = vec![
        Clip {
            id: ItemId::new(),
            segment: seg,
            src_in: MediaTime::ZERO,
            src_out: MediaTime::from_nanos(12_500_000_000),
            speed: 1.0,
        },
        Clip {
            id: ItemId::new(),
            segment: seg,
            src_in: MediaTime::from_nanos(15_200_000_000),
            src_out: MediaTime::from_nanos(45 * SECOND),
            speed: 1.5,
        },
    ];
    p.edit.zooms = vec![Zoom {
        id: ItemId::new(),
        segment: seg,
        start: MediaTime::from_nanos(3_100_000_000),
        end: MediaTime::from_nanos(6_800_000_000),
        scale: 2.2,
        target: ZoomTarget::FollowCursor,
        style: br_project::schema::ZoomStyle::Camera,
        glass: 0.8,
        motion: SpringParams::default(),
        origin: ZoomOrigin::Auto,
    }];
    p
}

#[test]
fn json_round_trip_and_on_disk_shape() {
    let project = sample_project();
    project.validate().unwrap();
    let json = serde_json::to_string_pretty(&project).unwrap();
    assert_eq!(parse_project(json.as_bytes()).unwrap(), project);

    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["status"], "complete");
    assert_eq!(v["segments"][0]["id"], "seg_000");
    assert_eq!(v["segments"][0]["duration_ns"], 45 * SECOND);
    assert_eq!(v["segments"][0]["source"]["kind"], "display");
    assert_eq!(v["segments"][0]["initial_geometry"]["scale"], 1.5);
    assert_eq!(v["segments"][0]["screen"]["color"]["range"], "limited");
    assert_eq!(v["edit"]["canvas"]["aspect"], "16:9");
    assert_eq!(v["edit"]["canvas"]["background"]["kind"], "wallpaper");
    assert_eq!(v["edit"]["canvas"]["background"]["name"], "dusk");
    assert_eq!(v["edit"]["cursor"]["pack"], "graphite");
    assert_eq!(v["edit"]["clips"][1]["src_in_ns"], 15_200_000_000_i64);
    assert_eq!(v["edit"]["zooms"][0]["target"]["kind"], "follow_cursor");
    // RFC 3339 timestamp.
    assert!(v["created_at"].as_str().unwrap().ends_with('Z'));
}

#[test]
fn validation_reports_every_problem() {
    let mut p = sample_project();
    p.edit.canvas.output.width = 1919; // odd, and no longer 16:9
    p.edit.clips[0].segment = SegmentId::from_index(9);
    p.edit.clips[1].speed = f64::NAN;
    p.edit.zooms[0].end = MediaTime::from_nanos(46 * SECOND); // past the segment
    p.segments[0].screen.path = path("seg_001/screen.mp4");
    p.segments[0].input.cursors = path("seg_000/input.bin"); // used twice

    let issues = p.validate().unwrap_err();
    let has = |needle: &str| issues.iter().any(|i| i.contains(needle));
    assert!(has("size must be even"), "{issues:#?}");
    assert!(has("does not match the aspect preset"), "{issues:#?}");
    assert!(has("unknown segment seg_009"), "{issues:#?}");
    assert!(has("edit.clips[1].speed"), "{issues:#?}");
    assert!(has("span ends after its segment"), "{issues:#?}");
    assert!(has("is outside seg_000/"), "{issues:#?}");
    assert!(has("is used twice"), "{issues:#?}");
}

#[test]
fn a_finished_project_needs_durations() {
    let mut p = sample_project();
    p.segments[0].duration = None;
    assert!(p.validate().is_err());
    p.status = RecordingStatus::Recording;
    p.edit.clips.clear();
    p.edit.zooms.clear();
    assert!(p.validate().is_ok());
}

#[test]
fn schema_versions_are_enforced() {
    let mut v = serde_json::to_value(sample_project()).unwrap();
    v["schema_version"] = 2.into();
    let err = parse_project(v.to_string().as_bytes()).unwrap_err();
    assert!(matches!(err, ProjectError::TooNew { found: 2, supported: 1 }), "{err}");
    assert_eq!(err.code(), ErrorCode::Unsupported);

    v["schema_version"] = 0.into();
    assert!(matches!(
        parse_project(v.to_string().as_bytes()),
        Err(ProjectError::UnsupportedVersion(0))
    ));

    v.as_object_mut().unwrap().remove("schema_version");
    assert!(matches!(
        parse_project(v.to_string().as_bytes()),
        Err(ProjectError::MissingSchemaVersion)
    ));

    let err = parse_project(b"{ not json").unwrap_err();
    assert_eq!(err.code(), ErrorCode::InvalidData);
}

#[test]
fn malicious_paths_are_rejected_on_load() {
    let mut v = serde_json::to_value(sample_project()).unwrap();
    v["segments"][0]["screen"]["path"] = "../../../Windows/System32/x.mp4".into();
    assert!(matches!(
        parse_project(v.to_string().as_bytes()),
        Err(ProjectError::Json(_))
    ));
}

/// Every name the user can type: spaces, accents, emoji, apostrophes.
const AWKWARD: &str = "Mes vidéos d'écran 🎬 été";

fn create_and_reopen(root: &Path) {
    let project = sample_project();
    let bundle = Bundle::create(root, &project).unwrap();
    let seg_dir = bundle.create_segment_dir(SegmentId::from_index(0)).unwrap();
    assert!(seg_dir.join("cursors").is_dir());
    assert_eq!(bundle.resolve(&path("seg_000/screen.mp4")), seg_dir.join("screen.mp4"));

    let (reopened, read) = Bundle::open(root).unwrap();
    assert_eq!(read, project);
    assert_eq!(reopened.root(), bundle.root());

    // Replace in place, several times.
    let mut edited = read;
    for i in 0..5 {
        edited.edit.cursor.scale = 1.0 + f64::from(i) / 10.0;
        reopened.write_project(&edited).unwrap();
    }
    assert_eq!(reopened.read_project().unwrap(), edited);
    assert_no_temp_files(reopened.root());
}

fn assert_no_temp_files(root: &Path) {
    let leftovers: Vec<_> = fs::read_dir(root)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
        .map(|e| e.path())
        .collect();
    assert!(leftovers.is_empty(), "temporary files left behind: {leftovers:?}");
}

#[test]
fn bundle_in_a_path_with_spaces_accents_and_emoji() {
    let tmp = tempfile::tempdir().unwrap();
    let parent = tmp.path().join(AWKWARD);
    fs::create_dir(&parent).unwrap();
    create_and_reopen(&parent.join(format!("{AWKWARD}.brec")));
}

#[test]
fn bundle_beyond_max_path() {
    let tmp = tempfile::tempdir().unwrap();
    let mut parent: PathBuf = tmp.path().to_path_buf();
    while parent.as_os_str().len() < 300 {
        parent.push(format!("{AWKWARD} – niveau très profond"));
    }
    fs::create_dir_all(&parent).unwrap();
    let root = parent.join("Démo longue.brec");
    assert!(
        root.as_os_str().len() > 260,
        "test path is only {} long",
        root.as_os_str().len()
    );
    create_and_reopen(&root);
}

#[test]
fn bundle_from_a_relative_path_is_stored_absolute() {
    let tmp = tempfile::tempdir().unwrap();
    // Relative to the current directory, without changing it (tests run in parallel).
    let cwd = std::env::current_dir().unwrap();
    let Some(relative) = pathdiff(&tmp.path().join("rel.brec"), &cwd) else {
        return;
    };
    let bundle = Bundle::create(&relative, &sample_project()).unwrap();
    assert!(bundle.root().is_absolute());
    assert!(!bundle.root().to_string_lossy().starts_with(r"\\?\"));
}

/// `target` relative to `base`, if they share a root.
fn pathdiff(target: &Path, base: &Path) -> Option<PathBuf> {
    let t: Vec<_> = target.components().collect();
    let b: Vec<_> = base.components().collect();
    if t.first() != b.first() {
        return None;
    }
    let common = t.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out = PathBuf::new();
    for _ in common..b.len() {
        out.push("..");
    }
    for c in &t[common..] {
        out.push(c);
    }
    Some(out)
}

#[test]
fn create_and_open_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("a.brec");
    Bundle::create(&root, &sample_project()).unwrap();
    assert!(matches!(
        Bundle::create(&root, &sample_project()),
        Err(ProjectError::AlreadyExists(_))
    ));

    assert!(matches!(
        Bundle::create(tmp.path().join("wrong.zip"), &sample_project()),
        Err(ProjectError::NotABundle { .. })
    ));
    assert!(matches!(
        Bundle::open(tmp.path().join("missing.brec")),
        Err(ProjectError::NotABundle { .. })
    ));

    let empty = tmp.path().join("empty.brec");
    fs::create_dir(&empty).unwrap();
    let err = Bundle::open(&empty).unwrap_err();
    assert!(
        matches!(
            err,
            ProjectError::NotABundle {
                reason: "no project.json",
                ..
            }
        ),
        "{err}"
    );

    // An invalid project is never written, and leaves nothing behind.
    let mut bad = sample_project();
    bad.edit.canvas.output.fps = 0;
    let bad_root = tmp.path().join("bad.brec");
    assert!(matches!(Bundle::create(&bad_root, &bad), Err(ProjectError::Invalid(_))));
    assert!(!bad_root.exists());
}

#[test]
fn stale_temp_files_from_a_crash_are_removed_on_open() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("crash.brec");
    Bundle::create(&root, &sample_project()).unwrap();

    let stale = root.join("project.json.4242.0.tmp");
    let fresh = root.join("project.json.4242.1.tmp");
    let unrelated = root.join("notes.tmp");
    for p in [&stale, &fresh, &unrelated] {
        fs::write(p, b"{").unwrap();
    }
    let old = SystemTime::now() - Duration::from_secs(3_600);
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(old)
        .unwrap();

    Bundle::open(&root).unwrap();
    assert!(!stale.exists());
    assert!(fresh.exists(), "a recent temp file may belong to a running writer");
    assert!(unrelated.exists());
}

#[test]
fn input_log_on_disk_survives_a_torn_write() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join(format!("{AWKWARD} input.bin"));
    let header = Header {
        clock: ClockKind::QueryPerformanceCounter,
        origin: MonoTime::from_nanos(1),
    };
    let mut w = InputLogWriter::create(&file, header).unwrap();
    for i in 0..1_000 {
        let e = InputEvent {
            time: MediaTime::from_nanos(i * 8_333_333),
            kind: InputKind::Move,
            buttons: Buttons::default(),
            modifiers: Modifiers::default(),
            cursor_id: 0,
            x: i as f32,
            y: -(i as f32),
            data: 0,
        };
        w.append(&e).unwrap();
    }
    w.sync().unwrap();
    drop(w);
    assert!(
        InputLogWriter::create(&file, header).is_err(),
        "an existing log must never be overwritten"
    );

    // Simulate a crash in the middle of the last record.
    let len = fs::metadata(&file).unwrap().len();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(len - 7)
        .unwrap();
    let log = InputLog::open(&file).unwrap();
    assert_eq!(log.events.len(), 999);
    assert_eq!(log.truncated_bytes, RECORD_SIZE - 7);
    assert_eq!(log.events[998].x, 998.0);
}

#[cfg(windows)]
mod windows_locks {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::mpsc;
    use std::thread;

    use super::*;

    const FILE_SHARE_READ: u32 = 0x1;

    /// Opens `project.json` the way a scanner does (no delete sharing), keeps it
    /// for `hold`, and returns once the lock is in place.
    fn lock_for(file: PathBuf, hold: Duration) -> thread::JoinHandle<()> {
        let (ready_tx, ready_rx) = mpsc::channel();
        let handle = thread::spawn(move || {
            let f = fs::File::options()
                .read(true)
                .share_mode(FILE_SHARE_READ)
                .open(&file)
                .unwrap();
            ready_tx.send(()).unwrap();
            thread::sleep(hold);
            drop(f);
        });
        ready_rx.recv().unwrap();
        handle
    }

    #[test]
    fn replace_waits_out_a_brief_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("locked.brec");
        let bundle = Bundle::create(&root, &sample_project()).unwrap();

        let holder = lock_for(root.join("project.json"), Duration::from_millis(80));
        let mut edited = sample_project();
        edited.edit.cursor.scale = 2.0;
        bundle.write_project(&edited).unwrap();
        holder.join().unwrap();

        assert_eq!(bundle.read_project().unwrap().edit.cursor.scale, 2.0);
        assert_no_temp_files(&root);
    }

    #[test]
    fn replace_gives_up_on_a_long_lock_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("held.brec");
        let bundle = Bundle::create(&root, &sample_project()).unwrap();

        let holder = lock_for(root.join("project.json"), Duration::from_secs(2));
        let mut edited = sample_project();
        edited.edit.cursor.scale = 2.0;
        let err = bundle.write_project(&edited).unwrap_err();
        assert!(matches!(err, ProjectError::Io { .. }), "{err}");
        holder.join().unwrap();

        // The previous version is intact and nothing is left behind.
        assert_eq!(
            bundle.read_project().unwrap().edit.cursor.scale,
            sample_project().edit.cursor.scale
        );
        assert_no_temp_files(&root);
    }
}
