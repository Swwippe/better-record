//! A recorded video track, decoded at any time into a wgpu texture on the
//! shared GPU device.
//!
//! ```text
//! screen.mp4 ─► Mp4VideoReader (br-mux index, seek to keyframe)
//!            ─► the system's H.264 decoder ─► the GPU (the `source` module)
//!            ─► NV12 to RGBA (colour from `colr`) ─► output texture
//! ```
//!
//! The GPU device is the process's one (`GpuContext::acquire`).
//!
//! Device loss (driver reset, TDR, removal) is detected on either device and
//! rebuilds everything above on a new device: GPU context, decoder, shared
//! textures and pipeline. The caller sees a new
//! output texture (and [`VideoPlayback::generation`] change), never a panic.

#[cfg_attr(windows, path = "playback/d3d11.rs")]
#[cfg_attr(not(windows), path = "playback/memory.rs")]
mod source;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use br_codec::reader::ReaderStats;
use br_core::{ErrorCode, MediaTime, PhysicalSize};
use br_gpu::wgpu;
use br_gpu::yuv::YuvConversion;
use br_gpu::{AdapterRequest, GpuContext, ImportStats};
use serde::Serialize;

use self::source::Source;
use crate::EngineError;

/// Consecutive rebuilds tried before a lost device is reported as an error.
pub const MAX_REBUILDS: u32 = 3;
/// The frame's format: the video's non-linear values, as decoded. Sample it
/// through a view of `OUTPUT_FORMAT.add_srgb_suffix()` (declared on the
/// texture) to get linear light, as `br_render::Compositor` expects.
pub const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackStats {
    pub frames: u64,
    /// Times the pipeline was rebuilt after a device loss.
    pub rebuilds: u64,
    pub reader: ReaderStats,
    pub import: ImportStats,
}

struct Pipeline {
    // Drop order: GPU users first, the devices last.
    output: wgpu::Texture,
    output_view: wgpu::TextureView,
    source: Source,
    gpu: Arc<GpuContext>,
    conversion: YuvConversion,
}

pub struct VideoPlayback {
    path: PathBuf,
    request: AdapterRequest,
    pipeline: Option<Pipeline>,
    stats: PlaybackStats,
    /// Stats of pipelines dropped by rebuilds, so totals survive them.
    previous: PlaybackStats,
}

impl std::fmt::Debug for VideoPlayback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoPlayback")
            .field("path", &self.path)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl VideoPlayback {
    pub fn open(path: &Path, request: AdapterRequest) -> Result<Self, EngineError> {
        let pipeline = Pipeline::build(path, request)?;
        Ok(Self {
            path: path.to_path_buf(),
            request,
            pipeline: Some(pipeline),
            stats: PlaybackStats::default(),
            previous: PlaybackStats::default(),
        })
    }

    /// The frame shown at `time` (segment timeline), converted to RGBA
    /// (`OUTPUT_FORMAT`, the video's size) on [`gpu`](Self::gpu). The
    /// texture is rewritten by the next call; the work is already submitted,
    /// so later submissions on the same queue see it complete.
    pub fn frame_at(&mut self, time: MediaTime) -> Result<&wgpu::Texture, EngineError> {
        let mut failures = 0;
        loop {
            if self.pipeline.is_none() {
                match Pipeline::build(&self.path, self.request) {
                    Ok(p) => self.pipeline = Some(p),
                    Err(e) if e.code() == ErrorCode::DeviceLost && failures < MAX_REBUILDS => {
                        failures += 1;
                        tracing::warn!("rebuilding playback failed ({e}), retrying");
                        continue;
                    }
                    Err(e) => return Err(e),
                }
            }
            let Some(pipeline) = self.pipeline.as_mut() else {
                continue;
            };
            match pipeline.render(time) {
                Ok(()) => break,
                Err(e) if e.code() == ErrorCode::DeviceLost && failures < MAX_REBUILDS => {
                    failures += 1;
                    tracing::warn!("GPU device lost during playback ({e}); rebuilding the video pipeline");
                    self.retire_pipeline();
                    self.stats.rebuilds += 1;
                }
                Err(e) => return Err(e),
            }
        }
        self.stats.frames += 1;
        self.pipeline
            .as_ref()
            .map(|p| &p.output)
            .ok_or_else(|| EngineError::Internal("no video pipeline after rendering".into()))
    }

    /// [`frame_at`](Self::frame_at) as linear light, for the compositor; `None`
    /// while this playback is on another device than `gpu` (one of them was
    /// lost: it is rebuilt by the next call).
    pub fn linear_view_at(
        &mut self,
        time: MediaTime,
        gpu: &Arc<GpuContext>,
    ) -> Result<Option<wgpu::TextureView>, EngineError> {
        let view = self.frame_at(time)?.create_view(&wgpu::TextureViewDescriptor {
            format: Some(OUTPUT_FORMAT.add_srgb_suffix()),
            ..Default::default()
        });
        let same = self.gpu().is_some_and(|g| Arc::ptr_eq(g, gpu));
        if !same {
            self.retire_pipeline();
        }
        Ok(same.then_some(view))
    }

    /// Lets go of a lost device, so that another can be made.
    pub fn release_lost(&mut self) {
        if self.gpu().is_some_and(|g| g.is_lost()) {
            self.retire_pipeline();
        }
    }

    fn retire_pipeline(&mut self) {
        if let Some(p) = self.pipeline.take() {
            let reader = p.source.reader().stats();
            let import = p.source.import_stats();
            let r = &mut self.previous.reader;
            r.seeks += reader.seeks;
            r.sequential += reader.sequential;
            r.cached += reader.cached;
            r.discarded += reader.discarded;
            r.samples_read += reader.samples_read;
            r.bytes_read += reader.bytes_read;
            let i = &mut self.previous.import;
            i.frames += import.frames;
            i.d3d11_waits += import.d3d11_waits;
            i.cpu_waits += import.cpu_waits;
        }
    }

    /// The GPU device the output lives on. Changes after a rebuild.
    pub fn gpu(&self) -> Option<&Arc<GpuContext>> {
        self.pipeline.as_ref().map(|p| &p.gpu)
    }

    /// The `GpuContext` generation the output belongs to.
    pub fn generation(&self) -> Option<u64> {
        self.gpu().map(|g| g.info().generation)
    }

    pub fn size(&self) -> Option<PhysicalSize> {
        self.pipeline.as_ref().map(|p| p.source.reader().size())
    }

    pub fn conversion(&self) -> Option<YuvConversion> {
        self.pipeline.as_ref().map(|p| p.conversion)
    }

    /// Times of every frame of the video.
    pub fn frame_times(&self) -> Vec<MediaTime> {
        self.pipeline
            .as_ref()
            .map(|p| p.source.reader().frame_times().collect())
            .unwrap_or_default()
    }

    /// Decoder surfaces held right now (at most 1 between calls).
    pub fn frames_held(&self) -> usize {
        self.pipeline.as_ref().map_or(0, |p| p.source.reader().frames_held())
    }

    pub fn hardware_decoding(&self) -> Option<bool> {
        self.pipeline.as_ref().map(|p| p.source.is_hardware())
    }

    pub fn stats(&self) -> PlaybackStats {
        let mut s = self.stats;
        let (reader, import) = self
            .pipeline
            .as_ref()
            .map(|p| (p.source.reader().stats(), p.source.import_stats()))
            .unwrap_or_default();
        let prev = &self.previous;
        s.reader = ReaderStats {
            seeks: prev.reader.seeks + reader.seeks,
            sequential: prev.reader.sequential + reader.sequential,
            cached: prev.reader.cached + reader.cached,
            discarded: prev.reader.discarded + reader.discarded,
            samples_read: prev.reader.samples_read + reader.samples_read,
            bytes_read: prev.reader.bytes_read + reader.bytes_read,
        };
        s.import = ImportStats {
            frames: prev.import.frames + import.frames,
            d3d11_waits: prev.import.d3d11_waits + import.d3d11_waits,
            cpu_waits: prev.import.cpu_waits + import.cpu_waits,
            slots: import.slots,
        };
        s
    }
}

impl Pipeline {
    fn build(path: &Path, request: AdapterRequest) -> Result<Self, EngineError> {
        let gpu = GpuContext::acquire(request)?;
        let source = Source::open(path, &gpu)?;
        let conversion = match source.reader().colour() {
            Some(c) => YuvConversion::from_codes(c.matrix, c.full_range).unwrap_or_else(|| {
                tracing::warn!(
                    "unsupported colour matrix {} in {}, assuming BT.709",
                    c.matrix,
                    path.display()
                );
                YuvConversion {
                    full_range: c.full_range,
                    ..YuvConversion::BT709_LIMITED
                }
            }),
            None => {
                tracing::warn!("no colr box in {}, assuming BT.709 limited range", path.display());
                YuvConversion::BT709_LIMITED
            }
        };
        let size = source.reader().size();
        let output = gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("br-engine: video frame"),
            size: wgpu::Extent3d {
                width: size.width,
                height: size.height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OUTPUT_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            // The compositor samples through an sRGB view (linear light).
            view_formats: &[OUTPUT_FORMAT.add_srgb_suffix()],
            texture_binding_view_dimension: None,
        });
        let output_view = output.create_view(&wgpu::TextureViewDescriptor::default());
        tracing::info!(
            "video playback of {} on {} (decoder: {})",
            path.display(),
            gpu.info().name,
            if source.is_hardware() { "hardware" } else { "software" }
        );
        Ok(Self {
            output,
            output_view,
            source,
            gpu,
            conversion,
        })
    }

    fn render(&mut self, time: MediaTime) -> Result<(), EngineError> {
        self.source.render(time, &self.output_view, self.conversion)
    }
}
