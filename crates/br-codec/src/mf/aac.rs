//! AAC-LC encoding of an exported video's sound, with the encoder that comes
//! with Windows. Synchronous: it runs on the caller's thread.

use std::mem::ManuallyDrop;

use windows::Win32::Media::MediaFoundation::{
    AACMFTEncoder, IMFMediaType, IMFSample, IMFTransform, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, MF_MT_AAC_PAYLOAD_TYPE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_MT_USER_DATA, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCreateMediaType,
    MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Audio, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_OUTPUT_DATA_BUFFER,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::GUID;

use super::{startup, win32};
use crate::CodecError;

/// Samples (per channel) in a packet.
pub const AAC_FRAME: usize = 1024;
/// Samples a decoder gives before the first real one. The encoder adds no
/// delay, but nothing overlaps its first packet, which decodes badly: it is
/// given silence.
pub const AAC_PRIMING: u32 = AAC_FRAME as u32;
/// 192 kbit/s, the most this encoder does.
const BYTES_PER_SECOND: u32 = 24_000;
/// `HEAACWAVEINFO` without its `WAVEFORMATEX`: what precedes the
/// `AudioSpecificConfig` in `MF_MT_USER_DATA`.
const USER_DATA_HEAD: usize = 12;

pub struct AacEncoder {
    transform: IMFTransform,
    config: Vec<u8>,
    channels: u32,
    sample_rate: u32,
    output_size: u32,
    /// Samples per channel given to the encoder.
    sent: u64,
    /// Packets of the silence, returned with the first ones.
    first: Vec<Vec<u8>>,
}

impl std::fmt::Debug for AacEncoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AacEncoder")
            .field("sent", &self.sent)
            .finish_non_exhaustive()
    }
}

fn media_type(subtype: &GUID, values: &[(GUID, u32)]) -> Result<IMFMediaType, CodecError> {
    // SAFETY: no preconditions (Media Foundation is started).
    let t = unsafe { MFCreateMediaType() }.map_err(win32("MFCreateMediaType"))?;
    for (key, value) in [(MF_MT_MAJOR_TYPE, MFMediaType_Audio), (MF_MT_SUBTYPE, *subtype)] {
        // SAFETY: plain attribute setter.
        unsafe { t.SetGUID(&key, &value) }.map_err(win32("IMFMediaType::SetGUID"))?;
    }
    for (key, value) in values {
        // SAFETY: plain attribute setter.
        unsafe { t.SetUINT32(key, *value) }.map_err(win32("IMFMediaType::SetUINT32"))?;
    }
    Ok(t)
}

impl AacEncoder {
    /// 44.1 or 48 kHz, one or two channels.
    pub fn new(sample_rate: u32, channels: u16) -> Result<Self, CodecError> {
        startup()?;
        // SAFETY: COM stays initialized for the thread; a different mode set
        // before is fine too, the encoder supports both.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: a documented in-process class.
        let transform: IMFTransform =
            unsafe { CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER) }.map_err(win32("AAC encoder"))?;
        let channels = u32::from(channels);
        let common = [
            (MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
            (MF_MT_AUDIO_SAMPLES_PER_SECOND, sample_rate),
            (MF_MT_AUDIO_NUM_CHANNELS, channels),
        ];
        let input = [
            (MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2),
            (MF_MT_AUDIO_AVG_BYTES_PER_SECOND, sample_rate * channels * 2),
        ];
        let output = [
            (MF_MT_AUDIO_AVG_BYTES_PER_SECOND, BYTES_PER_SECOND),
            (MF_MT_AAC_PAYLOAD_TYPE, 0),
            (MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29),
        ];
        let input = media_type(&MFAudioFormat_PCM, &[common.as_slice(), &input].concat())?;
        let output = media_type(&MFAudioFormat_AAC, &[common.as_slice(), &output].concat())?;
        // SAFETY: a complete media type.
        unsafe { transform.SetInputType(0, &input, 0) }.map_err(win32("AAC SetInputType"))?;
        // SAFETY: as above.
        unsafe { transform.SetOutputType(0, &output, 0) }.map_err(win32("AAC SetOutputType"))?;
        // SAFETY: both types are set.
        let info = unsafe { transform.GetOutputStreamInfo(0) }.map_err(win32("AAC GetOutputStreamInfo"))?;
        // SAFETY: both types are set.
        let current = unsafe { transform.GetOutputCurrentType(0) }.map_err(win32("AAC GetOutputCurrentType"))?;
        let mut data = [0u8; 64];
        let mut length = 0;
        // SAFETY: the buffer and the length live across the call.
        unsafe { current.GetBlob(&MF_MT_USER_DATA, &mut data, Some(&mut length)) }.map_err(win32("AAC config"))?;
        let config = data
            .get(USER_DATA_HEAD..length as usize)
            .filter(|c| c.len() >= 2)
            .ok_or(CodecError::Unsupported("the AAC encoder gives no configuration"))?
            .to_vec();
        for message in [MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM] {
            // SAFETY: a notification without parameter.
            unsafe { transform.ProcessMessage(message, 0) }.map_err(win32("AAC ProcessMessage"))?;
        }
        let mut encoder = Self {
            transform,
            config,
            channels,
            sample_rate,
            output_size: info.cbSize.max(8192),
            sent: 0,
            first: Vec::new(),
        };
        encoder.first = encoder.encode(&vec![0; AAC_FRAME * channels as usize])?;
        Ok(encoder)
    }

    /// The `AudioSpecificConfig`.
    pub fn config(&self) -> &[u8] {
        &self.config
    }

    /// Bits per second.
    pub fn bitrate(&self) -> u32 {
        BYTES_PER_SECOND * 8
    }

    /// Encodes interleaved samples; returns the packets that are ready.
    pub fn encode(&mut self, samples: &[i16]) -> Result<Vec<Vec<u8>>, CodecError> {
        let mut packets = std::mem::take(&mut self.first);
        for block in samples.chunks(AAC_FRAME * self.channels as usize) {
            let bytes: Vec<u8> = block.iter().flat_map(|s| s.to_le_bytes()).collect();
            let frames = block.len() as u64 / u64::from(self.channels);
            let time = |frames: u64| i64::try_from(frames * 10_000_000 / u64::from(self.sample_rate)).unwrap_or(0);
            let sample = sample(&bytes, bytes.len())?;
            // SAFETY: plain setter.
            unsafe { sample.SetSampleTime(time(self.sent)) }.map_err(win32("SetSampleTime"))?;
            // SAFETY: plain setter.
            unsafe { sample.SetSampleDuration(time(frames)) }.map_err(win32("SetSampleDuration"))?;
            // SAFETY: a complete sample; the encoder was emptied, so it takes it.
            unsafe { self.transform.ProcessInput(0, &sample, 0) }.map_err(win32("AAC ProcessInput"))?;
            self.sent += frames;
            self.collect(&mut packets)?;
        }
        Ok(packets)
    }

    /// The last packets.
    pub fn finish(mut self) -> Result<Vec<Vec<u8>>, CodecError> {
        // SAFETY: a command without parameter.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }.map_err(win32("AAC drain"))?;
        let mut packets = std::mem::take(&mut self.first);
        self.collect(&mut packets)?;
        Ok(packets)
    }

    fn collect(&self, packets: &mut Vec<Vec<u8>>) -> Result<(), CodecError> {
        loop {
            let sample = sample(&[], self.output_size as usize)?;
            let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
                pSample: ManuallyDrop::new(Some(sample.clone())),
                ..Default::default()
            }];
            let mut status = 0;
            // SAFETY: one output buffer, large enough, for the only stream.
            let outcome = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
            let [buffer] = buffers;
            drop(ManuallyDrop::into_inner(buffer.pSample));
            drop(ManuallyDrop::into_inner(buffer.pEvents));
            match outcome {
                Ok(()) => packets.push(contents(&sample)?),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(e) => return Err(win32("AAC ProcessOutput")(e)),
            }
        }
    }
}

/// A sample with one buffer of `capacity` bytes that starts with `bytes`.
fn sample(bytes: &[u8], capacity: usize) -> Result<IMFSample, CodecError> {
    let size = u32::try_from(capacity).map_err(|_| CodecError::Unsupported("too much sound at once"))?;
    // SAFETY: no preconditions.
    let buffer = unsafe { MFCreateMemoryBuffer(size) }.map_err(win32("MFCreateMemoryBuffer"))?;
    if !bytes.is_empty() {
        let mut data = std::ptr::null_mut();
        // SAFETY: a valid out-pointer; unlocked below.
        unsafe { buffer.Lock(&mut data, None, None) }.map_err(win32("IMFMediaBuffer::Lock"))?;
        // SAFETY: the buffer holds `capacity` bytes, at least `bytes.len()`.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len().min(capacity)) };
        // SAFETY: locked above.
        unsafe { buffer.Unlock() }.map_err(win32("IMFMediaBuffer::Unlock"))?;
        // SAFETY: within the capacity.
        unsafe { buffer.SetCurrentLength(size) }.map_err(win32("SetCurrentLength"))?;
    }
    // SAFETY: no preconditions.
    let sample = unsafe { MFCreateSample() }.map_err(win32("MFCreateSample"))?;
    // SAFETY: a valid buffer.
    unsafe { sample.AddBuffer(&buffer) }.map_err(win32("IMFSample::AddBuffer"))?;
    Ok(sample)
}

fn contents(sample: &IMFSample) -> Result<Vec<u8>, CodecError> {
    // SAFETY: plain getter.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(win32("ConvertToContiguousBuffer"))?;
    let (mut data, mut length) = (std::ptr::null_mut(), 0);
    // SAFETY: valid out-pointers; unlocked below.
    unsafe { buffer.Lock(&mut data, None, Some(&mut length)) }.map_err(win32("IMFMediaBuffer::Lock"))?;
    // SAFETY: the locked buffer holds `length` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data, length as usize) }.to_vec();
    // SAFETY: locked above.
    unsafe { buffer.Unlock() }.map_err(win32("IMFMediaBuffer::Unlock"))?;
    Ok(bytes)
}
