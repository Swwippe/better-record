//! H.264 on the processor with Cisco's OpenH264, for Linux ([`library`]).
//!
//! The encoder has the same shape as the Media Foundation one: the front end converts and
//! queues without ever waiting, and a thread owns the encoder.

mod decoder;
pub mod library;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError, channel, sync_channel};
use std::time::Duration;

use br_core::{MediaTime, MonoTime, PhysicalSize};
use openh264::Timestamp;
use openh264::encoder::{
    BitRate, Complexity, Encoder, FrameRate, IntraFramePeriod, Profile, RateControlMode, SpsPpsStrategy, UsageType,
    VuiConfig,
};
use openh264::formats::YUVSlices;
use openh264_sys2::{ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, SEncParamExt, SM_FIXEDSLCNUM_SLICE};

pub use decoder::{OpenH264Decoder, VideoReader};

use crate::i420::{self, Converter};
use crate::{
    CodecError, Converter as ConverterKind, EncodedPacket, EncoderConfig, EncoderInfo, EncoderStats, RateControl,
    Submitted, h264, nv12,
};

/// Pictures between the conversion and the encoder.
const QUEUE: usize = 3;
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
/// The largest picture that OpenH264 takes.
const LONG_SIDE: u32 = 3840;
const SHORT_SIDE: u32 = 2160;
/// More than 1080p for one thread.
const PIXELS_PER_THREAD: u64 = 2_100_000;
const MAX_THREADS: usize = 4;

struct Input {
    i420: Vec<u8>,
    time: MediaTime,
}

#[derive(Debug, Default)]
struct Shared {
    submitted: AtomicU64,
    dropped: AtomicU64,
    skipped: AtomicU64,
    adjusted: AtomicU64,
    packets: AtomicU64,
    keyframes: AtomicU64,
    forced_keyframes: AtomicU64,
    bytes: AtomicU64,
}

#[derive(Debug)]
pub struct OpenH264Encoder {
    converter: Converter,
    input: Option<SyncSender<Input>>,
    /// The memory of the pictures already encoded.
    recycled: Receiver<Vec<u8>>,
    packets: Receiver<EncodedPacket>,
    done: Receiver<Result<(), CodecError>>,
    info: EncoderInfo,
    shared: Arc<Shared>,
    origin: MonoTime,
    last_time: Option<MediaTime>,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Input({:?})", self.time)
    }
}

#[expect(clippy::needless_pass_by_value, reason = "given to map_err")]
fn failed(e: openh264::Error) -> CodecError {
    CodecError::NoEncoder(format!("OpenH264: {e}"))
}

/// [`nv12::encoded_size`], scaled down further if OpenH264 needs it.
fn output_size(source: PhysicalSize) -> PhysicalSize {
    let size = nv12::encoded_size(source);
    let (long, short) = (size.width.max(size.height), size.width.min(size.height));
    if long <= LONG_SIDE && short <= SHORT_SIDE {
        return size;
    }
    let scale = (f64::from(LONG_SIDE) / f64::from(long)).min(f64::from(SHORT_SIDE) / f64::from(short));
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "smaller than the size"
    )]
    let side = |v: u32| ((f64::from(v) * scale) as u32 & !1).max(2);
    PhysicalSize::new(side(size.width), side(size.height))
}

impl OpenH264Encoder {
    /// Starts an encoder for frames of `config.source_size`, with times from
    /// `origin`.
    pub fn new(config: &EncoderConfig, origin: MonoTime) -> Result<Self, CodecError> {
        let size = output_size(config.source_size);
        if size.width < 16 || size.height < 16 {
            return Err(CodecError::Unsupported("source smaller than 16x16 pixels"));
        }
        let bitrate = config.effective_bitrate();
        let settings = openh264::encoder::EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate))
            .max_frame_rate(FrameRate::from_hz(f32::from(u16::try_from(config.fps).unwrap_or(60))))
            // The same quality for every picture, like on Windows: a still
            // screen takes next to nothing. See `configure`.
            .rate_control_mode(RateControlMode::Off)
            // A picture is never left out to save space.
            .skip_frames(false)
            .usage_type(UsageType::ScreenContentRealTime)
            .complexity(Complexity::Low)
            .profile(Profile::High)
            // Not for screens: OpenH264 turns them off itself, and says so.
            .adaptive_quantization(false)
            .background_detection(false)
            .sps_pps_strategy(SpsPpsStrategy::ConstantId)
            .intra_frame_period(IntraFramePeriod::from_num_frames(config.gop_frames()))
            .num_threads(1)
            .vui(VuiConfig::bt709());
        let mut encoder = Encoder::with_api_config(library::api()?, settings).map_err(failed)?;
        // It opens for real at its first picture: now, not in the recording.
        let black = black(size);
        encoder.encode(&slices(&black, size)).map_err(failed)?;
        let threads = threads(size);
        configure(&mut encoder, quantizer(config.quality), threads)?;
        encoder.encode(&slices(&black, size)).map_err(failed)?;
        tracing::info!("H.264 encoder: OpenH264, {threads} thread(s)");

        let (input, received) = sync_channel::<Input>(QUEUE);
        let (recycle, recycled) = channel();
        let (packet, packets) = channel();
        let (finished, done) = channel();
        let shared = Arc::new(Shared::default());
        let worker = Worker {
            encoder,
            size,
            keyframe_interval: MediaTime::from_nanos(
                i64::try_from(config.keyframe_interval.as_nanos()).unwrap_or(i64::MAX),
            ),
            last_keyframe: None,
            packet,
            recycle,
            shared: Arc::clone(&shared),
        };
        std::thread::Builder::new()
            .name("h264-encoder".into())
            .spawn(move || {
                let _ = finished.send(worker.run(&received));
            })
            .map_err(|e| CodecError::WorkerStopped(e.to_string()))?;
        Ok(Self {
            converter: Converter::default(),
            input: Some(input),
            recycled,
            packets,
            done,
            info: EncoderInfo {
                name: "OpenH264".into(),
                hardware: false,
                adapter_luid: None,
                gpu_input: false,
                asynchronous: true,
                converter: ConverterKind::Cpu,
                encoded_size: size,
                rate_control: RateControl::Quality {
                    quality: config.quality,
                },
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

    /// Converts and queues the BGRX picture `pixels`, `valid` large, with rows
    /// `stride` bytes apart. Never waits: if the encoder is behind, the frame
    /// is dropped and counted.
    pub fn encode(
        &mut self,
        pixels: &[u8],
        stride: usize,
        valid: PhysicalSize,
        pts: MonoTime,
    ) -> Result<Submitted, CodecError> {
        let Some(input) = &self.input else {
            return Err(CodecError::WorkerStopped("the encoder was finished".into()));
        };
        let mut time = pts.media_time_since(self.origin);
        if time.is_negative() {
            self.shared.skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Submitted::SkippedBeforeOrigin);
        }
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        if let Some(last) = self.last_time
            && time <= last
        {
            // The container needs increasing times.
            time = MediaTime::from_nanos(last.as_nanos() + 100);
            self.shared.adjusted.fetch_add(1, Ordering::Relaxed);
        }
        let mut i420 = self.recycled.try_recv().unwrap_or_default();
        self.converter
            .convert(pixels, stride, valid, self.info.encoded_size, &mut i420)
            .ok_or(CodecError::Unsupported("invalid frame size for conversion"))?;
        match input.try_send(Input { i420, time }) {
            Ok(()) => {
                self.last_time = Some(time);
                Ok(Submitted::Queued)
            }
            Err(TrySendError::Full(_)) => {
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                Ok(Submitted::DroppedNoSlot)
            }
            Err(TrySendError::Disconnected(_)) => Err(self.stopped()),
        }
    }

    /// Like [`encode`](Self::encode), for work without a deadline (export):
    /// waits for the encoder instead of dropping the frame. `Ok(false)` if
    /// `cancelled` said so meanwhile. `time` is from the origin.
    pub fn encode_waiting(
        &mut self,
        pixels: &[u8],
        stride: usize,
        valid: PhysicalSize,
        time: MediaTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, CodecError> {
        let Some(input) = &self.input else {
            return Err(CodecError::WorkerStopped("the encoder was finished".into()));
        };
        if time.is_negative() || self.last_time.is_some_and(|last| time <= last) {
            return Err(CodecError::Unsupported("frame times must increase"));
        }
        if cancelled() {
            return Ok(false);
        }
        let mut i420 = self.recycled.try_recv().unwrap_or_default();
        self.converter
            .convert(pixels, stride, valid, self.info.encoded_size, &mut i420)
            .ok_or(CodecError::Unsupported("invalid frame size for conversion"))?;
        // A few pictures at most: soon over.
        if input.send(Input { i420, time }).is_err() {
            return Err(self.stopped());
        }
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        self.last_time = Some(time);
        Ok(true)
    }

    /// Why the thread is no longer there.
    fn stopped(&self) -> CodecError {
        match self.done.try_recv() {
            Ok(Err(e)) => e,
            _ => CodecError::WorkerStopped("the encoder thread exited".into()),
        }
    }

    /// Packets produced so far, in order.
    pub fn packets(&self) -> impl Iterator<Item = EncodedPacket> + '_ {
        self.packets.try_iter()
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
            surfaces_leaked: 0,
        }
    }

    /// Encodes everything queued so far, and returns the remaining packets.
    pub fn finish(mut self) -> Result<(Vec<EncodedPacket>, EncoderStats), CodecError> {
        self.input.take();
        let outcome = self
            .done
            .recv_timeout(DRAIN_TIMEOUT)
            .map_err(|_| CodecError::DrainTimeout(DRAIN_TIMEOUT))?;
        let packets = self.packets.try_iter().collect();
        outcome?;
        Ok((packets, self.stats()))
    }
}

/// How coarse the pictures are, for a quality of 1 to 100.
fn quantizer(quality: u8) -> u8 {
    40 - quality.clamp(1, 100) / 4
}

/// One slice of the picture for each: a large picture is too much for one core.
fn threads(size: PhysicalSize) -> u16 {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let wanted = usize::try_from(size.area() / PIXELS_PER_THREAD + 1).unwrap_or(1);
    // Half of the computer at most stays for what is recorded.
    u16::try_from(wanted.min(MAX_THREADS).min(cores.div_ceil(2))).unwrap_or(1)
}

/// What the `openh264` crate does not offer: the quantizer and the slices.
fn configure(encoder: &mut Encoder, quantizer: u8, threads: u16) -> Result<(), CodecError> {
    let mut settings = SEncParamExt::default();
    let option = |operation: &str, status: i32| {
        if status == 0 {
            Ok(())
        } else {
            Err(CodecError::NoEncoder(format!("OpenH264: {operation} gave {status}")))
        }
    };
    // SAFETY: only used below, for settings that the crate leaves alone after
    // the first picture as long as the size stays the same, which it does.
    let api = unsafe { encoder.raw_api() };
    // SAFETY: the encoder is open, and this option fills this structure.
    let status = unsafe { api.get_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut settings).cast()) };
    option("reading its settings", status)?;
    settings.iMultipleThreadIdc = threads;
    let layer = &mut settings.sSpatialLayers[0];
    layer.iDLayerQp = quantizer.into();
    layer.sSliceArgument.uiSliceMode = SM_FIXEDSLCNUM_SLICE;
    layer.sSliceArgument.uiSliceNum = threads.into();
    // SAFETY: as above; the structure is copied during the call.
    let status = unsafe { api.set_option(ENCODER_OPTION_SVC_ENCODE_PARAM_EXT, (&raw mut settings).cast()) };
    option("changing its settings", status)
}

fn black(size: PhysicalSize) -> Vec<u8> {
    let luma = size.width as usize * size.height as usize;
    let mut picture = vec![128; i420::len(size)];
    picture[..luma].fill(16);
    picture
}

fn slices(i420: &[u8], size: PhysicalSize) -> YUVSlices<'_> {
    let (w, h) = (size.width as usize, size.height as usize);
    let (y, colour) = i420.split_at(w * h);
    YUVSlices::new(
        (y, &colour[..w * h / 4], &colour[w * h / 4..]),
        (w, h),
        (w, w / 2, w / 2),
    )
}

struct Worker {
    encoder: Encoder,
    size: PhysicalSize,
    keyframe_interval: MediaTime,
    last_keyframe: Option<MediaTime>,
    packet: Sender<EncodedPacket>,
    recycle: Sender<Vec<u8>>,
    shared: Arc<Shared>,
}

impl Worker {
    fn run(mut self, input: &Receiver<Input>) -> Result<(), CodecError> {
        while let Ok(Input { i420, time }) = input.recv() {
            // Frames only come when something changes: the period in frames is
            // not one in seconds.
            let due = self
                .last_keyframe
                .is_none_or(|k| time.as_nanos() - k.as_nanos() >= self.keyframe_interval.as_nanos());
            if due {
                self.encoder.force_intra_frame();
            }
            let stream = self
                .encoder
                .encode_at(&slices(&i420, self.size), Timestamp::from_millis(milliseconds(time)))
                .map_err(failed)?;
            let data = stream.to_vec();
            // The front end may be gone: nothing left to reuse it.
            let _ = self.recycle.send(i420);
            if data.is_empty() {
                // It was told never to skip.
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let keyframe = h264::is_idr(&data);
            if keyframe {
                self.shared.keyframes.fetch_add(1, Ordering::Relaxed);
                if due && self.last_keyframe.is_some() {
                    self.shared.forced_keyframes.fetch_add(1, Ordering::Relaxed);
                }
                self.last_keyframe = Some(time);
            }
            self.shared.packets.fetch_add(1, Ordering::Relaxed);
            self.shared.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
            let sent = self.packet.send(EncodedPacket {
                pts: time,
                dts: time,
                keyframe,
                data,
            });
            if sent.is_err() {
                break;
            }
        }
        Ok(())
    }
}

fn milliseconds(time: MediaTime) -> u64 {
    u64::try_from(time.as_nanos() / 1_000_000).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn very_large_pictures_are_scaled_down() {
        let size = PhysicalSize::new;
        for kept in [size(1920, 1080), size(3840, 2160), size(2160, 3840), size(3440, 1440)] {
            assert_eq!(output_size(kept), kept);
        }
        assert_eq!(output_size(size(3840, 2400)), size(3456, 2160));
        assert_eq!(output_size(size(5120, 2880)), size(3840, 2160));
        assert_eq!(output_size(size(5120, 1440)), size(3840, 1080));
    }

    #[test]
    fn better_quality_quantizes_less() {
        assert!(quantizer(100) < quantizer(70));
        assert_eq!((quantizer(70), quantizer(0)), (23, 40));
    }
}
