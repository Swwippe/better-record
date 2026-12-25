//! Recording devices on macOS: ScreenCaptureKit for what the computer plays,
//! an audio queue for a microphone. Both convert to our format themselves.

pub(crate) mod output;

use std::ffi::c_void;
use std::mem::MaybeUninit;
use std::ptr::NonNull;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel, sync_channel};

use block2::RcBlock;
use br_core::MonoTime;
use br_platform::PlatformError;
use br_platform::macos::{Source, find_source, wait_for};
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, class, define_class, msg_send};
use objc2_audio_toolbox::{
    AudioQueueAllocateBuffer, AudioQueueBufferRef, AudioQueueDispose, AudioQueueEnqueueBuffer, AudioQueueNewInput,
    AudioQueueRef, AudioQueueSetProperty, AudioQueueStart, kAudioQueueProperty_CurrentDevice,
};
use objc2_core_audio::{
    AudioConvertHostTimeToNanos, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, AudioObjectPropertyScope, AudioObjectPropertySelector, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyStreams, kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyDefaultOutputDevice,
    kAudioHardwarePropertyDevices, kAudioObjectPropertyElementMain, kAudioObjectPropertyName,
    kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput, kAudioObjectSystemObject,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioStreamBasicDescription, AudioStreamPacketDescription, AudioTimeStamp, AudioTimeStampFlags,
    kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFRetained, CFString};
use objc2_core_media::{CMBlockBuffer, CMSampleBuffer, CMTime};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType};

use crate::recorder::{Devices, Input, Packets};
use crate::{AudioError, Microphone, SAMPLE_RATE};

/// The microphone gives pieces of 10 ms, and has 64 of them to fill.
const PIECE: u32 = SAMPLE_RATE / 100;
const PIECES: usize = 64;

fn check(operation: &'static str, status: i32) -> Result<(), AudioError> {
    if status == 0 {
        Ok(())
    } else {
        Err(AudioError::System {
            operation,
            detail: format!("status {status}"),
        })
    }
}

impl From<PlatformError> for AudioError {
    fn from(e: PlatformError) -> Self {
        match e {
            PlatformError::ScreenRecordingDenied => Self::SystemSoundDenied,
            e => Self::System {
                operation: "recording the sound of the computer",
                detail: e.to_string(),
            },
        }
    }
}

fn address(selector: AudioObjectPropertySelector, scope: AudioObjectPropertyScope) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// The size in bytes of a property of `object`.
fn size_of_property(object: AudioObjectID, mut property: AudioObjectPropertyAddress) -> Option<u32> {
    let mut size = 0;
    // SAFETY: a valid address, and a place for the size.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&mut property),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    (status == 0).then_some(size)
}

/// Reads one number.
fn number(object: AudioObjectID, mut property: AudioObjectPropertyAddress) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4);
    // SAFETY: a valid address, and a place of 4 bytes, as announced.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut property),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    (status == 0 && value != 0).then_some(value)
}

fn text(object: AudioObjectID, selector: AudioObjectPropertySelector) -> Option<CFRetained<CFString>> {
    let mut property = address(selector, kAudioObjectPropertyScopeGlobal);
    let mut value: *mut CFString = std::ptr::null_mut();
    let mut size = size_of::<*mut CFString>() as u32;
    // SAFETY: a valid address, and a place for one object, as announced.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut property),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    let value = NonNull::new(value).filter(|_| status == 0)?;
    // SAFETY: a string that the caller of this property owns.
    Some(unsafe { CFRetained::from_raw(value) })
}

fn devices() -> Vec<AudioObjectID> {
    let mut property = address(kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal);
    let Some(mut size) = size_of_property(SYSTEM, property) else {
        return Vec::new();
    };
    let mut list = vec![0u32; size as usize / 4];
    let Some(to) = NonNull::new(list.as_mut_ptr()).filter(|_| size >= 4) else {
        return Vec::new();
    };
    // SAFETY: a valid address, and a place of `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM,
            NonNull::from(&mut property),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
            to.cast(),
        )
    };
    list.truncate(if status == 0 { size as usize / 4 } else { 0 });
    list
}

fn default_input() -> Option<AudioObjectID> {
    number(
        SYSTEM,
        address(
            kAudioHardwarePropertyDefaultInputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )
}

fn has_input(device: AudioObjectID) -> bool {
    size_of_property(
        device,
        address(kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput),
    )
    .is_some_and(|size| size > 0)
}

/// The microphones plugged in, the default one first.
pub fn microphones() -> Result<Vec<Microphone>, AudioError> {
    let default = default_input();
    let mut list: Vec<_> = devices()
        .into_iter()
        .filter(|&d| has_input(d))
        .filter_map(|d| {
            let id = text(d, kAudioDevicePropertyDeviceUID)?.to_string();
            Some(Microphone {
                name: text(d, kAudioObjectPropertyName).map_or_else(|| id.clone(), |n| n.to_string()),
                id,
                default: default == Some(d),
            })
        })
        .collect();
    list.sort_by_key(|m| !m.default);
    Ok(list)
}

/// Whether there is something to record the computer's sound from.
pub fn has_output() -> bool {
    number(
        SYSTEM,
        address(
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
        ),
    )
    .is_some()
}

struct Packet {
    time: Option<MonoTime>,
    /// Interleaved.
    samples: Vec<f32>,
}

/// The sound of this Mac.
pub(crate) struct CoreAudio;

impl Devices for CoreAudio {
    type Device = Device;

    fn new() -> Result<Self, AudioError> {
        Ok(Self)
    }

    fn open(&self, input: &Input) -> Result<Device, AudioError> {
        let (sender, packets) = channel();
        let (flow, uid) = match input {
            Input::System => (Flow::System(SystemSound::start(sender)?), None),
            Input::Microphone(id) => {
                let uid = microphone_uid(id.as_deref())?;
                (Flow::Microphone(Queue::start(&uid, sender)?), Some(uid))
            }
        };
        Ok(Device {
            _flow: flow,
            uid,
            packets,
        })
    }

    fn is_right(&self, input: &Input, device: &Device) -> bool {
        match input {
            // ScreenCaptureKit takes the sound before it goes to an output.
            Input::System => true,
            Input::Microphone(id) => {
                microphone_uid(id.as_deref()).is_ok_and(|now| device.uid.as_ref().is_some_and(|uid| **uid == *now))
            }
        }
    }
}

fn microphone_uid(id: Option<&str>) -> Result<CFRetained<CFString>, AudioError> {
    match id {
        None => default_input()
            .and_then(|d| text(d, kAudioDevicePropertyDeviceUID))
            .ok_or(AudioError::NoDevice("microphone")),
        Some(id) => devices()
            .into_iter()
            .filter(|&d| has_input(d))
            .filter_map(|d| text(d, kAudioDevicePropertyDeviceUID))
            .find(|uid| uid.to_string() == id)
            .ok_or(AudioError::NoDevice("such microphone")),
    }
}

/// Only kept, to go on.
enum Flow {
    System(#[expect(dead_code, reason = "stops when dropped")] SystemSound),
    Microphone(#[expect(dead_code, reason = "stops when dropped")] Queue),
}

pub(crate) struct Device {
    _flow: Flow,
    uid: Option<CFRetained<CFString>>,
    packets: Receiver<Packet>,
}

impl Packets for Device {
    fn packet(&mut self, _: usize, out: &mut Vec<f32>) -> Result<Option<Option<MonoTime>>, AudioError> {
        match self.packets.try_recv() {
            Ok(p) => {
                *out = p.samples;
                Ok(Some(p.time))
            }
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(AudioError::NoDevice("sound any more")),
        }
    }
}

struct Ears {
    /// Taken when the stream ends: the other side then knows.
    sender: std::sync::Mutex<Option<Sender<Packet>>>,
}

define_class!(
    // SAFETY: NSObject has no requirement for its subclasses, and this one
    // does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[name = "BetterRecordSound"]
    #[ivars = Ears]
    struct Sound;

    // SAFETY: NSObjectProtocol has no requirement.
    unsafe impl NSObjectProtocol for Sound {}

    // SAFETY: the method has the documented signature.
    unsafe impl SCStreamOutput for Sound {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Audio
                && let Some(packet) = stereo(sample)
                && let Ok(sender) = self.ivars().sender.lock()
                && let Some(sender) = &*sender
            {
                // The device is closed: the stream stops soon.
                let _ = sender.send(packet);
            }
        }
    }

    // SAFETY: the method has the documented signature.
    unsafe impl SCStreamDelegate for Sound {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            tracing::warn!("the sound ended: {} ({})", error.localizedDescription(), error.code());
            if let Ok(mut sender) = self.ivars().sender.lock() {
                sender.take();
            }
        }
    }
);

/// The start of an `AudioBufferList`, with room for one buffer per channel.
#[repr(C)]
struct Buffers {
    count: u32,
    list: [AudioBuffer; 2],
}

/// The samples of both channels, one after the other in time.
fn stereo(sample: &CMSampleBuffer) -> Option<Packet> {
    let mut buffers = MaybeUninit::<Buffers>::zeroed();
    let mut block: *mut CMBlockBuffer = std::ptr::null_mut();
    // SAFETY: a valid sample, room for two buffers as announced, and a place
    // for the memory that they point to.
    let status = unsafe {
        sample.audio_buffer_list_with_retained_block_buffer(
            std::ptr::null_mut(),
            buffers.as_mut_ptr().cast(),
            size_of::<Buffers>(),
            None,
            None,
            0,
            &raw mut block,
        )
    };
    // SAFETY: given to us by the call. Kept until the samples are copied.
    let _block = NonNull::new(block).map(|b| unsafe { CFRetained::from_raw(b) })?;
    if status != 0 {
        return None;
    }
    // SAFETY: zeroed, which is valid for these numbers and pointers, then filled.
    let buffers = unsafe { buffers.assume_init() };
    let samples = |b: &AudioBuffer| -> Option<Vec<f32>> {
        let data = NonNull::new(b.mData)?;
        // SAFETY: that many bytes, in memory that `_block` keeps.
        let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr().cast::<u8>(), b.mDataByteSize as usize) };
        Some(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_ne_bytes(*b))
                .collect(),
        )
    };
    let [first, second] = &buffers.list;
    let samples = match (buffers.count, first.mNumberChannels) {
        (2, _) => samples(first)?
            .into_iter()
            .zip(samples(second)?)
            .flat_map(|(l, r)| [l, r])
            .collect(),
        (1, 2) => samples(first)?,
        (1, 1) => samples(first)?.into_iter().flat_map(|v| [v, v]).collect(),
        _ => return None,
    };
    // SAFETY: a valid sample.
    let time = unsafe { sample.presentation_time_stamp() };
    // SAFETY: a plain conversion.
    let seconds = unsafe { time.seconds() };
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "checked")]
    let time = (seconds.is_finite() && seconds > 0.0).then(|| MonoTime::from_nanos((seconds * 1e9) as u64));
    Some(Packet { time, samples })
}

/// What the computer plays, whatever the output.
struct SystemSound {
    stream: Retained<SCStream>,
    /// The stream does not keep them.
    _output: Retained<Sound>,
    _queue: DispatchRetained<DispatchQueue>,
}

impl SystemSound {
    fn start(sender: Sender<Packet>) -> Result<Self, AudioError> {
        // Sound comes with a display, of which the smallest and slowest
        // picture is asked for.
        let (filter, _) = find_source(&Source::Display(None))?;
        // SAFETY: plain setters of an object that is only used here.
        #[expect(clippy::multiple_unsafe_ops_per_block, reason = "the same for all")]
        let configuration = unsafe {
            let c = SCStreamConfiguration::new();
            c.setWidth(2);
            c.setHeight(2);
            c.setMinimumFrameInterval(CMTime::new(10, 1));
            c.setCapturesAudio(true);
            c.setSampleRate(isize::try_from(SAMPLE_RATE).unwrap_or(48_000));
            c.setChannelCount(2);
            c
        };
        let output = Sound::alloc().set_ivars(Ears {
            sender: std::sync::Mutex::new(Some(sender)),
        });
        // SAFETY: the designated initializer of NSObject.
        let output: Retained<Sound> = unsafe { msg_send![super(output), init] };
        let queue = DispatchQueue::new("better-record.sound", None);
        // SAFETY: valid objects; the delegate is kept as long as the stream.
        let stream = unsafe {
            SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &configuration,
                Some(ProtocolObject::from_ref(&*output)),
            )
        };
        // Without a listener for the picture, the system complains each time.
        for kind in [SCStreamOutputType::Audio, SCStreamOutputType::Screen] {
            // SAFETY: the output is kept as long as the stream.
            unsafe {
                stream.addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    kind,
                    Some(&queue),
                )
            }
            .map_err(|e| AudioError::System {
                operation: "SCStream.addStreamOutput",
                detail: e.localizedDescription().to_string(),
            })?;
        }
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
        wait_for(&started, "SCStream.startCapture")?;
        Ok(Self {
            stream,
            _output: output,
            _queue: queue,
        })
    }
}

impl Drop for SystemSound {
    fn drop(&mut self) {
        let (sender, stopped) = sync_channel(1);
        let done = RcBlock::new(move |_: *mut NSError| {
            let _ = sender.try_send(Ok(()));
        });
        // SAFETY: a valid block. A stream already over answers with an error.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        let _ = wait_for(&stopped, "SCStream.stopCapture");
    }
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

/// Whether the user refused the microphone. When not asked yet, the system
/// asks at the start of the queue.
fn microphone_denied() -> bool {
    let sound = NSString::from_str("soun");
    // SAFETY: a class method of a framework that is linked above, which takes
    // the constant `AVMediaTypeAudio` and gives an NSInteger.
    let status: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: &*sound] };
    // Restricted or denied.
    matches!(status, 1 | 2)
}

/// A microphone, in mono.
struct Queue {
    queue: AudioQueueRef,
    sender: *mut Sender<Packet>,
}

impl Queue {
    fn start(uid: &CFString, sender: Sender<Packet>) -> Result<Self, AudioError> {
        if microphone_denied() {
            return Err(AudioError::MicrophoneDenied);
        }
        let mut format = AudioStreamBasicDescription {
            mSampleRate: f64::from(SAMPLE_RATE),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 1,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let sender = Box::into_raw(Box::new(sender));
        let mut queue: AudioQueueRef = std::ptr::null_mut();
        // SAFETY: a valid format and place for the queue; the sender is freed
        // after the queue.
        let status = unsafe {
            AudioQueueNewInput(
                NonNull::from(&mut format),
                Some(on_sound),
                sender.cast(),
                None,
                None,
                0,
                NonNull::from(&mut queue),
            )
        };
        // From here on, dropping it frees both.
        let this = Self { queue, sender };
        check("AudioQueueNewInput", status)?;
        let mut device: *const CFString = uid;
        // SAFETY: a string, given by the address of its reference.
        check("choosing the microphone", unsafe {
            AudioQueueSetProperty(
                queue,
                kAudioQueueProperty_CurrentDevice,
                NonNull::from(&mut device).cast(),
                size_of::<*const CFString>() as u32,
            )
        })?;
        for _ in 0..PIECES {
            let mut buffer: AudioQueueBufferRef = std::ptr::null_mut();
            // SAFETY: a valid queue, and a place for the buffer.
            check("AudioQueueAllocateBuffer", unsafe {
                AudioQueueAllocateBuffer(queue, PIECE * 4, NonNull::from(&mut buffer))
            })?;
            // SAFETY: a buffer of this queue.
            check("AudioQueueEnqueueBuffer", unsafe {
                AudioQueueEnqueueBuffer(queue, buffer, 0, std::ptr::null())
            })?;
        }
        // SAFETY: a valid queue, started now.
        check("AudioQueueStart", unsafe { AudioQueueStart(queue, std::ptr::null()) })?;
        Ok(this)
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        if !self.queue.is_null() {
            // SAFETY: a valid queue, not used any more. This waits for the
            // callback, and frees the buffers.
            let _ = unsafe { AudioQueueDispose(self.queue, true) };
        }
        // SAFETY: made by `Box::into_raw`; the queue that knew it is gone.
        drop(unsafe { Box::from_raw(self.sender) });
    }
}

unsafe extern "C-unwind" fn on_sound(
    sender: *mut c_void,
    queue: AudioQueueRef,
    buffer: AudioQueueBufferRef,
    start: NonNull<AudioTimeStamp>,
    _: u32,
    _: *const AudioStreamPacketDescription,
) {
    // SAFETY: valid during the call.
    let start = unsafe { start.as_ref() };
    // SAFETY: valid during the call.
    let content = unsafe { &*buffer };
    // SAFETY: that many bytes were filled.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            content.mAudioData.as_ptr().cast::<u8>(),
            content.mAudioDataByteSize as usize,
        )
    };
    let time = start.mFlags.contains(AudioTimeStampFlags::HostTimeValid).then(|| {
        // SAFETY: a plain conversion.
        MonoTime::from_nanos(unsafe { AudioConvertHostTimeToNanos(start.mHostTime) })
    });
    let samples = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_ne_bytes(*b))
        .collect();
    // SAFETY: the sender given to the queue, which outlives it.
    let sender = unsafe { &*sender.cast::<Sender<Packet>>() };
    // The device is closed: the queue stops soon.
    let _ = sender.send(Packet { time, samples });
    // SAFETY: the same buffer, to be filled again. Fails while stopping.
    let _ = unsafe { AudioQueueEnqueueBuffer(queue, buffer, 0, std::ptr::null()) };
}
