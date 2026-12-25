//! `br record --out` end to end on macOS, with the real binary.
//!
//! It records the screen and moves the pointer: it only runs when
//! `BR_TEST_MACOS=1`, on a computer made for tests, where the terminal is
//! allowed to record the screen.
#![cfg(target_os = "macos")]
// Skips and measurements are reported on stderr, as in the other capture tests.
#![allow(clippy::print_stderr)]

use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use br_project::input_log::{InputKind, InputLog};
use br_project::tracks::GeometryTrack;
use objc2_core_foundation::CGPoint;
use objc2_core_graphics::{CGError, CGWarpMouseCursorPosition};

#[test]
fn a_display_is_recorded_with_its_pointer_and_sound() {
    if std::env::var_os("BR_TEST_MACOS").is_none() {
        eprintln!("skipped: set BR_TEST_MACOS=1 on a computer made for tests");
        return;
    }
    let displays = br_platform::list_displays().unwrap();
    eprintln!("{displays:#?}");
    eprintln!("{} windows", br_platform::list_windows().unwrap().len());
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("my recording.brec");
    let start = Instant::now();
    let child = Command::new(env!("CARGO_BIN_EXE_br"))
        .args(["record", "--duration", "4", "--system-audio", "--json", "--out"])
        .arg(&bundle)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Until it is over: opening the capture takes an unknown time.
    let pointer = std::thread::spawn(move || {
        while start.elapsed() < Duration::from_secs(12) {
            for (x, y) in [(100.0, 120.0), (300.0, 220.0), (500.0, 320.0)] {
                assert_eq!(CGWarpMouseCursorPosition(CGPoint::new(x, y)), CGError::Success);
                sleep(Duration::from_millis(100));
            }
        }
    });
    let output = child.wait_with_output().unwrap();
    pointer.join().unwrap();
    let log = String::from_utf8_lossy(&output.stderr);
    eprintln!("{log}");
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    eprintln!("{report:#}");
    assert_eq!(report["stoppedBy"], "duration");
    assert_eq!(report["encoder"]["packets"], report["mux"]["samples"]);

    let segment = bundle.join("seg_000");
    let video = br_mux::read(&segment.join("screen.mp4")).unwrap();
    assert!(video.sample_count() > 0);
    let sound = std::fs::metadata(segment.join("system.wav")).unwrap().len();
    // Four seconds in stereo, 16 bits.
    assert!((700_000..900_000).contains(&sound), "{sound}");

    let geometry: GeometryTrack =
        serde_json::from_slice(&std::fs::read(segment.join("geometry.json")).unwrap()).unwrap();
    geometry.validate().unwrap();
    let main = displays.iter().find(|d| d.is_primary).unwrap();
    assert_eq!(geometry.changes[0].rect, main.bounds);

    let events = InputLog::open(&segment.join("input.bin")).unwrap().events;
    let at = |x: f64, y: f64| {
        let scale = main.scale.get();
        events.iter().any(|e| {
            e.kind == InputKind::Move
                && (f64::from(e.x) - x * scale).abs() <= 1.0
                && (f64::from(e.y) - y * scale).abs() <= 1.0
        })
    };
    assert!(events.iter().any(|e| e.kind == InputKind::CursorShape));
    eprintln!(
        "{}",
        std::fs::read_to_string(segment.join("cursors/index.json")).unwrap()
    );
    assert!(at(100.0, 120.0) && at(300.0, 220.0) && at(500.0, 320.0), "{events:?}");
}

#[test]
fn a_window_is_recorded_until_it_closes() {
    if std::env::var_os("BR_TEST_MACOS").is_none() {
        eprintln!("skipped: set BR_TEST_MACOS=1 on a computer made for tests");
        return;
    }
    assert!(
        Command::new("open")
            .args(["-a", "Calculator"])
            .status()
            .unwrap()
            .success()
    );
    let start = Instant::now();
    let mut last = None;
    let window = loop {
        let list = br_platform::list_windows().unwrap();
        // It changes size while it opens.
        let found = list.into_iter().find(|w| w.executable.as_deref() == Some("Calculator"));
        if let Some(w) = found
            && last.replace(w.bounds) == Some(w.bounds)
        {
            break w;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "the window did not open");
        sleep(Duration::from_secs(1));
    };
    eprintln!("{window:#?}");
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("window.brec");
    let child = Command::new(env!("CARGO_BIN_EXE_br"))
        .args(["record", "--window", &format!("{:#x}", window.id.as_raw())])
        .args(["--duration", "15", "--json", "--out"])
        .arg(&bundle)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    sleep(Duration::from_secs(5));
    assert!(Command::new("killall").arg("Calculator").status().unwrap().success());
    let output = child.wait_with_output().unwrap();
    eprintln!("{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["endReason"], "source_lost", "{report:#}");
    let size = window.bounds.unwrap();
    assert_eq!(report["info"]["capture"]["initialSize"]["width"], size.width);
    let video = br_mux::read(&bundle.join("seg_000/screen.mp4")).unwrap();
    assert!(video.sample_count() > 0);
}

#[test]
fn displays_and_windows_have_a_picture() {
    if std::env::var_os("BR_TEST_MACOS").is_none() {
        eprintln!("skipped: set BR_TEST_MACOS=1 on a computer made for tests");
        return;
    }
    let varied = |p: &br_platform::Preview| p.rgba.chunks(4).any(|px| px[..3] != p.rgba[..3]);
    let main = br_platform::list_displays().unwrap().remove(0);
    let picture = br_platform::display_preview(&main.id, 640).unwrap();
    eprintln!("{picture:?}");
    assert_eq!(picture.width, 640);
    assert_eq!(picture.rgba.len(), (picture.width * picture.height * 4) as usize);
    assert!(varied(&picture), "one plain colour");

    let mut opened = Command::new("open")
        .args(["-a", "TextEdit", "/etc/hosts"])
        .spawn()
        .unwrap();
    opened.wait().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let window = loop {
        let windows = br_platform::list_windows().unwrap();
        if let Some(w) = windows
            .into_iter()
            .find(|w| w.executable.as_deref() == Some("TextEdit"))
        {
            break w;
        }
        assert!(Instant::now() < deadline, "TextEdit did not open");
        sleep(Duration::from_millis(300));
    };
    eprintln!("{window:?}");
    let picture = br_platform::window_preview(window.id, 480).unwrap();
    eprintln!("{picture:?}");
    assert!(varied(&picture), "one plain colour");
}
