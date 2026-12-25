//! Decoded frames on Windows: they stay on the graphics card.
//!
//! ```text
//! MfH264Decoder (DXVA, D3D11 device on the GPU's adapter)
//!   ─► Nv12Importer (shared NV12 ring + shared fences, D3D11 ─► D3D12)
//! ```
//!
//! The D3D11 device is created on the adapter of the GPU device, which shared
//! textures require.

use std::path::Path;
use std::sync::Arc;

use br_capture::wgc::{AdapterLuid, AdapterSelection, D3D11Device};
use br_codec::mf::Mp4VideoReader;
use br_core::MediaTime;
use br_gpu::d3d11::Nv12Importer;
use br_gpu::yuv::YuvConversion;
use br_gpu::{GpuContext, GpuError, ImportStats, wgpu};

use super::OUTPUT_FORMAT;
use crate::EngineError;

/// NV12 slots between the decoder and the GPU device.
const SLOTS: usize = 3;

pub(super) struct Source {
    // Drop order: the GPU user first.
    importer: Nv12Importer,
    /// Holds the decoder, and through it the D3D11 device.
    reader: Mp4VideoReader,
}

impl Source {
    pub(super) fn open(path: &Path, gpu: &Arc<GpuContext>) -> Result<Self, EngineError> {
        let luid = gpu
            .info()
            .luid
            .ok_or(GpuError::Unsupported("video playback needs a D3D12 device"))?;
        let d3d11 = D3D11Device::create(&AdapterSelection::Luid(AdapterLuid {
            low: (luid.0 & 0xFFFF_FFFF) as u32,
            high: ((luid.0 >> 32) as u32).cast_signed(),
        }))?;
        let reader = Mp4VideoReader::open(path, Arc::clone(&d3d11))?;
        let size = reader.size();
        let importer = Nv12Importer::new(
            Arc::clone(gpu),
            d3d11.device(),
            d3d11.immediate_context(),
            size.width,
            size.height,
            SLOTS,
            OUTPUT_FORMAT,
        )?;
        Ok(Self { importer, reader })
    }

    pub(super) fn reader(&self) -> &Mp4VideoReader {
        &self.reader
    }

    pub(super) fn is_hardware(&self) -> bool {
        self.reader.decoder().info().hardware
    }

    pub(super) fn import_stats(&self) -> ImportStats {
        self.importer.stats()
    }

    /// Draws the frame shown at `time` into `output`.
    pub(super) fn render(
        &mut self,
        time: MediaTime,
        output: &wgpu::TextureView,
        conversion: YuvConversion,
    ) -> Result<(), EngineError> {
        // Seen before decoding: a removed device would fail anywhere below.
        self.importer.check()?;
        let frame = self.reader.frame_at(time)?;
        self.importer
            .import(&frame.texture, frame.subresource, output, conversion)?;
        Ok(())
    }
}
