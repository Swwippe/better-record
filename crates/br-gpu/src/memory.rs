//! Pictures from memory into the GPU, and back.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use crate::yuv::{Nv12Converter, YuvConversion};
use crate::{GpuContext, GpuError, ImportStats};

/// An NV12 picture in memory: rows of luma, then half as many rows of pairs
/// of chroma, each `stride` bytes after the one before.
#[derive(Debug, Clone, Copy)]
pub struct Nv12Planes<'a> {
    pub luma: &'a [u8],
    pub luma_stride: u32,
    pub chroma: &'a [u8],
    pub chroma_stride: u32,
}

/// Brings NV12 pictures of one size into the GPU as RGB.
#[derive(Debug)]
pub struct Nv12Uploader {
    gpu: Arc<GpuContext>,
    converter: Nv12Converter,
    luma: wgpu::TextureView,
    chroma: wgpu::TextureView,
    frames: u64,
}

impl Nv12Uploader {
    /// `width` and `height` are even.
    pub fn new(
        gpu: Arc<GpuContext>,
        width: u32,
        height: u32,
        target_format: wgpu::TextureFormat,
    ) -> Result<Self, GpuError> {
        let converter = Nv12Converter::new(gpu.device(), target_format)?;
        let plane = |label, format, width, height| {
            gpu.device()
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        Ok(Self {
            luma: plane("luma", wgpu::TextureFormat::R8Unorm, width, height),
            chroma: plane("chroma", wgpu::TextureFormat::Rg8Unorm, width / 2, height / 2),
            converter,
            gpu,
            frames: 0,
        })
    }

    pub fn stats(&self) -> ImportStats {
        ImportStats {
            frames: self.frames,
            slots: 1,
            ..ImportStats::default()
        }
    }

    /// Fails if the device was lost.
    pub fn check(&self) -> Result<(), GpuError> {
        self.gpu.check()
    }

    /// Submits the drawing of the picture into `target`, of the same size.
    pub fn upload(
        &mut self,
        planes: Nv12Planes<'_>,
        target: &wgpu::TextureView,
        conversion: YuvConversion,
    ) -> Result<(), GpuError> {
        self.check()?;
        write(&self.gpu, self.luma.texture(), planes.luma, planes.luma_stride, 1)?;
        write(&self.gpu, self.chroma.texture(), planes.chroma, planes.chroma_stride, 2)?;
        let (device, queue) = (self.gpu.device(), self.gpu.queue());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("nv12 upload"),
        });
        self.converter.convert_planes(
            device,
            queue,
            &mut encoder,
            &self.luma,
            &self.chroma,
            target,
            conversion,
        );
        queue.submit([encoder.finish()]);
        self.frames += 1;
        Ok(())
    }
}

fn write(gpu: &GpuContext, texture: &wgpu::Texture, data: &[u8], stride: u32, pixel: u32) -> Result<(), GpuError> {
    let size = texture.size();
    let needed = u64::from(stride) * u64::from(size.height.saturating_sub(1)) + u64::from(size.width * pixel);
    if stride < size.width * pixel || (data.len() as u64) < needed {
        return Err(GpuError::Unsupported("a picture of another size than the video"));
    }
    gpu.queue().write_texture(
        texture.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(stride),
            rows_per_image: None,
        },
        size,
    );
    Ok(())
}

type Mapped = Result<(), wgpu::BufferAsyncError>;

/// Reads pictures of four bytes per pixel back, a few at a time: the GPU
/// goes on while they are used.
#[derive(Debug)]
pub struct Readback {
    gpu: Arc<GpuContext>,
    width: u32,
    height: u32,
    stride: u32,
    free: Vec<wgpu::Buffer>,
    started: VecDeque<(wgpu::Buffer, Option<wgpu::SubmissionIndex>, Receiver<Mapped>)>,
}

impl Readback {
    pub fn new(gpu: Arc<GpuContext>, width: u32, height: u32, slots: usize) -> Result<Self, GpuError> {
        gpu.check()?;
        let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let free = (0..slots)
            .map(|_| {
                gpu.device().create_buffer(&wgpu::BufferDescriptor {
                    label: Some("read back"),
                    size: u64::from(stride) * u64::from(height),
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        Ok(Self {
            gpu,
            width,
            height,
            stride,
            free,
            started: VecDeque::new(),
        })
    }

    /// Starts to read `texture`. Fails if every slot is taken.
    pub fn start(&mut self, texture: &wgpu::Texture) -> Result<(), GpuError> {
        self.gpu.check()?;
        let size = texture.size();
        if (size.width, size.height) != (self.width, self.height) {
            return Err(GpuError::Unsupported("reading a picture of another size"));
        }
        let buffer = self
            .free
            .pop()
            .ok_or(GpuError::Unsupported("reading more pictures at a time"))?;
        let mut encoder = self
            .gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("read back"),
            });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            size,
        );
        let index = self.gpu.queue().submit([encoder.finish()]);
        let (sender, mapped) = channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            // Given up otherwise.
            let _ = sender.send(result);
        });
        self.started.push_back((buffer, index, mapped));
        Ok(())
    }

    /// Waits for the picture started first and gives it to `read`, with the
    /// number of bytes from a row to the next.
    pub fn finish_oldest<T>(&mut self, read: impl FnOnce(&[u8], usize) -> T) -> Result<T, GpuError> {
        let (buffer, index, mapped) = self
            .started
            .pop_front()
            .ok_or(GpuError::Unsupported("reading a picture that was not drawn"))?;
        self.gpu
            .device()
            .poll(wgpu::PollType::Wait {
                submission_index: index,
                timeout: None,
            })
            .map_err(|e| GpuError::DeviceLost(e.to_string()))?;
        match mapped.recv() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(GpuError::DeviceLost(e.to_string())),
            Err(e) => return Err(GpuError::DeviceLost(e.to_string())),
        }
        let result = {
            let view = buffer
                .get_mapped_range(..)
                .map_err(|e| GpuError::DeviceLost(e.to_string()))?;
            read(&view, self.stride as usize)
        };
        buffer.unmap();
        self.free.push(buffer);
        Ok(result)
    }
}
