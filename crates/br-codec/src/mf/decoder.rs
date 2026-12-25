//! H.264 decoding with the Microsoft decoder MFT, hardware-accelerated
//! (DXVA) on a D3D11 device.
//!
//! Frames come out as NV12 surfaces of the decoder's own pool on that device.
//! A [`DecodedFrame`] holds its surface until it is dropped: keep as few as
//! possible alive, or the decoder runs out of surfaces and stops producing.
//!
//! Without DXVA (no video support on the device, as on WARP), the decoder
//! runs in software and each frame is uploaded into a D3D11 NV12 texture, so
//! the output is the same for the caller.
//!
//! Media Foundation objects are not `Send`: a decoder is created and used on
//! one thread.

use std::collections::VecDeque;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::sync::Arc;

use br_capture::wgc::D3D11Device;
use br_core::{MediaTime, PhysicalSize};
use serde::Serialize;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MSH264DecoderMFT, IMF2DBuffer, IMFDXGIBuffer, IMFDXGIDeviceManager, IMFSample, IMFTransform,
    MF_E_NOTACCEPTING, MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_LOW_LATENCY,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE,
    MFCreateDXGIDeviceManager, MFCreateMediaType, MFMediaType_Video, MFSampleExtension_CleanPoint,
    MFSampleExtension_Discontinuity, MFT_MESSAGE_COMMAND_DRAIN, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM, MFT_MESSAGE_SET_D3D_MANAGER,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFVideoFormat_H264, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::core::Interface;

use super::encoder::{Direction, available_type, bytes_sample, memory_sample};
use super::{pack, startup, win32};
use crate::CodecError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderInfo {
    /// DXVA on the device's GPU; false means software decoding plus an upload.
    pub hardware: bool,
    pub adapter: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DecoderStats {
    pub inputs: u64,
    pub outputs: u64,
    pub flushes: u64,
    pub drains: u64,
    pub stream_changes: u64,
}

/// A decoded picture: subresource `subresource` of `texture` (NV12, on the
/// decoder's D3D11 device). The texture can be larger than the picture
/// (decoders align to 16 lines); the picture is its top-left corner.
pub struct DecodedFrame {
    pub pts: MediaTime,
    pub texture: ID3D11Texture2D,
    pub subresource: u32,
    /// Keeps the decoder's surface out of its pool until the frame is dropped.
    _sample: Option<IMFSample>,
}

impl std::fmt::Debug for DecodedFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedFrame")
            .field("pts", &self.pts)
            .field("subresource", &self.subresource)
            .finish_non_exhaustive()
    }
}

pub struct MfH264Decoder {
    transform: IMFTransform,
    _manager: Option<IMFDXGIDeviceManager>,
    device: Arc<D3D11Device>,
    info: DecoderInfo,
    provides_samples: bool,
    output_buffer_size: u32,
    /// Coded size of the current output type (software path).
    coded_size: PhysicalSize,
    /// Bytes per luma row in system-memory output (software path).
    stride: u32,
    ready: VecDeque<DecodedFrame>,
    /// The next input starts a new stream (after creation or a flush).
    discontinuity: bool,
    stats: DecoderStats,
    _not_send: PhantomData<*const ()>,
}

impl std::fmt::Debug for MfH264Decoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MfH264Decoder")
            .field("info", &self.info)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl MfH264Decoder {
    /// `size` is the picture size of the stream (from the container).
    pub fn new(device: Arc<D3D11Device>, size: PhysicalSize) -> Result<Self, CodecError> {
        startup()?;
        // The decoder is a COM object. S_FALSE (already initialized) and
        // RPC_E_CHANGED_MODE (an STA thread) both leave COM usable here.
        // SAFETY: no preconditions; never balanced, COM stays initialized for the thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: plain COM activation of the in-box decoder.
        let transform: IMFTransform = unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) }
            .map_err(win32("CoCreateInstance(H.264 decoder)"))?;
        // SAFETY: plain getter.
        let attributes = unsafe { transform.GetAttributes() }.map_err(win32("IMFTransform::GetAttributes"))?;
        // No B-frames in our streams: low latency makes every frame come out
        // as soon as it is decoded, instead of after the reorder buffer fills.
        // SAFETY: plain attribute setter.
        if let Err(e) = unsafe { attributes.SetUINT32(&MF_LOW_LATENCY, 1) } {
            tracing::warn!("the H.264 decoder refused low-latency mode: {e}");
        }

        // SAFETY: plain getter; absent means not D3D11 aware.
        let aware = unsafe { attributes.GetUINT32(&MF_SA_D3D11_AWARE) }.unwrap_or(0) != 0;
        let manager = if aware && device.adapter().video_support {
            match set_d3d_manager(&transform, &device) {
                Ok(m) => Some(m),
                Err(e) => {
                    tracing::warn!(
                        "DXVA decoding unavailable on {}, decoding in software: {e}",
                        device.adapter().name
                    );
                    None
                }
            }
        } else {
            None
        };

        // SAFETY: plain constructor.
        let input = unsafe { MFCreateMediaType() }.map_err(win32("MFCreateMediaType"))?;
        // SAFETY: plain attribute setters on the new type.
        unsafe {
            input
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(win32("SetGUID"))?;
        }
        // SAFETY: as above.
        unsafe { input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264) }.map_err(win32("SetGUID"))?;
        // SAFETY: as above.
        unsafe { input.SetUINT64(&MF_MT_FRAME_SIZE, pack(size.width, size.height)) }.map_err(win32("SetUINT64"))?;
        // SAFETY: as above.
        unsafe { input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0.cast_unsigned()) }
            .map_err(win32("SetUINT32"))?;
        // SAFETY: plain call on a live MFT.
        unsafe { transform.SetInputType(0, &input, 0) }.map_err(win32("IMFTransform::SetInputType"))?;

        let mut decoder = Self {
            info: DecoderInfo {
                hardware: manager.is_some(),
                adapter: device.adapter().name.clone(),
            },
            transform,
            _manager: manager,
            device,
            provides_samples: false,
            output_buffer_size: 0,
            coded_size: size,
            stride: size.width,
            ready: VecDeque::new(),
            discontinuity: true,
            stats: DecoderStats::default(),
            _not_send: PhantomData,
        };
        decoder.set_output_type()?;
        // SAFETY: plain messages to a live MFT.
        unsafe { decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0) }
            .map_err(win32("NOTIFY_BEGIN_STREAMING"))?;
        // SAFETY: as above.
        unsafe { decoder.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0) }
            .map_err(win32("NOTIFY_START_OF_STREAM"))?;
        tracing::info!(
            "H.264 decoder on {} ({})",
            decoder.info.adapter,
            if decoder.info.hardware { "DXVA" } else { "software" }
        );
        Ok(decoder)
    }

    pub fn info(&self) -> &DecoderInfo {
        &self.info
    }

    pub fn stats(&self) -> DecoderStats {
        self.stats
    }

    pub fn device(&self) -> &Arc<D3D11Device> {
        &self.device
    }

    /// Frames decoded but not yet taken with [`receive`](Self::receive).
    pub fn pending(&self) -> usize {
        self.ready.len()
    }

    /// Queues one access unit (Annex B, with SPS/PPS before a keyframe).
    /// After [`flush`](Self::flush) the next one must be a keyframe.
    pub fn send(
        &mut self,
        annex_b: &[u8],
        pts: MediaTime,
        duration: MediaTime,
        keyframe: bool,
    ) -> Result<(), CodecError> {
        let sample = bytes_sample(annex_b)?;
        // SAFETY: plain setters on a fresh sample.
        unsafe { sample.SetSampleTime(pts.as_nanos() / 100) }.map_err(win32("SetSampleTime"))?;
        // SAFETY: as above.
        unsafe { sample.SetSampleDuration(duration.as_nanos() / 100) }.map_err(win32("SetSampleDuration"))?;
        if keyframe {
            // SAFETY: as above.
            unsafe { sample.SetUINT32(&MFSampleExtension_CleanPoint, 1) }.map_err(win32("CleanPoint"))?;
        }
        if std::mem::take(&mut self.discontinuity) {
            // SAFETY: as above.
            unsafe { sample.SetUINT32(&MFSampleExtension_Discontinuity, 1) }.map_err(win32("Discontinuity"))?;
        }
        // The decoder refuses input while it holds output: collect it, retry.
        for _ in 0..8 {
            // SAFETY: the sample is fully built.
            match unsafe { self.transform.ProcessInput(0, &sample, 0) } {
                Ok(()) => {
                    self.stats.inputs += 1;
                    return self.pull();
                }
                Err(e) if e.code() == MF_E_NOTACCEPTING => {
                    if !self.pull_one()? {
                        break;
                    }
                }
                Err(e) => {
                    return Err(CodecError::Win32 {
                        operation: "IMFTransform::ProcessInput",
                        source: e,
                    });
                }
            }
        }
        Err(CodecError::Unsupported(
            "the decoder neither accepts input nor produces output",
        ))
    }

    /// The next decoded frame, in presentation order.
    pub fn receive(&mut self) -> Option<DecodedFrame> {
        self.ready.pop_front()
    }

    /// Outputs every frame still inside the decoder (end of stream). Input
    /// can follow, starting with a keyframe.
    pub fn drain(&mut self) -> Result<(), CodecError> {
        // SAFETY: plain message to a live MFT.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }.map_err(win32("COMMAND_DRAIN"))?;
        self.stats.drains += 1;
        self.pull()?;
        self.discontinuity = true;
        Ok(())
    }

    /// Drops every frame inside the decoder and every frame not yet
    /// received, for a seek. The next input must be a keyframe.
    pub fn flush(&mut self) -> Result<(), CodecError> {
        self.ready.clear();
        // SAFETY: plain message to a live MFT.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) }.map_err(win32("COMMAND_FLUSH"))?;
        self.stats.flushes += 1;
        self.discontinuity = true;
        Ok(())
    }

    fn pull(&mut self) -> Result<(), CodecError> {
        while self.pull_one()? {}
        Ok(())
    }

    /// One `ProcessOutput`; false when the decoder needs more input.
    fn pull_one(&mut self) -> Result<bool, CodecError> {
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
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(false),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // The SPS was parsed: the decoder now knows the coded size
                // and proposes its output types again.
                self.set_output_type()?;
                self.stats.stream_changes += 1;
                return Ok(true);
            }
            Err(e) => {
                return Err(CodecError::Win32 {
                    operation: "IMFTransform::ProcessOutput",
                    source: e,
                });
            }
        }
        if let Some(sample) = sample {
            let frame = self.frame(sample)?;
            self.stats.outputs += 1;
            self.ready.push_back(frame);
        }
        Ok(true)
    }

    fn frame(&self, sample: IMFSample) -> Result<DecodedFrame, CodecError> {
        // SAFETY: plain getters on an output sample.
        let pts = MediaTime::from_nanos(
            unsafe { sample.GetSampleTime() }
                .map_err(win32("GetSampleTime"))?
                .saturating_mul(100),
        );
        // SAFETY: as above.
        let buffer = unsafe { sample.GetBufferByIndex(0) }.map_err(win32("GetBufferByIndex"))?;
        if let Ok(dxgi) = buffer.cast::<IMFDXGIBuffer>() {
            let mut texture: Option<ID3D11Texture2D> = None;
            // SAFETY: asks the buffer for its texture interface; `texture` receives a new reference.
            unsafe { dxgi.GetResource(&ID3D11Texture2D::IID, std::ptr::from_mut(&mut texture).cast()) }
                .map_err(win32("IMFDXGIBuffer::GetResource"))?;
            // SAFETY: plain getter.
            let subresource = unsafe { dxgi.GetSubresourceIndex() }.map_err(win32("GetSubresourceIndex"))?;
            let texture = texture.ok_or(CodecError::Unsupported("DXGI buffer without a texture"))?;
            return Ok(DecodedFrame {
                pts,
                texture,
                subresource,
                _sample: Some(sample),
            });
        }
        // Software decoder: system memory NV12, uploaded to a texture.
        let texture = self.upload(&buffer)?;
        Ok(DecodedFrame {
            pts,
            texture,
            subresource: 0,
            _sample: None,
        })
    }

    fn upload(
        &self,
        buffer: &windows::Win32::Media::MediaFoundation::IMFMediaBuffer,
    ) -> Result<ID3D11Texture2D, CodecError> {
        let size = self.coded_size;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0.cast_unsigned(),
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let create = |data: *const u8, pitch: u32| {
            let data = windows::Win32::Graphics::Direct3D11::D3D11_SUBRESOURCE_DATA {
                pSysMem: data.cast(),
                SysMemPitch: pitch,
                SysMemSlicePitch: 0,
            };
            let mut texture = None;
            // SAFETY: `data` holds NV12 of the coded size with this pitch (luma
            // rows, then interleaved chroma rows right after them), locked by the caller.
            unsafe {
                self.device
                    .device()
                    .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
            }
            .map_err(win32("CreateTexture2D(decoded NV12)"))?;
            texture.ok_or(CodecError::Unsupported("CreateTexture2D returned no texture"))
        };
        // A 2D buffer knows its pitch; the plain memory buffers we give the
        // software decoder use the output type's default stride.
        if let Ok(two_d) = buffer.cast::<IMF2DBuffer>() {
            let mut line0 = std::ptr::null_mut();
            let mut pitch = 0i32;
            // SAFETY: locks the buffer; unlocked right after the texture is created.
            unsafe { two_d.Lock2D(&mut line0, &mut pitch) }.map_err(win32("IMF2DBuffer::Lock2D"))?;
            let texture = create(line0.cast_const(), pitch.unsigned_abs());
            // SAFETY: matches the Lock2D above.
            let unlocked = unsafe { two_d.Unlock2D() };
            let texture = texture?;
            unlocked.map_err(win32("IMF2DBuffer::Unlock2D"))?;
            return Ok(texture);
        }
        let mut data = std::ptr::null_mut();
        let mut len = 0u32;
        // SAFETY: locks the buffer; unlocked right after the texture is created.
        unsafe { buffer.Lock(&mut data, None, Some(&mut len)) }.map_err(win32("IMFMediaBuffer::Lock"))?;
        let needed = u64::from(self.stride) * u64::from(size.height) * 3 / 2;
        let texture = if u64::from(len) < needed {
            Err(CodecError::Unsupported("decoded buffer smaller than an NV12 picture"))
        } else {
            create(data.cast_const(), self.stride)
        };
        // SAFETY: matches the Lock above.
        let unlocked = unsafe { buffer.Unlock() };
        let texture = texture?;
        unlocked.map_err(win32("IMFMediaBuffer::Unlock"))?;
        Ok(texture)
    }

    fn set_output_type(&mut self) -> Result<(), CodecError> {
        let output = available_type(&self.transform, Direction::Output, &MFVideoFormat_NV12)
            .ok_or(CodecError::Unsupported("the H.264 decoder offers no NV12 output"))?;
        // SAFETY: a type the decoder proposed.
        unsafe { self.transform.SetOutputType(0, &output, 0) }.map_err(win32("IMFTransform::SetOutputType"))?;
        // SAFETY: plain getter.
        if let Ok(packed) = unsafe { output.GetUINT64(&MF_MT_FRAME_SIZE) } {
            let width = u32::try_from(packed >> 32).unwrap_or(0);
            let height = u32::try_from(packed & 0xFFFF_FFFF).unwrap_or(0);
            if width > 0 && height > 0 {
                self.coded_size = PhysicalSize::new(width, height);
            }
        }
        // SAFETY: plain getter; a negative stride would mean bottom-up, which NV12 never is.
        self.stride = unsafe { output.GetUINT32(&MF_MT_DEFAULT_STRIDE) }
            .ok()
            .map(|v| v.cast_signed().unsigned_abs())
            .filter(|&v| v >= self.coded_size.width)
            .unwrap_or(self.coded_size.width);
        // SAFETY: plain getter.
        let info = unsafe { self.transform.GetOutputStreamInfo(0) }.map_err(win32("GetOutputStreamInfo"))?;
        let flags = (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0).cast_unsigned();
        self.provides_samples = info.dwFlags & flags != 0;
        let fallback = u32::try_from(crate::nv12::nv12_len(self.coded_size)).unwrap_or(u32::MAX);
        self.output_buffer_size = if info.cbSize > 0 { info.cbSize } else { fallback };
        Ok(())
    }
}

fn set_d3d_manager(transform: &IMFTransform, device: &D3D11Device) -> Result<IMFDXGIDeviceManager, CodecError> {
    let mut token = 0u32;
    let mut manager = None;
    // SAFETY: valid out-pointers.
    unsafe { MFCreateDXGIDeviceManager(&mut token, &mut manager) }.map_err(win32("MFCreateDXGIDeviceManager"))?;
    let manager = manager.ok_or(CodecError::Unsupported("no DXGI device manager"))?;
    // SAFETY: the playback device, shared with the decoder through the manager.
    unsafe { manager.ResetDevice(device.device(), token) }.map_err(win32("IMFDXGIDeviceManager::ResetDevice"))?;
    // SAFETY: the message takes the manager pointer; the MFT adds its own reference.
    unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize) }
        .map_err(win32("SET_D3D_MANAGER"))?;
    Ok(manager)
}
