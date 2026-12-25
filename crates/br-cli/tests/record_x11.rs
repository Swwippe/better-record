//! `br record --out` end to end on an X11 display, with the real binary.
//!
//! The test moves the pointer and presses keys: it only runs when
//! `BR_TEST_X11=1`, on a display made for it
//! (`BR_TEST_X11=1 xvfb-run cargo test -p br-cli`).
#![cfg(target_os = "linux")]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Skips are reported on stderr, as in the other capture tests.
#![allow(clippy::print_stderr)]

use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use br_core::PhysicalRect;
use br_project::input_log::{Buttons, InputKind, InputLog, Modifiers, MouseButton};
use br_project::tracks::GeometryTrack;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{
    AtomEnum, BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ChangeGCAux, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, KEY_PRESS_EVENT, KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT, PropMode,
    Rectangle, WindowClass,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// X key codes of the evdev layout, which Xvfb uses too.
const CTRL: u8 = 37;
const A: u8 = 38;
const F5: u8 = 71;
/// USB HID usage of F5.
const HID_F5: i32 = 0x3E;

struct Screen {
    x: RustConnection,
    root: u32,
    window: u32,
    gc: u32,
}

impl Screen {
    fn open() -> Self {
        let (x, index) = x11rb::connect(None).unwrap();
        let screen = &x.setup().roots[index];
        let (root, black) = (screen.root, screen.black_pixel);
        let window = x.generate_id().unwrap();
        let aux = CreateWindowAux::new()
            .background_pixel(black)
            // Placed where asked, with or without a window manager.
            .override_redirect(1)
            .event_mask(EventMask::EXPOSURE);
        x.create_window(
            0,
            window,
            root,
            100,
            80,
            320,
            240,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &aux,
        )
        .unwrap();
        // Windows without a title are not offered for recording.
        x.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"br-cli test",
        )
        .unwrap();
        x.map_window(window).unwrap();
        let gc = x.generate_id().unwrap();
        x.create_gc(gc, window, &CreateGCAux::new()).unwrap();
        x.sync().unwrap();
        Self { x, root, window, gc }
    }

    /// Paints the window in new colours for `ms` milliseconds.
    fn animate(&self, ms: u32) {
        for i in 0..ms / 10 {
            let colour = i.wrapping_mul(0x0003_1F47) & 0x00FF_FFFF;
            self.x
                .change_gc(self.gc, &ChangeGCAux::new().foreground(colour))
                .unwrap();
            let all = Rectangle {
                x: 0,
                y: 0,
                width: 2000,
                height: 2000,
            };
            self.x.poly_fill_rectangle(self.window, self.gc, &[all]).unwrap();
            self.x.sync().unwrap();
            sleep(Duration::from_millis(10));
        }
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
        self.x.xtest_fake_input(kind, detail, 0, self.root, x, y, 0).unwrap();
        self.x.sync().unwrap();
        self.animate(30);
    }

    fn key(&self, code: u8) {
        self.fake(KEY_PRESS_EVENT, code, 0, 0);
        self.fake(KEY_RELEASE_EVENT, code, 0, 0);
    }
}

#[test]
fn a_window_is_recorded_with_its_input_while_it_moves() {
    if std::env::var_os("BR_TEST_X11").is_none() {
        eprintln!("skipped: set BR_TEST_X11=1 on a display made for tests");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("my recording.brec");
    let screen = Screen::open();
    let child = Command::new(env!("CARGO_BIN_EXE_br"))
        .args(["record", "--window", &format!("{:#x}", screen.window)])
        .args(["--duration", "4", "--json", "--out"])
        .arg(&bundle)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    screen.animate(1200);
    screen.fake(MOTION_NOTIFY_EVENT, 0, 200, 150);
    screen.fake(MOTION_NOTIFY_EVENT, 0, 230, 170);
    screen.fake(BUTTON_PRESS_EVENT, 1, 0, 0);
    screen.fake(BUTTON_RELEASE_EVENT, 1, 0, 0);
    // Typed text must not be recorded; a shortcut must.
    screen.key(A);
    screen.fake(KEY_PRESS_EVENT, CTRL, 0, 0);
    screen.key(F5);
    screen.fake(KEY_RELEASE_EVENT, CTRL, 0, 0);
    let moved = ConfigureWindowAux::new().x(260).y(180).width(400).height(200);
    screen.x.configure_window(screen.window, &moved).unwrap();
    screen.animate(3500);

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["stoppedBy"], "duration");
    assert_eq!(report["encoder"]["packets"], report["mux"]["samples"]);

    let segment = bundle.join("seg_000");
    let video = br_mux::read(&segment.join("screen.mp4")).unwrap();
    assert!(video.sample_count() > 30, "{} pictures", video.sample_count());

    let geometry: GeometryTrack =
        serde_json::from_slice(&std::fs::read(segment.join("geometry.json")).unwrap()).unwrap();
    geometry.validate().unwrap();
    let rects: Vec<PhysicalRect> = geometry.changes.iter().map(|c| c.rect).collect();
    assert_eq!(rects.first(), Some(&PhysicalRect::new(100, 80, 320, 240)));
    assert_eq!(rects.last(), Some(&PhysicalRect::new(260, 180, 400, 200)));

    let events = InputLog::open(&segment.join("input.bin")).unwrap().events;
    let press = events.iter().find(|e| e.kind == InputKind::Press).expect("the click");
    assert_eq!((press.x, press.y, press.data), (230.0, 170.0, MouseButton::Left as i32));
    let release = events
        .iter()
        .find(|e| e.kind == InputKind::Release)
        .expect("the release");
    assert_eq!(release.buttons, Buttons::default());
    let shortcuts: Vec<(i32, Modifiers)> = events
        .iter()
        .filter(|e| e.kind == InputKind::Shortcut)
        .map(|e| (e.data, e.modifiers))
        .collect();
    assert_eq!(shortcuts, [(HID_F5, Modifiers(Modifiers::LEFT_CTRL))]);
}
