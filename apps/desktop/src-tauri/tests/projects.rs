//! The library, thumbnails, opening and saving on real bundles: a short
//! H.264 video made by our encoder and muxer (red, then blue), with an input
//! log. No window, and nothing from the screen.

// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

#[cfg(windows)]
use br_capture::wgc::{AdapterSelection, D3D11Device};
#[cfg(windows)]
use br_codec::mf::MfH264Encoder;
#[cfg(target_os = "linux")]
use br_codec::openh264::OpenH264Encoder as Encoder;
#[cfg(target_os = "macos")]
use br_codec::videotoolbox::VideoToolboxEncoder as Encoder;
use br_codec::{EncodedPacket, EncoderConfig};
use br_core::{DisplayId, ErrorCode, MediaTime, MonoTime, PhysicalRect, PhysicalSize, ScaleFactor};
use br_desktop::appearance::Saver;
use br_desktop::dto::{Appearance, ProjectStatus, SceneBackground};
use br_desktop::{library, project, thumbnail, zooms};
use br_engine::lock::BundleLock;
use br_mux::{Mp4Writer, VideoSample, VideoTrackConfig};
use br_project::input_log::{Buttons, ClockKind, Header, InputEvent, InputKind, InputLogWriter, Modifiers};
use br_project::schema::{
    AudioTracks, CaptureGeometry, CaptureSource, ColorInfo, InputTrack, RecordingStatus, Segment, VideoCodec,
    VideoTrack,
};
use br_project::{Bundle, BundlePath, Project, SegmentId};
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
};
#[cfg(windows)]
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

const SIZE: PhysicalSize = PhysicalSize::new(640, 360);
const FRAMES: u32 = 32;
const FRAME_NS: i64 = 50_000_000;
/// BGRA of the first and the second half of the video.
const RED: [u8; 4] = [0, 0, 255, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];

/// The test video, encoded once for all tests.
fn video() -> &'static [u8] {
    static VIDEO: OnceLock<Vec<u8>> = OnceLock::new();
    VIDEO.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screen.mp4");
        encode(&path);
        std::fs::read(&path).unwrap()
    })
}

/// The packets of the test video, and its parameter sets if the encoder gives
/// them apart.
#[cfg(not(windows))]
fn encoded() -> (Vec<EncodedPacket>, Option<Vec<u8>>) {
    let mut encoder = Encoder::new(&EncoderConfig::new(SIZE, 60), MonoTime::from_nanos(0)).unwrap();
    let mut packets = Vec::new();
    for n in 0..FRAMES {
        let color = if n < FRAMES / 2 { RED } else { BLUE };
        let px = color.repeat((SIZE.width * SIZE.height) as usize);
        let time = MediaTime::from_nanos(i64::from(n) * FRAME_NS);
        let queued = encoder.encode_waiting(&px, SIZE.width as usize * 4, SIZE, time, &|| false);
        assert!(queued.unwrap());
        packets.extend(encoder.packets());
    }
    packets.extend(encoder.finish().unwrap().0);
    (packets, None)
}

#[cfg(windows)]
fn encoded() -> (Vec<EncodedPacket>, Option<Vec<u8>>) {
    let device = D3D11Device::create(&AdapterSelection::Default).unwrap();
    let origin = MonoTime::from_nanos(10_000_000_000);
    let mut encoder = MfH264Encoder::new(Arc::clone(&device), &EncoderConfig::new(SIZE, 60), origin).unwrap();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIZE.width,
        Height: SIZE.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: u32::try_from(D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0).unwrap(),
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: valid descriptor, no initial data.
    unsafe { device.device().CreateTexture2D(&desc, None, Some(&mut texture)) }.unwrap();
    let texture = texture.unwrap();
    let mut packets = Vec::new();
    for n in 0..FRAMES {
        let color = if n < FRAMES / 2 { RED } else { BLUE };
        let px = color.repeat((SIZE.width * SIZE.height) as usize);
        // SAFETY: `px` holds SIZE BGRA pixels with a row pitch of width * 4.
        unsafe {
            device
                .immediate_context()
                .UpdateSubresource(&texture, 0, None, px.as_ptr().cast(), SIZE.width * 4, 0);
        }
        let offset = u64::try_from(i64::from(n) * FRAME_NS).unwrap();
        let pts = MonoTime::from_nanos(origin.as_nanos() + offset);
        let deadline = Instant::now() + Duration::from_secs(5);
        while encoder.encode(&texture, SIZE, pts).unwrap() != br_codec::Submitted::Queued {
            assert!(Instant::now() < deadline, "frame {n} not queued");
            packets.extend(encoder.packets());
            std::thread::sleep(Duration::from_millis(2));
        }
        packets.extend(encoder.packets());
    }
    let avcc = encoder.avcc();
    packets.extend(encoder.finish().unwrap().0);
    (packets, avcc)
}

fn encode(path: &Path) {
    let (packets, avcc) = encoded();
    let avcc = avcc.unwrap_or_else(|| {
        let (sps, pps) = br_mux::h264::parameter_sets(&packets[0].data).unwrap();
        br_mux::h264::avc_decoder_configuration_record(sps, pps).unwrap()
    });
    let mut mux = Mp4Writer::create(path, &VideoTrackConfig::new(avcc, 60)).unwrap();
    for p in &packets {
        mux.write(&VideoSample {
            pts: p.pts,
            dts: p.dts,
            keyframe: p.keyframe,
            annex_b: &p.data,
        })
        .unwrap();
    }
    mux.finish().unwrap();
}

/// A bundle named `name` in `dir`, created `age_s` seconds ago.
fn bundle(dir: &Path, name: &str, status: RecordingStatus, age_s: i64) -> PathBuf {
    let root = dir.join(format!("{name}.brec"));
    let mut project = Project::new("test");
    project.created_at -= time::Duration::seconds(age_s);
    let id = SegmentId::from_index(0);
    let path = |file: &str| BundlePath::new(format!("{id}/{file}")).unwrap();
    let segment = Segment {
        id,
        duration: (status != RecordingStatus::Recording).then(|| MediaTime::from_nanos(i64::from(FRAMES) * FRAME_NS)),
        source: CaptureSource::Display {
            display_id: DisplayId::new(r"\\.\DISPLAY1"),
            name: "Test display".into(),
        },
        initial_geometry: CaptureGeometry {
            rect: PhysicalRect::new(0, 0, SIZE.width, SIZE.height),
            scale: ScaleFactor::new(1.0).unwrap(),
        },
        screen: VideoTrack {
            path: path("screen.mp4"),
            codec: VideoCodec::H264,
            width: SIZE.width,
            height: SIZE.height,
            nominal_fps: 60,
            color: ColorInfo::BT709_LIMITED,
            start_offset: MediaTime::ZERO,
        },
        input: InputTrack {
            events: path("input.bin"),
            cursors: path("cursors/index.json"),
            geometry: path("geometry.json"),
        },
        webcam: None,
        audio: AudioTracks::default(),
    };
    let (video_file, input_file) = (segment.screen.path.clone(), segment.input.events.clone());
    project.segments.push(segment);
    project.status = status;
    let bundle = Bundle::create(&root, &project).unwrap();
    bundle.create_segment_dir(id).unwrap();
    std::fs::write(bundle.resolve(&video_file), video()).unwrap();
    let header = Header {
        clock: ClockKind::QueryPerformanceCounter,
        origin: MonoTime::from_nanos(1),
    };
    let mut log = InputLogWriter::create(&bundle.resolve(&input_file), header).unwrap();
    log.append(&InputEvent {
        time: MediaTime::from_nanos(200_000_000),
        kind: InputKind::Press,
        buttons: Buttons::default(),
        modifiers: Modifiers::default(),
        cursor_id: 0,
        x: 10.0,
        y: 10.0,
        data: 0,
    })
    .unwrap();
    log.sync().unwrap();
    root
}

/// RGBA pixels of a PNG `data:` file on disk.
fn decode(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info().unwrap();
    let mut rgba = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut rgba).unwrap();
    (rgba, info.width, info.height)
}

fn is_close(px: &[u8], rgb: [u8; 3]) -> bool {
    px.iter().zip(rgb).all(|(a, b)| a.abs_diff(b) <= 4)
}

fn cached(cache: &Path, suffix: &str) -> Vec<PathBuf> {
    std::fs::read_dir(cache)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(suffix))
        .collect()
}

#[test]
fn the_library_lists_readable_bundles_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    assert!(library::list(&dir.path().join("missing")).unwrap().is_empty());

    bundle(dir.path(), "old", RecordingStatus::Complete, 300);
    bundle(dir.path(), "crashed", RecordingStatus::Recording, 200);
    let live = bundle(dir.path(), "live", RecordingStatus::Recording, 100);
    bundle(dir.path(), "repaired", RecordingStatus::Recovered, 0);
    std::fs::create_dir(dir.path().join("empty.brec")).unwrap();
    let corrupt = dir.path().join("corrupt.brec");
    std::fs::create_dir(&corrupt).unwrap();
    std::fs::write(corrupt.join("project.json"), "{ not json").unwrap();
    std::fs::create_dir(dir.path().join("other folder")).unwrap();
    std::fs::write(dir.path().join("file.brec"), "").unwrap();
    let _recording = BundleLock::acquire(&live).unwrap();

    let list = library::list(dir.path()).unwrap();
    let found: Vec<_> = list.iter().map(|p| (p.title.as_str(), p.status)).collect();
    assert_eq!(
        found,
        [
            ("repaired", ProjectStatus::Recovered),
            ("live", ProjectStatus::Recording),
            ("crashed", ProjectStatus::Interrupted),
            ("old", ProjectStatus::Complete),
        ]
    );
    assert_eq!(list[3].appearance.padding, 80);
    assert_eq!((list[3].duration_ms, list[3].width, list[3].height), (1600, 640, 360));
}

#[test]
fn thumbnails_and_filmstrips_show_the_video_and_are_cached() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let root = bundle(dir.path(), "a", RecordingStatus::Complete, 0);

    // The editor holds a finished bundle's lock: its thumbnail still works.
    let held = BundleLock::acquire(&root).unwrap();
    let url = thumbnail::data_url(&root, &cache).unwrap();
    assert!(url.starts_with("data:image/png;base64,"));
    drop(held);
    let files = cached(&cache, ".png");
    assert_eq!(files.len(), 1);
    let (px, w, h) = decode(&std::fs::read(&files[0]).unwrap());
    assert_eq!((w, h), (480, 270));
    let centre = ((h / 2 * w + w / 2) * 4) as usize;
    assert!(
        is_close(&px[centre..centre + 3], [255, 0, 0]),
        "{:?}",
        &px[centre..centre + 3]
    );

    let strip = thumbnail::filmstrip(&root, &cache).unwrap();
    let files = cached(&cache, "-strip16.png");
    assert_eq!((strip.frames, files.len()), (16, 1));
    let (px, w, h) = decode(&std::fs::read(&files[0]).unwrap());
    assert_eq!((w, h), (16 * 192, 108));
    for tile in 0..16 {
        let i = ((h / 2 * w + tile * 192 + 96) * 4) as usize;
        let expected = if tile < 8 { [255, 0, 0] } else { [0, 0, 255] };
        assert!(is_close(&px[i..i + 3], expected), "tile {tile}: {:?}", &px[i..i + 3]);
    }

    // From the cache: the video is no longer needed.
    std::fs::remove_file(root.join("seg_000/screen.mp4")).unwrap();
    assert_eq!(thumbnail::data_url(&root, &cache).unwrap(), url);
    assert_eq!(thumbnail::filmstrip(&root, &cache).unwrap().url, strip.url);
}

#[test]
fn a_recording_in_progress_has_no_thumbnail_and_cannot_be_opened() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "live", RecordingStatus::Recording, 0);
    let _recording = BundleLock::acquire(&root).unwrap();
    let e = thumbnail::data_url(&root, &dir.path().join("cache")).unwrap_err();
    assert_eq!(e.code, ErrorCode::PermissionDenied.as_str());
    project::load(&root).unwrap_err();
    // Refusing did not touch it.
    assert_eq!(Bundle::open(&root).unwrap().1.status, RecordingStatus::Recording);
}

#[test]
fn opening_repairs_an_interrupted_recording_and_holds_the_bundle() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "crashed", RecordingStatus::Recording, 0);
    let loaded = project::load(&root).unwrap();
    assert!(loaded.recovered);
    assert!(
        loaded.duration > MediaTime::from_nanos(1_000_000_000),
        "{:?}",
        loaded.duration
    );
    assert_eq!(loaded.events.len(), 1);
    assert_eq!(loaded.source, "Test display");
    // It never ended normally: it gets its zooms now, and keeps them.
    assert_eq!(loaded.edit.zooms.len(), 1);
    assert_eq!(Bundle::open(&root).unwrap().1.edit.zooms, loaded.edit.zooms);
    project::load(&root).unwrap_err();
    drop(loaded);

    // Now an ordinary project, in the library too.
    assert!(!project::load(&root).unwrap().recovered);
    assert_eq!(library::list(dir.path()).unwrap()[0].status, ProjectStatus::Recovered);
}

#[test]
fn a_finished_recording_gets_zooms_from_its_clicks_once() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "a", RecordingStatus::Complete, 0);
    zooms::generate(&root, MediaTime::from_nanos(0)).unwrap();
    let mut edit = Bundle::open(&root).unwrap().1.edit;
    assert_eq!(edit.zooms.len(), 1);
    assert!(edit.zooms[0].start < edit.zooms[0].end);

    // Zooms the user deleted do not come back on opening.
    edit.zooms.clear();
    br_desktop::appearance::save_edit(&root, edit).unwrap();
    assert!(project::load(&root).unwrap().edit.zooms.is_empty());
}

#[test]
fn a_bundle_without_its_side_files_still_opens() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "partial", RecordingStatus::Complete, 0);
    std::fs::remove_file(root.join("seg_000/input.bin")).unwrap();
    std::fs::write(root.join("seg_000/geometry.json"), "broken").unwrap();
    let loaded = project::load(&root).unwrap();
    assert!(loaded.events.is_empty() && loaded.geometry.changes.is_empty());
}

#[test]
fn scene_changes_are_saved_once_quiet_and_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "a", RecordingStatus::Complete, 0);
    let other = bundle(dir.path(), "b", RecordingStatus::Complete, 0);
    let edit = |root: &Path, padding| {
        let mut edit = Bundle::open(root).unwrap().1.edit;
        let appearance = Appearance {
            background: SceneBackground::Solid {
                color: "#1F6F6B".into(),
            },
            padding,
            ..Appearance::of(&edit)
        };
        appearance.apply(&mut edit, SIZE).unwrap();
        edit
    };
    let padding = |root: &Path| Appearance::of(&Bundle::open(root).unwrap().1.edit).padding;
    let before = Bundle::open(&root).unwrap().1;

    // A drag: nothing is written until flushed (the quiet time is long).
    let (errors_tx, errors) = channel();
    let saver = Saver::spawn(Duration::from_secs(3600), move |e| errors_tx.send(e).unwrap()).unwrap();
    for p in 100..=200 {
        saver.save(root.clone(), edit(&root, p)).unwrap();
    }
    assert_eq!(padding(&root), 80);
    saver.flush().unwrap();
    assert_eq!(padding(&root), 200);
    let after = Bundle::open(&root).unwrap().1;
    assert_eq!((&after.id, &after.segments), (&before.id, &before.segments));

    // Switching projects writes the first; dropping writes the last.
    saver.save(root.clone(), edit(&root, 10)).unwrap();
    saver.save(other.clone(), edit(&other, 20)).unwrap();
    drop(saver);
    assert_eq!((padding(&root), padding(&other)), (10, 20));
    errors.try_recv().unwrap_err();

    // A folder that went away is reported, and the thread keeps working.
    let (errors_tx, errors) = channel();
    let saver = Saver::spawn(Duration::from_millis(10), move |e| errors_tx.send(e).unwrap()).unwrap();
    saver.save(dir.path().join("gone.brec"), edit(&root, 30)).unwrap();
    errors.recv_timeout(Duration::from_secs(10)).unwrap();
    saver.save(root.clone(), edit(&root, 40)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while padding(&root) != 40 {
        assert!(Instant::now() < deadline, "the change was not saved on its own");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn recordings_are_renamed_in_place() {
    let dir = tempfile::tempdir().unwrap();
    let root = bundle(dir.path(), "first", RecordingStatus::Complete, 0);
    bundle(dir.path(), "taken", RecordingStatus::Complete, 0);
    let id = Bundle::open(&root).unwrap().1.id;

    library::rename(&root, "taken").unwrap_err();
    // Linux tells the case of file names apart.
    #[cfg(not(target_os = "linux"))]
    library::rename(&root, "Taken").unwrap_err();
    library::rename(&root, "a/b").unwrap_err();
    let held = BundleLock::acquire(&root).unwrap();
    library::rename(&root, "busy").unwrap_err();
    library::delete(&root).unwrap_err();
    drop(held);
    assert!(root.exists());

    let renamed = library::rename(&root, "  Demo v2  ").unwrap();
    assert_eq!(library::title_of(&renamed), "Demo v2");
    let recased = library::rename(&renamed, "DEMO v2").unwrap();
    assert_eq!(Bundle::open(&recased).unwrap().1.id, id);
    let titles: Vec<_> = library::list(dir.path())
        .unwrap()
        .into_iter()
        .map(|p| p.title)
        .collect();
    assert!(
        titles.contains(&"DEMO v2".to_owned()) && titles.len() == 2,
        "{titles:?}"
    );
}

#[test]
fn only_recordings_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("documents");
    std::fs::create_dir(&folder).unwrap();
    library::delete(&folder).unwrap_err();
    let fake = dir.path().join("fake.brec");
    std::fs::create_dir(&fake).unwrap();
    library::delete(&fake).unwrap_err();
    assert!(folder.exists() && fake.exists());

    // Only on CI: it leaves an item in the machine's Recycle Bin.
    if std::env::var_os("CI").is_some() {
        let root = bundle(dir.path(), "br-test-deleted", RecordingStatus::Complete, 0);
        library::delete(&root).unwrap();
        assert!(!root.exists());
    }
}
