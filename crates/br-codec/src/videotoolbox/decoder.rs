//! H.264 decoding with VideoToolbox.

use std::collections::VecDeque;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, PoisonError};

use block2::RcBlock;
use br_core::{MediaTime, PhysicalSize};
use br_mux::h264::AvcConfig;
use objc2_core_foundation::{CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, kCMBlockBufferAssureMemoryNowFlag, kCMTimeInvalid,
};
use objc2_core_video::{
    CVImageBuffer, CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeight, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTDecodeFrameFlags, VTDecodeInfoFlags, VTDecompressionSession, VTSessionCopyProperty,
    kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
};

use super::{TIMESCALE, check};
use crate::CodecError;
use crate::picture::Picture;
use crate::reader::{Decoder, Mp4VideoReader, Sample};

/// Reads recorded videos.
pub type VideoReader = Mp4VideoReader<VideoToolboxDecoder>;

impl VideoReader {
    pub fn open(path: &Path) -> Result<Self, CodecError> {
        // The values stay as they are in the file: `colr` says their range.
        let full_range = br_mux::read(path)
            .map_err(|e| CodecError::Container(e.to_string()))?
            .colour
            .is_some_and(|c| c.full_range);
        Self::open_with(path, |config, _| VideoToolboxDecoder::new(config, full_range))
    }
}

/// What the callback received for a sample.
type Received = Arc<Mutex<Option<Result<Picture, CodecError>>>>;

pub struct VideoToolboxDecoder {
    session: CFRetained<VTDecompressionSession>,
    format: CFRetained<CMFormatDescription>,
    hardware: bool,
    ready: VecDeque<Picture>,
    skip_until: MediaTime,
}

// SAFETY: a decompression session may be used from any thread, one at a time;
// a format description never changes.
unsafe impl Send for VideoToolboxDecoder {}

impl std::fmt::Debug for VideoToolboxDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoToolboxDecoder")
            .field("hardware", &self.hardware)
            .field("ready", &self.ready)
            .finish_non_exhaustive()
    }
}

/// Takes ownership of what a system call created.
///
/// # Safety
///
/// `object` must be null or an object that we own a reference to.
unsafe fn created<T: objc2_core_foundation::Type>(
    object: *mut T,
    operation: &'static str,
) -> Result<CFRetained<T>, CodecError> {
    let object = NonNull::new(object).ok_or(CodecError::VideoToolbox { operation, status: 0 })?;
    // SAFETY: the caller's promise.
    Ok(unsafe { CFRetained::from_raw(object) })
}

fn format(config: &AvcConfig) -> Result<CFRetained<CMFormatDescription>, CodecError> {
    let sets: Vec<&Vec<u8>> = config.sps.iter().chain(&config.pps).collect();
    let mut pointers: Vec<NonNull<u8>> = sets.iter().map(|s| NonNull::from(s.as_slice()).cast()).collect();
    let mut sizes: Vec<usize> = sets.iter().map(|s| s.len()).collect();
    let (Some(pointer), Some(size)) = (NonNull::new(pointers.as_mut_ptr()), NonNull::new(sizes.as_mut_ptr())) else {
        return Err(CodecError::Unsupported("a video without parameter sets"));
    };
    let mut out: *const CMFormatDescription = std::ptr::null();
    let length_size = i32::try_from(config.length_size).unwrap_or(4);
    // SAFETY: as many pointers and sizes as told, alive during the call, which
    // copies the sets.
    let status = unsafe {
        CMVideoFormatDescriptionCreateFromH264ParameterSets(
            None,
            sets.len(),
            pointer,
            size,
            length_size,
            NonNull::from(&mut out),
        )
    };
    const OPERATION: &str = "CMVideoFormatDescriptionCreateFromH264ParameterSets";
    check(OPERATION, status)?;
    // SAFETY: created by the call above.
    unsafe { created(out.cast_mut(), OPERATION) }
}

impl VideoToolboxDecoder {
    pub fn new(config: &AvcConfig, full_range: bool) -> Result<Self, CodecError> {
        let format = format(config)?;
        let pixels = CFNumber::new_i64(i64::from(if full_range {
            kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
        } else {
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        }));
        // SAFETY: a constant of the system.
        let key: &CFString = unsafe { kCVPixelBufferPixelFormatTypeKey };
        let pixels: &CFType = pixels.as_ref();
        let attributes: CFRetained<CFDictionary<CFString, CFType>> = CFDictionary::from_slices(&[key], &[pixels]);
        let mut session = std::ptr::null_mut();
        const OPERATION: &str = "VTDecompressionSessionCreate";
        // SAFETY: valid objects and place for the result; no callback, since
        // each sample comes with a handler.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some((*attributes).as_ref()),
                std::ptr::null(),
                NonNull::from(&mut session),
            )
        };
        check(OPERATION, status)?;
        // SAFETY: created by the call above.
        let session = unsafe { created(session, OPERATION) }?;
        Ok(Self {
            hardware: is_hardware(&session),
            session,
            format,
            ready: VecDeque::new(),
            skip_until: MediaTime::ZERO,
        })
    }

    pub fn is_hardware(&self) -> bool {
        self.hardware
    }

    /// The sample in the form that VideoToolbox takes.
    fn sample_buffer(&self, sample: &Sample<'_>) -> Result<CFRetained<CMSampleBuffer>, CodecError> {
        const BLOCK: &str = "CMBlockBufferCreateWithMemoryBlock";
        const BUFFER: &str = "CMSampleBufferCreateReady";
        let length = sample.data.len();
        let Some(data) = NonNull::new(sample.data.as_ptr().cast_mut()).filter(|_| length > 0) else {
            return Err(CodecError::Container("an empty sample".into()));
        };
        let mut block = std::ptr::null_mut();
        // SAFETY: no memory is given: the system allocates `length` bytes.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                std::ptr::null_mut(),
                length,
                None,
                std::ptr::null(),
                0,
                length,
                kCMBlockBufferAssureMemoryNowFlag,
                NonNull::from(&mut block),
            )
        };
        check(BLOCK, status)?;
        // SAFETY: created by the call above.
        let block = unsafe { created(block, BLOCK) }?;
        // SAFETY: both are `length` bytes long.
        check("CMBlockBufferReplaceDataBytes", unsafe {
            CMBlockBuffer::replace_data_bytes(data.cast(), &block, 0, length)
        })?;
        // SAFETY: plain conversions.
        let time = |t: MediaTime| unsafe { CMTime::new(t.as_nanos(), TIMESCALE) };
        let timing = CMSampleTimingInfo {
            duration: time(sample.duration),
            presentationTimeStamp: time(sample.time),
            // SAFETY: a constant of the system.
            decodeTimeStamp: unsafe { kCMTimeInvalid },
        };
        let mut buffer = std::ptr::null_mut();
        // SAFETY: one sample, one timing and one size, alive during the call.
        let status = unsafe {
            CMSampleBuffer::create_ready(
                None,
                Some(&block),
                Some(&self.format),
                1,
                1,
                &raw const timing,
                1,
                &raw const length,
                NonNull::from(&mut buffer),
            )
        };
        check(BUFFER, status)?;
        // SAFETY: created by the call above.
        unsafe { created(buffer, BUFFER) }
    }
}

impl Drop for VideoToolboxDecoder {
    fn drop(&mut self) {
        // SAFETY: nothing uses the session after this.
        unsafe { self.session.invalidate() };
    }
}

fn is_hardware(session: &VTDecompressionSession) -> bool {
    let mut value: *const CFType = std::ptr::null();
    // SAFETY: a constant key, and a place for one object, which we then own.
    let status = unsafe {
        VTSessionCopyProperty(
            session.as_ref(),
            kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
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

impl Decoder for VideoToolboxDecoder {
    type Frame = Picture;

    fn send(&mut self, sample: Sample<'_>) -> Result<(), CodecError> {
        let buffer = self.sample_buffer(&sample)?;
        let (time, wanted) = (sample.time, sample.time >= self.skip_until);
        let received: Received = Arc::default();
        let slot = Arc::clone(&received);
        let handler = RcBlock::new(
            move |status: i32, _: VTDecodeInfoFlags, image: *mut CVImageBuffer, _: CMTime, _: CMTime| {
                // SAFETY: null, or a picture that is valid during the call.
                let image = unsafe { image.as_ref() };
                let result = match (check("decoding a picture", status), image) {
                    (Err(e), _) => Some(Err(e)),
                    (Ok(()), Some(image)) if wanted => Some(picture(image, time)),
                    (Ok(()), Some(_)) => None,
                    (Ok(()), None) => Some(Err(CodecError::Container(format!(
                        "no picture could be decoded at {time:?}"
                    )))),
                };
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = result;
            },
        );
        // SAFETY: a valid sample, and a handler that is called before this
        // returns, since nothing asks for asynchronous decoding.
        let status = unsafe {
            self.session.decode_frame_with_output_handler(
                &buffer,
                VTDecodeFrameFlags(0),
                std::ptr::null_mut(),
                RcBlock::as_ptr(&handler),
            )
        };
        check("VTDecompressionSessionDecodeFrame", status)?;
        let result = received.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(result) = result {
            self.ready.push_back(result?);
        }
        Ok(())
    }

    fn receive(&mut self) -> Option<Picture> {
        self.ready.pop_front()
    }

    fn pending(&self) -> usize {
        self.ready.len()
    }

    /// Nothing is ever left inside.
    fn drain(&mut self) -> Result<(), CodecError> {
        Ok(())
    }

    fn flush(&mut self) -> Result<(), CodecError> {
        self.ready.clear();
        Ok(())
    }

    fn skip_until(&mut self, time: MediaTime) {
        self.skip_until = time;
    }

    fn time(frame: &Picture) -> MediaTime {
        frame.time
    }
}

fn picture(image: &CVPixelBuffer, time: MediaTime) -> Result<Picture, CodecError> {
    let side = |v: usize| u32::try_from(v).map_err(|_| CodecError::Unsupported("a video this large"));
    // Even: H.264 pictures are cropped by pairs.
    let size = PhysicalSize::new(
        side(CVPixelBufferGetWidth(image) & !1)?,
        side(CVPixelBufferGetHeight(image) & !1)?,
    );
    if CVPixelBufferGetPlaneCount(image) != 2 {
        return Err(CodecError::Unsupported("a decoded picture that is not NV12"));
    }
    // SAFETY: a valid picture, unlocked below with the same flags.
    check("CVPixelBufferLockBaseAddress", unsafe {
        CVPixelBufferLockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly)
    })?;
    let plane = |index, rows: u32| {
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, index);
        let start = CVPixelBufferGetBaseAddressOfPlane(image, index).cast::<u8>();
        if start.is_null() {
            return Err(CodecError::Unsupported("a decoded picture without memory"));
        }
        // SAFETY: the plane is locked, and has at least `rows` rows of
        // `stride` bytes; copied at once.
        let bytes = unsafe { std::slice::from_raw_parts(start, stride * rows as usize) }.to_vec();
        Ok((bytes, side(stride)?))
    };
    let planes = plane(0, size.height).and_then(|luma| Ok((luma, plane(1, size.height / 2)?)));
    // SAFETY: locked above.
    let _ = unsafe { CVPixelBufferUnlockBaseAddress(image, CVPixelBufferLockFlags::ReadOnly) };
    let ((luma, luma_stride), (chroma, chroma_stride)) = planes?;
    Ok(Picture {
        time,
        size,
        luma,
        luma_stride,
        chroma,
        chroma_stride,
    })
}
