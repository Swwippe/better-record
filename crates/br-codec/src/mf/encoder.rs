//! The Media Foundation H.264 encoder: a capture-side front end that never
//! blocks, and an encoder thread that owns every Media Foundation object.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TryRecvError, TrySendError, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use br_capture::wgc::{AdapterLuid, D3D11Device};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12};
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMaxBitRate, CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonQuality,
    CODECAPI_AVEncCommonRateControlMode, CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMF2DBuffer, IMFActivate, IMFAsyncCallback,
    IMFAsyncCallback_Impl, IMFAsyncResult, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType, IMFSample,
    IMFTrackedSample, IMFTransform, METransformDrainComplete, METransformHaveOutput, METransformNeedInput,
    MF_E_NO_EVENTS_AVAILABLE, MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE,
    MF_EVENT_FLAG_NO_WAIT, MF_EVENT_FLAG_NONE, MF_EVENT_TYPE, MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES, MF_MT_YUV_MATRIX,
    MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC, MF_TRANSFORM_ASYNC_UNLOCK, MFCreateDXGIDeviceManager,
    MFCreateDXGISurfaceBuffer, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFCreateTrackedSample,
    MFMediaType_Video, MFNominalRange_16_235, MFSampleExtension_CleanPoint, MFSampleExtension_DecodeTimestamp,
    MFSampleExtension_Discontinuity, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
    MFT_MESSAGE_NOTIFY_END_OF_STREAM, MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoPrimaries_BT709, MFVideoTransFunc_709, MFVideoTransferMatrix_BT709, eAVEncCommonRateControlMode_CBR,
    eAVEncCommonRateControlMode_PeakConstrainedVBR, eAVEncCommonRateControlMode_Quality,
    eAVEncCommonRateControlMode_UnconstrainedVBR, eAVEncH264VProfile_High,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, IUnknown, Interface, implement};

use super::convert::{Readback, VideoConverter, pack_nv12};
use super::nvenc::{self, Nvenc};
use super::pool::Nv12Pool;
use super::select::{self, Candidate, format_luid};
use super::{pack, startup, variant_u32, win32};
use crate::h264;
use crate::{
    CodecError, Converter, EncodedPacket, EncoderConfig, EncoderInfo, EncoderPreference, EncoderStats, RateControl,
    Submitted, nv12,
};

/// NV12 surfaces between conversion and the encoder.
const SURFACES: usize = 6;
/// Encoded before an encoder is chosen: fewer than [`SURFACES`].
const TRIAL_PICTURES: i64 = 4;
/// An encoder that takes longer for them is not used.
const TRIAL_TIMEOUT: Duration = Duration::from_secs(3);
/// An encoder that takes no frame for this long has failed.
const STALL_TIMEOUT: Duration = Duration::from_secs(20);
/// How long `finish` waits for the encoder to drain.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long `finish` waits for Media Foundation to return the last surfaces.
const SURFACE_RETURN_GRACE: Duration = Duration::from_millis(250);
/// How long an NVIDIA card is kept busy before a recording.
const WAKE: Duration = Duration::from_millis(400);
/// 100 ns units, the Media Foundation time base.
const HNS_PER_SECOND: i64 = 10_000_000;

/// A frame on its way to the encoder thread. Times are in 100 ns units from
/// the segment origin.
enum Input {
    Gpu { slot: usize, time: i64, duration: i64 },
    Cpu { nv12: Vec<u8>, time: i64, duration: i64 },
}

impl Input {
    fn times(&self) -> (i64, i64) {
        match self {
            Self::Gpu { time, duration, .. } | Self::Cpu { time, duration, .. } => (*time, *duration),
        }
    }
}

#[derive(Default)]
struct Shared {
    submitted: AtomicU64,
    dropped: AtomicU64,
    skipped: AtomicU64,
    adjusted: AtomicU64,
    packets: AtomicU64,
    keyframes: AtomicU64,
    forced_keyframes: AtomicU64,
    bytes: AtomicU64,
    stream_changes: AtomicU64,
    avcc: Mutex<Option<Vec<u8>>>,
}

/// Encodes captured BGRA textures to H.264. Lives on the capture side;
/// [`encode`](Self::encode) never waits for the encoder.
pub struct MfH264Encoder {
    device: Arc<D3D11Device>,
    converter: Option<VideoConverter>,
    readback: Readback,
    pool: Option<Arc<Nv12Pool>>,
    input: Option<SyncSender<Input>>,
    packets: Receiver<EncodedPacket>,
    done: Receiver<Result<(), CodecError>>,
    info: EncoderInfo,
    shared: Arc<Shared>,
    origin: MonoTime,
    last_time: Option<i64>,
    frame_duration: i64,
    output_size: PhysicalSize,
}

impl std::fmt::Debug for MfH264Encoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MfH264Encoder")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

impl MfH264Encoder {
    /// Starts an encoder for frames of `config.source_size` on `device`.
    /// Frame times are taken relative to `origin`, the segment start.
    pub fn new(device: Arc<D3D11Device>, config: &EncoderConfig, origin: MonoTime) -> Result<Self, CodecError> {
        let output_size = nv12::encoded_size(config.source_size);
        if output_size.width < 2 || output_size.height < 2 {
            return Err(CodecError::Unsupported("source smaller than 2x2 pixels"));
        }

        let converter = if device.adapter().video_support {
            VideoConverter::new(
                device.device(),
                device.immediate_context(),
                config.source_size,
                output_size,
                config.fps,
            )
            .inspect_err(|e| tracing::warn!("GPU colour conversion unavailable, using the CPU: {e}"))
            .ok()
        } else {
            None
        };
        let pool = match converter {
            Some(_) => Some(Arc::new(Nv12Pool::new(device.device(), output_size, SURFACES)?)),
            None => None,
        };

        let shared = Arc::new(Shared::default());
        let (input_tx, input_rx) = sync_channel(SURFACES);
        let (packet_tx, packets) = channel();
        let (ready_tx, ready_rx) = sync_channel(1);
        let (done_tx, done) = sync_channel(1);
        let ctx = WorkerContext {
            device: Arc::clone(&device),
            pool: pool.clone(),
            config: config.clone(),
            output_size,
            converter: if converter.is_some() {
                Converter::VideoProcessor
            } else {
                Converter::Cpu
            },
            packets: packet_tx,
            shared: Arc::clone(&shared),
        };
        std::thread::Builder::new()
            .name("h264-encoder".into())
            .spawn(move || {
                let result = run_worker(ctx, &input_rx, &ready_tx);
                let _ = done_tx.send(result);
            })
            .map_err(|_| CodecError::Unsupported("could not start the encoder thread"))?;

        let info = ready_rx
            .recv()
            .map_err(|_| CodecError::WorkerStopped("the encoder thread exited during setup".into()))??;
        let fps = i64::from(config.fps.max(1));
        Ok(Self {
            device,
            converter,
            readback: Readback::new(),
            pool,
            input: Some(input_tx),
            packets,
            done,
            info,
            shared,
            origin,
            last_time: None,
            frame_duration: HNS_PER_SECOND / fps,
            output_size,
        })
    }

    pub fn info(&self) -> &EncoderInfo {
        &self.info
    }

    /// Sets the segment origin that frame times are measured from. Only
    /// before the first frame: it lets a recording start its clock after the
    /// encoder (slow to create) is ready, so no start-up time ends up in the
    /// video's start offset.
    pub fn set_origin(&mut self, origin: MonoTime) -> Result<(), CodecError> {
        if self.last_time.is_some() {
            return Err(CodecError::Unsupported(
                "the origin cannot change after the first frame",
            ));
        }
        self.origin = origin;
        Ok(())
    }

    /// Converts and queues one frame. Never waits: if the encoder is behind,
    /// the frame is dropped and counted. `valid` is the part of `texture`
    /// that holds the picture; `pts` is its capture time.
    pub fn encode(
        &mut self,
        texture: &ID3D11Texture2D,
        valid: PhysicalSize,
        pts: MonoTime,
    ) -> Result<Submitted, CodecError> {
        let Some(input) = self.input.clone() else {
            return Err(CodecError::WorkerStopped("the encoder was finished".into()));
        };
        let relative = pts.media_time_since(self.origin);
        if relative.is_negative() {
            self.shared.skipped.fetch_add(1, Ordering::Relaxed);
            return Ok(Submitted::SkippedBeforeOrigin);
        }
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);

        // Media Foundation needs strictly increasing times. Capture times are
        // already increasing; equal ones are nudged by 100 ns and counted.
        let mut time = relative.as_nanos() / 100;
        if let Some(last) = self.last_time
            && time <= last
        {
            time = last + 1;
            self.shared.adjusted.fetch_add(1, Ordering::Relaxed);
        }
        let duration = self.frame_duration;

        let frame = match (&mut self.converter, &self.pool) {
            (Some(converter), Some(pool)) => {
                let Some(slot) = pool.acquire() else {
                    self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                    return Ok(Submitted::DroppedNoSlot);
                };
                if let Err(e) = converter.convert(texture, valid, pool.surface(slot)) {
                    pool.release(slot);
                    return Err(e);
                }
                Input::Gpu { slot, time, duration }
            }
            _ => Input::Cpu {
                nv12: self.convert_on_cpu(texture, valid)?,
                time,
                duration,
            },
        };

        match input.try_send(frame) {
            Ok(()) => {
                self.last_time = Some(time);
                Ok(Submitted::Queued)
            }
            Err(TrySendError::Full(frame)) => {
                self.release(&frame);
                self.shared.dropped.fetch_add(1, Ordering::Relaxed);
                Ok(Submitted::DroppedNoSlot)
            }
            Err(TrySendError::Disconnected(frame)) => {
                self.release(&frame);
                Err(self.worker_error())
            }
        }
    }

    /// Like [`encode`](Self::encode), for work without a deadline (export):
    /// waits for the encoder instead of dropping the frame. `Ok(false)` if
    /// `cancelled` said so meanwhile. `time` is from the origin.
    pub fn encode_waiting(
        &mut self,
        texture: &ID3D11Texture2D,
        valid: PhysicalSize,
        time: MediaTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, CodecError> {
        let Some(input) = self.input.clone() else {
            return Err(CodecError::WorkerStopped("the encoder was finished".into()));
        };
        let time = time.as_nanos() / 100;
        if time < 0 || self.last_time.is_some_and(|last| time <= last) {
            return Err(CodecError::Unsupported("frame times must increase"));
        }
        let duration = self.frame_duration;
        let frame = if self.converter.is_some()
            && let Some(pool) = self.pool.clone()
        {
            let deadline = Instant::now() + STALL_TIMEOUT;
            let slot = loop {
                if let Some(slot) = pool.acquire() {
                    break slot;
                }
                if cancelled() {
                    return Ok(false);
                }
                match self.done.try_recv() {
                    Ok(Err(e)) => return Err(e),
                    Ok(Ok(())) | Err(TryRecvError::Disconnected) => return Err(self.worker_error()),
                    Err(TryRecvError::Empty) => {}
                }
                if Instant::now() > deadline {
                    return Err(CodecError::WorkerStopped("the encoder stopped responding".into()));
                }
                std::thread::sleep(Duration::from_micros(500));
            };
            let converted = match &mut self.converter {
                Some(converter) => converter.convert(texture, valid, pool.surface(slot)),
                None => Ok(()),
            };
            if let Err(e) = converted {
                pool.release(slot);
                return Err(e);
            }
            Input::Gpu { slot, time, duration }
        } else {
            Input::Cpu {
                nv12: self.convert_on_cpu(texture, valid)?,
                time,
                duration,
            }
        };
        self.shared.submitted.fetch_add(1, Ordering::Relaxed);
        if let Err(std::sync::mpsc::SendError(frame)) = input.send(frame) {
            self.release(&frame);
            return Err(self.worker_error());
        }
        self.last_time = Some(time);
        Ok(true)
    }

    /// Packets produced so far, in decode order (which is presentation order).
    pub fn packets(&self) -> impl Iterator<Item = EncodedPacket> + '_ {
        self.packets.try_iter()
    }

    /// `AVCDecoderConfigurationRecord` for the MP4 `avcC` box, available after
    /// the first keyframe.
    pub fn avcc(&self) -> Option<Vec<u8>> {
        self.shared.avcc.lock().unwrap_or_else(PoisonError::into_inner).clone()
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
            stream_changes: s.stream_changes.load(Ordering::Relaxed),
            surfaces_leaked: 0,
        }
    }

    /// Drains the encoder: every frame queued so far is encoded, and the
    /// remaining packets are returned. Checks that every NV12 surface came back.
    pub fn finish(mut self) -> Result<(Vec<EncodedPacket>, EncoderStats), CodecError> {
        self.input.take();
        let outcome = self
            .done
            .recv_timeout(DRAIN_TIMEOUT)
            .map_err(|_| CodecError::DrainTimeout(DRAIN_TIMEOUT))?;
        let packets: Vec<EncodedPacket> = self.packets.try_iter().collect();
        outcome?;
        let mut stats = self.stats();
        // Surfaces come back through the tracked samples' allocator callback,
        // which Media Foundation invokes on one of its work queue threads after
        // the last release: give the last ones a moment before calling them leaked.
        let deadline = Instant::now() + SURFACE_RETURN_GRACE;
        let in_use = || self.pool.as_ref().map_or(0, |p| p.in_use());
        while in_use() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        stats.surfaces_leaked = in_use() as u64;
        Ok((packets, stats))
    }

    fn release(&self, frame: &Input) {
        if let (Input::Gpu { slot, .. }, Some(pool)) = (frame, &self.pool) {
            pool.release(*slot);
        }
    }

    fn worker_error(&self) -> CodecError {
        match self.done.try_recv() {
            Ok(Err(e)) => e,
            _ => CodecError::WorkerStopped("the encoder thread exited".into()),
        }
    }

    /// Fallback without a video processor: read the frame back and convert it
    /// in Rust, placed exactly as the video processor places it
    /// ([`nv12::Placement`]: odd edge cropped, other sizes letterboxed).
    /// Slow, but exact.
    fn convert_on_cpu(&mut self, texture: &ID3D11Texture2D, valid: PhysicalSize) -> Result<Vec<u8>, CodecError> {
        let out = self.output_size;
        let texture_size = super::convert::texture_size(texture);
        let valid = PhysicalSize::new(
            valid.width.min(texture_size.width),
            valid.height.min(texture_size.height),
        );
        let (w, h) = (valid.width as usize, valid.height as usize);
        let mut source = vec![0u8; w * h * 4];
        self.readback.read(
            self.device.device(),
            self.device.immediate_context(),
            texture,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            valid,
            |bytes, pitch| {
                for (y, row) in bytes.chunks(pitch).take(h).enumerate() {
                    source[y * w * 4..(y + 1) * w * 4].copy_from_slice(&row[..w * 4]);
                }
            },
        )?;
        let bgra = nv12::place_bgra(&source, w * 4, valid, out);
        let w = out.width as usize;
        nv12::bgra_to_nv12(&bgra, w * 4, out).ok_or(CodecError::Unsupported("invalid frame size for CPU conversion"))
    }
}

impl Drop for MfH264Encoder {
    fn drop(&mut self) {
        // Closing the input lets the thread drain and exit on its own.
        self.input.take();
    }
}

struct WorkerContext {
    device: Arc<D3D11Device>,
    pool: Option<Arc<Nv12Pool>>,
    config: EncoderConfig,
    output_size: PhysicalSize,
    converter: Converter,
    packets: Sender<EncodedPacket>,
    shared: Arc<Shared>,
}

fn run_worker(
    ctx: WorkerContext,
    input: &Receiver<Input>,
    ready: &SyncSender<Result<EncoderInfo, CodecError>>,
) -> Result<(), CodecError> {
    // SAFETY: balanced by CoUninitialize below, after every COM object is dropped.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let result = (|| {
        let ctx = match NvencWorker::open(ctx) {
            Ok(worker) => {
                let _ = ready.send(Ok(worker.info.clone()));
                return worker.run(input);
            }
            Err(ctx) => *ctx,
        };
        let mut worker = match Worker::open(ctx) {
            Ok(w) => w,
            Err(e) => {
                let _ = ready.send(Err(e));
                return Ok(());
            }
        };
        let _ = ready.send(Ok(worker.info.clone()));
        if worker.events.is_some() {
            worker.run_async(input)
        } else {
            worker.run_sync(input)
        }
    })();
    if com.is_ok() {
        // SAFETY: matches the successful CoInitializeEx above.
        unsafe { CoUninitialize() };
    }
    result
}

/// Gives one access unit to the receiver. `sets` are the SPS and PPS of a
/// keyframe.
fn publish(
    ctx: &WorkerContext,
    (time, decode): (i64, i64),
    data: Vec<u8>,
    sets: Option<(&[u8], &[u8])>,
) -> Result<(), CodecError> {
    let s = &ctx.shared;
    if let Some((sps, pps)) = sets {
        let mut avcc = s.avcc.lock().unwrap_or_else(PoisonError::into_inner);
        if avcc.is_none() {
            *avcc = Some(h264::avc_decoder_configuration_record(sps, pps)?);
        }
        s.keyframes.fetch_add(1, Ordering::Relaxed);
    }
    s.packets.fetch_add(1, Ordering::Relaxed);
    s.bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
    let packet = EncodedPacket {
        pts: MediaTime::from_nanos(time.saturating_mul(100)),
        dts: MediaTime::from_nanos(decode.saturating_mul(100)),
        keyframe: sets.is_some(),
        data,
    };
    // The receiver only goes away when the encoder is dropped unfinished.
    let _ = ctx.packets.send(packet);
    Ok(())
}

/// Encodes on an NVIDIA card through its own interface.
struct NvencWorker {
    // Closed before the surfaces and the device of `ctx`.
    encoder: Nvenc,
    ctx: WorkerContext,
    info: EncoderInfo,
}

impl NvencWorker {
    /// The context is handed back when the capture device is not an NVIDIA
    /// card, or its encoder cannot be used.
    fn open(ctx: WorkerContext) -> Result<Self, Box<WorkerContext>> {
        let adapter = ctx.device.adapter();
        let pool = match &ctx.pool {
            Some(pool)
                if adapter.vendor_id == nvenc::VENDOR && ctx.config.preference == EncoderPreference::HardwareFirst =>
            {
                Arc::clone(pool)
            }
            _ => return Err(Box::new(ctx)),
        };
        match Nvenc::open(Arc::clone(&ctx.device), pool, &ctx.config) {
            Ok(mut encoder) => {
                if let Err(e) = Self::wake(&mut encoder) {
                    tracing::warn!("NVIDIA's own encoder does not encode: {e}");
                    // Closed before the surfaces are used by another encoder.
                    drop(encoder);
                    return Err(Box::new(ctx));
                }
                let info = EncoderInfo {
                    name: "NVIDIA NVENC".into(),
                    hardware: true,
                    adapter_luid: Some(format_luid(luid_u64(adapter.luid))),
                    gpu_input: true,
                    asynchronous: false,
                    converter: ctx.converter,
                    encoded_size: ctx.output_size,
                    rate_control: RateControl::Quality {
                        quality: ctx.config.quality.clamp(1, 100),
                    },
                    gop_frames: ctx.config.gop_frames(),
                    b_frames_disabled: true,
                };
                tracing::info!("H.264 encoder selected: {} on {}", info.name, adapter.name);
                Ok(Self { encoder, ctx, info })
            }
            Err(e) => {
                tracing::warn!("NVIDIA's own encoder cannot be used: {e}");
                Err(Box::new(ctx))
            }
        }
    }

    /// Encodes a few pictures for nothing: proves that the encoder works while
    /// another can still be chosen, and brings the card out of its idle state,
    /// which would otherwise hold back the first images of a recording.
    fn wake(encoder: &mut Nvenc) -> Result<(), CodecError> {
        let begin = Instant::now();
        let mut n = 0;
        while n < 2 || begin.elapsed() < WAKE {
            encoder.encode(0, n, 1, n == 0)?;
            n += 1;
        }
        Ok(())
    }

    fn run(mut self, input: &Receiver<Input>) -> Result<(), CodecError> {
        let interval = i64::try_from(self.ctx.config.keyframe_interval.as_nanos() / 100).unwrap_or(i64::MAX);
        let mut last_keyframe: Option<i64> = None;
        while let Ok(frame) = input.recv() {
            let (time, duration) = frame.times();
            let Input::Gpu { slot, .. } = frame else {
                return Err(CodecError::Unsupported("a picture in memory for the NVIDIA encoder"));
            };
            // As in `Worker::keyframe_by_time`.
            let due = last_keyframe.is_some_and(|last| time.saturating_sub(last) >= interval);
            // The stream starts here, after the pictures of `wake`.
            let keyframe = due || last_keyframe.is_none();
            let encoded = self.encoder.encode(slot, time, duration, keyframe);
            if let Some(pool) = &self.ctx.pool {
                pool.release(slot);
            }
            let encoded = encoded?;
            if encoded.keyframe {
                last_keyframe = Some(time);
                if due {
                    self.ctx.shared.forced_keyframes.fetch_add(1, Ordering::Relaxed);
                }
                let sets = h264::parameter_sets(&encoded.data).map(|(s, p)| (s.to_vec(), p.to_vec()));
                let (sps, pps) = sets.ok_or(CodecError::Unsupported("NVIDIA keyframe without SPS/PPS"))?;
                publish(&self.ctx, (time, time), encoded.data, Some((&sps, &pps)))?;
            } else {
                publish(&self.ctx, (time, time), encoded.data, None)?;
            }
        }
        Ok(())
    }
}

enum Output {
    Produced,
    NeedMoreInput,
    StreamChanged,
}

struct Worker {
    ctx: WorkerContext,
    /// What made `transform`, to shut it down.
    activate: IMFActivate,
    transform: IMFTransform,
    /// Present for asynchronous (hardware) encoders.
    events: Option<IMFMediaEventGenerator>,
    /// Kept alive for the encoder's lifetime.
    _manager: Option<IMFDXGIDeviceManager>,
    gpu_input: bool,
    provides_samples: bool,
    output_buffer_size: u32,
    readback: Readback,
    info: EncoderInfo,
    /// No sample has been given to the encoder yet.
    first_sample: bool,
    /// Sample time (100 ns) of the last keyframe produced or requested.
    last_keyframe: Option<i64>,
    /// For keyframe requests; `None` if the encoder refused one.
    codec_api: Option<ICodecAPI>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        // SAFETY: plain message to a live MFT.
        let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0) };
        // A hardware encoder holds on to itself, its surfaces and the device
        // until it is shut down: over 100 MB for each recording.
        // SAFETY: the transform is not used after this.
        if let Err(e) = unsafe { self.activate.ShutdownObject() } {
            tracing::warn!("shutting the encoder down: {e}");
        }
    }
}

impl Worker {
    fn open(ctx: WorkerContext) -> Result<Self, CodecError> {
        startup()?;
        let device_luid = luid_u64(ctx.device.adapter().luid);
        let mut attempts: Vec<(Candidate, bool)> = Vec::new();
        if ctx.config.preference == EncoderPreference::HardwareFirst && ctx.pool.is_some() {
            match select::hardware_for_adapter(device_luid) {
                Ok(found) => {
                    for c in &found {
                        tracing::info!(
                            "hardware H.264 encoder on the capture adapter {}: {}",
                            format_luid(device_luid),
                            c.name
                        );
                    }
                    if found.is_empty() {
                        tracing::info!(
                            "no hardware H.264 encoder on the capture adapter {}",
                            format_luid(device_luid)
                        );
                    }
                    // Try the GPU vendor's own encoder first: on a hybrid laptop the
                    // other vendor's encoder is listed too but cannot use this device.
                    let vendor = ctx.device.adapter().vendor_id;
                    let mut found = found;
                    found.sort_by_key(|c| c.vendor_id != Some(vendor));
                    attempts.extend(found.into_iter().map(|c| (c, true)));
                }
                Err(e) => tracing::warn!("hardware encoder enumeration failed: {e}"),
            }
        }
        attempts.extend(select::software()?.into_iter().map(|c| (c, false)));

        let mut failures = Vec::new();
        let mut ctx = Some(ctx);
        for (candidate, hardware) in attempts {
            let name = candidate.name.clone();
            let Some(c) = ctx.take() else { break };
            if hardware && let Err(e) = Self::prove(&c, &candidate) {
                tracing::warn!("H.264 encoder {name} does not encode: {e}");
                failures.push(format!("{name}: {e}"));
                ctx = Some(c);
                continue;
            }
            match Self::configure(c, candidate, hardware) {
                Ok(worker) => {
                    let i = &worker.info;
                    tracing::info!(
                        "H.264 encoder selected: {} ({}, adapter {}, {} input, {:?})",
                        i.name,
                        if i.hardware { "hardware" } else { "software" },
                        i.adapter_luid.as_deref().unwrap_or("none"),
                        if i.gpu_input { "GPU" } else { "CPU" },
                        i.rate_control
                    );
                    return Ok(worker);
                }
                Err(failed) => {
                    let (c, e) = *failed;
                    tracing::warn!("H.264 encoder {name} could not be configured: {e}");
                    failures.push(format!("{name}: {e}"));
                    ctx = Some(c);
                }
            }
        }
        Err(CodecError::NoEncoder(if failures.is_empty() {
            "none installed".into()
        } else {
            failures.join("; ")
        }))
    }

    /// Encodes a few pictures for nothing. Some drivers accept every setting
    /// and then fail, or never answer, once pictures come: this tells while
    /// another encoder can still be chosen. Done once for each encoder and
    /// size while the app runs.
    fn prove(ctx: &WorkerContext, candidate: &Candidate) -> Result<(), CodecError> {
        static PROVEN: Mutex<Vec<(String, Option<u64>, PhysicalSize)>> = Mutex::new(Vec::new());
        let key = (candidate.name.clone(), candidate.luid, ctx.output_size);
        if PROVEN.lock().unwrap_or_else(PoisonError::into_inner).contains(&key) {
            return Ok(());
        }
        let begin = Instant::now();
        // Its packets and its counts go nowhere.
        let (packets, encoded) = channel();
        let trial = WorkerContext {
            device: Arc::clone(&ctx.device),
            pool: ctx.pool.clone(),
            config: ctx.config.clone(),
            output_size: ctx.output_size,
            converter: ctx.converter,
            packets,
            shared: Arc::default(),
        };
        let mut worker = Self::configure(trial, candidate.clone(), true).map_err(|failed| failed.1)?;
        let result = worker.encode_trial(begin + TRIAL_TIMEOUT);
        drop(worker);
        // The surfaces come back a little after the encoder is gone.
        while ctx.pool.as_ref().is_some_and(|p| p.in_use() > 0) && begin.elapsed() < TRIAL_TIMEOUT {
            std::thread::sleep(Duration::from_millis(1));
        }
        ctx.device.trim();
        result?;
        if !encoded.try_iter().next().is_some_and(|p| p.keyframe) {
            return Err(CodecError::Unsupported("the first picture is not a keyframe"));
        }
        tracing::info!(
            "{} proved that it encodes in {:.0} ms",
            candidate.name,
            begin.elapsed().as_secs_f64() * 1e3
        );
        PROVEN.lock().unwrap_or_else(PoisonError::into_inner).push(key);
        Ok(())
    }

    /// Encodes [`TRIAL_PICTURES`] surfaces, whatever they show, and drains.
    fn encode_trial(&mut self, deadline: Instant) -> Result<(), CodecError> {
        let duration = HNS_PER_SECOND / i64::from(self.ctx.config.fps.max(1));
        let mut inputs = (0..TRIAL_PICTURES).map(|i| (i * duration, duration));
        let Some(events) = self.events.clone() else {
            while let Some(sample) = self.trial_sample(&mut inputs)? {
                // SAFETY: the sample is fully built.
                unsafe { self.transform.ProcessInput(0, &sample, 0) }.map_err(win32("IMFTransform::ProcessInput"))?;
                self.pull_outputs()?;
            }
            self.begin_drain()?;
            return self.pull_outputs();
        };
        let mut draining = false;
        while Instant::now() < deadline {
            // SAFETY: plain call; it does not wait.
            let event = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                Err(e) => return Err(win32("IMFMediaEventGenerator::GetEvent")(e)),
            };
            // SAFETY: plain getter.
            let kind = unsafe { event.GetType() }.map_err(win32("IMFMediaEvent::GetType"))?;
            let kind = MF_EVENT_TYPE(i32::try_from(kind).unwrap_or(-1));
            if kind == METransformNeedInput && !draining {
                if let Some(sample) = self.trial_sample(&mut inputs)? {
                    // SAFETY: the MFT asked for input; the sample is fully built.
                    unsafe { self.transform.ProcessInput(0, &sample, 0) }
                        .map_err(win32("IMFTransform::ProcessInput"))?;
                } else {
                    draining = true;
                    self.begin_drain()?;
                }
            } else if kind == METransformHaveOutput {
                self.process_output()?;
            } else if kind == METransformDrainComplete {
                return Ok(());
            }
        }
        Err(CodecError::DrainTimeout(TRIAL_TIMEOUT))
    }

    fn trial_sample(&mut self, inputs: &mut impl Iterator<Item = (i64, i64)>) -> Result<Option<IMFSample>, CodecError> {
        let Some((time, duration)) = inputs.next() else {
            return Ok(None);
        };
        let slot = self.ctx.pool.as_ref().and_then(|p| p.acquire());
        let slot = slot.ok_or(CodecError::Unsupported("no surface left for a trial"))?;
        self.sample_for(Input::Gpu { slot, time, duration }).map(Some)
    }

    /// Activates and configures one candidate. On failure the context is
    /// handed back so the next candidate can be tried.
    fn configure(
        ctx: WorkerContext,
        candidate: Candidate,
        hardware: bool,
    ) -> Result<Self, Box<(WorkerContext, CodecError)>> {
        match Self::try_configure(&ctx, &candidate, hardware) {
            Ok(parts) => Ok(parts.into_worker(ctx, candidate, hardware)),
            Err(e) => {
                // SAFETY: releases the MFT the failed attempt may have created.
                let _ = unsafe { candidate.activate.ShutdownObject() };
                Err(Box::new((ctx, e)))
            }
        }
    }

    fn try_configure(ctx: &WorkerContext, candidate: &Candidate, hardware: bool) -> Result<Parts, CodecError> {
        // SAFETY: creates the MFT described by the activation object.
        let transform: IMFTransform =
            unsafe { candidate.activate.ActivateObject() }.map_err(win32("ActivateObject"))?;
        // SAFETY: plain attribute access on a live MFT.
        let attributes = unsafe { transform.GetAttributes() }.map_err(win32("IMFTransform::GetAttributes"))?;
        // SAFETY: as above.
        let asynchronous = unsafe { attributes.GetUINT32(&MF_TRANSFORM_ASYNC) }.unwrap_or(0) != 0;
        if asynchronous {
            // SAFETY: as above.
            unsafe { attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1) }
                .map_err(win32("MF_TRANSFORM_ASYNC_UNLOCK"))?;
        }
        // SAFETY: as above.
        let d3d_aware = unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) != 0;
        let gpu_input = d3d_aware && ctx.pool.is_some();
        if hardware && !gpu_input {
            return Err(CodecError::Unsupported("hardware encoder without D3D11 input"));
        }

        let manager = if gpu_input {
            let mut token = 0u32;
            let mut manager = None;
            // SAFETY: valid out-pointers.
            unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }
                .map_err(win32("MFCreateDXGIDeviceManager"))?;
            let manager = manager.ok_or(CodecError::Unsupported("no DXGI device manager"))?;
            // SAFETY: the capture device, shared with the encoder through the manager.
            unsafe { manager.ResetDevice(ctx.device.device(), token) }
                .map_err(win32("IMFDXGIDeviceManager::ResetDevice"))?;
            // The encoder accepting our device is what proves it runs on the capture
            // adapter: MFTEnum2 lists encoders of other adapters too.
            // SAFETY: the message takes the manager pointer; the MFT adds its own reference.
            unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }
                .map_err(win32("MFT_MESSAGE_SET_D3D_MANAGER"))?;
            Some(manager)
        } else {
            None
        };

        let settings = apply_codec_settings(&transform, &ctx.config);
        let size = ctx.output_size;
        let fps = ctx.config.fps.max(1);
        let output = output_type(&transform, &ctx.config, size)?;
        // SAFETY: encoders take the output type first.
        unsafe { transform.SetOutputType(0, &output, 0) }.map_err(win32("IMFTransform::SetOutputType"))?;
        let input = video_type(
            available_type(&transform, Direction::Input, &MFVideoFormat_NV12),
            &MFVideoFormat_NV12,
            size,
            fps,
        )?;
        // SAFETY: as above.
        unsafe { transform.SetInputType(0, &input, 0) }.map_err(win32("IMFTransform::SetInputType"))?;

        // SAFETY: as above.
        unsafe { transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0) }
            .map_err(win32("NOTIFY_BEGIN_STREAMING"))?;
        // SAFETY: as above.
        unsafe { transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0) }
            .map_err(win32("NOTIFY_START_OF_STREAM"))?;
        let events = if asynchronous {
            Some(
                transform
                    .cast::<IMFMediaEventGenerator>()
                    .map_err(win32("IMFMediaEventGenerator"))?,
            )
        } else {
            None
        };
        Ok(Parts {
            transform,
            events,
            manager,
            gpu_input,
            asynchronous,
            settings,
        })
    }

    fn run_async(&mut self, input: &Receiver<Input>) -> Result<(), CodecError> {
        let Some(events) = self.events.clone() else {
            return Ok(());
        };
        let mut draining = false;
        loop {
            // SAFETY: blocking wait for the next MFT event.
            let event =
                unsafe { events.GetEvent(MF_EVENT_FLAG_NONE) }.map_err(win32("IMFMediaEventGenerator::GetEvent"))?;
            // SAFETY: plain getter.
            let kind = unsafe { event.GetType() }.map_err(win32("IMFMediaEvent::GetType"))?;
            let kind = MF_EVENT_TYPE(i32::try_from(kind).unwrap_or(-1));
            if kind == METransformNeedInput && !draining {
                match input.recv() {
                    Ok(frame) => {
                        let sample = self.sample_for(frame)?;
                        // SAFETY: the MFT asked for input; the sample is fully built.
                        unsafe { self.transform.ProcessInput(0, &sample, 0) }
                            .map_err(win32("IMFTransform::ProcessInput"))?;
                    }
                    Err(_) => {
                        draining = true;
                        self.begin_drain()?;
                    }
                }
            } else if kind == METransformHaveOutput {
                // One ProcessOutput per event. After a stream change the encoder
                // raises a new METransformHaveOutput; calling ProcessOutput again
                // without it fails with E_UNEXPECTED (seen with Intel Quick Sync).
                self.process_output()?;
            } else if kind == METransformDrainComplete {
                return Ok(());
            }
        }
    }

    fn run_sync(&mut self, input: &Receiver<Input>) -> Result<(), CodecError> {
        while let Ok(frame) = input.recv() {
            let sample = self.sample_for(frame)?;
            // The MFT refuses input while output is pending: collect it and retry.
            let mut retries = 0;
            loop {
                // SAFETY: the sample is fully built.
                match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                    Ok(()) => break,
                    Err(e) if e.code() == MF_E_NOTACCEPTING && retries < 8 => {
                        retries += 1;
                        self.pull_outputs()?;
                    }
                    Err(e) => {
                        return Err(CodecError::Win32 {
                            operation: "IMFTransform::ProcessInput",
                            source: e,
                        });
                    }
                }
            }
            self.pull_outputs()?;
        }
        self.begin_drain()?;
        self.pull_outputs()
    }

    fn begin_drain(&self) -> Result<(), CodecError> {
        // SAFETY: plain messages to a live MFT.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0) }
            .map_err(win32("NOTIFY_END_OF_STREAM"))?;
        // SAFETY: as above.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }.map_err(win32("COMMAND_DRAIN"))
    }

    fn pull_outputs(&mut self) -> Result<(), CodecError> {
        loop {
            match self.process_output()? {
                Output::Produced | Output::StreamChanged => {}
                Output::NeedMoreInput => return Ok(()),
            }
        }
    }

    fn process_output(&mut self) -> Result<Output, CodecError> {
        let provided = if self.provides_samples {
            None
        } else {
            Some(memory_sample(self.output_buffer_size)?)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(provided),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        // SAFETY: one output buffer descriptor, as declared.
        let result = unsafe { self.transform.ProcessOutput(0, &mut buffers, &mut status) };
        // SAFETY: take back the references held by the descriptor, exactly once.
        let sample = unsafe { ManuallyDrop::take(&mut buffers[0].pSample) };
        // SAFETY: as above.
        drop(unsafe { ManuallyDrop::take(&mut buffers[0].pEvents) });
        match result {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(Output::NeedMoreInput),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                self.renegotiate()?;
                return Ok(Output::StreamChanged);
            }
            Err(e) => {
                return Err(CodecError::Win32 {
                    operation: "IMFTransform::ProcessOutput",
                    source: e,
                });
            }
        }
        if let Some(sample) = sample {
            self.emit(&sample)?;
        }
        Ok(Output::Produced)
    }

    /// The encoder changed its output format (often once, before the first
    /// frame): accept its preferred type and refresh the stream info.
    fn renegotiate(&mut self) -> Result<(), CodecError> {
        // The proposed type alone would drop our bitrate, profile and colour.
        let output = output_type(&self.transform, &self.ctx.config, self.ctx.output_size)?;
        // SAFETY: plain call on a live MFT.
        unsafe { self.transform.SetOutputType(0, &output, 0) }.map_err(win32("SetOutputType after stream change"))?;
        self.refresh_stream_info()?;
        self.ctx.shared.stream_changes.fetch_add(1, Ordering::Relaxed);
        tracing::info!("encoder output type renegotiated (MF_E_TRANSFORM_STREAM_CHANGE)");
        Ok(())
    }

    fn refresh_stream_info(&mut self) -> Result<(), CodecError> {
        // SAFETY: plain getter.
        let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(win32("GetOutputStreamInfo"))?;
        let flags = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        self.provides_samples = info.dwFlags & flags != 0;
        let fallback = u32::try_from(nv12::nv12_len(self.ctx.output_size)).unwrap_or(u32::MAX);
        self.output_buffer_size = if info.cbSize > 0 { info.cbSize } else { fallback };
        Ok(())
    }

    fn emit(&mut self, sample: &IMFSample) -> Result<(), CodecError> {
        // SAFETY: plain getters on an output sample.
        let time = unsafe { sample.GetSampleTime() }.map_err(win32("GetSampleTime"))?;
        // SAFETY: as above; absent means "same as the presentation time".
        let decode = unsafe { sample.GetUINT64(&MFSampleExtension_DecodeTimestamp) }
            .ok()
            .and_then(|v| i64::try_from(v).ok())
            .unwrap_or(time);
        // SAFETY: as above.
        let clean_point = unsafe { sample.GetUINT32(&MFSampleExtension_CleanPoint) }.unwrap_or(0) != 0;
        let mut data = read_sample(sample)?;
        let keyframe = clean_point || h264::is_idr(&data);

        let sets = if keyframe {
            let in_band = h264::parameter_sets(&data).map(|(s, p)| (s.to_vec(), p.to_vec()));
            let sets = match in_band {
                Some(sets) => sets,
                None => {
                    // Some encoders only put SPS/PPS in the media type: prepend them,
                    // so every keyframe can start a decoder on its own.
                    let header = self.sequence_header().ok_or(CodecError::Unsupported(
                        "keyframe without SPS/PPS and no sequence header in the media type",
                    ))?;
                    let sets = h264::parameter_sets(&header)
                        .map(|(s, p)| (s.to_vec(), p.to_vec()))
                        .ok_or(CodecError::Unsupported("sequence header without SPS/PPS"))?;
                    data.splice(0..0, header);
                    sets
                }
            };
            self.last_keyframe = Some(self.last_keyframe.map_or(time, |k| k.max(time)));
            Some(sets)
        } else {
            None
        };
        let sets = sets.as_ref().map(|(s, p)| (s.as_slice(), p.as_slice()));
        publish(&self.ctx, (time, decode), data, sets)
    }

    fn sequence_header(&self) -> Option<Vec<u8>> {
        // SAFETY: plain getters on the current output type.
        let current = unsafe { self.transform.GetOutputCurrentType(0) }.ok()?;
        // SAFETY: as above.
        let len = unsafe { current.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) }.ok()?;
        let mut blob = vec![0u8; len as usize];
        // SAFETY: the buffer has exactly `len` bytes.
        unsafe { current.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None) }.ok()?;
        Some(blob)
    }

    /// The GOP is a frame count, but capture delivers fewer frames while the
    /// screen is still: a keyframe is requested once `keyframe_interval` has
    /// passed since the last one, which bounds both the seek distance and
    /// what a crash can lose (one MP4 fragment per GOP).
    fn keyframe_by_time(&mut self, time: i64) {
        let interval = i64::try_from(self.ctx.config.keyframe_interval.as_nanos() / 100).unwrap_or(i64::MAX);
        let Some(last) = self.last_keyframe else {
            // The first frame is a keyframe.
            self.last_keyframe = Some(time);
            return;
        };
        if time.saturating_sub(last) < interval {
            return;
        }
        let Some(api) = &self.codec_api else {
            return;
        };
        // SAFETY: valid GUID and VARIANT for the duration of the call; applies to the next input.
        if unsafe { api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &variant_u32(1)) }.is_ok() {
            self.ctx.shared.forced_keyframes.fetch_add(1, Ordering::Relaxed);
            self.last_keyframe = Some(time);
        } else {
            tracing::warn!("the encoder refused a keyframe request; keyframes follow the GOP frame count only");
            self.codec_api = None;
        }
    }

    /// Builds the input sample for one frame. GPU frames given to a D3D11
    /// encoder are tracked: their surface returns to the pool only when Media
    /// Foundation releases the sample.
    fn sample_for(&mut self, frame: Input) -> Result<IMFSample, CodecError> {
        let (time, duration) = frame.times();
        self.keyframe_by_time(time);
        let sample = match frame {
            Input::Gpu { slot, .. } => {
                let pool = self
                    .ctx
                    .pool
                    .clone()
                    .ok_or(CodecError::Unsupported("GPU frame without surfaces"))?;
                if self.gpu_input {
                    tracked_sample(&pool, slot)?
                } else {
                    // Software encoder: copy the surface to memory and free it at once.
                    let size = pool.size();
                    let copied = self.readback.read(
                        self.ctx.device.device(),
                        self.ctx.device.immediate_context(),
                        pool.surface(slot),
                        DXGI_FORMAT_NV12,
                        size,
                        |bytes, pitch| pack_nv12(bytes, pitch, size),
                    );
                    pool.release(slot);
                    bytes_sample(&copied?)?
                }
            }
            Input::Cpu { nv12, .. } => bytes_sample(&nv12)?,
        };
        // SAFETY: plain setters on a fresh sample.
        unsafe { sample.SetSampleTime(time) }.map_err(win32("SetSampleTime"))?;
        // SAFETY: as above.
        unsafe { sample.SetSampleDuration(duration) }.map_err(win32("SetSampleDuration"))?;
        if self.first_sample {
            // The start of a stream is a discontinuity (ffmpeg's h264_mf flags it too).
            // SAFETY: plain attribute setter.
            unsafe { sample.SetUINT32(&MFSampleExtension_Discontinuity, 1) }
                .map_err(win32("MFSampleExtension_Discontinuity"))?;
            self.first_sample = false;
        }
        Ok(sample)
    }
}

struct Parts {
    transform: IMFTransform,
    events: Option<IMFMediaEventGenerator>,
    manager: Option<IMFDXGIDeviceManager>,
    gpu_input: bool,
    asynchronous: bool,
    settings: CodecSettings,
}

impl Parts {
    fn into_worker(self, ctx: WorkerContext, candidate: Candidate, hardware: bool) -> Worker {
        let info = EncoderInfo {
            name: candidate.name,
            hardware,
            adapter_luid: if hardware {
                candidate.luid.map(format_luid)
            } else {
                None
            },
            gpu_input: self.gpu_input,
            asynchronous: self.asynchronous,
            converter: ctx.converter,
            encoded_size: ctx.output_size,
            rate_control: self.settings.rate_control,
            gop_frames: ctx.config.gop_frames(),
            b_frames_disabled: self.settings.b_frames_disabled,
        };
        let codec_api = self.transform.cast::<ICodecAPI>().ok();
        let mut worker = Worker {
            ctx,
            activate: candidate.activate,
            transform: self.transform,
            events: self.events,
            _manager: self.manager,
            gpu_input: self.gpu_input,
            provides_samples: false,
            output_buffer_size: 0,
            readback: Readback::new(),
            info,
            first_sample: true,
            last_keyframe: None,
            codec_api,
        };
        if let Err(e) = worker.refresh_stream_info() {
            tracing::warn!("could not read the encoder output stream info: {e}");
        }
        worker
    }
}

struct CodecSettings {
    rate_control: RateControl,
    b_frames_disabled: bool,
}

/// Rate control, GOP and B-frames through `ICodecAPI`. Low-latency mode is
/// deliberately not used: it makes the encoder take one frame at a time, and
/// Intel Quick Sync then fell behind 1080p at 72 fps (66 fps encoded); without
/// it, every frame was encoded. B-frames stay disabled either way. Every
/// setting is best effort: drivers differ in what they accept, so the
/// outcome is recorded rather than assumed.
fn apply_codec_settings(transform: &IMFTransform, config: &EncoderConfig) -> CodecSettings {
    let Ok(api) = transform.cast::<ICodecAPI>() else {
        return CodecSettings {
            rate_control: RateControl::EncoderDefault,
            b_frames_disabled: false,
        };
    };
    let set = |key: &GUID, value: VARIANT| {
        // SAFETY: valid GUID and VARIANT for the duration of the call.
        unsafe { api.SetValue(key, &value) }.is_ok()
    };
    let mode = |m: i32| variant_u32(u32::try_from(m).unwrap_or(0));
    let bitrate = config.effective_bitrate();
    let quality = u32::from(config.quality.clamp(1, 100));

    let rate_control = if set(
        &CODECAPI_AVEncCommonRateControlMode,
        mode(eAVEncCommonRateControlMode_Quality.0),
    ) && set(&CODECAPI_AVEncCommonQuality, variant_u32(quality))
    {
        RateControl::Quality {
            quality: config.quality.clamp(1, 100),
        }
    } else if set(
        &CODECAPI_AVEncCommonRateControlMode,
        mode(eAVEncCommonRateControlMode_UnconstrainedVBR.0),
    ) && set(&CODECAPI_AVEncCommonMeanBitRate, variant_u32(bitrate))
    {
        RateControl::UnconstrainedVbr { bitrate }
    } else if set(
        &CODECAPI_AVEncCommonRateControlMode,
        mode(eAVEncCommonRateControlMode_PeakConstrainedVBR.0),
    ) && set(&CODECAPI_AVEncCommonMeanBitRate, variant_u32(bitrate))
        && set(
            &CODECAPI_AVEncCommonMaxBitRate,
            variant_u32(bitrate.saturating_mul(3) / 2),
        )
    {
        RateControl::PeakConstrainedVbr {
            bitrate,
            peak: bitrate.saturating_mul(3) / 2,
        }
    } else if set(
        &CODECAPI_AVEncCommonRateControlMode,
        mode(eAVEncCommonRateControlMode_CBR.0),
    ) && set(&CODECAPI_AVEncCommonMeanBitRate, variant_u32(bitrate))
    {
        RateControl::Cbr { bitrate }
    } else {
        RateControl::EncoderDefault
    };
    if !set(&CODECAPI_AVEncMPVGOPSize, variant_u32(config.gop_frames())) {
        tracing::warn!("the encoder refused a GOP of {} frames", config.gop_frames());
    }
    // Fewer pictures in flight inside the encoder: 16 MB less with Intel at
    // 1080p, for the same pictures and file size.
    if !set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true)) {
        tracing::debug!("the encoder has no low-latency mode");
    }
    CodecSettings {
        rate_control,
        b_frames_disabled: set(&CODECAPI_AVEncMPVDefaultBPictureCount, variant_u32(0)),
    }
}

/// The H.264 output type: the encoder's proposal with our size, rate,
/// bitrate, profile and colour on top (as ffmpeg's h264_mf does), so that
/// vendor-specific attributes survive.
fn output_type(
    transform: &IMFTransform,
    config: &EncoderConfig,
    size: PhysicalSize,
) -> Result<IMFMediaType, CodecError> {
    let base = available_type(transform, Direction::Output, &MFVideoFormat_H264);
    let output = video_type(base, &MFVideoFormat_H264, size, config.fps.max(1))?;
    // SAFETY: plain attribute setters.
    unsafe { output.SetUINT32(&MF_MT_AVG_BITRATE, config.effective_bitrate()) }.map_err(win32("MF_MT_AVG_BITRATE"))?;
    // SAFETY: as above.
    unsafe { output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32) }
        .map_err(win32("MF_MT_MPEG2_PROFILE"))?;
    Ok(output)
}

#[derive(Clone, Copy)]
pub(super) enum Direction {
    Input,
    Output,
}

/// The first type of `subtype` the encoder proposes for a stream. Input types
/// can only be listed once the output type is set.
pub(super) fn available_type(transform: &IMFTransform, direction: Direction, subtype: &GUID) -> Option<IMFMediaType> {
    (0..64)
        .map_while(|i| match direction {
            // SAFETY: plain enumeration; stops at MF_E_NO_MORE_TYPES.
            Direction::Input => unsafe { transform.GetInputAvailableType(0, i) }.ok(),
            // SAFETY: as above.
            Direction::Output => unsafe { transform.GetOutputAvailableType(0, i) }.ok(),
        })
        // SAFETY: plain attribute getter.
        .find(|t| unsafe { t.GetGUID(&MF_MT_SUBTYPE) }.is_ok_and(|g| g == *subtype))
}

/// A video media type with explicit BT.709 limited-range colour, the same
/// colour the converter produces. `base` is a type proposed by the encoder;
/// without one a blank type is used.
fn video_type(
    base: Option<IMFMediaType>,
    subtype: &GUID,
    size: PhysicalSize,
    fps: u32,
) -> Result<IMFMediaType, CodecError> {
    let t = match base {
        Some(t) => t,
        // SAFETY: plain constructor.
        None => unsafe { MFCreateMediaType() }.map_err(win32("MFCreateMediaType"))?,
    };
    let set_guid = |k: &GUID, v: &GUID| {
        // SAFETY: plain attribute setter.
        unsafe { t.SetGUID(k, v) }.map_err(win32("IMFMediaType::SetGUID"))
    };
    let set_u32 = |k: &GUID, v: u32| {
        // SAFETY: plain attribute setter.
        unsafe { t.SetUINT32(k, v) }.map_err(win32("IMFMediaType::SetUINT32"))
    };
    let set_u64 = |k: &GUID, v: u64| {
        // SAFETY: plain attribute setter.
        unsafe { t.SetUINT64(k, v) }.map_err(win32("IMFMediaType::SetUINT64"))
    };
    set_guid(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    set_guid(&MF_MT_SUBTYPE, subtype)?;
    set_u64(&MF_MT_FRAME_SIZE, pack(size.width, size.height))?;
    set_u64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
    set_u64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    set_u32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
    set_u32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
    set_u32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
    set_u32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
    set_u32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
    Ok(t)
}

/// Returns its NV12 surface to the pool when Media Foundation releases the
/// sample built on it.
#[implement(IMFAsyncCallback)]
struct SurfaceReturn {
    pool: Arc<Nv12Pool>,
    slot: usize,
}

impl IMFAsyncCallback_Impl for SurfaceReturn_Impl {
    fn GetParameters(&self, _flags: *mut u32, _queue: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Invoke(&self, _result: windows::core::Ref<'_, IMFAsyncResult>) -> windows::core::Result<()> {
        self.pool.release(self.slot);
        Ok(())
    }
}

fn tracked_sample(pool: &Arc<Nv12Pool>, slot: usize) -> Result<IMFSample, CodecError> {
    // SAFETY: plain constructor.
    let tracked: IMFTrackedSample = unsafe { MFCreateTrackedSample() }.map_err(win32("MFCreateTrackedSample"))?;
    let sample: IMFSample = tracked.cast().map_err(win32("IMFSample"))?;
    // SAFETY: wraps subresource 0 of a live NV12 texture.
    let buffer = unsafe { MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, pool.surface(slot), 0, false) }
        .map_err(win32("MFCreateDXGISurfaceBuffer"))?;
    let two_d: IMF2DBuffer = buffer.cast().map_err(win32("IMF2DBuffer"))?;
    // SAFETY: plain getter and setter on the new buffer.
    let len = unsafe { two_d.GetContiguousLength() }.map_err(win32("GetContiguousLength"))?;
    // SAFETY: as above.
    unsafe { buffer.SetCurrentLength(len) }.map_err(win32("SetCurrentLength"))?;
    // SAFETY: as above.
    unsafe { sample.AddBuffer(&buffer) }.map_err(win32("AddBuffer"))?;
    let callback: IMFAsyncCallback = SurfaceReturn {
        pool: Arc::clone(pool),
        slot,
    }
    .into();
    // SAFETY: from here on the surface is released by the callback, never by us.
    unsafe { tracked.SetAllocator(&callback, None::<&IUnknown>) }.map_err(win32("IMFTrackedSample::SetAllocator"))?;
    Ok(sample)
}

pub(super) fn memory_sample(capacity: u32) -> Result<IMFSample, CodecError> {
    // SAFETY: plain constructors.
    let buffer = unsafe { MFCreateMemoryBuffer(capacity) }.map_err(win32("MFCreateMemoryBuffer"))?;
    // SAFETY: as above.
    let sample = unsafe { MFCreateSample() }.map_err(win32("MFCreateSample"))?;
    // SAFETY: as above.
    unsafe { sample.AddBuffer(&buffer) }.map_err(win32("AddBuffer"))?;
    Ok(sample)
}

pub(super) fn bytes_sample(bytes: &[u8]) -> Result<IMFSample, CodecError> {
    let len = u32::try_from(bytes.len()).map_err(|_| CodecError::Unsupported("frame over 4 GiB"))?;
    // SAFETY: plain constructor.
    let buffer = unsafe { MFCreateMemoryBuffer(len) }.map_err(win32("MFCreateMemoryBuffer"))?;
    let mut ptr = std::ptr::null_mut();
    // SAFETY: locks a buffer of `len` bytes; unlocked right after the copy.
    unsafe { buffer.Lock(&mut ptr, None, None) }.map_err(win32("IMFMediaBuffer::Lock"))?;
    // SAFETY: `ptr` points to at least `len` writable bytes while locked.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    // SAFETY: matches the Lock above.
    unsafe { buffer.Unlock() }.map_err(win32("IMFMediaBuffer::Unlock"))?;
    // SAFETY: plain setter.
    unsafe { buffer.SetCurrentLength(len) }.map_err(win32("SetCurrentLength"))?;
    // SAFETY: plain constructor.
    let sample = unsafe { MFCreateSample() }.map_err(win32("MFCreateSample"))?;
    // SAFETY: as above.
    unsafe { sample.AddBuffer(&buffer) }.map_err(win32("AddBuffer"))?;
    Ok(sample)
}

fn read_sample(sample: &IMFSample) -> Result<Vec<u8>, CodecError> {
    // SAFETY: plain call on an output sample.
    let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(win32("ConvertToContiguousBuffer"))?;
    let mut ptr = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: locks the buffer; unlocked right after the copy.
    unsafe { buffer.Lock(&mut ptr, None, Some(&mut len)) }.map_err(win32("IMFMediaBuffer::Lock"))?;
    // SAFETY: `ptr` points to `len` readable bytes while locked.
    let data = unsafe { std::slice::from_raw_parts(ptr, len as usize) }.to_vec();
    // SAFETY: matches the Lock above.
    unsafe { buffer.Unlock() }.map_err(win32("IMFMediaBuffer::Unlock"))?;
    Ok(data)
}

fn luid_u64(luid: AdapterLuid) -> u64 {
    (u64::from(luid.high.cast_unsigned()) << 32) | u64::from(luid.low)
}
