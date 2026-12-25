//! Capture with ScreenCaptureKit. Frames stay in shared GPU memory, already
//! in the format of the encoder (NV12, BT.709). The pointer is never in them.
//!
//! The system only sends a frame when something was drawn. The stream is
//! started by [`prepare`](SckCapture::prepare), because that takes a while;
//! the last frame before [`begin`](SckCapture::begin) becomes the first one.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use block2::RcBlock;
use br_core::{MonoTime, MonotonicClock, PhysicalSize};
use br_platform::macos::{Desktop, Source, find_source, wait_for};
use br_platform::{PlatformError, SystemClock, display_geometry, window_geometry};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{kCGColorSpaceSRGB, kCGDisplayStreamYCbCrMatrix_ITU_R_709_2};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfoContentRect,
    SCStreamFrameInfoContentScale, SCStreamFrameInfoScaleFactor, SCStreamFrameInfoStatus, SCStreamOutput,
    SCStreamOutputType,
};
use serde::Serialize;

use crate::cadence::FrameTiming;
use crate::{CaptureError, CaptureOptions, CaptureStats, CaptureTarget, EndReason};

/// Frames waiting for the consumer.
const CHANNEL_CAPACITY: usize = 2;
/// The most that ScreenCaptureKit takes: the encoder holds some for a while.
const SURFACES: isize = 8;
/// How often the source is checked to still exist.
const CHECK_PERIOD: Duration = Duration::from_secs(1);

/// What the session could configure, reported once at start.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureInfo {
    pub source_name: String,
    /// Size of the source when the session started.
    pub initial_size: PhysicalSize,
    /// The pointer is not drawn into frames (we render our own).
    pub cursor_excluded: bool,
    pub frame_interval_ms: f64,
}

/// One captured picture. The system uses its memory again once it is dropped.
#[derive(Debug, Clone)]
pub struct Frame {
    pub timing: FrameTiming,
    pub content_size: PhysicalSize,
    pixels: CFRetained<CVPixelBuffer>,
}

// SAFETY: a pixel buffer is a reference-counted object made to go from the
// capture queue to others, and nothing writes to it any more.
unsafe impl Send for Frame {}

impl Frame {
    pub fn pixels(&self) -> &CVPixelBuffer {
        &self.pixels
    }
}

enum Gate {
    /// Not begun: the last frame, if any.
    Before(Option<Frame>),
    Open(SyncSender<Frame>),
    Ended,
}

struct Shared {
    gate: Mutex<Gate>,
    sender: Mutex<Option<SyncSender<Frame>>>,
    end: Mutex<Option<EndReason>>,
    /// The size asked for: frames of another one are of a window being resized.
    size: Mutex<PhysicalSize>,
    interval: CMTime,
    delivered: AtomicU64,
    dropped: AtomicU64,
    resizes: AtomicU64,
    errors: AtomicU64,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared").finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Plain data: a panic elsewhere cannot leave it inconsistent.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn send(&self, sender: &SyncSender<Frame>, frame: Frame) {
        match sender.try_send(frame) {
            Ok(()) => self.delivered.fetch_add(1, Ordering::Relaxed),
            Err(TrySendError::Full(_)) => self.dropped.fetch_add(1, Ordering::Relaxed),
            Err(TrySendError::Disconnected(_)) => 0,
        };
    }

    /// Ends the frames: the consumer sees the channel close.
    fn lose(&self, reason: Option<EndReason>) {
        if let Some(reason) = reason {
            lock(&self.end).get_or_insert(reason);
        }
        *lock(&self.gate) = Gate::Ended;
        lock(&self.sender).take();
    }
}

define_class!(
    // SAFETY: NSObject has no requirement for its subclasses, and this one
    // does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[name = "BetterRecordFrames"]
    #[ivars = Arc<Shared>]
    #[derive(Debug)]
    struct Frames;

    // SAFETY: NSObjectProtocol has no requirement.
    unsafe impl NSObjectProtocol for Frames {}

    // SAFETY: the method has the documented signature.
    unsafe impl SCStreamOutput for Frames {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn output(&self, stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen {
                self.ivars().receive(stream, sample);
            }
        }
    }

    // SAFETY: the method has the documented signature.
    unsafe impl SCStreamDelegate for Frames {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            tracing::warn!("capture ended: {} ({})", error.localizedDescription(), error.code());
            self.ivars().lose(Some(EndReason::SourceLost));
        }
    }
);

impl Frames {
    fn new(shared: Arc<Shared>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(shared);
        // SAFETY: the designated initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

type Info = CFDictionary<CFString, CFType>;

fn info(sample: &CMSampleBuffer) -> Option<CFRetained<Info>> {
    // SAFETY: a valid sample.
    let list = unsafe { sample.sample_attachments_array(false) }?;
    // SAFETY: documented as an array of dictionaries whose keys are strings.
    let list: CFRetained<CFArray<Info>> = unsafe { CFRetained::cast_unchecked(list) };
    list.get(0)
}

fn number(info: &Info, key: &CFString) -> Option<f64> {
    info.get(key)?.downcast_ref::<CFNumber>()?.as_f64()
}

/// The keys are strings of either framework.
fn key(name: &objc2_foundation::NSString) -> &CFString {
    // SAFETY: the documentation says that both types are the same object.
    unsafe { &*std::ptr::from_ref(name).cast() }
}

/// The real size of what the frame shows. A window can be smaller or larger
/// than the frame, which is filled from its top left.
fn source_size(info: &Info) -> Option<(f64, f64)> {
    // SAFETY: constants of the system.
    let (rect, content_scale, scale) = unsafe {
        (
            SCStreamFrameInfoContentRect,
            SCStreamFrameInfoContentScale,
            SCStreamFrameInfoScaleFactor,
        )
    };
    let rect = info.get(key(rect))?;
    let size = br_platform::macos::rect_of(&rect)?.size;
    let factor = number(info, key(scale))? / number(info, key(content_scale)).filter(|s| *s > 0.0)?;
    Some((size.width * factor, size.height * factor))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the size of a window"
)]
fn rounded(size: (f64, f64)) -> PhysicalSize {
    PhysicalSize::new(size.0.round().max(1.0) as u32, size.1.round().max(1.0) as u32)
}

impl Shared {
    fn receive(&self, stream: &SCStream, sample: &CMSampleBuffer) {
        let Some(info) = info(sample) else { return };
        // SAFETY: a constant of the system.
        let status = number(&info, key(unsafe { SCStreamFrameInfoStatus }));
        // Otherwise nothing changed, or there is no picture.
        #[expect(clippy::cast_precision_loss, reason = "a small constant")]
        let complete = SCFrameStatus::Complete.0 as f64;
        if status != Some(complete) {
            return;
        }
        // SAFETY: a valid sample.
        let Some(pixels) = (unsafe { sample.image_buffer() }) else {
            return;
        };
        let size = |v: usize| u32::try_from(v).unwrap_or(0);
        let content_size = PhysicalSize::new(
            size(CVPixelBufferGetWidth(&pixels)),
            size(CVPixelBufferGetHeight(&pixels)),
        );
        let asked = *lock(&self.size);
        if let Some(real) = source_size(&info).map(rounded)
            && (real.width.abs_diff(asked.width) > 1 || real.height.abs_diff(asked.height) > 1)
        {
            self.resize(stream, real);
            return;
        }
        if content_size != asked {
            // Made before the new size was in use.
            return;
        }
        // SAFETY: a valid sample.
        let time = unsafe { sample.presentation_time_stamp() };
        let now = SystemClock.now();
        let frame = Frame {
            timing: FrameTiming {
                pts: host_time(time).unwrap_or(now),
                arrival: now,
                after_pool_starvation: false,
            },
            content_size,
            pixels,
        };
        match &mut *lock(&self.gate) {
            Gate::Before(last) => *last = Some(frame),
            Gate::Open(sender) => self.send(sender, frame),
            Gate::Ended => {}
        }
    }

    fn resize(&self, stream: &SCStream, size: PhysicalSize) {
        *lock(&self.size) = size;
        self.resizes.fetch_add(1, Ordering::Relaxed);
        let done = RcBlock::new(|error: *mut NSError| {
            // SAFETY: null, or an object that is valid during the call.
            if let Some(e) = unsafe { error.as_ref() } {
                tracing::warn!("the capture kept its size: {}", e.localizedDescription());
            }
        });
        // SAFETY: a valid configuration and block.
        unsafe {
            stream.updateConfiguration_completionHandler(&configuration(size, self.interval), Some(&done));
        }
    }
}

/// Times of ScreenCaptureKit are those of [`SystemClock`].
fn host_time(time: CMTime) -> Option<MonoTime> {
    // SAFETY: a plain conversion.
    let seconds = unsafe { time.seconds() };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "checked")]
    let nanos = (seconds * 1e9) as u64;
    (seconds.is_finite() && seconds > 0.0).then(|| MonoTime::from_nanos(nanos))
}

fn configuration(size: PhysicalSize, interval: CMTime) -> Retained<SCStreamConfiguration> {
    // SAFETY: plain setters of an object that is only used here, with
    // constants of the system.
    #[expect(clippy::multiple_unsafe_ops_per_block, reason = "the same for all")]
    unsafe {
        let c = SCStreamConfiguration::new();
        c.setWidth(size.width as usize);
        c.setHeight(size.height as usize);
        c.setMinimumFrameInterval(interval);
        c.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        c.setColorMatrix(kCGDisplayStreamYCbCrMatrix_ITU_R_709_2);
        c.setColorSpaceName(kCGColorSpaceSRGB);
        c.setShowsCursor(false);
        c.setQueueDepth(SURFACES);
        c
    }
}

/// A capture. Dropping it stops it.
#[derive(Debug)]
pub struct SckCapture {
    stream: Retained<SCStream>,
    /// The stream does not keep them.
    _output: Retained<Frames>,
    _queue: DispatchRetained<DispatchQueue>,
    frames: Receiver<Frame>,
    info: CaptureInfo,
    shared: Arc<Shared>,
    watch: Option<(Sender<()>, JoinHandle<()>)>,
}

// SAFETY: SCStream takes calls from any thread and answers on its own queues;
// the other objects are only kept alive.
unsafe impl Send for SckCapture {}

impl SckCapture {
    /// Opens the source and starts the stream, but gives no frame yet: see
    /// [`begin`](Self::begin).
    pub fn prepare(options: &CaptureOptions) -> Result<Self, CaptureError> {
        let not_found = || CaptureError::TargetNotFound(format!("{:?}", options.target));
        let (source, place) = match &options.target {
            CaptureTarget::Display(id) => (Source::Display(Some(id.clone())), display_geometry(id)),
            CaptureTarget::Window(id) => (Source::Window(*id), window_geometry(*id)),
        };
        let (filter, source_name) = find_source(&source).map_err(|e| match e {
            PlatformError::DisplayNotFound(_) | PlatformError::WindowNotFound(_) => not_found(),
            e => e.into(),
        })?;
        let size = place.ok_or_else(not_found)?.0.size();
        let nanos = i64::try_from(options.frame_interval.as_nanos()).unwrap_or(i64::MAX);
        // SAFETY: a plain conversion.
        let interval = unsafe { CMTime::new(nanos, 1_000_000_000) };
        let (sender, frames) = sync_channel(CHANNEL_CAPACITY);
        let shared = Arc::new(Shared {
            gate: Mutex::new(Gate::Before(None)),
            sender: Mutex::new(Some(sender)),
            end: Mutex::new(None),
            size: Mutex::new(size),
            interval,
            delivered: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            resizes: AtomicU64::new(0),
            errors: AtomicU64::new(0),
        });
        let output = Frames::new(Arc::clone(&shared));
        let queue = DispatchQueue::new("better-record.capture", None);
        // SAFETY: valid objects; the delegate is kept as long as the stream.
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &configuration(size, interval),
                Some(ProtocolObject::from_ref(&*output)),
            )
        };
        // SAFETY: the output is kept as long as the stream.
        unsafe {
            stream.addStreamOutput_type_sampleHandlerQueue_error(
                ProtocolObject::from_ref(&*output),
                SCStreamOutputType::Screen,
                Some(&queue),
            )
        }
        .map_err(|e| failed("SCStream.addStreamOutput", &e))?;
        start(&stream)?;
        let watch = watch(options.target.clone(), Arc::clone(&shared));
        Ok(Self {
            stream,
            _output: output,
            _queue: queue,
            frames,
            info: CaptureInfo {
                source_name,
                initial_size: size,
                cursor_excluded: true,
                frame_interval_ms: options.frame_interval.as_secs_f64() * 1e3,
            },
            shared,
            watch,
        })
    }

    pub fn begin(&self) -> Result<(), CaptureError> {
        let mut gate = lock(&self.shared.gate);
        if let Gate::Before(last) = &mut *gate {
            let last = last.take();
            let sender = lock(&self.shared.sender).clone().ok_or(CaptureError::SourceLost)?;
            if let Some(mut frame) = last {
                // Still what the screen shows: nothing was drawn since.
                frame.timing.pts = SystemClock.now();
                self.shared.send(&sender, frame);
            }
            *gate = Gate::Open(sender);
            return Ok(());
        }
        Err(CaptureError::SourceLost)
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

    pub fn stats(&self) -> CaptureStats {
        let s = &self.shared;
        CaptureStats {
            delivered: s.delivered.load(Ordering::Relaxed),
            dropped_backpressure: s.dropped.load(Ordering::Relaxed),
            pool_starvations: 0,
            resizes: s.resizes.load(Ordering::Relaxed),
            callback_errors: s.errors.load(Ordering::Relaxed),
            last_content_size: *lock(&s.size),
        }
    }
}

impl Drop for SckCapture {
    fn drop(&mut self) {
        if let Some((stop, thread)) = self.watch.take() {
            drop(stop);
            let _ = thread.join();
        }
        self.shared.lose(None);
        let (sender, stopped) = sync_channel(1);
        let done = RcBlock::new(move |_: *mut NSError| {
            let _ = sender.try_send(Ok(()));
        });
        // SAFETY: a valid block. A stream already over answers with an error.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = wait_for(&stopped, "SCStream.stopCapture");
    }
}

fn failed(operation: &'static str, error: &NSError) -> CaptureError {
    CaptureError::Platform(PlatformError::System {
        operation,
        detail: format!("{} ({})", error.localizedDescription(), error.code()),
    })
}

fn start(stream: &SCStream) -> Result<(), CaptureError> {
    let (sender, started) = sync_channel(1);
    let done = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: null, or an object that is valid during the call.
        let answer = match unsafe { error.as_ref() } {
            Some(e) => Err(format!("{} ({})", e.localizedDescription(), e.code())),
            None => Ok(()),
        };
        let _ = sender.try_send(answer);
    });
    // SAFETY: a valid block.
    unsafe { stream.startCaptureWithCompletionHandler(Some(&done)) };
    Ok(wait_for(&started, "SCStream.startCapture")?)
}

/// ScreenCaptureKit does not always tell that a window was closed.
fn watch(target: CaptureTarget, shared: Arc<Shared>) -> Option<(Sender<()>, JoinHandle<()>)> {
    let (stop, stopped) = channel::<()>();
    let exists = move || match &target {
        CaptureTarget::Display(id) => display_geometry(id).is_some(),
        CaptureTarget::Window(id) => Desktop::window_exists(*id),
    };
    std::thread::Builder::new()
        .name("sck-watch".into())
        .spawn(move || {
            while stopped.recv_timeout(CHECK_PERIOD) == Err(RecvTimeoutError::Timeout) {
                if !exists() {
                    shared.lose(Some(EndReason::SourceLost));
                    return;
                }
            }
        })
        .ok()
        .map(|thread| (stop, thread))
}
