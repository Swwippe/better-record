//! Render thread: owns every wgpu object and presents continuously while the
//! viewport is visible. The UI thread only publishes a [`Target`] and may wait
//! for it to be presented (lock-step resize).

use std::num::NonZeroIsize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use raw_window_handle::{RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle};

use super::ViewportError;
use super::stats::{FrameStats, StaticInfo, StatsReport};

const MAX_CONSECUTIVE_INIT_FAILURES: u32 = 3;
const OCCLUDED_RETRY: Duration = Duration::from_millis(100);
/// Swapchain dimensions are rounded up to this granularity so that a live
/// resize reuses the same buffers instead of calling `ResizeBuffers` per step.
const ALLOC_GRANULARITY: u32 = 256;
/// Once the size has been stable this long, an oversized swapchain is trimmed.
const SHRINK_AFTER: Duration = Duration::from_secs(1);

/// Swapchain size for a visible `size`. The composition swapchain is shown 1:1
/// and clipped by the child window, so the extra area is never visible.
/// An HWND swapchain is stretched to the window, so it must match exactly.
fn allocation_for((w, h): (u32, u32), composition: bool) -> (u32, u32) {
    if !composition {
        return (w, h);
    }
    let round = |v: u32| v.div_ceil(ALLOC_GRANULARITY).max(1) * ALLOC_GRANULARITY;
    (round(w), round(h))
}

fn fits((aw, ah): (u32, u32), (w, h): (u32, u32)) -> bool {
    w <= aw && h <= ah
}

/// What the UI thread wants on screen. Sizes are physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub visible: bool,
}

impl Target {
    const HIDDEN: Self = Self { width: 0, height: 0, scale: 1.0, visible: false };

    fn drawable(&self) -> bool {
        self.visible && self.width > 0 && self.height > 0
    }
}

struct State {
    target: Target,
    /// Bumped whenever `target` changes.
    generation: u64,
    /// Generation of the last frame that reached `present()`.
    presented: u64,
    shutdown: bool,
}

pub struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    sync_timeouts: AtomicU32,
    device_recoveries: AtomicU32,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // State is plain data, a panic elsewhere cannot leave it half-updated.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Publishes a new target and returns its generation.
    pub fn request(&self, target: Target) -> u64 {
        let mut s = self.lock();
        if s.target != target {
            s.target = target;
            s.generation += 1;
            self.changed.notify_all();
        }
        s.generation
    }

    /// Blocks until `generation` has been presented, the deadline passes or the
    /// renderer shuts down. `idle` runs between short waits so the caller can
    /// service cross-thread sent messages and avoid a deadlock with the driver.
    pub fn wait_presented(&self, generation: u64, timeout: Duration, mut idle: impl FnMut()) -> bool {
        const SLICE: Duration = Duration::from_millis(2);
        let deadline = Instant::now() + timeout;
        loop {
            {
                let s = self.lock();
                if s.presented >= generation || s.shutdown {
                    return true;
                }
                let now = Instant::now();
                if now >= deadline {
                    self.sync_timeouts.fetch_add(1, Ordering::Relaxed);
                    return false;
                }
                let (s, _) = self
                    .changed
                    .wait_timeout(s, SLICE.min(deadline - now))
                    .unwrap_or_else(PoisonError::into_inner);
                if s.presented >= generation || s.shutdown {
                    return true;
                }
            }
            idle();
        }
    }

    fn mark_presented(&self, generation: u64) {
        let mut s = self.lock();
        if generation > s.presented {
            s.presented = generation;
            self.changed.notify_all();
        }
    }

    fn begin_shutdown(&self) {
        self.lock().shutdown = true;
        self.changed.notify_all();
    }
}

/// Window handle moved onto the render thread.
#[derive(Clone, Copy)]
pub struct SurfaceHandle(NonZeroIsize);

impl SurfaceHandle {
    /// # Safety
    /// `hwnd` must be a valid window that outlives the renderer created from it.
    pub unsafe fn new(hwnd: NonZeroIsize) -> Self {
        Self(hwnd)
    }
}

pub type Reporter = Box<dyn Fn(Result<StatsReport, String>) + Send + 'static>;

pub struct Renderer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    exited: Arc<AtomicBool>,
}

impl Renderer {
    pub fn spawn(handle: SurfaceHandle, reporter: Reporter) -> Result<Self, ViewportError> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State { target: Target::HIDDEN, generation: 0, presented: 0, shutdown: false }),
            changed: Condvar::new(),
            sync_timeouts: AtomicU32::new(0),
            device_recoveries: AtomicU32::new(0),
        });
        let exited = Arc::new(AtomicBool::new(false));
        let thread = std::thread::Builder::new()
            .name("viewport-render".into())
            .spawn({
                let shared = Arc::clone(&shared);
                let exited = Arc::clone(&exited);
                move || {
                    run(&shared, handle, &reporter);
                    exited.store(true, Ordering::Release);
                }
            })
            .map_err(ViewportError::SpawnThread)?;
        Ok(Self { shared, thread: Some(thread), exited })
    }

    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Stops the render thread. `idle` is pumped while waiting, for the same
    /// reason as in [`Shared::wait_presented`]. Returns `false` if the thread
    /// did not exit within `timeout`; it is then detached rather than joined.
    pub fn shutdown(mut self, timeout: Duration, mut idle: impl FnMut()) -> bool {
        self.shared.begin_shutdown();
        let deadline = Instant::now() + timeout;
        while !self.exited.load(Ordering::Acquire) {
            if Instant::now() >= deadline {
                tracing::error!("render thread did not stop within {timeout:?}; detaching it");
                self.thread.take();
                return false;
            }
            idle();
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("render thread panicked");
        }
        true
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if self.thread.is_some() {
            // Only reached if `shutdown` was never called; never block here.
            self.shared.begin_shutdown();
        }
    }
}

enum Exit {
    Shutdown,
    /// Device or surface lost: rebuild every GPU object.
    Rebuild,
}

fn run(shared: &Shared, handle: SurfaceHandle, report: &Reporter) {
    let epoch = Instant::now();
    let mut failures = 0;
    loop {
        if shared.lock().shutdown {
            return;
        }
        match Gpu::new(handle) {
            Ok(mut gpu) => {
                failures = 0;
                match render_loop(&mut gpu, shared, report, epoch) {
                    Exit::Shutdown => return,
                    Exit::Rebuild => {
                        shared.device_recoveries.fetch_add(1, Ordering::Relaxed);
                        tracing::warn!("GPU device or surface lost, rebuilding");
                    }
                }
            }
            Err(err) => {
                failures += 1;
                tracing::error!("viewport GPU init failed ({failures}/{MAX_CONSECUTIVE_INIT_FAILURES}): {err}");
                report(Err(err.to_string()));
                if failures >= MAX_CONSECUTIVE_INIT_FAILURES {
                    return;
                }
                // Back off without ignoring a shutdown request.
                let s = shared.lock();
                let _ = shared
                    .changed
                    .wait_timeout_while(s, Duration::from_millis(250 << failures), |s| !s.shutdown);
            }
        }
    }
}

fn render_loop(gpu: &mut Gpu, shared: &Shared, report: &Reporter, epoch: Instant) -> Exit {
    let mut stats = FrameStats::new(Instant::now());
    // Size of the swapchain buffers, which may exceed the visible size.
    let mut allocated: Option<(u32, u32)> = None;
    let mut last_size: Option<(u32, u32)> = None;
    let mut size_changed_at = Instant::now();

    loop {
        let (target, generation) = {
            let s = shared.lock();
            if !s.target.drawable() {
                // A hidden period is not a hitch.
                stats.break_cadence();
            }
            let s = shared
                .changed
                .wait_while(s, |s| !s.shutdown && !s.target.drawable())
                .unwrap_or_else(PoisonError::into_inner);
            if s.shutdown {
                return Exit::Shutdown;
            }
            (s.target, s.generation)
        };
        if gpu.lost.load(Ordering::Acquire) {
            return Exit::Rebuild;
        }

        let size = (target.width, target.height);
        let now = Instant::now();
        if last_size != Some(size) {
            last_size = Some(size);
            size_changed_at = now;
        }
        let wanted = allocation_for(size, gpu.composition);
        let must_grow = !allocated.is_some_and(|a| fits(a, size));
        let may_shrink = allocated.is_some_and(|a| a != wanted) && now - size_changed_at >= SHRINK_AFTER;
        if must_grow || may_shrink {
            let t = Instant::now();
            gpu.configure(wanted);
            tracing::debug!(target: "viewport::timing", op = "configure", ms = t.elapsed().as_secs_f32() * 1e3, ?wanted);
            allocated = Some(wanted);
            stats.on_configure();
        }

        let t_acquire = Instant::now();
        let acquired = gpu.surface.get_current_texture();
        let acquire_ms = t_acquire.elapsed().as_secs_f32() * 1e3;
        let frame = match acquired {
            wgpu::CurrentSurfaceTexture::Success(f) | wgpu::CurrentSurfaceTexture::Suboptimal(f) => f,
            wgpu::CurrentSurfaceTexture::Outdated => {
                allocated = None;
                continue;
            }
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                stats.break_cadence();
                let s = shared.lock();
                let _ = shared
                    .changed
                    .wait_timeout_while(s, OCCLUDED_RETRY, |s| !s.shutdown && s.generation == generation);
                continue;
            }
            wgpu::CurrentSurfaceTexture::Lost => return Exit::Rebuild,
            wgpu::CurrentSurfaceTexture::Validation => {
                tracing::error!("surface validation error");
                return Exit::Rebuild;
            }
        };

        gpu.draw(&frame, size, target.scale, epoch.elapsed().as_secs_f32());
        let t_present = Instant::now();
        gpu.queue.present(frame);
        let present_ms = t_present.elapsed().as_secs_f32() * 1e3;
        if acquire_ms > 12.0 || present_ms > 12.0 {
            tracing::debug!(target: "viewport::timing", acquire_ms, present_ms, ?size);
        }

        let now = Instant::now();
        let stale = shared.lock().generation != generation;
        stats.on_present(now, stale);
        shared.mark_presented(generation);

        if stats.due(now) {
            let r = stats.take_report(
                now,
                &gpu.info,
                size,
                target.scale,
                shared.sync_timeouts.swap(0, Ordering::Relaxed),
                shared.device_recoveries.load(Ordering::Relaxed),
            );
            report(Ok(r));
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Globals {
    size: [f32; 2],
    time: f32,
    scale: f32,
}

impl Globals {
    fn as_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        for (dst, v) in out.chunks_exact_mut(4).zip([self.size[0], self.size[1], self.time, self.scale]) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
        out
    }
}

struct Gpu {
    // Field order matters: the surface must drop before the device and instance.
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    device: wgpu::Device,
    queue: wgpu::Queue,
    _adapter: wgpu::Adapter,
    _instance: wgpu::Instance,
    lost: Arc<AtomicBool>,
    info: StaticInfo,
    /// Presenting through a DirectComposition visual rather than the HWND.
    composition: bool,
}

impl Gpu {
    fn new(handle: SurfaceHandle) -> Result<Self, ViewportError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::DX12;
        // A composition swapchain is displayed 1:1 (never stretched), which lets
        // us over-allocate it; see `allocation_for`.
        let composition = std::env::var("BR_SPIKE_PRESENT").as_deref() != Ok("hwnd");
        desc.backend_options.dx12.presentation_system = if composition {
            wgpu::Dx12SwapchainKind::DxgiFromVisual
        } else {
            wgpu::Dx12SwapchainKind::DxgiFromHwnd
        };
        let instance = wgpu::Instance::new(desc);

        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Windows(WindowsDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::Win32(Win32WindowHandle::new(handle.0)),
        };
        // SAFETY: the host guarantees the HWND outlives the renderer (see `SurfaceHandle::new`),
        // and the render thread is joined before the window is destroyed.
        let surface = unsafe { instance.create_surface_unsafe(target)? };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: match std::env::var("BR_SPIKE_POWER").as_deref() {
                Ok("low") => wgpu::PowerPreference::LowPower,
                _ => wgpu::PowerPreference::HighPerformance,
            },
            force_fallback_adapter: false,
            compatible_surface: Some(&surface),
            apply_limit_buckets: false,
        }))?;
        let adapter_info = adapter.get_info();
        tracing::info!(name = %adapter_info.name, backend = ?adapter_info.backend, "viewport adapter");

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("viewport"),
            ..Default::default()
        }))?;

        let lost = Arc::new(AtomicBool::new(false));
        device.set_device_lost_callback({
            let lost = Arc::clone(&lost);
            move |reason, message| {
                tracing::error!(?reason, %message, "wgpu device lost");
                lost.store(true, Ordering::Release);
            }
        });

        let caps = surface.get_capabilities(&adapter);
        let mut config = surface.get_default_config(&adapter, 1, 1).ok_or(ViewportError::SurfaceUnsupported)?;
        if let Some(srgb) = caps.formats.iter().copied().find(wgpu::TextureFormat::has_srgb_suffix) {
            config.format = srgb;
        }
        config.present_mode = wgpu::PresentMode::Fifo;
        config.desired_maximum_frame_latency = 1;
        if caps.alpha_modes.contains(&wgpu::CompositeAlphaMode::Opaque) {
            config.alpha_mode = wgpu::CompositeAlphaMode::Opaque;
        }

        let shader = device.create_shader_module(wgpu::include_wgsl!("shader.wgsl"));
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("viewport globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("viewport"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("viewport diagnostic"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: config.format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("viewport globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("viewport globals"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });

        let info = StaticInfo {
            adapter: format!("{} ({:?})", adapter_info.name, adapter_info.backend),
            present_mode: format!(
                "{:?}, latency {}, {}",
                config.present_mode,
                config.desired_maximum_frame_latency,
                if composition { "DComp visual" } else { "HWND" }
            ),
        };

        Ok(Self {
            surface,
            config,
            pipeline,
            globals,
            bind_group,
            device,
            queue,
            _adapter: adapter,
            _instance: instance,
            lost,
            info,
            composition,
        })
    }

    fn configure(&mut self, (width, height): (u32, u32)) {
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
    }

    fn draw(&self, frame: &wgpu::SurfaceTexture, (width, height): (u32, u32), scale: f64, time: f32) {
        let globals = Globals { size: [width as f32, height as f32], time, scale: scale as f32 };
        self.queue.write_buffer(&self.globals, 0, &globals.as_bytes());

        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("viewport frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("viewport"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                ..Default::default()
            });
            // Only the top-left `width x height` region of the buffer is visible.
            pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
            pass.set_scissor_rect(0, 0, width, height);
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
    }
}
