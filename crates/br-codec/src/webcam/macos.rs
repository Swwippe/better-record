//! Webcams through AVFoundation: built-in, plugged in, an iPhone nearby, and
//! virtual ones.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, channel, sync_channel};
use std::time::Duration;

use block2::RcBlock;
use br_core::{MonoTime, PhysicalSize};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceInput, AVCaptureOutput,
    AVCaptureSession, AVCaptureSessionPreset1280x720, AVCaptureSessionPreset1920x1080, AVCaptureSessionPresetHigh,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType, AVMediaTypeVideo,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetHeight, CVPixelBufferGetWidth, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString};

use super::{Device, PictureSource, WebcamInfo, plausible};
use crate::CodecError;

/// Pictures waiting for the encoder; a new one is dropped when it is full.
const CHANNEL_CAPACITY: usize = 2;
/// Cameras film at this rate unless asked otherwise.
const FPS: u32 = 30;
/// Turning on, an iPhone included.
const FIRST_PICTURE: Duration = Duration::from_secs(12);
/// A camera that gives nothing for this long is gone.
const SILENCE: Duration = Duration::from_secs(4);
/// For the user to answer the system's question.
const ANSWER: Duration = Duration::from_secs(120);

fn video() -> Result<&'static AVMediaType, CodecError> {
    // SAFETY: a constant of the system.
    unsafe { AVMediaTypeVideo }.ok_or(CodecError::Unsupported("no camera support"))
}

/// The cameras there are. Does not turn them on, and needs no permission.
pub fn webcams() -> Result<Vec<WebcamInfo>, CodecError> {
    let media = video()?;
    // Its replacement wants the kinds of camera to look for, and the kind for
    // external ones does not exist before macOS 14.
    #[expect(deprecated, reason = "see above")]
    // SAFETY: a valid media type.
    let devices = unsafe { AVCaptureDevice::devicesWithMediaType(media) };
    Ok(devices
        .iter()
        .map(|d| {
            // SAFETY: plain property.
            let id = unsafe { d.uniqueID() };
            // SAFETY: plain property.
            let name = unsafe { d.localizedName() };
            WebcamInfo {
                id: id.to_string(),
                name: name.to_string(),
            }
        })
        .collect())
}

/// Asks the user whether the camera may be used, the first time; waits for
/// the answer.
pub fn ask_permission() -> Result<(), CodecError> {
    let media = video()?;
    // SAFETY: a valid media type.
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) };
    let allowed = if status == AVAuthorizationStatus::NotDetermined {
        let (tx, rx) = channel();
        let answered = RcBlock::new(move |yes: Bool| {
            // Nobody waits any more after `ANSWER`.
            let _ = tx.send(yes.as_bool());
        });
        // SAFETY: a valid media type and block. The application says why it
        // wants the camera in its Info.plist.
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &answered) };
        rx.recv_timeout(ANSWER).unwrap_or(false)
    } else {
        status == AVAuthorizationStatus::Authorized
    };
    if allowed { Ok(()) } else { Err(CodecError::CameraDenied) }
}

/// Turns on the camera `id` (from [`webcams`]).
pub fn open_webcam(id: &str, _: Device) -> Result<Box<dyn PictureSource>, CodecError> {
    Ok(Box::new(Webcam::open(id)?))
}

struct Picture {
    pixels: CFRetained<CVPixelBuffer>,
    time: MonoTime,
}

// SAFETY: a pixel buffer is a reference-counted object made to go from the
// capture queue to others, and nothing writes to it any more.
unsafe impl Send for Picture {}

define_class!(
    // SAFETY: NSObject has no requirement for its subclasses, and this one
    // does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[name = "BetterRecordCamera"]
    #[ivars = SyncSender<Picture>]
    #[derive(Debug)]
    struct Pictures;

    // SAFETY: NSObjectProtocol has no requirement.
    unsafe impl NSObjectProtocol for Pictures {}

    // SAFETY: the method has the documented signature.
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Pictures {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn output(&self, _output: &AVCaptureOutput, sample: &CMSampleBuffer, _connection: &AVCaptureConnection) {
            // SAFETY: a valid sample.
            let Some(pixels) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            // SAFETY: as above.
            let time = unsafe { sample.presentation_time_stamp() };
            // Full: the encoder is behind, and this picture is left out.
            let _ = self.ivars().try_send(Picture {
                pixels,
                time: plausible(host_time(time)),
            });
        }
    }
);

impl Pictures {
    fn new(sender: SyncSender<Picture>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(sender);
        // SAFETY: the designated initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

fn host_time(time: CMTime) -> Option<MonoTime> {
    // SAFETY: a plain conversion.
    let seconds = unsafe { time.seconds() };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "checked")]
    let nanos = (seconds * 1e9) as u64;
    (seconds.is_finite() && seconds > 0.0).then(|| MonoTime::from_nanos(nanos))
}

struct Webcam {
    session: Retained<AVCaptureSession>,
    output: Retained<AVCaptureVideoDataOutput>,
    /// The output only borrows it.
    _delegate: Retained<Pictures>,
    _queue: DispatchRetained<DispatchQueue>,
    pictures: Receiver<Picture>,
    current: Picture,
    size: PhysicalSize,
}

fn size(pixels: &CVPixelBuffer) -> PhysicalSize {
    let side = |v: usize| u32::try_from(v).unwrap_or(0);
    PhysicalSize::new(
        side(CVPixelBufferGetWidth(pixels)),
        side(CVPixelBufferGetHeight(pixels)),
    )
}

impl Webcam {
    fn open(id: &str) -> Result<Self, CodecError> {
        // SAFETY: a valid string.
        let device = unsafe { AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)) }
            .ok_or_else(|| CodecError::Webcam("the camera is no longer there".into()))?;
        // SAFETY: a valid device.
        let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
            .map_err(|e| CodecError::Webcam(e.localizedDescription().to_string()))?;
        // SAFETY: plain constructor.
        let session = unsafe { AVCaptureSession::new() };
        // SAFETY: a valid input.
        if !unsafe { session.canAddInput(&input) } {
            return Err(CodecError::Webcam("the camera cannot be used now".into()));
        }
        // SAFETY: checked just above.
        unsafe { session.addInput(&input) };
        // SAFETY: a constant of the system.
        let full = unsafe { AVCaptureSessionPreset1920x1080 };
        // SAFETY: a constant of the system.
        let smaller = unsafe { AVCaptureSessionPreset1280x720 };
        // SAFETY: a constant of the system.
        let best = unsafe { AVCaptureSessionPresetHigh };
        for preset in [full, smaller, best] {
            // SAFETY: a valid preset.
            if unsafe { session.canSetSessionPreset(preset) } {
                // SAFETY: checked just above.
                unsafe { session.setSessionPreset(preset) };
                break;
            }
        }

        // SAFETY: plain constructor.
        let output = unsafe { AVCaptureVideoDataOutput::new() };
        // SAFETY: a constant of the system.
        let format_key: &CFString = unsafe { kCVPixelBufferPixelFormatTypeKey };
        // SAFETY: CFString and NSString are the same object to the system.
        let format_key: &NSString = unsafe { &*std::ptr::from_ref(format_key).cast::<NSString>() };
        let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        let format: &AnyObject = &format;
        let settings = NSDictionary::from_slices(&[format_key], &[format]);
        // SAFETY: the documented key, with a number.
        unsafe { output.setVideoSettings(Some(&settings)) };
        // SAFETY: plain setter.
        unsafe { output.setAlwaysDiscardsLateVideoFrames(true) };
        let (sender, pictures) = sync_channel(CHANNEL_CAPACITY);
        let delegate = Pictures::new(sender);
        let queue = DispatchQueue::new("better-record.camera", None);
        // SAFETY: a serial queue, and a delegate kept as long as the output.
        unsafe { output.setSampleBufferDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue)) };
        // SAFETY: a valid output.
        if !unsafe { session.canAddOutput(&output) } {
            return Err(CodecError::Webcam("the camera gives no picture".into()));
        }
        // SAFETY: checked just above.
        unsafe { session.addOutput(&output) };
        // SAFETY: a session with an input and an output. It turns the camera on
        // and waits for it, which this thread may do.
        unsafe { session.startRunning() };
        // Its size is only known now.
        let Ok(current) = pictures.recv_timeout(FIRST_PICTURE) else {
            // SAFETY: plain call.
            unsafe { session.stopRunning() };
            return Err(CodecError::Webcam("the camera gives no picture".into()));
        };
        let size = size(&current.pixels);
        tracing::info!("camera: {size:?}");
        Ok(Self {
            session,
            output,
            _delegate: delegate,
            _queue: queue,
            pictures,
            current,
            size,
        })
    }
}

impl PictureSource for Webcam {
    fn size(&self) -> PhysicalSize {
        self.size
    }

    fn fps(&self) -> u32 {
        FPS
    }

    fn next_picture(&mut self) -> Result<Option<(&CVPixelBuffer, MonoTime)>, CodecError> {
        match self.pictures.recv_timeout(SILENCE) {
            Ok(picture) => {
                self.current = picture;
                Ok(Some((&self.current.pixels, self.current.time)))
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                Err(CodecError::Webcam("the camera gives nothing any more".into()))
            }
        }
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // SAFETY: plain call; waits until the camera is off.
        unsafe { self.session.stopRunning() };
        // SAFETY: no delegate, so no picture is on its way to it any more.
        unsafe { self.output.setSampleBufferDelegate_queue(None, None) };
    }
}
