//! Encoding of drawn frames on Windows: shared with the D3D11 device of the
//! encoder, without leaving the graphics card.

use std::sync::Arc;

use br_capture::wgc::{AdapterLuid, AdapterSelection, D3D11Device};
use br_codec::mf::MfH264Encoder;
use br_codec::{EncodedPacket, EncoderConfig, EncoderInfo};
use br_core::{MediaTime, MonoTime, PhysicalSize};
use br_gpu::d3d11::BgraExporter;
use br_gpu::{GpuContext, GpuError, wgpu};

use crate::EngineError;

/// Frames between the compositor and the encoder's colour conversion.
const SLOTS: usize = 3;

pub(super) struct Encoding {
    frames: BgraExporter,
    encoder: MfH264Encoder,
    size: PhysicalSize,
}

impl Encoding {
    pub(super) fn new(gpu: &Arc<GpuContext>, size: PhysicalSize, fps: u32) -> Result<Self, EngineError> {
        let luid = gpu
            .info()
            .luid
            .ok_or(GpuError::Unsupported("video export needs a D3D12 device"))?;
        let d3d11 = D3D11Device::create(&AdapterSelection::Luid(AdapterLuid {
            low: (luid.0 & 0xFFFF_FFFF) as u32,
            high: ((luid.0 >> 32) as u32).cast_signed(),
        }))?;
        let frames = BgraExporter::new(
            Arc::clone(gpu),
            d3d11.device(),
            d3d11.immediate_context(),
            size.width,
            size.height,
            SLOTS,
        )?;
        let encoder = MfH264Encoder::new(d3d11, &EncoderConfig::new(size, fps), MonoTime::from_nanos(0))?;
        Ok(Self { frames, encoder, size })
    }

    pub(super) fn info(&self) -> &EncoderInfo {
        self.encoder.info()
    }

    /// Queues what `frame` shows once the work submitted so far is done.
    /// `false` if `cancelled` said so meanwhile.
    pub(super) fn send(
        &mut self,
        frame: &wgpu::Texture,
        time: MediaTime,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<bool, EngineError> {
        let (encoder, size) = (&mut self.encoder, self.size);
        let queued = self
            .frames
            .send(frame, |texture| encoder.encode_waiting(texture, size, time, cancelled))??;
        Ok(queued)
    }

    /// Packets that are ready.
    pub(super) fn packets(&mut self) -> Vec<EncodedPacket> {
        self.encoder.packets().collect()
    }

    /// The parameter sets, when the encoder gives them apart.
    pub(super) fn avcc(&self) -> Option<Vec<u8>> {
        self.encoder.avcc()
    }

    /// The last packets; `None` if cancelled.
    pub(super) fn finish(self, _cancelled: &dyn Fn() -> bool) -> Result<Option<Vec<EncodedPacket>>, EngineError> {
        Ok(Some(self.encoder.finish()?.0))
    }
}
