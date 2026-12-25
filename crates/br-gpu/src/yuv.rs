//! YUV to RGB on the GPU, driven by the stream's colour description.
//!
//! The MP4 `colr` box (ADR 0005) is the source of truth for the matrix and
//! the range: encoders' VUI is not reliable (ADR 0004). Our recordings are
//! BT.709, limited range. The output keeps the transfer function of the
//! source (non-linear values), so the target must not be an sRGB format,
//! which would encode them a second time.

use serde::Serialize;

use crate::GpuError;

/// Matrix coefficients, as coded in `colr` / VUI (ISO/IEC 23091-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum YuvMatrix {
    Bt709,
    Bt601,
    Bt2020Ncl,
}

impl YuvMatrix {
    /// (Kr, Kb).
    fn weights(self) -> (f32, f32) {
        match self {
            Self::Bt709 => (0.2126, 0.0722),
            Self::Bt601 => (0.299, 0.114),
            Self::Bt2020Ncl => (0.2627, 0.0593),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YuvConversion {
    pub matrix: YuvMatrix,
    pub full_range: bool,
}

impl YuvConversion {
    /// What `br-codec` encodes and writes in `colr`.
    pub const BT709_LIMITED: Self = Self {
        matrix: YuvMatrix::Bt709,
        full_range: false,
    };

    /// From the `matrix_coefficients` code and range flag of `colr`. `None`
    /// for codes without a YUV matrix we handle (identity, unspecified...).
    pub fn from_codes(matrix_coefficients: u16, full_range: bool) -> Option<Self> {
        let matrix = match matrix_coefficients {
            1 => YuvMatrix::Bt709,
            5 | 6 => YuvMatrix::Bt601,
            9 => YuvMatrix::Bt2020Ncl,
            _ => return None,
        };
        Some(Self { matrix, full_range })
    }

    /// `rgb = rows * (Y, Cb, Cr, 1)` on unorm plane values, range expansion included.
    pub fn rows(&self) -> [[f32; 4]; 3] {
        let (kr, kb) = self.matrix.weights();
        let kg = 1.0 - kr - kb;
        // 8-bit code values scaled to unorm.
        let (y_offset, y_scale, c_scale) = if self.full_range {
            (0.0, 1.0, 1.0)
        } else {
            (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0)
        };
        let c_offset = 128.0 / 255.0;
        let r_cr = 2.0 * (1.0 - kr) * c_scale;
        let b_cb = 2.0 * (1.0 - kb) * c_scale;
        let g_cb = 2.0 * kb * (1.0 - kb) / kg * c_scale;
        let g_cr = 2.0 * kr * (1.0 - kr) / kg * c_scale;
        let y0 = -y_scale * y_offset;
        [
            [y_scale, 0.0, r_cr, y0 - r_cr * c_offset],
            [y_scale, -g_cb, -g_cr, y0 + (g_cb + g_cr) * c_offset],
            [y_scale, b_cb, 0.0, y0 - b_cb * c_offset],
        ]
    }

    /// The conversion the shader does, on the CPU (reference for tests).
    pub fn to_rgb(&self, y: u8, cb: u8, cr: u8) -> [f32; 3] {
        let v = [f32::from(y) / 255.0, f32::from(cb) / 255.0, f32::from(cr) / 255.0, 1.0];
        self.rows()
            .map(|row| (row[0] * v[0] + row[1] * v[1] + row[2] * v[2] + row[3]).clamp(0.0, 1.0))
    }
}

/// Size of the uniform block in `nv12.wgsl`.
const PARAMS_SIZE: u64 = 64;

/// Renders an NV12 texture's planes into an RGB(A) target.
#[derive(Debug)]
pub struct Nv12Converter {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    target_format: wgpu::TextureFormat,
}

impl Nv12Converter {
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Result<Self, GpuError> {
        if target_format.has_srgb_suffix() {
            return Err(GpuError::Unsupported(
                "an sRGB target would encode the already non-linear video values again",
            ));
        }
        let shader = device.create_shader_module(wgpu::include_wgsl!("nv12.wgsl"));
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("nv12 to rgb"),
            entries: &[
                texture(0, false),
                texture(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(PARAMS_SIZE),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("nv12 to rgb"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("nv12 to rgb"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("nv12 chroma"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nv12 params"),
            size: PARAMS_SIZE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(Self {
            pipeline,
            layout,
            sampler,
            params,
            target_format,
        })
    }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Records the conversion of `source` (an NV12 texture) into `target`,
    /// which must be `source`'s size. The parameters are uploaded through
    /// `queue`: submit `encoder` before converting again.
    pub fn convert(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        target: &wgpu::TextureView,
        conversion: YuvConversion,
    ) {
        let plane = |format, aspect| {
            source.create_view(&wgpu::TextureViewDescriptor {
                label: Some("nv12 plane"),
                format: Some(format),
                aspect,
                ..Default::default()
            })
        };
        let luma = plane(wgpu::TextureFormat::R8Unorm, wgpu::TextureAspect::Plane0);
        let chroma = plane(wgpu::TextureFormat::Rg8Unorm, wgpu::TextureAspect::Plane1);
        self.convert_planes(device, queue, encoder, &luma, &chroma, target, conversion);
    }

    /// Like [`convert`](Self::convert), from a texture for each plane: `R8Unorm`
    /// luma, and `Rg8Unorm` chroma of half its size.
    #[expect(clippy::too_many_arguments, reason = "what a draw call needs")]
    pub fn convert_planes(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        luma: &wgpu::TextureView,
        chroma: &wgpu::TextureView,
        target: &wgpu::TextureView,
        conversion: YuvConversion,
    ) {
        let rows = conversion.rows();
        let size = luma.texture().size();
        let chroma_size = [size.width.div_ceil(2) as f32, size.height.div_ceil(2) as f32];
        let mut bytes = Vec::with_capacity(PARAMS_SIZE as usize);
        for v in rows.iter().flatten().chain(&chroma_size).chain(&[0.0, 0.0]) {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        queue.write_buffer(&self.params, 0, &bytes);

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("nv12 to rgb"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(luma),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(chroma),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.params.as_entire_binding(),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("nv12 to rgb"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.003)
    }

    #[test]
    fn limited_range_bt709_reference_colours() {
        let c = YuvConversion::BT709_LIMITED;
        assert!(close(c.to_rgb(16, 128, 128), [0.0, 0.0, 0.0]));
        assert!(close(c.to_rgb(235, 128, 128), [1.0, 1.0, 1.0]));
        // 100 % primaries in 8-bit BT.709 limited range. Rounding the codes
        // to integers moves the result by up to about 1 %.
        for (yuv, rgb) in [
            ((63, 102, 240), [1.0, 0.0, 0.0]),
            ((173, 42, 26), [0.0, 1.0, 0.0]),
            ((32, 240, 118), [0.0, 0.0, 1.0]),
        ] {
            let got = c.to_rgb(yuv.0, yuv.1, yuv.2);
            assert!(
                got.iter().zip(rgb).all(|(g, w)| (g - w).abs() < 0.015),
                "{yuv:?} -> {got:?}"
            );
        }
    }

    #[test]
    fn full_range_has_no_offset() {
        let c = YuvConversion {
            matrix: YuvMatrix::Bt709,
            full_range: true,
        };
        assert!(close(c.to_rgb(0, 128, 128), [0.0, 0.0, 0.0]));
        assert!(close(c.to_rgb(255, 128, 128), [1.0, 1.0, 1.0]));
    }

    #[test]
    fn colr_codes() {
        assert_eq!(YuvConversion::from_codes(1, false), Some(YuvConversion::BT709_LIMITED));
        assert_eq!(
            YuvConversion::from_codes(6, true).map(|c| c.matrix),
            Some(YuvMatrix::Bt601)
        );
        assert_eq!(YuvConversion::from_codes(2, false), None);
    }
}
