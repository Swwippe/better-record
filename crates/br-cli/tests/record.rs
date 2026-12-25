//! `br record --out` and `br recover` end to end, with the real binary: a
//! complete recording, a recording killed like `kill -9` (TerminateProcess),
//! and the bundle lock between processes.
#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// Skips are reported on stderr, as in the other capture tests.
#![allow(clippy::print_stderr)]
// The test window is plain Win32 boilerplate: one documented unsafe block per
// function rather than one per call.
#![allow(clippy::multiple_unsafe_ops_per_block)]

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use br_capture::wgc::WgcCapture;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SetTimer, SetWindowLongPtrW, TranslateMessage, WM_CLOSE,
    WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

/// A window that repaints a new colour every 10 ms, so that the recording
/// gets frames (and keyframes) whatever the rest of the desktop does.
struct TestWindow {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open() -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || {
            // SAFETY: plain Win32 window creation and message loop on this thread.
            unsafe {
                let instance = GetModuleHandleW(None).unwrap();
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: instance.into(),
                    lpszClassName: w!("BrCliTestWindow"),
                    ..Default::default()
                };
                RegisterClassExW(&class); // fails harmlessly when already registered
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST,
                    w!("BrCliTestWindow"),
                    w!("br-cli test"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    100,
                    100,
                    640,
                    360,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                SetTimer(Some(hwnd), 1, 10, None);
                tx.send(hwnd.0 as isize).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        });
        let hwnd = rx.recv().unwrap();
        Self {
            hwnd,
            thread: Some(thread),
        }
    }

    /// As `br record --window` takes it.
    fn arg(&self) -> String {
        format!("{:#x}", self.hwnd)
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: WM_CLOSE makes the owner thread destroy the window and leave its loop.
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: standard window procedure for the test window.
    unsafe {
        match msg {
            WM_TIMER => {
                let n = GetWindowLongPtrW(hwnd, GWLP_USERDATA).wrapping_add(1);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, n);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_PAINT => {
                let n = GetWindowLongPtrW(hwnd, GWLP_USERDATA).to_le_bytes()[0];
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let brush = CreateSolidBrush(COLORREF(u32::from(n).wrapping_mul(7919) & 0x00FF_FFFF));
                let rect: RECT = ps.rcPaint;
                FillRect(dc, &rect, brush);
                let _ = DeleteObject(brush.into());
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn br(args: &[&str], bundle: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_br"))
        .args(args)
        .arg(bundle)
        .output()
        .unwrap()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json(o: &Output) -> serde_json::Value {
    assert!(o.status.success(), "stderr: {}", stderr(o));
    serde_json::from_slice(&o.stdout).unwrap()
}

fn status(bundle: &Path) -> String {
    let project: serde_json::Value =
        serde_json::from_slice(&std::fs::read(bundle.join("project.json")).unwrap()).unwrap();
    project["status"].as_str().unwrap().to_owned()
}

fn video_samples(bundle: &Path) -> usize {
    br_mux::recover(&bundle.join("seg_000/screen.mp4")).map_or(0, |r| r.info.sample_count())
}

fn supported() -> bool {
    let ok = WgcCapture::is_supported();
    if !ok {
        eprintln!("skipped: Windows Graphics Capture is not supported here");
    }
    ok
}

#[test]
fn a_recording_completes_and_reports_what_it_dropped() {
    if !supported() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    // A space in the path, as in a user's Documents folder.
    let bundle = tmp.path().join("my recording.brec");
    let report = json(&br(&["record", "--duration", "2", "--json", "--out"], &bundle));

    assert_eq!(report["stoppedBy"], "duration");
    assert!(report["capture"]["delivered"].as_u64().unwrap() > 0, "{report:#}");
    assert_eq!(report["encoder"]["packets"], report["mux"]["samples"]);
    for (section, field) in [
        ("capture", "droppedBackpressure"),
        ("encoder", "droppedNoSlot"),
        ("input", "ringOverflows"),
        ("input", "lateEvents"),
        ("input", "polledMoves"),
    ] {
        assert!(report[section][field].is_u64(), "missing {section}.{field}: {report:#}");
    }
    let duration = report["duration"].as_i64().unwrap();
    assert!(duration >= 2_000_000_000, "{duration}");

    assert_eq!(status(&bundle), "complete");
    assert!(!bundle.join(".lock").exists() && !bundle.join(".lock-owner").exists());
    let video = br_mux::read(&bundle.join("seg_000/screen.mp4")).unwrap();
    assert!(video.sample_count() > 0);
    assert!(bundle.join("seg_000/input.bin").is_file());

    // A complete bundle needs no recovery, and is never overwritten.
    assert_eq!(json(&br(&["recover", "--json"], &bundle))["changed"], false);
    let again = br(&["record", "--duration", "1", "--out"], &bundle);
    assert!(!again.status.success());
    assert_eq!(status(&bundle), "complete");
}

#[test]
fn a_killed_recording_is_locked_while_alive_and_recovered_after() {
    if !supported() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("killed.brec");
    let window = TestWindow::open();
    let mut child = Command::new(env!("CARGO_BIN_EXE_br"))
        .args(["record", "--window", &window.arg(), "--out"])
        .arg(&bundle)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    // Keyframes come at least every second: wait for two complete fragments.
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut fragments_seen = 0;
    while fragments_seen < 2 {
        if let Some(exit) = child.try_wait().unwrap() {
            panic!("the recording ended on its own: {exit}");
        }
        assert!(Instant::now() < deadline, "no video reached the disk");
        std::thread::sleep(Duration::from_millis(100));
        fragments_seen = br_mux::recover(&bundle.join("seg_000/screen.mp4")).map_or(0, |r| r.info.fragments.len());
    }

    // Held by a live process: refused, and the owner is named.
    let refused = br(&["recover"], &bundle);
    assert!(!refused.status.success());
    let message = stderr(&refused);
    assert!(
        message.contains("in use") && message.contains(&child.id().to_string()),
        "{message}"
    );
    assert_eq!(status(&bundle), "recording");

    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(status(&bundle), "recording");
    assert!(bundle.join(".lock").exists(), "a killed owner leaves its lock file");

    let report = json(&br(&["recover", "--json"], &bundle));
    assert_eq!(report["changed"], true);
    assert_eq!(report["previousStatus"], "recording");
    assert!(!report["orphanedLock"].is_null(), "{report:#}");
    let segment = &report["segments"][0];
    assert_eq!(segment["removed"], false);
    assert!(segment["videoSamples"].as_u64().unwrap() > 0);
    assert_eq!(status(&bundle), "recovered");
    assert!(!bundle.join(".lock").exists());
    // Fully readable now, with what the report says.
    let video = br_mux::read(&bundle.join("seg_000/screen.mp4")).unwrap();
    assert_eq!(video.sample_count() as u64, segment["videoSamples"].as_u64().unwrap());
    assert_eq!(video.trailing_bytes, 0);
    assert_eq!(video_samples(&bundle), video.sample_count());

    // Idempotent.
    let again = json(&br(&["recover", "--json"], &bundle));
    assert_eq!(again["changed"], false);
    assert_eq!(again["previousStatus"], "recovered");
    assert!(again["orphanedLock"].is_null());
}

#[test]
fn a_recording_that_cannot_start_leaves_no_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let bundle = tmp.path().join("never.brec");
    let out = br(&["record", "--window", "0x1", "--duration", "1", "--out"], &bundle);
    assert!(!out.status.success());
    assert!(stderr(&out).contains("[source_not_found]"), "{}", stderr(&out));
    assert!(!bundle.exists());
}
