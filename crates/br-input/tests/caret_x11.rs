//! Where text is typed in a GTK application, on an X11 display.
//!
//! The test types: it only runs when `BR_TEST_CARET=1`, on a display and a
//! session made for it (`BR_TEST_CARET=1 dbus-run-session -- xvfb-run cargo
//! test -p br-input`), with GTK 3 for Python.
#![cfg(target_os = "linux")]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

use br_core::MonotonicClock;
use br_input::{InputOptions, InputPaths, InputRecorder};
use br_project::input_log::{InputKind, InputLog};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{KEY_PRESS_EVENT, KEY_RELEASE_EVENT};
use x11rb::protocol::xtest::ConnectionExt as _;

/// A field at a known place, that says when it is there. `argv[1]`: whether
/// it is one for a password.
const FIELD: &str = r#"
import sys, gi
gi.require_version("Gtk", "3.0")
from gi.repository import GLib, Gtk
window = Gtk.Window(type=Gtk.WindowType.POPUP)
field = Gtk.Entry(visibility=sys.argv[1] == "text")
field.set_size_request(400, 40)
window.add(field)
window.move(200, 150)
window.show_all()
field.grab_focus()
window.present()
GLib.timeout_add(500, lambda: print("ready", flush=True))
Gtk.main()
"#;
/// X key code of `a` in the evdev layout, which Xvfb uses too.
const A: u8 = 38;

struct Field(Child);

impl Drop for Field {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The places of the caret, and how many letters were typed.
fn carets_in(kind: &str) -> Vec<(f32, f32)> {
    let mut child = Command::new("python3")
        .args(["-c", FIELD, kind])
        // Its accessibility is off in some environments of test.
        .env_remove("NO_AT_BRIDGE")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let field = Field(child);
    assert_eq!(line.trim(), "ready");
    let (x, index) = x11rb::connect(None).unwrap();
    let root = x.setup().roots[index].root;
    // Without a window manager, keys go to what is under the pointer.
    x.xtest_fake_input(6, 0, 0, root, 300, 170, 0).unwrap();
    x.flush().unwrap();
    sleep(Duration::from_millis(500));

    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("seg_000/cursors")).unwrap();
    let paths = InputPaths::for_segment(tmp.path(), "seg_000");
    let events = paths.events.clone();
    let recorder = InputRecorder::start(InputOptions {
        origin: br_platform::SystemClock.now(),
        paths,
        geometry: None,
        flush_interval: Duration::from_millis(100),
        synthetic_shortcuts: false,
        ink: None,
        own_shortcut: None,
    })
    .unwrap();
    sleep(Duration::from_millis(300));
    for _ in 0..8 {
        for event in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            x.xtest_fake_input(event, A, 0, root, 0, 0, 0).unwrap();
        }
        x.flush().unwrap();
        sleep(Duration::from_millis(150));
    }
    sleep(Duration::from_millis(300));
    let stats = recorder.stop().unwrap();
    eprintln!("{kind}: {stats:?}");
    drop(field);
    let log = InputLog::open(&events).unwrap();
    log.events
        .iter()
        .filter(|e| e.kind == InputKind::Caret)
        .map(|e| (e.x, e.y))
        .collect()
}

#[test]
fn the_caret_is_followed_except_in_passwords() {
    if std::env::var_os("BR_TEST_CARET").is_none() {
        eprintln!("skipped: BR_TEST_CARET is not set");
        return;
    }
    let carets = carets_in("text");
    eprintln!("{carets:?}");
    assert!(carets.len() >= 4, "{carets:?}");
    for &(x, y) in &carets {
        assert!((200.0..600.0).contains(&x) && (150.0..200.0).contains(&y), "{x}, {y}");
    }
    assert!(carets.is_sorted_by(|a, b| a.0 < b.0), "{carets:?}");
    assert_eq!(carets_in("password"), []);
}
