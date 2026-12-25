//! Decoded frames on Linux and macOS: they come in memory, and are uploaded.

use std::path::Path;
use std::sync::Arc;

#[cfg(target_os = "linux")]
use br_codec::openh264::VideoReader;
#[cfg(target_os = "macos")]
use br_codec::videotoolbox::VideoReader;
use br_core::MediaTime;
use br_gpu::memory::{Nv12Planes, Nv12Uploader};
use br_gpu::yuv::YuvConversion;
use br_gpu::{GpuContext, ImportStats, wgpu};

use super::OUTPUT_FORMAT;
use crate::EngineError;

pub(super) struct Source {
    uploader: Nv12Uploader,
    reader: VideoReader,
    /// When the frame drawn last starts, and with what colours.
    drawn: Option<(MediaTime, YuvConversion)>,
}

impl Source {
    pub(super) fn open(path: &Path, gpu: &Arc<GpuContext>) -> Result<Self, EngineError> {
        let reader = VideoReader::open(path)?;
        let size = reader.size();
        Ok(Self {
            uploader: Nv12Uploader::new(Arc::clone(gpu), size.width, size.height, OUTPUT_FORMAT)?,
            reader,
            drawn: None,
        })
    }

    pub(super) fn reader(&self) -> &VideoReader {
        &self.reader
    }

    pub(super) fn is_hardware(&self) -> bool {
        self.reader.decoder().is_hardware()
    }

    pub(super) fn import_stats(&self) -> ImportStats {
        self.uploader.stats()
    }

    /// Draws the frame shown at `time` into `output`, always the same one.
    pub(super) fn render(
        &mut self,
        time: MediaTime,
        output: &wgpu::TextureView,
        conversion: YuvConversion,
    ) -> Result<(), EngineError> {
        self.uploader.check()?;
        let frame = self.reader.frame_at(time)?;
        // It is still there while the video does not change.
        if self.drawn != Some((frame.time, conversion)) {
            let planes = Nv12Planes {
                luma: &frame.luma,
                luma_stride: frame.luma_stride,
                chroma: &frame.chroma,
                chroma_stride: frame.chroma_stride,
            };
            self.uploader.upload(planes, output, conversion)?;
            self.drawn = Some((frame.time, conversion));
        }
        Ok(())
    }
}
