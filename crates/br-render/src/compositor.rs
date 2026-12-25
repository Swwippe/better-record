//! The render graph: background, frame shadow, video, blurred areas, drawn lines, clicks,
//! cursor, magnifying glass and labels, on any sRGB colour target. The target can be an off-screen texture (tests,
//! export) or a swapchain image (preview): the graph does not depend on it.
//!
//! Every layer writes premultiplied, linear-light colour and is blended with
//! premultiplied "over": no dark fringe at anti-aliased corners or cursor
//! edges. The target is sRGB, so the GPU blends in linear light and encodes
//! on store; a swapchain without an sRGB format is used through an sRGB view.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use br_core::PhysicalSize;
use br_gpu::{GpuContext, wgpu};
use br_project::schema::Background;

use crate::RenderError;
use crate::cursor_art::CursorImage;
use crate::ink::{InkDraw, MAX_POINTS};
use crate::layout::{Layout, Projection};

/// The cursor, placed on the canvas.
#[derive(Debug, Clone)]
pub struct CursorDraw {
    pub image: Arc<CursorImage>,
    /// Canvas position of the hotspot (continuous pixels).
    pub x: f64,
    pub y: f64,
    /// Canvas pixels per image pixel.
    pub scale: f64,
    pub opacity: f32,
    /// How far it moves while the shutter is open (canvas pixels).
    pub motion: [f64; 2],
    /// Turned about its hotspot (radians), like [`Projection::turn`].
    pub tilt: [f64; 2],
    /// Turned in the plane about its hotspot (radians, clockwise).
    pub lean: f64,
    /// Drawn 1:1, put it on whole pixels: sharper, but a moving cursor would
    /// advance in steps.
    pub snap: bool,
}

/// Clicks drawn at the same time at most.
pub const MAX_CLICKS: usize = 4;

/// The ring of a click, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClickDraw {
    pub x: f64,
    pub y: f64,
    /// To the middle of the line.
    pub radius: f64,
    pub width: f64,
    pub opacity: f32,
    /// Opacity of the inside, in parts of `opacity`.
    pub fill: f32,
}

/// A blurred part of the video.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlurDraw {
    /// Left, top, width and height, in fractions of the video.
    pub area: [f64; 4],
    /// 0 to 1.
    pub strength: f64,
}

/// A round magnifying glass on the canvas, and what is seen in it.
#[derive(Debug, Clone)]
pub struct LensDraw {
    /// Its centre and radius (canvas pixels).
    pub x: f64,
    pub y: f64,
    pub radius: f64,
    pub layout: Layout,
    pub shutter: Option<[Layout; 2]>,
    pub cursor: Option<CursorDraw>,
    pub clicks: Vec<ClickDraw>,
    pub ink: Option<InkDraw>,
}

/// An image over everything else (text), its top-left corner at (`x`, `y`).
#[derive(Debug, Clone)]
pub struct LabelDraw {
    pub image: Arc<CursorImage>,
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub opacity: f32,
}

/// The webcam's picture, over the screen.
#[derive(Debug, Clone)]
pub struct WebcamDraw {
    pub layout: Layout,
    pub shutter: Option<[Layout; 2]>,
    /// Like [`Scene::video`]; nothing is drawn without it.
    pub view: Option<wgpu::TextureView>,
}

/// What most frames do not have.
#[derive(Debug, Clone, Default)]
pub struct Extras {
    pub blurs: Vec<BlurDraw>,
    pub ink: Option<InkDraw>,
    pub lens: Option<LensDraw>,
    pub webcam: Option<WebcamDraw>,
    pub labels: Vec<LabelDraw>,
}

/// Where the canvas goes in the render target, in target pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One frame to draw.
#[derive(Debug)]
pub struct Scene<'a> {
    pub layout: Layout,
    /// Where the video is when the shutter opens and closes, for its motion
    /// blur; `None` without.
    pub shutter: Option<[Layout; 2]>,
    pub background: &'a Background,
    /// The video frame, through a view that decodes sRGB (for example the
    /// `Rgba8UnormSrgb` view of the playback texture): samples are linear.
    pub video: &'a wgpu::TextureView,
    pub cursor: Option<CursorDraw>,
    /// The first [`MAX_CLICKS`] are drawn, under the cursor.
    pub clicks: &'a [ClickDraw],
    pub extras: Extras,
}

/// The uniforms of one draw: the largest is `FrameParams`, but for the lines
/// drawn with the mouse, which have their own buffers.
const UNIFORM_SIZE: u64 = 256;
const INK_SIZE: u64 = 32 + 16 * MAX_POINTS as u64;
#[cfg(test)]
const BACKGROUND_SIZE: u64 = 192;
/// The logo's violet, light enough for dark pictures (sRGB).
const CLICK_COLOR: [f32; 4] = [0.545, 0.42, 1.0, 1.0];
/// Images averaged for the motion blur of a frame, at most.
const MAX_BLUR_SAMPLES: f64 = 24.0;
/// Halvings of the video for the blurred areas; the first keeps the least.
const BLUR_LEVELS: u32 = 7;
/// The blur of strength 0 and 1, in halvings.
const BLUR_LODS: (f64, f64) = (2.0, 5.5);
/// Distance the cursor is seen from when it turns, in its own sizes.
const CURSOR_EYE: f64 = 1.35;
const MAX_STOPS: usize = 8;

struct Uniform {
    buffer: wgpu::Buffer,
    group: wgpu::BindGroup,
}

/// Uniform buffers, one per draw of a frame, used again by the next frame.
struct Uniforms {
    /// Of each buffer.
    size: u64,
    layout: wgpu::BindGroupLayout,
    buffers: Vec<Uniform>,
    used: usize,
}

impl Uniforms {
    const fn new(size: u64, layout: wgpu::BindGroupLayout) -> Self {
        Self {
            size,
            layout,
            buffers: Vec::new(),
            used: 0,
        }
    }

    fn write(&mut self, gpu: &GpuContext, bytes: &[u8]) -> wgpu::BindGroup {
        if self.used == self.buffers.len() {
            let buffer = gpu.device().create_buffer(&wgpu::BufferDescriptor {
                label: Some("br-render uniforms"),
                size: self.size,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("br-render uniforms"),
                layout: &self.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            });
            self.buffers.push(Uniform { buffer, group });
        }
        let uniform = &self.buffers[self.used];
        self.used += 1;
        gpu.queue().write_buffer(&uniform.buffer, 0, bytes);
        uniform.group.clone()
    }
}

/// A texture kept from frame to frame while its size stays.
struct Kept {
    size: (u32, u32),
    /// Of each mip level, to draw into.
    levels: Vec<wgpu::TextureView>,
    /// To sample all of it.
    view: wgpu::TextureView,
}

impl Kept {
    fn new(device: &wgpu::Device, label: &str, size: (u32, u32), mips: u32, format: wgpu::TextureFormat) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let level = |base_mip_level| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        Self {
            size,
            levels: (0..mips).map(level).collect(),
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
        }
    }
}

/// The background picture drawn last.
struct Wallpaper {
    name: String,
    /// Its size, if it was made smaller than the file.
    smaller: Option<(u32, u32)>,
    /// `None` if it could not be loaded.
    group: Option<wgpu::BindGroup>,
}

impl Wallpaper {
    /// Whether it is sharp on `canvas`.
    fn fits(&self, canvas: PhysicalSize) -> bool {
        self.smaller
            .is_none_or(|(width, height)| canvas.width <= width && canvas.height <= height)
    }
}

/// The draws of a scene, or of what a magnifying glass shows of it.
struct Layers {
    background: wgpu::BindGroup,
    wallpaper: Option<wgpu::BindGroup>,
    frame: wgpu::BindGroup,
    shadow: bool,
    video: wgpu::BindGroup,
    blurs: Vec<wgpu::BindGroup>,
    blurred: Option<wgpu::BindGroup>,
    /// With its number of points.
    ink: Option<(wgpu::BindGroup, u32)>,
    clicks: Option<wgpu::BindGroup>,
    cursor: Option<[wgpu::BindGroup; 2]>,
}

/// What [`Layers`] are made from.
struct Parts<'a> {
    layout: &'a Layout,
    shutter: Option<[Layout; 2]>,
    cursor: Option<&'a CursorDraw>,
    clicks: &'a [ClickDraw],
    ink: Option<&'a InkDraw>,
    origin: [f32; 2],
}

struct CursorTexture {
    image: Weak<CursorImage>,
    view: wgpu::TextureView,
}

pub struct Compositor {
    target_format: wgpu::TextureFormat,
    background: wgpu::RenderPipeline,
    wallpaper: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    video: wgpu::RenderPipeline,
    ink: wgpu::RenderPipeline,
    clicks: wgpu::RenderPipeline,
    sprite: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    halve: wgpu::RenderPipeline,
    lens: wgpu::RenderPipeline,
    image_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniforms: Uniforms,
    ink_uniforms: Uniforms,
    /// What the magnifying glass shows, and the halved video.
    magnified: Option<Kept>,
    halved: Option<Kept>,
    /// Where the project's own pictures are.
    assets: PathBuf,
    cursor_textures: Vec<CursorTexture>,
    wallpaper_image: Option<Wallpaper>,
}

impl std::fmt::Debug for Compositor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Compositor")
            .field("target_format", &self.target_format)
            .finish_non_exhaustive()
    }
}

impl Compositor {
    /// `target_format` must be an sRGB format (see the module docs).
    pub fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Result<Self, RenderError> {
        if !target_format.has_srgb_suffix() {
            return Err(RenderError::Unsupported(
                "the render target must be an sRGB format (use an sRGB view of the swapchain)",
            ));
        }
        let uniform_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("br-render uniforms"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("br-render image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let module = |label, source: &'static str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(source.into()),
            })
        };
        let background_module = module(
            "br-render background",
            concat!(include_str!("common.wgsl"), include_str!("background.wgsl")),
        );
        let wallpaper_module = module(
            "br-render wallpaper",
            concat!(include_str!("common.wgsl"), include_str!("wallpaper.wgsl")),
        );
        let frame_module = module(
            "br-render frame",
            concat!(include_str!("common.wgsl"), include_str!("frame.wgsl")),
        );
        let sprite_module = module(
            "br-render sprite",
            concat!(include_str!("common.wgsl"), include_str!("sprite.wgsl")),
        );
        let clicks_module = module(
            "br-render clicks",
            concat!(include_str!("common.wgsl"), include_str!("clicks.wgsl")),
        );
        let ink_module = module(
            "br-render ink",
            concat!(include_str!("common.wgsl"), include_str!("ink.wgsl")),
        );
        let lens_module = module(
            "br-render lens",
            concat!(include_str!("common.wgsl"), include_str!("lens.wgsl")),
        );
        let layout = |groups: &[&wgpu::BindGroupLayout]| {
            let groups: Vec<Option<&wgpu::BindGroupLayout>> = groups.iter().map(|g| Some(*g)).collect();
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("br-render"),
                bind_group_layouts: &groups,
                immediate_size: 0,
            })
        };
        let uniforms_only = layout(&[&uniform_layout]);
        let with_image = layout(&[&uniform_layout, &image_layout]);
        let pipeline_to = |format, label, module: &wgpu::ShaderModule, vs, fs, layout: &wgpu::PipelineLayout, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some(vs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipeline = |label, module: &wgpu::ShaderModule, vs, fs, layout: &wgpu::PipelineLayout, blend| {
            pipeline_to(target_format, label, module, vs, fs, layout, blend)
        };
        let over = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);
        Ok(Self {
            target_format,
            background: pipeline(
                "br-render background",
                &background_module,
                "vs_full",
                "fs_background",
                &uniforms_only,
                None,
            ),
            wallpaper: pipeline(
                "br-render wallpaper",
                &wallpaper_module,
                "vs_full",
                "fs_wallpaper",
                &with_image,
                None,
            ),
            shadow: pipeline(
                "br-render shadow",
                &frame_module,
                "vs_full",
                "fs_shadow",
                &uniforms_only,
                over,
            ),
            video: pipeline(
                "br-render video",
                &frame_module,
                "vs_full",
                "fs_video",
                &with_image,
                over,
            ),
            ink: pipeline("br-render ink", &ink_module, "vs_ink", "fs_ink", &uniforms_only, over),
            clicks: pipeline(
                "br-render clicks",
                &clicks_module,
                "vs_full",
                "fs_clicks",
                &uniforms_only,
                over,
            ),
            sprite: pipeline(
                "br-render cursor",
                &sprite_module,
                "vs_sprite",
                "fs_sprite",
                &with_image,
                over,
            ),
            blur: pipeline("br-render blur", &frame_module, "vs_full", "fs_blur", &with_image, over),
            halve: pipeline_to(
                wgpu::TextureFormat::Rgba8UnormSrgb,
                "br-render halve",
                &lens_module,
                "vs_full",
                "fs_halve",
                &with_image,
                None,
            ),
            lens: pipeline("br-render lens", &lens_module, "vs_full", "fs_lens", &with_image, over),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("br-render linear"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            }),
            ink_uniforms: Uniforms::new(INK_SIZE, uniform_layout.clone()),
            uniforms: Uniforms::new(UNIFORM_SIZE, uniform_layout),
            magnified: None,
            halved: None,
            assets: PathBuf::new(),
            image_layout,
            cursor_textures: Vec::new(),
            wallpaper_image: None,
        })
    }

    pub fn target_format(&self) -> wgpu::TextureFormat {
        self.target_format
    }

    /// Where the pictures named by [`Background::Image`] are: the bundle.
    pub fn set_assets(&mut self, folder: PathBuf) {
        if self.assets != folder {
            self.assets = folder;
            self.wallpaper_image = None;
        }
    }

    /// Draws `scene` into `target` (a view of the compositor's target format,
    /// the size of `scene.layout.canvas`) and submits the work.
    pub fn render(
        &mut self,
        gpu: &GpuContext,
        target: &wgpu::TextureView,
        scene: &Scene<'_>,
    ) -> Result<(), RenderError> {
        let region = Region {
            x: 0,
            y: 0,
            width: scene.layout.canvas.width,
            height: scene.layout.canvas.height,
        };
        self.render_into(gpu, target, region, wgpu::Color::BLACK, scene)
    }

    /// Draws `scene` into `region` of `target`, the rest of the target being
    /// cleared to `clear` (linear light). `region` is the canvas: the size of
    /// `scene.layout.canvas`, inside the target (for example a preview
    /// swapchain, larger than the canvas and over-allocated).
    pub fn render_into(
        &mut self,
        gpu: &GpuContext,
        target: &wgpu::TextureView,
        region: Region,
        clear: wgpu::Color,
        scene: &Scene<'_>,
    ) -> Result<(), RenderError> {
        self.uniforms.used = 0;
        self.ink_uniforms.used = 0;
        let mut encoder = gpu.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("br-render frame"),
        });
        if !scene.extras.blurs.is_empty() {
            self.halve_video(gpu, &mut encoder, scene);
        }
        let size = (region.width, region.height);
        let canvas = [size.0 as f32, size.1 as f32];
        let origin = [region.x as f32, region.y as f32];
        let lens = scene.extras.lens.as_ref().filter(|l| l.radius > 0.5).map(|lens| {
            let kept = match self.magnified.take() {
                Some(kept) if kept.size == size => kept,
                _ => Kept::new(gpu.device(), "br-render magnified", size, 1, self.target_format),
            };
            let layers = self.layers(
                gpu,
                scene,
                &Parts {
                    layout: &lens.layout,
                    shutter: lens.shutter,
                    cursor: lens.cursor.as_ref(),
                    clicks: &lens.clicks,
                    ink: lens.ink.as_ref(),
                    origin: [0.0; 2],
                },
            );
            let mut pass = begin(&mut encoder, &kept.view, wgpu::Color::BLACK);
            self.draw(&mut pass, &layers);
            drop(pass);
            let params = floats(&[
                canvas[0],
                canvas[1],
                origin[0],
                origin[1],
                lens.x as f32,
                lens.y as f32,
                lens.radius as f32,
                0.0,
            ]);
            let groups = [
                self.uniforms.write(gpu, &params),
                self.image_group(gpu.device(), &kept.view),
            ];
            self.magnified = Some(kept);
            groups
        });
        let layers = self.layers(
            gpu,
            scene,
            &Parts {
                layout: &scene.layout,
                shutter: scene.shutter,
                cursor: scene.cursor.as_ref(),
                clicks: scene.clicks,
                ink: scene.extras.ink.as_ref(),
                origin,
            },
        );
        let webcam = scene.extras.webcam.as_ref().and_then(|w| {
            let frame = frame_bytes(&w.layout, w.shutter.as_ref(), None, canvas, origin);
            Some([
                self.uniforms.write(gpu, &frame),
                self.image_group(gpu.device(), w.view.as_ref()?),
            ])
        });
        let labels: Vec<_> = scene
            .extras
            .labels
            .iter()
            .filter(|l| l.opacity > 0.0)
            .map(|label| {
                let sprite = CursorDraw {
                    image: Arc::clone(&label.image),
                    x: label.x + label.image.hotspot[0] * label.scale,
                    y: label.y + label.image.hotspot[1] * label.scale,
                    scale: label.scale,
                    opacity: label.opacity,
                    motion: [0.0; 2],
                    tilt: [0.0; 2],
                    lean: 0.0,
                    snap: true,
                };
                self.sprite_groups(gpu, &sprite, canvas, origin)
            })
            .collect();
        {
            let mut pass = begin(&mut encoder, target, clear);
            let [x, y] = origin;
            pass.set_viewport(x, y, canvas[0], canvas[1], 0.0, 1.0);
            pass.set_scissor_rect(region.x, region.y, region.width, region.height);
            self.draw(&mut pass, &layers);
            if let Some(groups) = &lens {
                layer(&mut pass, &self.lens, groups, 3);
            }
            if let Some([frame, image]) = &webcam {
                layer(&mut pass, &self.shadow, [frame], 3);
                layer(&mut pass, &self.video, [frame, image], 3);
            }
            for groups in &labels {
                layer(&mut pass, &self.sprite, groups, 6);
            }
        }
        gpu.submit(encoder.finish());
        gpu.check()?;
        Ok(())
    }

    /// Writes the uniforms and finds the images of what `parts` shows.
    fn layers(&mut self, gpu: &GpuContext, scene: &Scene<'_>, parts: &Parts<'_>) -> Layers {
        let canvas = [parts.layout.canvas.width as f32, parts.layout.canvas.height as f32];
        let origin = parts.origin;
        let frame = |blur: Option<&BlurDraw>| frame_bytes(parts.layout, parts.shutter.as_ref(), blur, canvas, origin);
        Layers {
            background: self
                .uniforms
                .write(gpu, &background_bytes(scene.background, canvas, origin)),
            wallpaper: match scene.background {
                Background::Wallpaper { name } => self.wallpaper_group(gpu, name, false, parts.layout.canvas),
                Background::Image { path } => self.wallpaper_group(gpu, path.as_str(), true, parts.layout.canvas),
                Background::Solid { .. } | Background::LinearGradient { .. } => None,
            },
            frame: self.uniforms.write(gpu, &frame(None)),
            shadow: parts.layout.shadow_opacity > 0.0,
            video: self.image_group(gpu.device(), scene.video),
            blurs: scene
                .extras
                .blurs
                .iter()
                .map(|b| self.uniforms.write(gpu, &frame(Some(b))))
                .collect(),
            blurred: self
                .halved
                .as_ref()
                .map(|kept| self.image_group(gpu.device(), &kept.view)),
            ink: parts.ink.map(|ink| {
                let points = ink.points.len().min(MAX_POINTS);
                let group = self.ink_uniforms.write(gpu, &ink_bytes(ink, canvas, origin));
                (group, u32::try_from(points).unwrap_or(0))
            }),
            clicks: (!parts.clicks.is_empty())
                .then(|| self.uniforms.write(gpu, &clicks_bytes(parts.clicks, canvas, origin))),
            cursor: parts.cursor.map(|c| self.sprite_groups(gpu, c, canvas, origin)),
        }
    }

    fn draw(&self, pass: &mut wgpu::RenderPass<'_>, layers: &Layers) {
        if let Some(wallpaper) = &layers.wallpaper {
            layer(pass, &self.wallpaper, [&layers.background, wallpaper], 3);
        } else {
            layer(pass, &self.background, [&layers.background], 3);
        }
        if layers.shadow {
            layer(pass, &self.shadow, [&layers.frame], 3);
        }
        layer(pass, &self.video, [&layers.frame, &layers.video], 3);
        if let Some(blurred) = &layers.blurred {
            for blur in &layers.blurs {
                layer(pass, &self.blur, [blur, blurred], 3);
            }
        }
        if let Some((ink, points)) = &layers.ink {
            layer(pass, &self.ink, [ink], points.saturating_sub(1) * 6);
        }
        if let Some(clicks) = &layers.clicks {
            layer(pass, &self.clicks, [clicks], 3);
        }
        if let Some(groups) = &layers.cursor {
            layer(pass, &self.sprite, groups, 6);
        }
    }

    /// The video halved again and again, for the blurred areas.
    fn halve_video(&mut self, gpu: &GpuContext, encoder: &mut wgpu::CommandEncoder, scene: &Scene<'_>) {
        let video = scene.layout.video;
        let size = ((video.width / 2).max(1), (video.height / 2).max(1));
        let kept = match self.halved.take() {
            Some(kept) if kept.size == size => kept,
            _ => {
                let mips = BLUR_LEVELS.min(size.0.max(size.1).ilog2() + 1);
                Kept::new(
                    gpu.device(),
                    "br-render halved",
                    size,
                    mips,
                    wgpu::TextureFormat::Rgba8UnormSrgb,
                )
            }
        };
        let unused = self.uniforms.write(gpu, &floats(&[0.0; 8]));
        let sources = std::iter::once(scene.video).chain(&kept.levels);
        for (source, target) in sources.zip(&kept.levels) {
            let group = self.image_group(gpu.device(), source);
            let mut pass = begin(encoder, target, wgpu::Color::BLACK);
            layer(&mut pass, &self.halve, [&unused, &group], 3);
        }
        self.halved = Some(kept);
    }

    /// The uniform and the image of a cursor (or a label).
    fn sprite_groups(
        &mut self,
        gpu: &GpuContext,
        cursor: &CursorDraw,
        canvas: [f32; 2],
        origin: [f32; 2],
    ) -> [wgpu::BindGroup; 2] {
        let params = self.uniforms.write(gpu, &sprite_bytes(cursor, canvas, origin));
        let view = self.cursor_view(gpu, &cursor.image);
        [params, self.image_group(gpu.device(), &view)]
    }

    fn image_group(&self, device: &wgpu::Device, view: &wgpu::TextureView) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("br-render image"),
            layout: &self.image_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// The wallpaper `name` on the GPU, large enough for `canvas`, kept until
    /// another one or a much different size is drawn. `own`: the name is a
    /// file of the project.
    fn wallpaper_group(
        &mut self,
        gpu: &GpuContext,
        name: &str,
        own: bool,
        canvas: PhysicalSize,
    ) -> Option<wgpu::BindGroup> {
        if let Some(current) = &self.wallpaper_image
            && current.name == name
            && current.fits(canvas)
        {
            return current.group.clone();
        }
        // Before the next one is made, so that they are never both in memory.
        self.wallpaper_image = None;
        let picture = if own {
            Some(crate::wallpapers::read(&self.assets.join(name)))
        } else {
            crate::wallpapers::decode(name)
        };
        // Of the smaller copy that was made, if one was.
        let mut size = None;
        let group = match picture {
            Some(Ok(picture)) => {
                let full = (picture.width, picture.height);
                let levels = crate::wallpapers::fitted(picture, (canvas.width, canvas.height));
                size = levels.first().map(|l| (l.width, l.height)).filter(|s| *s != full);
                Some(self.upload_wallpaper(gpu, &levels))
            }
            Some(Err(e)) => {
                tracing::error!("wallpaper {name}: {e}");
                None
            }
            None => {
                tracing::warn!("there is no wallpaper {name:?}; drawing black");
                None
            }
        };
        self.wallpaper_image = Some(Wallpaper {
            name: name.to_owned(),
            smaller: size,
            group: group.clone(),
        });
        group
    }

    fn upload_wallpaper(&self, gpu: &GpuContext, levels: &[crate::wallpapers::Level]) -> wgpu::BindGroup {
        let extent = |l: &crate::wallpapers::Level| wgpu::Extent3d {
            width: l.width,
            height: l.height,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("br-render wallpaper"),
            size: levels.first().map(extent).unwrap_or_default(),
            mip_level_count: u32::try_from(levels.len()).unwrap_or(1),
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        for (mip_level, level) in (0..).zip(levels) {
            gpu.queue().write_texture(
                wgpu::TexelCopyTextureInfo {
                    mip_level,
                    ..texture.as_image_copy()
                },
                &level.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(level.width * 4),
                    rows_per_image: Some(level.height),
                },
                extent(level),
            );
        }
        self.image_group(
            gpu.device(),
            &texture.create_view(&wgpu::TextureViewDescriptor::default()),
        )
    }

    /// The GPU copy of a cursor image, uploaded once per image.
    fn cursor_view(&mut self, gpu: &GpuContext, image: &Arc<CursorImage>) -> wgpu::TextureView {
        self.cursor_textures.retain(|t| t.image.strong_count() > 0);
        if let Some(t) = self
            .cursor_textures
            .iter()
            .find(|t| std::ptr::eq(t.image.as_ptr(), Arc::as_ptr(image)))
        {
            return t.view.clone();
        }
        let size = wgpu::Extent3d {
            width: image.width,
            height: image.height,
            depth_or_array_layers: 1,
        };
        let texture = gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("br-render cursor"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Half floats: premultiplied linear values keep their precision in the darks.
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let bytes: Vec<u8> = image
            .pixels
            .iter()
            .flatten()
            .flat_map(|v| f16_bits(*v).to_le_bytes())
            .collect();
        gpu.queue().write_texture(
            texture.as_image_copy(),
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(image.width * 8),
                rows_per_image: Some(image.height),
            },
            size,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.cursor_textures.push(CursorTexture {
            image: Arc::downgrade(image),
            view: view.clone(),
        });
        view
    }
}

fn begin<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    clear: wgpu::Color,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("br-render composite"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(clear),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn layer<'g>(
    pass: &mut wgpu::RenderPass<'_>,
    pipeline: &wgpu::RenderPipeline,
    groups: impl IntoIterator<Item = &'g wgpu::BindGroup>,
    vertices: u32,
) {
    pass.set_pipeline(pipeline);
    for (i, group) in (0..).zip(groups) {
        pass.set_bind_group(i, group, &[]);
    }
    pass.draw(0..vertices, 0..1);
}

/// The `Sprite` uniform of `sprite.wgsl`.
fn sprite_bytes(cursor: &CursorDraw, canvas: [f32; 2], origin: [f32; 2]) -> Vec<u8> {
    let image = &cursor.image;
    let (w, h) = (
        f64::from(image.width) * cursor.scale,
        f64::from(image.height) * cursor.scale,
    );
    let (mut x, mut y) = (
        cursor.x - image.hotspot[0] * cursor.scale,
        cursor.y - image.hotspot[1] * cursor.scale,
    );
    if cursor.snap && (cursor.scale - 1.0).abs() < 1e-9 {
        // The hotspot moves by at most half a pixel.
        (x, y) = (x.round(), y.round());
    }
    let turned = cursor.tilt != [0.0; 2] || cursor.lean != 0.0;
    let hotspot = (cursor.x, cursor.y);
    let turn = Projection::turn(cursor.tilt, hotspot, CURSOR_EYE * w.max(h).max(1.0)).spun(cursor.lean, hotspot);
    // What the turned image covers.
    let corners = [(x, y), (x + w, y), (x, y + h), (x + w, y + h)]
        .map(|(x, y)| if turned { turn.apply(x, y) } else { (x, y, 1.0) });
    let low = corners
        .iter()
        .fold((f64::MAX, f64::MAX), |a, c| (a.0.min(c.0), a.1.min(c.1)));
    let high = corners
        .iter()
        .fold((f64::MIN, f64::MIN), |a, c| (a.0.max(c.0), a.1.max(c.1)));
    let mut values = vec![
        x as f32,
        y as f32,
        w as f32,
        h as f32,
        canvas[0],
        canvas[1],
        cursor.opacity,
        blur_samples(cursor.motion[0].hypot(cursor.motion[1])),
        origin[0],
        origin[1],
        cursor.motion[0] as f32,
        cursor.motion[1] as f32,
        low.0 as f32,
        low.1 as f32,
        (high.0 - low.0) as f32,
        (high.1 - low.1) as f32,
    ];
    for row in turn.inverse().0 {
        values.extend(row.map(|v| v as f32));
        values.push(if turned { 1.0 } else { 0.0 });
    }
    floats(&values)
}

fn floats(values: &[f32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// Images to average for something that moves by `distance` canvas pixels.
fn blur_samples(distance: f64) -> f32 {
    if distance < 0.5 {
        return 1.0;
    }
    (distance / 1.5).ceil().clamp(2.0, MAX_BLUR_SAMPLES) as f32
}

/// The `FrameParams` uniform of `frame.wgsl`.
fn frame_bytes(
    layout: &Layout,
    shutter: Option<&[Layout; 2]>,
    blur: Option<&BlurDraw>,
    canvas: [f32; 2],
    origin: [f32; 2],
) -> Vec<u8> {
    let c = &layout.content;
    let [open, close] = shutter.copied().unwrap_or([*layout; 2]);
    let moved = open
        .corners()
        .iter()
        .zip(close.corners())
        .map(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1))
        .fold(0.0, f64::max);
    let samples = blur_samples(moved);
    let [open, close] = if samples > 1.0 { [open, close] } else { [*layout; 2] };
    let mut values = vec![
        c.x as f32,
        c.y as f32,
        c.width as f32,
        c.height as f32,
        canvas[0],
        canvas[1],
        layout.corner_radius as f32,
        layout.shadow_sigma as f32,
        layout.shadow_opacity as f32,
        layout.shadow_offset_y as f32,
        origin[0],
        origin[1],
    ];
    for projection in [
        layout.canvas_to_flat(),
        open.canvas_to_fraction(),
        close.canvas_to_fraction(),
    ] {
        for row in projection.0 {
            values.extend(row.map(|v| v as f32));
            values.push(0.0);
        }
    }
    let lod = blur.map_or(0.0, |b| {
        BLUR_LODS.0 + (BLUR_LODS.1 - BLUR_LODS.0) * b.strength.clamp(0.0, 1.0)
    });
    // The texture's first level is half the video.
    values.extend([samples, (lod - 1.0).max(0.0) as f32, 0.0, 0.0]);
    let crop = &layout.crop;
    values.extend([crop.x, crop.y, crop.width, crop.height].map(|v| v as f32));
    values.extend(blur.map_or([0.0; 4], |b| b.area).map(|v| v as f32));
    floats(&values)
}

/// The `Ink` uniform of `ink.wgsl`, as far as it is used.
fn ink_bytes(ink: &InkDraw, canvas: [f32; 2], origin: [f32; 2]) -> Vec<u8> {
    let c = ink.color;
    let mut values = vec![canvas[0], canvas[1], origin[0], origin[1]];
    values.extend([c.r, c.g, c.b, c.a].map(|v| f32::from(v) / 255.0));
    values.extend(ink.points.iter().take(MAX_POINTS).flat_map(|p| [p[0], p[1], p[2], 0.0]));
    floats(&values)
}

/// The `Clicks` uniform of `clicks.wgsl`.
fn clicks_bytes(clicks: &[ClickDraw], canvas: [f32; 2], origin: [f32; 2]) -> Vec<u8> {
    let mut values = vec![canvas[0], canvas[1], origin[0], origin[1]];
    values.extend(CLICK_COLOR);
    let at = |i: usize| clicks.get(i);
    for i in 0..MAX_CLICKS {
        values.extend(at(i).map_or([0.0; 4], |c| [c.x as f32, c.y as f32, c.radius as f32, c.width as f32]));
    }
    values.extend((0..MAX_CLICKS).map(|i| at(i).map_or(0.0, |c| c.opacity)));
    values.extend((0..MAX_CLICKS).map(|i| at(i).map_or(0.0, |c| c.fill)));
    floats(&values)
}

/// The `Background` uniform of `background.wgsl`.
fn background_bytes(background: &Background, canvas: [f32; 2], origin: [f32; 2]) -> Vec<u8> {
    let (stops, angle): (Vec<(br_project::color::Color, f64)>, f64) = match background {
        Background::Solid { color } => (vec![(*color, 0.0)], 0.0),
        // Only its placement is read, or black shows if it cannot be loaded.
        Background::Wallpaper { .. } | Background::Image { .. } => (Vec::new(), 0.0),
        Background::LinearGradient { stops, angle_deg } => {
            let mut s: Vec<_> = stops.iter().map(|s| (s.color, s.position.clamp(0.0, 1.0))).collect();
            s.sort_by(|a, b| a.1.total_cmp(&b.1));
            (s, *angle_deg)
        }
    };
    let stops = if stops.is_empty() {
        vec![(br_project::color::Color::rgb(0, 0, 0), 0.0)]
    } else {
        stops
    };
    let count = stops.len().min(MAX_STOPS);
    let radians = angle.to_radians();
    let mut bytes = floats(&[
        canvas[0],
        canvas[1],
        radians.sin() as f32,
        -radians.cos() as f32,
        origin[0],
        origin[1],
    ]);
    for v in [u32::try_from(count).unwrap_or(1), 0] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    for i in 0..MAX_STOPS {
        let (c, _) = stops[i.min(count - 1)];
        bytes.extend(floats(&[
            f32::from(c.r) / 255.0,
            f32::from(c.g) / 255.0,
            f32::from(c.b) / 255.0,
            1.0,
        ]));
    }
    let positions: Vec<f32> = (0..MAX_STOPS).map(|i| stops[i.min(count - 1)].1 as f32).collect();
    bytes.extend(floats(&positions));
    bytes
}

/// IEEE 754 binary16 bits of `v`, rounded to nearest.
fn f16_bits(v: f32) -> u16 {
    if v.is_nan() {
        return 0x7E00;
    }
    let bits = v.to_bits();
    let sign = u16::try_from((bits >> 16) & 0x8000).unwrap_or(0);
    let exponent = i32::try_from((bits >> 23) & 0xFF).unwrap_or(0) - 127 + 15;
    let mantissa = bits & 0x007F_FFFF;
    if exponent >= 31 {
        return sign | 0x7C00;
    }
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        // Subnormal: shift the implicit 1 in, round to nearest.
        let m = mantissa | 0x0080_0000;
        let shift = u32::try_from(14 - exponent).unwrap_or(31);
        let half = 1u32 << (shift - 1);
        return sign | u16::try_from((m + half) >> shift).unwrap_or(0);
    }
    let rounded = (u32::try_from(exponent).unwrap_or(0) << 10) + ((mantissa + 0x1000) >> 13);
    sign | u16::try_from(rounded.min(0x7C00)).unwrap_or(0x7C00)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_float_conversion() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3C00);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(-2.0), 0xC000);
        assert_eq!(f16_bits(65_504.0), 0x7BFF);
        assert_eq!(f16_bits(1e6), 0x7C00);
        // Smallest subnormal.
        assert_eq!(f16_bits(5.960_464_5e-8), 1);
        // Rounds to nearest: 1 + 2^-11 is halfway, 1 + 3 * 2^-12 rounds up.
        assert_eq!(f16_bits(1.0 + 3.0 / 4096.0), 0x3C01);
    }

    #[test]
    fn background_uniform_layout() {
        let bg = Background::Solid {
            color: br_project::color::Color::rgb(255, 0, 0),
        };
        let bytes = background_bytes(&bg, [640.0, 360.0], [0.0, 0.0]);
        assert_eq!(bytes.len() as u64, BACKGROUND_SIZE);
        assert_eq!(&bytes[24..28], &1u32.to_le_bytes());
        assert_eq!(&bytes[32..36], &1.0f32.to_le_bytes());
    }
}
