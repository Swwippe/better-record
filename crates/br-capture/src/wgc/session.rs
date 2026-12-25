//! A Windows Graphics Capture session.
//!
//! The `FrameArrived` callback runs on a WGC worker thread and must never
//! wait on the consumer: it takes the frame, timestamps it, and hands it over
//! with a non-blocking `try_send`. When the consumer is behind, the frame is
//! returned to the pool at once and counted as dropped. The channel holds
//! fewer frames than the pool, so a consumer that keeps up can never starve
//! the pool.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use br_core::{MonotonicClock, PhysicalSize};
use br_platform::{SystemClock, qpc};
use serde::Serialize;
use windows::Foundation::Metadata::ApiInformation;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{HSTRING, IInspectable, Interface, factory};

use super::device::{AdapterInfo, D3D11Device};
use super::watchdog::Watchdog;
use super::{ensure_mta, win32};
use crate::cadence::FrameTiming;
use crate::{BorderState, CaptureError, CaptureOptions, CaptureStats, CaptureTarget, EndReason};

/// Buffers in the WGC frame pool.
const POOL_BUFFERS: i32 = 4;
/// Frames waiting for the consumer. With one more being processed, at most
/// three buffers are held, one fewer than the pool has.
const CHANNEL_CAPACITY: usize = 2;
const PIXEL_FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const SESSION_CLASS: &str = "Windows.Graphics.Capture.GraphicsCaptureSession";

/// What the session could configure, reported once at start.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub source_name: String,
    /// Size of the source when the session started.
    pub initial_size: PhysicalSize,
    pub adapter: AdapterInfo,
    /// The OS cursor is not drawn into frames (we render our own).
    pub cursor_excluded: bool,
    pub border: BorderState,
    /// Requested minimum time between frames.
    pub frame_interval_ms: f64,
    /// The OS accepted it. When false (before Windows 11 24H2), frames come
    /// at the OS default rate.
    pub frame_interval_applied: bool,
}

/// One captured frame. Dropping it returns its buffer to the pool, so do not
/// keep it longer than needed to copy or encode it.
pub struct Frame {
    pub timing: FrameTiming,
    /// Size of the source when the frame was composed.
    pub content_size: PhysicalSize,
    /// Size of the texture. After a resize, the first frames still come in
    /// old-size buffers: only the top-left `content_size` (clamped to this)
    /// region is valid.
    pub texture_size: PhysicalSize,
    frame: Direct3D11CaptureFrame,
    shared: Arc<Shared>,
}

impl Frame {
    /// BGRA8 texture on the session's [`D3D11Device`]. Valid until the frame is dropped.
    pub fn texture(&self) -> Result<ID3D11Texture2D, CaptureError> {
        let surface = self.frame.Surface().map_err(win32("Direct3D11CaptureFrame::Surface"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(win32("IDirect3DDxgiInterfaceAccess"))?;
        // SAFETY: the surface of a capture frame is backed by an ID3D11Texture2D.
        unsafe { access.GetInterface() }.map_err(win32("IDirect3DDxgiInterfaceAccess::GetInterface"))
    }

    /// The region of the texture that holds the picture.
    pub fn valid_size(&self) -> PhysicalSize {
        PhysicalSize::new(
            self.content_size.width.min(self.texture_size.width),
            self.content_size.height.min(self.texture_size.height),
        )
    }
}

impl std::fmt::Debug for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Frame")
            .field("timing", &self.timing)
            .field("content_size", &self.content_size)
            .field("texture_size", &self.texture_size)
            .finish_non_exhaustive()
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        let _ = self.frame.Close();
        if self.shared.in_flight.fetch_sub(1, Ordering::AcqRel) == POOL_BUFFERS as usize {
            // Every buffer was held until now: the OS may have skipped frames.
            self.shared.starved.store(true, Ordering::Release);
            self.shared.pool_starvations.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// State shared between the session and its WGC callbacks.
struct Shared {
    sender: Mutex<Option<SyncSender<Frame>>>,
    end: Mutex<Option<EndReason>>,
    pool_size: Mutex<SizeInt32>,
    in_flight: AtomicUsize,
    starved: AtomicBool,
    delivered: AtomicU64,
    dropped: AtomicU64,
    pool_starvations: AtomicU64,
    resizes: AtomicU64,
    callback_errors: AtomicU64,
}

impl Shared {
    /// Ends the session: the consumer sees the channel disconnect once it has
    /// drained the frames already delivered.
    fn mark_source_lost(&self) {
        lock(&self.end).get_or_insert(EndReason::SourceLost);
        lock(&self.sender).take();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Plain data: a panic elsewhere cannot leave it inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A running capture. Dropping it stops the capture.
pub struct WgcCapture {
    frames: Receiver<Frame>,
    info: CaptureInfo,
    shared: Arc<Shared>,
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    frame_token: i64,
    closed_token: i64,
    _watchdog: Watchdog,
    _device: Arc<D3D11Device>,
}

impl std::fmt::Debug for WgcCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WgcCapture")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl WgcCapture {
    pub fn is_supported() -> bool {
        GraphicsCaptureSession::IsSupported().unwrap_or(false)
    }

    /// Prepares and starts a capture. See [`prepare`](Self::prepare) to set up
    /// consumers (an encoder) between the two.
    pub fn start(device: Arc<D3D11Device>, options: &CaptureOptions) -> Result<Self, CaptureError> {
        let capture = Self::prepare(device, options)?;
        capture.begin()?;
        Ok(capture)
    }

    /// Creates the session without capturing yet. [`info`](Self::info) already
    /// gives the source size, so the encoder can be ready before the first
    /// frame arrives; then call [`begin`](Self::begin).
    pub fn prepare(device: Arc<D3D11Device>, options: &CaptureOptions) -> Result<Self, CaptureError> {
        ensure_mta();
        if !Self::is_supported() {
            return Err(CaptureError::Unsupported(
                "Windows Graphics Capture is unavailable (Windows 10 1903+ required)",
            ));
        }

        let item = create_item(&options.target)?;
        let size = item.Size().map_err(win32("GraphicsCaptureItem::Size"))?;
        let winrt_device = winrt_device(&device)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt_device, PIXEL_FORMAT, POOL_BUFFERS, size)
            .map_err(win32("Direct3D11CaptureFramePool::CreateFreeThreaded"))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(win32("CreateCaptureSession"))?;

        let cursor_excluded = exclude_cursor(&session);
        let border = hide_border(&session);
        let frame_interval_applied = set_frame_interval(&session, options.frame_interval);

        let (sender, frames) = sync_channel(CHANNEL_CAPACITY);
        let shared = Arc::new(Shared {
            sender: Mutex::new(Some(sender)),
            end: Mutex::new(None),
            pool_size: Mutex::new(size),
            in_flight: AtomicUsize::new(0),
            starved: AtomicBool::new(false),
            delivered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            pool_starvations: AtomicU64::new(0),
            resizes: AtomicU64::new(0),
            callback_errors: AtomicU64::new(0),
        });

        let frame_token = pool
            .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new({
                let shared = Arc::clone(&shared);
                let pool = pool.clone();
                let device = Arc::clone(&device);
                move |_, _| {
                    if let Err(e) = on_frame(&shared, &pool, &device) {
                        shared.callback_errors.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!("capture callback failed: {e}");
                    }
                    Ok(())
                }
            }))
            .map_err(win32("FrameArrived"))?;

        let closed_token = item
            .Closed(&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new({
                let shared = Arc::clone(&shared);
                move |_, _| {
                    shared.mark_source_lost();
                    Ok(())
                }
            }))
            .map_err(win32("GraphicsCaptureItem::Closed"))?;

        let watchdog = Watchdog::spawn(&options.target, {
            let shared = Arc::clone(&shared);
            move || shared.mark_source_lost()
        })
        .map_err(|_| CaptureError::Unsupported("could not start the capture watchdog thread"))?;

        let info = CaptureInfo {
            source_name: item.DisplayName().map(|n| n.to_string_lossy()).unwrap_or_default(),
            initial_size: to_size(size),
            adapter: device.adapter().clone(),
            cursor_excluded,
            border,
            frame_interval_ms: options.frame_interval.as_secs_f64() * 1e3,
            frame_interval_applied,
        };
        Ok(Self {
            frames,
            info,
            shared,
            item,
            pool,
            session,
            frame_token,
            closed_token,
            _watchdog: watchdog,
            _device: device,
        })
    }

    /// Starts delivering frames. Calling it twice is an error from the OS.
    pub fn begin(&self) -> Result<(), CaptureError> {
        self.session
            .StartCapture()
            .map_err(win32("GraphicsCaptureSession::StartCapture"))
    }

    /// Captured frames, in order. The channel disconnects when the source is
    /// lost; check [`end_reason`](Self::end_reason) then.
    pub fn frames(&self) -> &Receiver<Frame> {
        &self.frames
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn end_reason(&self) -> Option<EndReason> {
        *lock(&self.shared.end)
    }

    /// `Err(SourceLost)` once the source has gone away.
    pub fn check_alive(&self) -> Result<(), CaptureError> {
        match self.end_reason() {
            Some(EndReason::SourceLost) => Err(CaptureError::SourceLost),
            None => Ok(()),
        }
    }

    pub fn stats(&self) -> CaptureStats {
        let s = &self.shared;
        CaptureStats {
            delivered: s.delivered.load(Ordering::Relaxed),
            dropped_backpressure: s.dropped.load(Ordering::Relaxed),
            pool_starvations: s.pool_starvations.load(Ordering::Relaxed),
            resizes: s.resizes.load(Ordering::Relaxed),
            callback_errors: s.callback_errors.load(Ordering::Relaxed),
            last_content_size: to_size(*lock(&s.pool_size)),
        }
    }

    /// Stops capturing and returns the final counters.
    pub fn stop(self) -> CaptureStats {
        self.stats()
    }
}

impl Drop for WgcCapture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
        lock(&self.shared.sender).take();
    }
}

/// The `FrameArrived` body. Never blocks on the consumer.
fn on_frame(shared: &Arc<Shared>, pool: &Direct3D11CaptureFramePool, device: &D3D11Device) -> Result<(), CaptureError> {
    let arrival = SystemClock.now();
    let frame = pool.TryGetNextFrame().map_err(win32("TryGetNextFrame"))?;
    shared.in_flight.fetch_add(1, Ordering::AcqRel);
    let after_pool_starvation = shared.starved.swap(false, Ordering::AcqRel);
    // From here on, `Frame`'s destructor gives the buffer back, even on error.
    let mut out = Frame {
        timing: FrameTiming {
            pts: arrival,
            arrival,
            after_pool_starvation,
        },
        content_size: PhysicalSize::default(),
        texture_size: PhysicalSize::default(),
        frame,
        shared: Arc::clone(shared),
    };

    // Same QPC time base as SystemClock, in 100 ns units.
    let pts = out.frame.SystemRelativeTime().map_err(win32("SystemRelativeTime"))?;
    out.timing.pts = qpc::hundred_nanos_to_mono(pts.Duration);
    let content = out.frame.ContentSize().map_err(win32("ContentSize"))?;
    out.content_size = to_size(content);
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` is a valid out-pointer.
    unsafe { out.texture()?.GetDesc(&mut desc) };
    out.texture_size = PhysicalSize::new(desc.Width, desc.Height);

    // The source changed size: later frames need buffers of the new size.
    // This frame is still delivered (in its old-size buffer).
    {
        let mut size = lock(&shared.pool_size);
        if content.Width > 0 && content.Height > 0 && (content.Width != size.Width || content.Height != size.Height) {
            // The WinRT device wrapper is not `Send`, so it is rebuilt here; resizes are rare.
            pool.Recreate(&winrt_device(device)?, PIXEL_FORMAT, POOL_BUFFERS, content)
                .map_err(win32("Direct3D11CaptureFramePool::Recreate"))?;
            *size = content;
            shared.resizes.fetch_add(1, Ordering::Relaxed);
        }
    }

    let sender = lock(&shared.sender);
    match sender.as_ref().map(|tx| tx.try_send(out)) {
        Some(Ok(())) => {
            shared.delivered.fetch_add(1, Ordering::Relaxed);
        }
        Some(Err(TrySendError::Full(_))) => {
            shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
        // Consumer gone or session ending: the frame is simply released.
        Some(Err(TrySendError::Disconnected(_))) | None => {}
    }
    Ok(())
}

fn create_item(target: &CaptureTarget) -> Result<GraphicsCaptureItem, CaptureError> {
    let interop =
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(win32("IGraphicsCaptureItemInterop"))?;
    match target {
        CaptureTarget::Display(id) => {
            let monitor = br_platform::win32::monitor_handle(id)?;
            // SAFETY: `monitor` was resolved just now from the current display configuration.
            unsafe { interop.CreateForMonitor(monitor) }.map_err(win32("CreateForMonitor"))
        }
        CaptureTarget::Window(id) => {
            let hwnd = HWND(id.as_raw() as usize as *mut _);
            // SAFETY: any HWND value is accepted.
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                return Err(CaptureError::TargetNotFound(format!("window {id}")));
            }
            // SAFETY: `hwnd` designates an existing top-level window.
            unsafe { interop.CreateForWindow(hwnd) }.map_err(win32("CreateForWindow"))
        }
    }
}

fn winrt_device(device: &D3D11Device) -> Result<IDirect3DDevice, CaptureError> {
    let dxgi: IDXGIDevice = device.device().cast().map_err(win32("IDXGIDevice"))?;
    // SAFETY: `dxgi` is a valid DXGI device.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .map_err(win32("CreateDirect3D11DeviceFromDXGIDevice"))?;
    inspectable.cast().map_err(win32("IDirect3DDevice"))
}

fn property_present(name: &str) -> bool {
    ApiInformation::IsPropertyPresent(&HSTRING::from(SESSION_CLASS), &HSTRING::from(name)).unwrap_or(false)
}

/// Windows 10 2004+.
fn exclude_cursor(session: &GraphicsCaptureSession) -> bool {
    property_present("IsCursorCaptureEnabled") && session.SetIsCursorCaptureEnabled(false).is_ok()
}

/// Windows 11. Borderless capture must be granted first; desktop apps are
/// normally allowed without a prompt.
fn hide_border(session: &GraphicsCaptureSession) -> BorderState {
    if !property_present("IsBorderRequired") {
        return BorderState::ShownUnsupported;
    }
    let granted = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
        .and_then(|op| op.join())
        .is_ok_and(|status| status == AppCapabilityAccessStatus::Allowed);
    if granted && session.SetIsBorderRequired(false).is_ok() {
        BorderState::Hidden
    } else {
        BorderState::ShownDenied
    }
}

/// Windows 11 24H2+. Slightly below the target, so that vsync jitter never
/// pushes a frame to the following vsync.
fn set_frame_interval(session: &GraphicsCaptureSession, interval: Duration) -> bool {
    let slack = Duration::from_micros(500).min(interval / 4);
    let ticks = (interval - slack).as_nanos() / 100;
    let value = TimeSpan {
        Duration: i64::try_from(ticks).unwrap_or(i64::MAX),
    };
    property_present("MinUpdateInterval") && session.SetMinUpdateInterval(value).is_ok()
}

fn to_size(s: SizeInt32) -> PhysicalSize {
    PhysicalSize::new(
        u32::try_from(s.Width).unwrap_or(0),
        u32::try_from(s.Height).unwrap_or(0),
    )
}
