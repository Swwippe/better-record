//! Windows Graphics Capture against a real window owned by the test: frames,
//! timestamps, resize, minimize, close, and missing targets.

#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
// The test window is plain Win32 boilerplate: one documented unsafe block per
// function rather than one per call, and handle values reinterpreted as ids.
#![allow(clippy::multiple_unsafe_ops_per_block, clippy::cast_sign_loss)]
// Tests report what they observed on this machine.
#![allow(clippy::print_stderr)]

use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use br_capture::wgc::{AdapterSelection, D3D11Device, Frame, WgcCapture};
use br_capture::{
    BorderState, CadenceAnalyzer, CaptureError, CaptureOptions, CaptureTarget, EndReason, frame_interval,
};
use br_core::{DisplayId, ErrorCode, PhysicalSize, WindowId};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, MSG,
    PostMessageW, PostQuitMessage, RegisterClassExW, SW_MINIMIZE, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER,
    WNDCLASSEXW, WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

/// A top-level window that repaints a new colour every timer tick, so that
/// capture always has fresh content.
struct TestWindow {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open(width: i32, height: i32) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || {
            // SAFETY: plain Win32 window creation and message loop on this thread.
            unsafe {
                let instance = GetModuleHandleW(None).unwrap();
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: instance.into(),
                    lpszClassName: w!("BrCaptureTestWindow"),
                    ..Default::default()
                };
                RegisterClassExW(&class); // fails harmlessly when already registered
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST,
                    w!("BrCaptureTestWindow"),
                    w!("br-capture test"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    120,
                    120,
                    width,
                    height,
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

    fn handle(&self) -> HWND {
        HWND(self.hwnd as *mut _)
    }

    fn id(&self) -> WindowId {
        WindowId::from_raw(self.hwnd as u64)
    }

    fn resize(&self, width: i32, height: i32) {
        // SAFETY: cross-thread SetWindowPos is synchronous with the owner thread's message loop.
        unsafe {
            SetWindowPos(
                self.handle(),
                None,
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        }
        .unwrap();
    }

    fn show(&self, cmd: windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD) {
        // SAFETY: any HWND is accepted.
        let _ = unsafe { ShowWindow(self.handle(), cmd) };
    }

    fn close(&mut self) {
        // SAFETY: WM_CLOSE makes the owner thread destroy the window and leave its loop.
        unsafe { PostMessageW(Some(self.handle()), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
        if let Some(t) = self.thread.take() {
            t.join().unwrap();
        }
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.close();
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
                let n = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let brush = CreateSolidBrush(COLORREF((n * 7919) & 0x00FF_FFFF));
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

/// `None` (and a note on stderr) when this machine cannot capture at all.
fn device() -> Option<std::sync::Arc<D3D11Device>> {
    br_platform::ensure_dpi_awareness().unwrap();
    if !WgcCapture::is_supported() {
        eprintln!("skipped: Windows Graphics Capture is not supported here");
        return None;
    }
    Some(D3D11Device::create(&AdapterSelection::Default).unwrap())
}

fn options(target: CaptureTarget) -> CaptureOptions {
    let refresh = br_platform::list_displays()
        .ok()
        .and_then(|d| d.into_iter().find(|d| d.is_primary)?.refresh_hz);
    CaptureOptions {
        target,
        frame_interval: frame_interval(refresh, Some(60)),
    }
}

/// Receives frames for `duration` (or until the source is lost), passing each to `f`.
fn drain(capture: &WgcCapture, duration: Duration, mut f: impl FnMut(&Frame)) -> usize {
    let deadline = Instant::now() + duration;
    let mut n = 0;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return n;
        }
        match capture.frames().recv_timeout(left) {
            Ok(frame) => {
                n += 1;
                f(&frame);
            }
            Err(RecvTimeoutError::Timeout) => return n,
            Err(RecvTimeoutError::Disconnected) => return n,
        }
    }
}

#[test]
fn window_frames_are_timed_on_our_clock() {
    let Some(device) = device() else { return };
    let window = TestWindow::open(640, 480);
    let capture = WgcCapture::start(device, &options(CaptureTarget::Window(window.id()))).unwrap();
    let info = capture.info().clone();
    eprintln!(
        "cursor excluded: {}, border: {:?}, pacing applied: {}",
        info.cursor_excluded, info.border, info.frame_interval_applied
    );

    let mut cadence = CadenceAnalyzer::new(Duration::from_secs_f64(info.frame_interval_ms / 1e3));
    let mut first_size = None;
    let n = drain(&capture, Duration::from_millis(1_500), |f| {
        cadence.record(f.timing);
        first_size.get_or_insert(f.content_size);
        // The texture is reachable from the consumer thread.
        assert!(f.texture().is_ok());
    });
    let r = cadence.report();
    eprintln!("{n} frames, latency {:?}", r.latency_ms);
    assert!(n >= 20, "only {n} frames in 1.5 s");
    assert_eq!(r.clock_mismatches, 0, "{r:#?}");
    assert_eq!(r.out_of_order, 0, "{r:#?}");
    let size = first_size.unwrap();
    assert!(
        size.width >= 600 && size.height >= 440,
        "unexpected content size {size:?}"
    );
    // Borderless capture is a policy decision (denied on Windows Server CI runners): reported, not asserted.
    if info.border != BorderState::Hidden {
        eprintln!("note: capture border shown ({:?})", info.border);
    }
    assert!(capture.end_reason().is_none());
}

#[test]
fn resize_recreates_the_pool_at_the_new_size() {
    let Some(device) = device() else { return };
    let window = TestWindow::open(640, 480);
    let capture = WgcCapture::start(device, &options(CaptureTarget::Window(window.id()))).unwrap();
    let mut before = PhysicalSize::default();
    assert!(drain(&capture, Duration::from_millis(500), |f| before = f.content_size) > 0);

    window.resize(960, 720);
    // After the resize, frames must end up in buffers of the new size.
    let mut settled = None;
    drain(&capture, Duration::from_millis(1_500), |f| {
        if f.content_size != before && f.texture_size == f.content_size {
            settled = Some(f.content_size);
        }
    });
    let after = settled.expect("no frame at the new size in a recreated pool");
    assert!(
        after.width > before.width && after.height > before.height,
        "{before:?} -> {after:?}"
    );
    let stats = capture.stats();
    assert!(stats.resizes >= 1, "{stats:?}");
    assert_eq!(stats.last_content_size, after);
}

#[test]
fn minimized_window_pauses_then_resumes() {
    let Some(device) = device() else { return };
    let window = TestWindow::open(640, 480);
    let capture = WgcCapture::start(device, &options(CaptureTarget::Window(window.id()))).unwrap();
    assert!(drain(&capture, Duration::from_millis(500), |_| {}) > 0);

    window.show(SW_MINIMIZE);
    // Let frames already in flight arrive, then count what comes while minimized.
    drain(&capture, Duration::from_millis(300), |_| {});
    let while_minimized = drain(&capture, Duration::from_millis(700), |_| {});
    window.show(SW_RESTORE);
    let after_restore = drain(&capture, Duration::from_millis(1_000), |_| {});

    eprintln!("frames while minimized: {while_minimized}, after restore: {after_restore}");
    assert!(
        while_minimized <= 3,
        "a minimized window kept producing frames: {while_minimized}"
    );
    assert!(after_restore >= 10, "capture did not resume: {after_restore}");
    assert!(capture.end_reason().is_none(), "minimizing must not end the session");
}

#[test]
fn closing_the_window_ends_with_source_lost() {
    let Some(device) = device() else { return };
    let mut window = TestWindow::open(640, 480);
    let capture = WgcCapture::start(device, &options(CaptureTarget::Window(window.id()))).unwrap();
    assert!(drain(&capture, Duration::from_millis(300), |_| {}) > 0);

    window.close();
    let start = Instant::now();
    loop {
        match capture.frames().recv_timeout(Duration::from_millis(100)) {
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "capture did not notice the closed window"
        );
    }
    let detection = start.elapsed();
    eprintln!(
        "source loss detected {:.0} ms after the window was destroyed",
        detection.as_secs_f64() * 1e3
    );
    // One watchdog period (250 ms) plus scheduling slack.
    assert!(detection < Duration::from_millis(600), "slow detection: {detection:?}");
    assert_eq!(capture.end_reason(), Some(EndReason::SourceLost));
    let err = capture.check_alive().unwrap_err();
    assert!(matches!(err, CaptureError::SourceLost));
    assert_eq!(err.code(), ErrorCode::SourceLost);
}

#[test]
fn primary_display_capture() {
    let Some(_) = device() else { return };
    let primary = br_platform::list_displays()
        .unwrap()
        .into_iter()
        .find(|d| d.is_primary)
        .unwrap();
    let device = D3D11Device::create(&AdapterSelection::ForDisplay(primary.id.clone())).unwrap();
    let _window = TestWindow::open(400, 300); // guarantees changing content on screen
    let capture = WgcCapture::start(device, &options(CaptureTarget::Display(primary.id.clone()))).unwrap();
    let mut size = None;
    let n = drain(&capture, Duration::from_millis(1_500), |f| size = Some(f.content_size));
    assert!(n > 0, "no frame from the primary display");
    assert_eq!(size.unwrap(), primary.bounds.size());
    eprintln!(
        "display capture on {} ({}), {n} frames",
        capture.info().adapter.name,
        capture.info().adapter.luid
    );
}

#[test]
fn missing_targets_are_reported() {
    let Some(device) = device() else { return };
    let bogus_window = CaptureTarget::Window(WindowId::from_raw(0x7fff_fff0));
    let err = WgcCapture::start(device.clone(), &options(bogus_window)).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SourceNotFound, "{err}");

    let bogus_display = CaptureTarget::Display(DisplayId::new(r"\\.\DISPLAY99"));
    let err = WgcCapture::start(device, &options(bogus_display)).unwrap_err();
    assert_eq!(err.code(), ErrorCode::SourceNotFound, "{err}");
}
