//! Windows input recording against real hooks.
//!
//! Tests that inject input with `SendInput` move the pointer and press keys,
//! so they only run with `BR_TEST_INJECT_INPUT=1` (set in CI). They only press
//! keys without a default action (F13–F24), click inside their own window,
//! type a letter only when their own window has focus, and put the pointer
//! back where it was.

#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Win32 test scaffolding (window, SendInput): thin unsafe wrappers whose contract is the
// Win32 call itself; raw handles are used as ids.
#![allow(
    clippy::undocumented_unsafe_blocks,
    clippy::multiple_unsafe_ops_per_block,
    clippy::cast_sign_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap
)]

use std::path::Path;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use br_core::{MonotonicClock, PhysicalRect, WindowId};
use br_input::win::{CaretFinder, InputRecorder};
use br_input::{GeometrySource, HIDDEN_CURSOR, InputOptions, InputPaths};
use br_platform::SystemClock;
use br_project::input_log::{InputKind, InputLog, Modifiers, MouseButton};
use br_project::tracks::{CursorIndex, CursorKind, GeometryTrack};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK,
    MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, SetFocus, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_PASSWORD, GWLP_USERDATA, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW, GetWindowThreadProcessId, HCURSOR, IDC_HAND,
    IDC_IBEAM, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOZORDER,
    SetCursor, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WINDOW_STYLE, WM_CLOSE, WM_DESTROY, WM_SETCURSOR,
    WNDCLASSEXW, WS_CHILD, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

fn inject_enabled() -> bool {
    std::env::var_os("BR_TEST_INJECT_INPUT").is_some()
}

/// There is one pointer and one keyboard: tests that inject input (or that
/// must not see injected input) run one at a time, whatever the test runner's
/// thread count.
fn exclusive_input() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A topmost window showing the hand (or, with `text_cursor`, the I-beam)
/// cursor over its client area.
struct TestWindow {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self::with_cursor(x, y, w, h, false)
    }

    fn with_cursor(x: i32, y: i32, w: i32, h: i32, text_cursor: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || unsafe {
            let _ = br_platform::ensure_dpi_awareness();
            let instance = GetModuleHandleW(None).unwrap();
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: w!("BrInputTestWindow"),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                w!("BrInputTestWindow"),
                w!("br-input test"),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, isize::from(text_cursor));
            tx.send(hwnd.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
        Self {
            hwnd: rx.recv().unwrap(),
            thread: Some(thread),
        }
    }

    fn handle(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn id(&self) -> WindowId {
        WindowId::from_raw(self.hwnd as u64)
    }

    fn bounds(&self) -> PhysicalRect {
        br_platform::win32::window_geometry(self.id()).unwrap().0
    }

    fn move_to(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { SetWindowPos(self.handle(), None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = PostMessageW(Some(self.handle()), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            // HTCLIENT is 1 in the low word of lParam.
            WM_SETCURSOR if (lparam.0 & 0xFFFF) == 1 => {
                let id = if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 1 {
                    IDC_IBEAM
                } else {
                    IDC_HAND
                };
                let cursor: HCURSOR = LoadCursorW(None, id).unwrap();
                SetCursor(Some(cursor));
                LRESULT(1)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn send(inputs: &[INPUT]) {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    assert_eq!(
        sent as usize,
        inputs.len(),
        "SendInput was blocked (UIPI or no interactive desktop)"
    );
    thread::sleep(Duration::from_millis(30));
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// A text field filling `parent`, with the focus. Made and pumped by the
/// calling thread, whose input is attached to the window's.
struct TextField {
    hwnd: HWND,
}

impl TextField {
    fn new(parent: &TestWindow, password: bool) -> Self {
        let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(if password { ES_PASSWORD as u32 } else { 0 });
        unsafe {
            let thread = GetWindowThreadProcessId(parent.handle(), None);
            AttachThreadInput(GetCurrentThreadId(), thread, true).unwrap();
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                None,
                style,
                20,
                30,
                400,
                40,
                Some(parent.handle()),
                None,
                None,
                None,
            )
            .unwrap();
            SetFocus(Some(hwnd)).unwrap();
            Self { hwnd }
        }
    }

    fn pump(duration: Duration) {
        let end = std::time::Instant::now() + duration;
        while std::time::Instant::now() < end {
            let mut msg = MSG::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for TextField {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Absolute move to a physical desktop point.
fn move_pointer(x: i32, y: i32) {
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let nx = ((x - vx) * 65_535 + (vw - 1) / 2) / (vw - 1);
    let ny = ((y - vy) * 65_535 + (vh - 1) / 2) / (vh - 1);
    send(&[mouse(
        nx,
        ny,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )]);
}

fn key(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn press(keys: &[u16]) {
    let mut inputs: Vec<INPUT> = keys.iter().map(|&k| key(k, false)).collect();
    inputs.extend(keys.iter().rev().map(|&k| key(k, true)));
    send(&inputs);
}

fn pointer() -> POINT {
    let mut p = POINT::default();
    unsafe { GetCursorPos(&mut p) }.unwrap();
    p
}

fn options(dir: &Path, geometry: Option<GeometrySource>) -> (InputOptions, InputPaths) {
    let paths = InputPaths::for_segment(dir, "seg_000");
    std::fs::create_dir_all(dir.join("seg_000")).unwrap();
    let options = InputOptions {
        origin: SystemClock.now(),
        paths: paths.clone(),
        geometry,
        flush_interval: Duration::from_millis(250),
        synthetic_shortcuts: true,
        ink: None,
        own_shortcut: None,
    };
    (options, paths)
}

const VK_LCONTROL: u16 = 0xA2;
const VK_LSHIFT: u16 = 0xA0;
const VK_A: u16 = 0x41;
const VK_F13: u16 = 0x7C;
const VK_F14: u16 = 0x7D;

#[test]
fn starts_and_stops_cleanly_without_input() {
    let _input = exclusive_input();
    let tmp = tempfile::tempdir().unwrap();
    let primary = br_platform::list_displays()
        .unwrap()
        .into_iter()
        .find(|d| d.is_primary)
        .unwrap();
    let (opts, paths) = options(tmp.path(), Some(GeometrySource::Display(primary.id.clone())));
    let recorder = InputRecorder::start(opts).unwrap();
    thread::sleep(Duration::from_millis(300));
    let stats = recorder.stop().unwrap();
    eprintln!("{stats:?}");

    let log = InputLog::open(&paths.events).unwrap();
    assert_eq!(log.truncated_bytes, 0);
    let geometry: GeometryTrack = serde_json::from_slice(&std::fs::read(&paths.geometry).unwrap()).unwrap();
    geometry.validate().unwrap();
    assert_eq!(geometry.changes[0].rect, primary.bounds);
    assert_eq!(geometry.changes[0].scale, primary.scale);
    assert_eq!(stats.ring_overflows, 0);
}

#[test]
fn records_pointer_clicks_shortcuts_and_never_text() {
    let _input = exclusive_input();
    if !inject_enabled() {
        eprintln!("skipped: set BR_TEST_INJECT_INPUT=1 to inject real input");
        return;
    }
    let original = pointer();
    let window = TestWindow::open(300, 260, 480, 360);
    thread::sleep(Duration::from_millis(200));
    let tmp = tempfile::tempdir().unwrap();
    let (opts, paths) = options(tmp.path(), Some(GeometrySource::Window(window.id())));
    let recorder = InputRecorder::start(opts).unwrap();

    let b = window.bounds();
    let (cx, cy) = (b.x + b.width as i32 / 2, b.y + b.height as i32 / 2);
    for step in 0..5 {
        move_pointer(cx - 100 + step * 25, cy);
    }
    send(&[mouse(0, 0, 0, MOUSEEVENTF_LEFTDOWN), mouse(0, 0, 0, MOUSEEVENTF_LEFTUP)]);
    send(&[mouse(0, 0, 120, MOUSEEVENTF_WHEEL)]);
    press(&[VK_LCONTROL, VK_F13]); // shortcut with a modifier
    press(&[VK_F14]); // special key on its own
    let typed_letter = unsafe { GetForegroundWindow() } == window.handle();
    if typed_letter {
        press(&[VK_A]); // plain typing: must not be recorded
        press(&[VK_LSHIFT, VK_A]);
    } else {
        eprintln!("note: test window not in the foreground, letter check skipped");
    }

    // Point 5: flushed within ~250 ms, readable while recording continues.
    thread::sleep(Duration::from_millis(400));
    let live = InputLog::open(&paths.events).unwrap();
    assert!(
        live.events.iter().any(|e| e.kind == InputKind::Press),
        "nothing flushed after 400 ms"
    );

    // Geometry: moving and resizing the captured window is tracked.
    window.move_to(360, 300, 560, 400);
    thread::sleep(Duration::from_millis(200));
    let moved = window.bounds();

    let stats = recorder.stop().unwrap();
    move_pointer(original.x, original.y);
    eprintln!("{stats:?}");

    let log = InputLog::open(&paths.events).unwrap();
    let ev = &log.events;
    assert!(ev.windows(2).all(|w| w[0].time <= w[1].time));
    let press_ev = ev.iter().find(|e| e.kind == InputKind::Press).expect("no click");
    assert_eq!(press_ev.data, MouseButton::Left as i32);
    assert_eq!(
        (press_ev.x as i32, press_ev.y as i32),
        (cx, cy),
        "click not at the physical pointer position"
    );
    assert!(ev.iter().any(|e| e.kind == InputKind::Release && e.buttons.0 == 0));
    assert!(ev.iter().any(|e| e.kind == InputKind::Wheel && e.data == 120));

    let shortcuts: Vec<_> = ev.iter().filter(|e| e.kind == InputKind::Shortcut).collect();
    assert_eq!(shortcuts.len(), 2, "{shortcuts:#?}");
    assert_eq!(shortcuts[0].data, 0x68); // F13
    assert_ne!(shortcuts[0].modifiers.0 & Modifiers::LEFT_CTRL, 0);
    assert_eq!(shortcuts[1].data, 0x69); // F14
    assert!(
        !ev.iter().any(|e| e.kind == InputKind::Shortcut && e.data == 0x04),
        "typed letter recorded"
    );

    // The hand cursor over the window was captured once.
    let index: CursorIndex = serde_json::from_slice(&std::fs::read(&paths.cursor_index).unwrap()).unwrap();
    index.validate().unwrap();
    let hand = index
        .cursors
        .iter()
        .find(|c| c.kind == CursorKind::Pointer)
        .expect("hand cursor not identified");
    let png = tmp.path().join(hand.image.as_ref().unwrap().as_str());
    assert!(png.is_file());
    assert!(
        ev.iter()
            .any(|e| e.kind == InputKind::CursorShape && e.cursor_id == hand.id)
    );
    assert!(
        ev.iter()
            .all(|e| e.cursor_id == HIDDEN_CURSOR || index.cursors.iter().any(|c| c.id == e.cursor_id))
    );

    let geometry: GeometryTrack = serde_json::from_slice(&std::fs::read(&paths.geometry).unwrap()).unwrap();
    geometry.validate().unwrap();
    assert_eq!(geometry.changes.first().unwrap().rect, b);
    assert_eq!(geometry.changes.last().unwrap().rect, moved);
}

#[test]
fn typing_records_where_the_text_goes_and_nothing_else() {
    let _input = exclusive_input();
    if !inject_enabled() {
        eprintln!("skipped: set BR_TEST_INJECT_INPUT=1 to inject real input");
        return;
    }
    for password in [false, true] {
        let window = TestWindow::open(320, 280, 480, 200);
        TextField::pump(Duration::from_millis(200));
        let field = TextField::new(&window, password);
        let tmp = tempfile::tempdir().unwrap();
        let (opts, paths) = options(tmp.path(), Some(GeometrySource::Window(window.id())));
        let recorder = InputRecorder::start(opts).unwrap();
        for _ in 0..6 {
            if unsafe { GetForegroundWindow() } != window.handle() {
                eprintln!("skipped: the test window is not in the foreground");
                return;
            }
            press(&[VK_A]);
            TextField::pump(Duration::from_millis(150));
        }
        TextField::pump(Duration::from_millis(300));
        let stats = recorder.stop().unwrap();
        let elsewhere = TestWindow::open(900, 280, 300, 200);
        let mut finder = CaretFinder::new();
        let other = finder.find(Some(&GeometrySource::Window(elsewhere.id())));
        drop(elsewhere);
        drop(field);

        let log = InputLog::open(&paths.events).unwrap();
        let carets: Vec<_> = log.events.iter().filter(|e| e.kind == InputKind::Caret).collect();
        eprintln!("password {password}: {stats:?}, {carets:?}");
        assert!(!log.events.iter().any(|e| e.kind == InputKind::Shortcut));
        assert!(carets.iter().all(|e| e.data == 0 && e.modifiers.0 == 0));
        if password {
            assert!(carets.is_empty());
            continue;
        }
        assert!(carets.len() >= 3, "{carets:?}");
        assert!(carets.windows(2).all(|c| c[0].x < c[1].x && c[0].y == c[1].y));
        let b = window.bounds();
        assert!(carets.iter().all(|c| {
            let (x, y) = (c.x as i32 - b.x, c.y as i32 - b.y);
            (0..b.width as i32).contains(&x) && (0..b.height as i32).contains(&y)
        }));
        // The empty window has no text field of its own.
        assert_eq!(other, None);
    }
}

/// Where the caret of the application in use is, for a few seconds: run by
/// hand to try an application (`--ignored --nocapture caret_probe`).
#[test]
#[ignore = "manual"]
fn caret_probe() {
    let mut finder = CaretFinder::new();
    for _ in 0..20 {
        let t = std::time::Instant::now();
        let found = finder.find(None);
        eprintln!("{found:?} in {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
        thread::sleep(Duration::from_millis(250));
    }
}

#[test]
fn cursor_shapes_are_written_once() {
    let _input = exclusive_input();
    if !inject_enabled() {
        eprintln!("skipped: set BR_TEST_INJECT_INPUT=1 to inject real input");
        return;
    }
    let original = pointer();
    // Two windows we control: hand on the left, I-beam on the right.
    let hand_window = TestWindow::with_cursor(300, 280, 360, 280, false);
    let text_window = TestWindow::with_cursor(700, 280, 360, 280, true);
    thread::sleep(Duration::from_millis(200));
    let tmp = tempfile::tempdir().unwrap();
    let (opts, paths) = options(tmp.path(), None);
    let recorder = InputRecorder::start(opts).unwrap();

    let centre = |w: &TestWindow| {
        let b = w.bounds();
        (b.x + b.width as i32 / 2, b.y + b.height as i32 / 2)
    };
    let (a, b) = (centre(&hand_window), centre(&text_window));
    for _ in 0..6 {
        move_pointer(a.0, a.1);
        thread::sleep(Duration::from_millis(50));
        move_pointer(b.0, b.1);
        thread::sleep(Duration::from_millis(50));
    }
    let stats = recorder.stop().unwrap();
    move_pointer(original.x, original.y);
    eprintln!("{stats:?}");

    let index: CursorIndex = serde_json::from_slice(&std::fs::read(&paths.cursor_index).unwrap()).unwrap();
    index.validate().unwrap();
    let pngs = std::fs::read_dir(&paths.cursor_dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .is_ok_and(|e| e.path().extension().is_some_and(|x| x == "png"))
        })
        .count();
    let kinds: Vec<CursorKind> = index.cursors.iter().map(|c| c.kind).collect();
    // Twelve alternations between two shapes: each captured exactly once
    // (plus possibly the shape under the pointer when recording started).
    assert!(
        kinds.contains(&CursorKind::Pointer) && kinds.contains(&CursorKind::Text),
        "{kinds:?}"
    );
    // Each shape at most once. Other shapes may legitimately appear (Windows
    // shows the busy cursor briefly while the test windows are created).
    let mut distinct = kinds.clone();
    distinct.sort_by_key(|k| *k as u8);
    distinct.dedup();
    assert_eq!(distinct.len(), kinds.len(), "a shape was captured twice: {kinds:?}");
    assert_eq!(pngs, index.cursors.len());
    let changes = InputLog::open(&paths.events)
        .unwrap()
        .events
        .iter()
        .filter(|e| e.kind == InputKind::CursorShape)
        .count();
    assert!(
        changes >= 11,
        "only {changes} shape changes recorded for 12 alternations"
    );

    let hand = index.cursors.iter().find(|c| c.kind == CursorKind::Pointer).unwrap();
    let file = std::fs::File::open(tmp.path().join(hand.image.as_ref().unwrap().as_str())).unwrap();
    let reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().unwrap();
    let (w, h) = (reader.info().width, reader.info().height);
    assert!(
        w >= 16 && h >= 16 && hand.hotspot[0] < w && hand.hotspot[1] < h,
        "{w}x{h}, hotspot {:?}",
        hand.hotspot
    );
}
