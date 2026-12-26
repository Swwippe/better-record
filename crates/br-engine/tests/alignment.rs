//! The cursor lands on what was under it, end to end: a real window is
//! recorded (Windows Graphics Capture, encoder, muxer, input hooks), the
//! video is decoded, and the pointer's recorded position, mapped through
//! `geometry.json` and the encoder's placement, is compared with a red square
//! the window painted where the pointer was put.
//!
//! The test moves the real pointer (`SetCursorPos`), so it only runs with
//! `BR_TEST_INJECT_INPUT=1` (set in CI), and puts it back afterwards.

#![cfg(windows)]
// Test helpers outside `#[test]` functions are not covered by clippy.toml's test exemptions.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::print_stderr)]
// Small known pixel values and coordinates.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss
)]
// The test window is plain Win32 boilerplate: one documented unsafe block per
// function rather than one per call.
#![allow(clippy::multiple_unsafe_ops_per_block)]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use br_capture::CaptureTarget;
use br_capture::wgc::WgcCapture;
use br_codec::EncoderPreference;
use br_core::{MediaTime, WindowId};
use br_engine::playback::VideoPlayback;
use br_engine::session::{RecordingConfig, RecordingSession, SoundConfig};
use br_gpu::{AdapterRequest, GpuContext, wgpu};
use br_project::Bundle;
use br_project::input_log::InputLog;
use br_project::tracks::GeometryTrack;
use br_render::cursor::CursorTrack;
use br_render::mapping::CaptureMapping;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateSolidBrush, DeleteObject, EndPaint, FillRect, InvalidateRect, PAINTSTRUCT,
    UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetCursorPos,
    SetTimer, SetWindowLongPtrW, SetWindowPos, TranslateMessage, WM_CLOSE, WM_DESTROY, WM_PAINT, WM_TIMER, WNDCLASSEXW,
    WS_EX_TOPMOST, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

/// The marker: a white 8 x 8 square at this client position, measured in
/// luma (full resolution, unlike 4:2:0 chroma). Its centre is the corner
/// shared by its four middle pixels: `MARKER + MARKER_SIZE / 2`.
const MARKER: (i32, i32) = (200, 120);
const MARKER_SIZE: i32 = 8;

/// A window with a black client area, a white marker, and a blinking pixel in
/// its corner so that capture keeps delivering frames.
struct TestWindow {
    hwnd: isize,
    thread: Option<JoinHandle<()>>,
}

impl TestWindow {
    fn open(x: i32, y: i32) -> Self {
        let (tx, rx) = mpsc::channel();
        let thread = thread::spawn(move || {
            // SAFETY: plain Win32 window creation and message loop on this thread.
            unsafe {
                let instance = GetModuleHandleW(None).unwrap();
                let class = WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(wndproc),
                    hInstance: instance.into(),
                    lpszClassName: w!("BrAlignmentTestWindow"),
                    ..Default::default()
                };
                RegisterClassExW(&class); // fails harmlessly when already registered
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST,
                    w!("BrAlignmentTestWindow"),
                    w!("br alignment test"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    x,
                    y,
                    520,
                    340,
                    None,
                    None,
                    Some(instance.into()),
                    None,
                )
                .unwrap();
                SetTimer(Some(hwnd), 1, 15, None);
                // Painted before anyone captures it: the first frame must
                // already show the marker.
                let _ = UpdateWindow(hwnd);
                tx.send(hwnd.0 as isize).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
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
}

/// Screen (physical) position of a client point of `hwnd`.
fn to_screen(hwnd: HWND, x: i32, y: i32) -> (i32, i32) {
    let mut p = POINT { x, y };
    // SAFETY: valid window and out-pointer.
    let _ = unsafe { ClientToScreen(hwnd, &mut p) };
    (p.x, p.y)
}

fn move_window(hwnd: HWND, x: i32, y: i32) {
    // SAFETY: SetWindowPos on another process's window is synchronous with its message loop.
    unsafe { SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE) }.unwrap();
}

/// The test window, in a child process: the app never lists its own
/// windows as capture targets, so the recording cannot target one of the
/// test process. The child is this test binary running [`window_host`].
struct RemoteWindow {
    child: Child,
    hwnd: HWND,
}

impl RemoteWindow {
    fn open() -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["window_host", "--exact", "--ignored", "--nocapture"])
            .env(HOST_ENV, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut lines = BufReader::new(stdout).lines().map_while(Result::ok);
        let line = lines
            .find_map(|l| l.strip_prefix("HWND=").map(str::to_owned))
            .expect("the window host did not start");
        // Keep reading what the host's test harness prints until it exits, so
        // that it never writes into a closed pipe.
        thread::spawn(move || lines.for_each(drop));
        let raw = isize::from_str_radix(line.trim_start_matches("0x"), 16).unwrap();
        Self {
            child,
            hwnd: HWND(raw as *mut _),
        }
    }
}

impl Drop for RemoteWindow {
    fn drop(&mut self) {
        // Closing stdin ends the host, which closes its window.
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

const HOST_ENV: &str = "BR_ALIGNMENT_WINDOW_HOST";

/// Hosts the test window for [`the_recorded_pointer_lands_on_what_it_pointed_at`]
/// until stdin closes. Does nothing when run directly.
#[test]
#[ignore = "helper run in a child process by the alignment test"]
#[allow(clippy::print_stdout)]
fn window_host() {
    if std::env::var_os(HOST_ENV).is_none() {
        return;
    }
    let _ = br_platform::ensure_dpi_awareness();
    let window = TestWindow::open(140, 120);
    println!("HWND={:#x}", window.hwnd);
    std::io::stdout().flush().unwrap();
    let mut rest = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut rest);
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: WM_CLOSE makes the owner thread destroy the window and leave its loop.
        let _ = unsafe { PostMessageW(Some(self.handle()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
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
                // Only the blinking pixel: repainting the marker would let
                // the compositor catch it erased, half way through WM_PAINT.
                let blink = RECT {
                    left: 0,
                    top: 0,
                    right: 2,
                    bottom: 2,
                };
                let _ = InvalidateRect(Some(hwnd), Some(&blink), false);
                LRESULT(0)
            }
            WM_PAINT => {
                let n = GetWindowLongPtrW(hwnd, GWLP_USERDATA);
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let fill = |rect: RECT, rgb: u32| {
                    let brush = CreateSolidBrush(COLORREF(rgb));
                    FillRect(dc, &rect, brush);
                    let _ = DeleteObject(brush.into());
                };
                fill(ps.rcPaint, 0);
                let (mx, my) = MARKER;
                fill(
                    RECT {
                        left: mx,
                        top: my,
                        right: mx + MARKER_SIZE,
                        bottom: my + MARKER_SIZE,
                    },
                    0x00FF_FFFF,
                );
                let blink = if n % 2 == 0 { 0x0040_4040 } else { 0x0080_8080 };
                fill(
                    RECT {
                        left: 0,
                        top: 0,
                        right: 2,
                        bottom: 2,
                    },
                    blink,
                );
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

fn read_back(gpu: &GpuContext, texture: &wgpu::Texture) -> Vec<u8> {
    let (w, h) = (texture.width(), texture.height());
    let padded = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("test read-back"),
        size: u64::from(padded * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(h),
            },
        },
        texture.size(),
    );
    gpu.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    gpu.device().poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let data = buffer.slice(..).get_mapped_range().unwrap();
    data.chunks(padded as usize)
        .take(h as usize)
        .flat_map(|row| row[..(w * 4) as usize].to_vec())
        .collect()
}

/// Centre of the marker in a decoded frame (video pixels, continuous),
/// searched within `radius` px of `near`: luma-weighted, above mid grey.
fn marker_centre(rgba: &[u8], width: u32, near: (f64, f64), radius: i64) -> Option<(f64, f64)> {
    let height = (rgba.len() / 4) as u32 / width;
    let (cx, cy) = (near.0 as i64, near.1 as i64);
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
    for y in (cy - radius).max(0)..(cy + radius).min(i64::from(height)) {
        for x in (cx - radius).max(0)..(cx + radius).min(i64::from(width)) {
            let i = ((y as u32 * width + x as u32) * 4) as usize;
            let luma = 0.2126 * f64::from(rgba[i]) + 0.7152 * f64::from(rgba[i + 1]) + 0.0722 * f64::from(rgba[i + 2]);
            let w = (luma - 128.0).max(0.0);
            sx += (x as f64 + 0.5) * w;
            sy += (y as f64 + 0.5) * w;
            n += w;
        }
    }
    (n > 0.0).then(|| (sx / n, sy / n))
}

struct CursorRestore(POINT);

impl Drop for CursorRestore {
    fn drop(&mut self) {
        // SAFETY: plain call.
        let _ = unsafe { SetCursorPos(self.0.x, self.0.y) };
    }
}

/// `BR_TEST_ADAPTER_LUID=hhhhhhhh:llllllll` captures on another graphics card,
/// such as one whose encoder does not work.
fn adapter() -> Option<br_capture::wgc::AdapterLuid> {
    let value = std::env::var("BR_TEST_ADAPTER_LUID").ok()?;
    let (high, low) = value.split_once(':').unwrap();
    Some(br_capture::wgc::AdapterLuid {
        high: i32::from_str_radix(high, 16).unwrap(),
        low: u32::from_str_radix(low, 16).unwrap(),
    })
}

#[test]
fn the_recorded_pointer_lands_on_what_it_pointed_at() {
    if std::env::var_os("BR_TEST_INJECT_INPUT").is_none() {
        eprintln!("skipped: moves the pointer; set BR_TEST_INJECT_INPUT=1");
        return;
    }
    if !WgcCapture::is_supported() {
        eprintln!("skipped: Windows Graphics Capture is not supported here");
        return;
    }
    let _ = br_platform::ensure_dpi_awareness();
    let mut saved = POINT::default();
    // SAFETY: valid out-pointer.
    unsafe { GetCursorPos(&mut saved) }.unwrap();
    let _restore = CursorRestore(saved);

    let window = RemoteWindow::open();
    thread::sleep(Duration::from_millis(300));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("alignment test.brec");
    let session = RecordingSession::start(&RecordingConfig {
        replay_minutes: 0,
        clips_only: None,
        follow_pointer: false,
        drawing: false,
        bundle: path.clone(),
        target: CaptureTarget::Window(WindowId::from_raw(window.hwnd.0 as u64)),
        fps: 60,
        encoder: EncoderPreference::HardwareFirst,
        adapter: adapter(),
        sound: SoundConfig::default(),
        webcam: None,
        own_shortcut: None,
        app_version: "test".into(),
    })
    .unwrap();
    // The pointer moves once the window is being captured.
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.progress().frames == 0 {
        assert!(Instant::now() < deadline, "no frame captured");
        thread::sleep(Duration::from_millis(10));
    }

    // Still: the pointer on the marker's centre corner.
    let point = |w: &RemoteWindow| to_screen(w.hwnd, MARKER.0 + MARKER_SIZE / 2, MARKER.1 + MARKER_SIZE / 2);
    let (x, y) = point(&window);
    // SAFETY: plain call.
    unsafe { SetCursorPos(x, y) }.unwrap();
    thread::sleep(Duration::from_millis(700));
    let still_until = session.elapsed();

    // A drag: the window and the pointer move together, 1 px per 4 ms.
    let start = Instant::now();
    let drag_from = session.elapsed();
    for i in 1..=150 {
        move_window(window.hwnd, 140 + i, 120 + i / 3);
        let (x, y) = point(&window);
        // SAFETY: plain call.
        unsafe { SetCursorPos(x, y) }.unwrap();
        let next = start + Duration::from_millis(4 * i as u64);
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    let drag_to = session.elapsed();
    thread::sleep(Duration::from_millis(300));
    let summary = session.stop().unwrap();
    drop(window);
    eprintln!(
        "recorded {} frames, {} input events, {} geometry changes",
        summary.capture.delivered, summary.input.events_written, summary.input.geometry_changes
    );

    let (bundle, project) = Bundle::open(&path).unwrap();
    let segment = &project.segments[0];
    let log = InputLog::open(&bundle.resolve(&segment.input.events)).unwrap();
    let geometry: GeometryTrack = std::fs::read(bundle.resolve(&segment.input.geometry))
        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        .unwrap_or_default();
    let track = CursorTrack::new(&log.events);
    let mut playback = VideoPlayback::open(&bundle.resolve(&segment.screen.path), AdapterRequest::Any).unwrap();
    let mapping = CaptureMapping::new(segment.initial_geometry, &geometry, playback.size().unwrap());

    let check = |playback: &mut VideoPlayback, time: MediaTime| -> f64 {
        let texture = playback.frame_at(time).unwrap().clone();
        let gpu = Arc::clone(playback.gpu().unwrap());
        let rgba = read_back(&gpu, &texture);
        let pointer = track.at(time).unwrap();
        let mapped = mapping.to_video(time, pointer.x, pointer.y);
        let Some((mx, my)) = marker_centre(&rgba, texture.width(), (mapped.x, mapped.y), 64) else {
            // Where is it then? The whole frame, for the report.
            let size = (texture.width(), texture.height());
            let anywhere = marker_centre(&rgba, size.0, (0.0, 0.0), i64::from(size.0.max(size.1)));
            panic!(
                "marker not found near the pointer at {time:?}: pointer {pointer:?}, mapped {mapped:?},                  area {:?}, initial geometry {:?}, frame {size:?}, bright pixels centred on {anywhere:?}",
                mapping.area_at(time),
                segment.initial_geometry,
            );
        };
        if std::env::var_os("BR_TEST_ALIGNMENT_TRACE").is_some() {
            eprintln!(
                "{time:?}: pointer ({:.1}, {:.1}) mapped ({:.2}, {:.2}) marker ({mx:.2}, {my:.2})",
                pointer.x, pointer.y, mapped.x, mapped.y
            );
        }
        (mapped.x - mx).abs().max((mapped.y - my).abs()) / mapped.scale
    };

    // Every frame of the still part (after the pointer arrived), then every
    // frame of the drag.
    let times = playback.frame_times();
    let still: Vec<MediaTime> = times
        .iter()
        .copied()
        .filter(|t| t.as_nanos() > still_until.as_nanos() - 400_000_000 && *t < still_until)
        .collect();
    let drag: Vec<MediaTime> = times
        .iter()
        .copied()
        // Steady motion only: at the start and the stop, linear
        // interpolation between samples 8 ms apart cannot follow the change
        // of speed (up to speed x period, 2 px at 250 px/s).
        .filter(|t| {
            *t > MediaTime::from_nanos(drag_from.as_nanos() + 30_000_000)
                && *t < MediaTime::from_nanos(drag_to.as_nanos() - 30_000_000)
        })
        .collect();
    assert!(!still.is_empty() && !drag.is_empty(), "no frames to check");
    let still_error = still.iter().map(|&t| check(&mut playback, t)).fold(0.0, f64::max);
    let drag_errors: Vec<f64> = drag.iter().map(|&t| check(&mut playback, t)).collect();
    let drag_error = drag_errors.iter().copied().fold(0.0, f64::max);
    let within = drag_errors.iter().filter(|&&e| e <= 1.0).count();
    eprintln!(
        "still: {} frames, max error {still_error:.2} px; drag: {} frames, max error {drag_error:.2} px, {within} within 1 px",
        still.len(),
        drag.len()
    );
    assert!(still_error <= 1.0, "still pointer off by {still_error:.2} physical px");
    // The simulated drag moves the window, then the pointer: a sample taken
    // between the two calls sees them one step (about 1 px) apart, which is
    // the test's own race, not an error of the recording. Everything else
    // must be within 1 px. On a busy machine (shared CI runners) it happens
    // to a quarter of the samples.
    assert!(
        within * 3 >= drag_errors.len() * 2,
        "only {within} of {} dragged frames within 1 px: {drag_errors:?}",
        drag_errors.len()
    );
    assert!(
        drag_error <= 2.5,
        "dragged pointer off by {drag_error:.2} physical px: {drag_errors:?}"
    );
}

/// Processor time used by this process.
fn cpu_time() -> Duration {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let mut t = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut t;
    // SAFETY: a pseudo-handle and valid out-pointers.
    unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) }.unwrap();
    let ticks = |f: &FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    Duration::from_nanos((ticks(&t[2]) + ticks(&t[3])) * 100)
}

/// Nothing of a pause is in the video, and the clips leave it out, also for a
/// recovery.
#[test]
fn a_pause_is_not_recorded() {
    if !WgcCapture::is_supported() {
        eprintln!("skipped: Windows Graphics Capture is not supported here");
        return;
    }
    let _ = br_platform::ensure_dpi_awareness();
    let window = RemoteWindow::open();
    thread::sleep(Duration::from_millis(300));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("pause test.brec");
    let mut session = RecordingSession::start(&RecordingConfig {
        replay_minutes: 0,
        clips_only: None,
        follow_pointer: false,
        drawing: false,
        bundle: path.clone(),
        target: CaptureTarget::Window(WindowId::from_raw(window.hwnd.0 as u64)),
        fps: 60,
        encoder: EncoderPreference::HardwareFirst,
        adapter: adapter(),
        sound: SoundConfig::default(),
        webcam: None,
        own_shortcut: None,
        app_version: "test".into(),
    })
    .unwrap();
    let encoder = &session.info().encoder;
    eprintln!("encoder: {} on {:?}", encoder.name, encoder.adapter_luid);
    let deadline = Instant::now() + Duration::from_secs(5);
    while session.progress().frames == 0 {
        assert!(Instant::now() < deadline, "no frame captured");
        thread::sleep(Duration::from_millis(10));
    }
    let (used, from) = (cpu_time(), Instant::now());
    thread::sleep(Duration::from_millis(1500));
    eprintln!(
        "recording: {:.1} % of one core",
        (cpu_time() - used).as_secs_f64() / from.elapsed().as_secs_f64() * 100.0
    );

    session.set_paused(true).unwrap();
    session.set_paused(true).unwrap(); // Nothing changes.
    assert!(session.is_paused());
    let at_pause = session.elapsed();
    // What a crash would find: only what was recorded before.
    let (_, project) = Bundle::open(&path).unwrap();
    assert_eq!(project.edit.clips.len(), 1);
    thread::sleep(Duration::from_millis(1200));
    assert_eq!(session.elapsed(), at_pause, "the time stands still");
    session.set_paused(false).unwrap();
    let (_, project) = Bundle::open(&path).unwrap();
    assert_eq!(project.edit.clips.len(), 2);
    thread::sleep(Duration::from_millis(600));
    // Ended during a pause.
    session.set_paused(true).unwrap();
    thread::sleep(Duration::from_millis(500));
    session.stop().unwrap();
    drop(window);

    let (bundle, project) = Bundle::open(&path).unwrap();
    let clips = &project.edit.clips;
    assert_eq!(clips.len(), 2, "{clips:?}");
    let pause = clips[1].src_in.as_secs_f64() - clips[0].src_out.as_secs_f64();
    assert!((1.2..1.6).contains(&pause), "{pause}");
    let video = bundle.resolve(&project.segments[0].screen.path);
    let playback = VideoPlayback::open(&video, AdapterRequest::Any).unwrap();
    let times: Vec<f64> = playback.frame_times().iter().map(|t| t.as_secs_f64()).collect();
    // A frame on its way when the pause starts may still arrive.
    let inside = |from: f64, to: f64| times.iter().filter(|t| **t > from + 0.1 && **t < to - 0.001).count();
    assert_eq!(inside(clips[0].src_out.as_secs_f64(), clips[1].src_in.as_secs_f64()), 0);
    assert_eq!(inside(clips[1].src_out.as_secs_f64(), f64::MAX), 0);
    // It goes on with what is on the screen then, within three images: a
    // computer that encodes on its processor takes them less regularly.
    let resumed = clips[1].src_in.as_secs_f64();
    assert!(times.iter().any(|t| (*t - resumed).abs() < 0.05), "{resumed} {times:?}");
}
