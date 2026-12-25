//! H.264 with VideoToolbox: Apple's media engine, or the processor when there
//! is none (virtual machines).
//!
//! The encoder takes the captured picture where it is, without a copy. One of
//! another size (a window that was resized) is fitted inside the video, with
//! black bars, by VideoToolbox.

mod decoder;

use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use block2::RcBlock;
use br_core::{MediaTime, MonoTime, PhysicalSize};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFBooleanTrue};
use objc2_core_media::{
    CMFormatDescription, CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid,
    kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    kCVImageBufferColorPrimaries_ITU_R_709_2, kCVImageBufferTransferFunction_ITU_R_709_2,
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelFormatType_32BGRA,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionCopyProperty, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxFrameDelayCount, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_PixelTransferProperties, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_Quality, kVTCompressionPropertyKey_RealTime, kVTCompressionPropertyKey_TransferFunction,
    kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTPixelTransferPropertyKey_ScalingMode,
    kVTProfileLevel_H264_High_AutoLevel, kVTScalingMode_Letterbox,
    kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder,
};

pub use decoder::{VideoReader, VideoToolboxDecoder};

use crate::{
    CodecError, Converter, EncodedPacket, EncoderConfig, EncoderInfo, EncoderPreference, EncoderStats, RateControl,
    Submitted, h264, nv12,
};

/// Pictures inside the encoder. The capture has eight in all.
const IN_FLIGHT: usize = 4;
/// Media times are in nanoseconds.
const TIMESCALE: i32 = 1_000_000_000;

#[derive(Debug, Default)]
struct Shared {
    in_flight: AtomicUsize,
    submitted: AtomicU64,
    dropped: AtomicU64,
    skipped: AtomicU64,
    adjusted: AtomicU64,
    packets: AtomicU64,
    keyframes: AtomicU64,
    forced_keyframes: AtomicU64,
    bytes: AtomicU64,
}

/// What VideoToolbox calls for each picture, on a thread of its own.
type Handler = RcBlock<dyn Fn(i32, VTEncodeInfoFlags, *mut CMSampleBuffer)>;

pub struct VideoToolboxEncoder {
    session: CFRetained<VTCompressionSession>,
    handler: Handler,
    packets: Receiver<Result<EncodedPacket, CodecError>>,
    /// A failure met while reading the packets.
    failure: Option<CodecError>,
    force_keyframe: CFRetained<CFDictionary<CFString, CFType>>,
    keyframe_interval: MediaTime,
    last_keyframe: Option<MediaTime>,
    info: EncoderInfo,
    shared: Arc<Shared>,
    origin: MonoTime,
    last_time: Option<MediaTime>,
}

// SAFETY: a compression session may be used from any thread, one at a time,
// and the handler only holds things that are `Send` and `Sync`.
unsafe impl Send for VideoToolboxEncoder {}

impl std::fmt::Debug for VideoToolboxEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoToolboxEncoder")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

fn check(operation: &'static str, status: i32) -> Result<(), CodecError> {
    if status == 0 {
        Ok(())
    } else {
        Err(CodecError::VideoToolbox { operation, status })
    }
}

fn dictionary(key: &CFString, value: &CFType) -> CFRetained<CFDictionary<CFString, CFType>> {
    CFDictionary::from_slices(&[key], &[value])
}

fn truth(value: bool) -> &'static CFType {
    CFBoolean::new(value).as_ref()
}

fn set(session: &VTCompressionSession, key: &CFString, value: &CFType) -> i32 {
    // SAFETY: each caller gives a value of the documented type for the key.
    unsafe { VTSessionSetProperty(session.as_ref(), key, Some(value)) }
}

fn create(size: PhysicalSize, hardware: bool) -> Result<CFRetained<VTCompressionSession>, CodecError> {
    let side = |v: u32| i32::try_from(v).map_err(|_| CodecError::Unsupported("a video this large"));
    // SAFETY: a constant of the system.
    let key = unsafe { kVTVideoEncoderSpecification_EnableHardwareAcceleratedVideoEncoder };
    let specification = dictionary(key, truth(hardware));
    let mut session = std::ptr::null_mut();
    // SAFETY: a valid specification and place for the result; no callback,
    // since each picture comes with a handler.
    let status = unsafe {
        VTCompressionSession::create(
            None,
            side(size.width)?,
            side(size.height)?,
            kCMVideoCodecType_H264,
            Some(specification.as_ref()),
            None,
            None,
            None,
            std::ptr::null_mut(),
            NonNull::from(&mut session),
        )
    };
    check("VTCompressionSessionCreate", status)?;
    let session = NonNull::new(session).ok_or_else(|| CodecError::NoEncoder("VideoToolbox gave none".into()))?;
    // SAFETY: created above, and owned by us.
    Ok(unsafe { CFRetained::from_raw(session) })
}

/// The settings that the recording relies on, then the ones that only help.
fn configure(session: &VTCompressionSession, config: &EncoderConfig) -> Result<RateControl, CodecError> {
    let number = |v: u32| CFNumber::new_i64(v.into());
    // SAFETY: constants of the system.
    unsafe {
        check(
            "no B-frames",
            set(session, kVTCompressionPropertyKey_AllowFrameReordering, truth(false)),
        )?;
        check(
            "the profile",
            set(
                session,
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_High_AutoLevel,
            ),
        )?;
        let letterbox = dictionary(kVTPixelTransferPropertyKey_ScalingMode, kVTScalingMode_Letterbox);
        for (name, key, value) in [
            ("real time", kVTCompressionPropertyKey_RealTime, truth(true)),
            (
                "the frame rate",
                kVTCompressionPropertyKey_ExpectedFrameRate,
                number(config.fps).as_ref(),
            ),
            (
                "the keyframes",
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                number(config.gop_frames()).as_ref(),
            ),
            (
                "the primaries",
                kVTCompressionPropertyKey_ColorPrimaries,
                kCVImageBufferColorPrimaries_ITU_R_709_2.as_ref(),
            ),
            (
                "the transfer function",
                kVTCompressionPropertyKey_TransferFunction,
                kCVImageBufferTransferFunction_ITU_R_709_2.as_ref(),
            ),
            (
                "the matrix",
                kVTCompressionPropertyKey_YCbCrMatrix,
                kCVImageBufferYCbCrMatrix_ITU_R_709_2.as_ref(),
            ),
            (
                "the scaling",
                kVTCompressionPropertyKey_PixelTransferProperties,
                letterbox.as_ref(),
            ),
        ] {
            let status = set(session, key, value);
            if status != 0 {
                tracing::warn!("VideoToolbox refused {name}: {status}");
            }
        }
        // The same quality for every picture: only Apple's own chips do that.
        let quality = CFNumber::new_f64(f64::from(config.quality.clamp(1, 100)) / 100.0);
        if set(session, kVTCompressionPropertyKey_Quality, &quality) == 0 {
            return Ok(RateControl::Quality {
                quality: config.quality,
            });
        }
        let bitrate = config.effective_bitrate();
        let status = set(session, kVTCompressionPropertyKey_AverageBitRate, &number(bitrate));
        Ok(if status == 0 {
            RateControl::UnconstrainedVbr { bitrate }
        } else {
            RateControl::EncoderDefault
        })
    }
}

fn is_hardware(session: &VTCompressionSession) -> bool {
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: a constant key, and a place for one object, which we then own.
    let status = unsafe {
        VTSessionCopyProperty(
            session.as_ref(),
            kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
            None,
            (&raw mut value).cast(),
        )
    };
    let Some(value) = NonNull::new(value.cast_mut()).filter(|_| status == 0) else {
        return false;
    };
    // SAFETY: copied for us by the call above.
    let value = unsafe { CFRetained::from_raw(value) };
    value.downcast_ref::<CFBoolean>().is_some_and(CFBoolean::as_bool)
}

impl VideoToolboxEncoder {
    /// Starts an encoder for frames of `config.source_size`, with times from
    /// `origin`.
    pub fn new(config: &EncoderConfig, origin: MonoTime) -> Result<Self, CodecError> {
        let size = nv12::encoded_size(config.source_size);
        if size.width < 16 || size.height < 16 {
            return Err(CodecError::Unsupported("source smaller than 16x16 pixels"));
        }
        let session = create(size, config.preference == EncoderPreference::HardwareFirst)?;
        let rate_control = configure(&session, config)?;
        // SAFETY: a valid session. Its start-up time is not part of the recording.
        check("VTCompressionSessionPrepareToEncodeFrames", unsafe {
            session.prepare_to_encode_frames()
        })?;
        let hardware = is_hardware(&session);
        tracing::info!("H.264 encoder: VideoToolbox, hardware: {hardware}");
        if !hardware {
            let held = CFNumber::new_i64(i64::try_from(IN_FLIGHT - 1).unwrap_or(1));
            // SAFETY: a constant of the system.
            let status = set(&session, unsafe { kVTCompressionPropertyKey_MaxFrameDelayCount }, &held);
            if status != 0 {
                tracing::warn!("VideoToolbox refused a limit on the pictures it keeps: {status}");
            }
        }
        let (sender, packets) = channel();
        let shared = Arc::new(Shared::default());
        // SAFETY: a constant of the system.
        let key = unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame };
        // SAFETY: the same.
        let yes = unsafe { kCFBooleanTrue };
        Ok(Self {
            handler: handler(sender, Arc::clone(&shared)),
            session,
            packets,
            failure: None,
            force_keyframe: dictionary(key, yes.map_or_else(|| truth(true), AsRef::as_ref)),
            keyframe_interval: MediaTime::from_nanos(
                i64::try_from(config.keyframe_interval.as_nanos()).unwrap_or(i64::MAX),
            ),
            last_keyframe: None,
            info: EncoderInfo {
                name: "VideoToolbox".into(),
                hardware,
                adapter_luid: None,
                gpu_input: true,
                asynchronous: true,
                converter: Converter::VideoProcessor,
                encoded_size: size,
                rate_control,
                gop_frames: config.gop_frames(),
                b_frames_disabled: true,
            },
            shared,
            origin,
            last_time: None,
        })
    }

    pub fn info(&self) -> &EncoderInfo {
        &self.info
    }

    /// Sets the segment origin that frame times are measured from. Only
    /// before the first frame.
    pub fn set_origin(&mut self, origin: MonoTime) -> Result<(), CodecError> {
        if self.last_time.is_some() {
            return Err(CodecError::Unsupported(
                "the origin cannot change after the first frame",
            ));
        }
        self.origin = origin;
        Ok(())
    }

    /// The software encoder may keep pictures back to compare them with the
    /// next ones, which then never find a place: it is made to give them.
    fn make_room(&self) -> Result<(), CodecError> {
        if self.info.hardware || self.shared.in_flight.load(Ordering::Acquire) < IN_FLIGHT {
            return Ok(());
        }
        // SAFETY: an invalid time means all of them.
        check("VTCompressionSessionCompleteFrames", unsafe {
            self.session.complete_frames(kCMTimeInvalid)
        })
    }

    /// Queues `picture`. If a graphics card is behind, the frame is dropped
    /// and counted. The software encoder makes the caller wait instead.
    pub fn encode(&mut self, picture: &CVPixelBuffer, pts: MonoTime) -> Result<Submitted, CodecError> {
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        let mut time = pts.media_time_since(self.origin);
        if time.is_negative() {
            self.shared.skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Submitted::SkippedBeforeOrigin);
        }
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        self.make_room()?;
        if self.shared.in_flight.load(Ordering::Acquire) >= IN_FLIGHT {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            return Ok(Submitted::DroppedNoSlot);
        }
        if let Some(last) = self.last_time
            && time <= last
        {
            // The container needs increasing times.
            time = MediaTime::from_nanos(last.as_nanos() + 100);
            self.shared.adjusted.fetch_add(1, Ordering::Relaxed);
        }
        // Frames only come when something changes: the period in frames is
        // not one in seconds.
        let due = self
            .last_keyframe
            .is_none_or(|k| time.as_nanos() - k.as_nanos() >= self.keyframe_interval.as_nanos());
        self.shared.in_flight.fetch_add(1, Ordering::AcqRel);
        // SAFETY: a plain conversion.
        let time_stamp = unsafe { CMTime::new(time.as_nanos(), TIMESCALE) };
        // SAFETY: a valid picture, which VideoToolbox keeps as long as it
        // needs, and a handler that lives as long as the session.
        let status = unsafe {
            self.session.encode_frame_with_output_handler(
                picture,
                time_stamp,
                kCMTimeInvalid,
                due.then(|| (*self.force_keyframe).as_ref()),
                std::ptr::null_mut(),
                RcBlock::as_ptr(&self.handler),
            )
        };
        if status != 0 {
            // The handler is not called then.
            self.shared.in_flight.fetch_sub(1, Ordering::AcqRel);
            return Err(CodecError::VideoToolbox {
                operation: "VTCompressionSessionEncodeFrame",
                status,
            });
        }
        if due {
            if self.last_keyframe.is_some() {
                self.shared.forced_keyframes.fetch_add(1, Ordering::Relaxed);
            }
            self.last_keyframe = Some(time);
        }
        self.last_time = Some(time);
        Ok(Submitted::Queued)
    }

    /// Queues the BGRX picture `pixels`, `valid` large, with rows `stride`
    /// bytes apart, for work without a deadline (export): waits for the
    /// encoder instead of dropping the frame. `Ok(false)` if `cancelled` said
    /// so meanwhile. `time` is from the origin.
    pub fn encode_waiting(
        &mut self,
        pixels: &[u8],
        stride: usize,
        valid: PhysicalSize,
        time: MediaTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, CodecError> {
        if time.is_negative() || self.last_time.is_some_and(|last| time <= last) {
            return Err(CodecError::Unsupported("frame times must increase"));
        }
        self.make_room()?;
        while self.shared.in_flight.load(Ordering::Acquire) >= IN_FLIGHT {
            if cancelled() {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let picture = pixel_buffer(pixels, stride, valid)?;
        let since = u64::try_from(time.as_nanos()).unwrap_or(0);
        let pts = MonoTime::from_nanos(self.origin.as_nanos() + since);
        Ok(self.encode(&picture, pts)? == Submitted::Queued)
    }

    /// Packets produced so far, in order. A failure stops them, and is given
    /// by the next call to [`encode`](Self::encode) or [`finish`](Self::finish).
    pub fn packets(&mut self) -> impl Iterator<Item = EncodedPacket> + use<> {
        let mut ready = Vec::new();
        while self.failure.is_none() {
            match self.packets.try_recv() {
                Ok(Ok(packet)) => ready.push(packet),
                Ok(Err(e)) => self.failure = Some(e),
                Err(_) => break,
            }
        }
        ready.into_iter()
    }

    pub fn stats(&self) -> EncoderStats {
        let s = &self.shared;
        EncoderStats {
            submitted: s.submitted.load(Ordering::Relaxed),
            dropped_no_slot: s.dropped.load(Ordering::Relaxed),
            skipped_before_origin: s.skipped.load(Ordering::Relaxed),
            timestamp_adjustments: s.adjusted.load(Ordering::Relaxed),
            packets: s.packets.load(Ordering::Relaxed),
            keyframes: s.keyframes.load(Ordering::Relaxed),
            forced_keyframes: s.forced_keyframes.load(Ordering::Relaxed),
            bytes: s.bytes.load(Ordering::Relaxed),
            stream_changes: 0,
            surfaces_leaked: s.in_flight.load(Ordering::Acquire) as u64,
        }
    }

    /// Encodes everything queued so far, and returns the remaining packets.
    pub fn finish(mut self) -> Result<(Vec<EncodedPacket>, EncoderStats), CodecError> {
        // SAFETY: an invalid time means all of them; every handler has been
        // called when this returns.
        let status = unsafe { self.session.complete_frames(kCMTimeInvalid) };
        let packets = self.packets().collect();
        if let Some(e) = self.failure.take() {
            return Err(e);
        }
        check("VTCompressionSessionCompleteFrames", status)?;
        Ok((packets, self.stats()))
    }
}

impl Drop for VideoToolboxEncoder {
    fn drop(&mut self) {
        // SAFETY: nothing uses the session after this.
        unsafe { self.session.invalidate() };
    }
}

/// A copy of the BGRX picture `pixels`, for VideoToolbox.
fn pixel_buffer(pixels: &[u8], stride: usize, size: PhysicalSize) -> Result<CFRetained<CVPixelBuffer>, CodecError> {
    let (width, height) = (size.width as usize, size.height as usize);
    if size.is_empty() || stride < width * 4 || pixels.len() < stride * (height - 1) + width * 4 {
        return Err(CodecError::Unsupported("invalid frame size for conversion"));
    }
    let mut buffer = std::ptr::null_mut();
    // SAFETY: a valid place for the result.
    let status = unsafe {
        CVPixelBufferCreate(
            None,
            width,
            height,
            kCVPixelFormatType_32BGRA,
            None,
            NonNull::from(&mut buffer),
        )
    };
    check("CVPixelBufferCreate", status)?;
    let buffer = NonNull::new(buffer).ok_or(CodecError::Unsupported("no memory for a picture"))?;
    // SAFETY: created above, and owned by us.
    let buffer = unsafe { CFRetained::from_raw(buffer) };
    let flags = CVPixelBufferLockFlags(0);
    // SAFETY: a valid buffer, unlocked below.
    check("CVPixelBufferLockBaseAddress", unsafe {
        CVPixelBufferLockBaseAddress(&buffer, flags)
    })?;
    let to = CVPixelBufferGetBaseAddress(&buffer).cast::<u8>();
    let to_stride = CVPixelBufferGetBytesPerRow(&buffer);
    if !to.is_null() && to_stride >= width * 4 {
        for (row, from) in pixels.chunks(stride).take(height).enumerate() {
            // SAFETY: `row` is within the `height` rows of the locked buffer.
            let to = unsafe { to.add(row * to_stride) };
            // SAFETY: both rows are at least `width * 4` bytes long.
            unsafe { std::ptr::copy_nonoverlapping(from.as_ptr(), to, width * 4) };
        }
    }
    // SAFETY: locked above with the same flags.
    check("CVPixelBufferUnlockBaseAddress", unsafe {
        CVPixelBufferUnlockBaseAddress(&buffer, flags)
    })?;
    if to.is_null() {
        return Err(CodecError::Unsupported("a picture without memory"));
    }
    Ok(buffer)
}

fn handler(sender: Sender<Result<EncodedPacket, CodecError>>, shared: Arc<Shared>) -> Handler {
    RcBlock::new(
        move |status: i32, flags: VTEncodeInfoFlags, sample: *mut CMSampleBuffer| {
            shared.in_flight.fetch_sub(1, Ordering::AcqRel);
            // SAFETY: null, or a sample that is valid during the call.
            let sample = unsafe { sample.as_ref() };
            let packet = match (check("encoding a picture", status), sample) {
                (Err(e), _) => Err(e),
                (Ok(()), Some(sample)) if !flags.contains(VTEncodeInfoFlags::FrameDropped) => packet(sample),
                // VideoToolbox left the picture out to keep up.
                (Ok(()), _) => {
                    shared.dropped.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            };
            if let Ok(p) = &packet {
                shared.packets.fetch_add(1, Ordering::Relaxed);
                shared.bytes.fetch_add(p.data.len() as u64, Ordering::Relaxed);
                shared.keyframes.fetch_add(p.keyframe.into(), Ordering::Relaxed);
            }
            // The front end may be gone.
            let _ = sender.send(packet);
        },
    )
}

/// The sample in the form that the muxer takes.
fn packet(sample: &CMSampleBuffer) -> Result<EncodedPacket, CodecError> {
    let missing = |what: &str| CodecError::WorkerStopped(format!("VideoToolbox gave a picture without {what}"));
    // SAFETY: a valid sample.
    let block = unsafe { sample.data_buffer() }.ok_or_else(|| missing("data"))?;
    // SAFETY: a valid sample.
    let format = unsafe { sample.format_description() }.ok_or_else(|| missing("a format"))?;
    // SAFETY: a valid block.
    let mut avcc = vec![0u8; unsafe { block.data_length() }];
    if let Some(to) = NonNull::new(avcc.as_mut_ptr()).filter(|_| !avcc.is_empty()) {
        // SAFETY: there is room for the whole block.
        check("CMBlockBufferCopyDataBytes", unsafe {
            block.copy_data_bytes(0, avcc.len(), to.cast())
        })?;
    }
    let (sps, length_size) = parameter_set(&format, 0)?;
    let mut data = Vec::with_capacity(avcc.len() + 128);
    h264::length_prefixed_to_annex_b(&avcc, length_size, &mut data)?;
    let keyframe = h264::is_idr(&data);
    if keyframe {
        let (pps, _) = parameter_set(&format, 1)?;
        let mut whole = Vec::with_capacity(data.len() + 128);
        for unit in [sps, pps] {
            whole.extend_from_slice(&[0, 0, 0, 1]);
            whole.extend_from_slice(&unit);
        }
        whole.append(&mut data);
        data = whole;
    }
    // SAFETY: a valid sample.
    let time = unsafe { sample.presentation_time_stamp() };
    // The time given with the picture, in the same unit.
    let pts = MediaTime::from_nanos(time.value);
    Ok(EncodedPacket {
        pts,
        dts: pts,
        keyframe,
        data,
    })
}

/// A parameter set, and the size of the lengths in front of the units.
fn parameter_set(format: &CMFormatDescription, index: usize) -> Result<(Vec<u8>, usize), CodecError> {
    let (mut start, mut size, mut length_size) = (std::ptr::null(), 0, 0);
    // SAFETY: a valid description of an H.264 video, and places for the results.
    let status = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            format,
            index,
            &raw mut start,
            &raw mut size,
            std::ptr::null_mut(),
            &raw mut length_size,
        )
    };
    check("reading a parameter set", status)?;
    if start.is_null() {
        return Err(CodecError::NoEncoder("VideoToolbox gave no parameter set".into()));
    }
    // SAFETY: `size` bytes that belong to the description, copied at once.
    let set = unsafe { std::slice::from_raw_parts(start, size) }.to_vec();
    Ok((set, usize::try_from(length_size).unwrap_or(4)))
}
