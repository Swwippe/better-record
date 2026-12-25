//! The shared GPU device and its loss.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use serde::Serialize;
#[cfg(windows)]
use windows::Win32::Graphics::Direct3D12::ID3D12Fence;

use crate::{GpuError, Luid};

/// Which adapter the device must live on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdapterRequest {
    /// Whatever device is alive; otherwise the system default adapter.
    Any,
    /// This adapter, for example the one driving the preview's monitor or the
    /// one a D3D11 device already lives on (shared textures cannot cross
    /// adapters).
    Luid(Luid),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub vendor_id: u32,
    /// `None` outside D3D12.
    pub luid: Option<Luid>,
    /// NV12 textures can be created and sampled (`TEXTURE_FORMAT_NV12`).
    pub nv12: bool,
    /// Increases every time a device is created in this process: a
    /// different value means every resource of the previous one is gone.
    pub generation: u64,
}

#[derive(Default)]
struct LostState {
    lost: AtomicBool,
    reason: Mutex<Option<String>>,
}

/// The process-wide wgpu device. Shared through `Arc`; obtain it with
/// [`acquire`](Self::acquire).
pub struct GpuContext {
    // Field order is drop order: the device goes before its adapter and instance.
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: wgpu::Adapter,
    instance: wgpu::Instance,
    info: GpuInfo,
    lost: Arc<LostState>,
    /// Held during a submission, see `submit`.
    submitting: Mutex<()>,
}

impl std::fmt::Debug for GpuContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuContext")
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// The live context, if any. Weak: the device goes away with its last user.
static SHARED: Mutex<Weak<GpuContext>> = Mutex::new(Weak::new());
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Room for the views of all live bind groups. The device allocates the table
/// at once: the default (a million) took 61 MB of system memory on an Intel
/// GPU, for the few hundred that are ever in use.
const MAX_BINDINGS: u32 = 16_384;

impl GpuContext {
    /// The process's device: the live one if it satisfies `request` and is
    /// not lost, else a new one. Never two live devices at once.
    pub fn acquire(request: AdapterRequest) -> Result<Arc<Self>, GpuError> {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(live) = shared.upgrade() {
            if !live.is_lost() {
                return match (request, live.info.luid) {
                    (AdapterRequest::Any, _) => Ok(live),
                    (AdapterRequest::Luid(want), Some(have)) if want == have => Ok(live),
                    (AdapterRequest::Luid(want), have) => Err(GpuError::AdapterInUse {
                        in_use: have.unwrap_or(Luid(0)),
                        requested: want,
                    }),
                };
            }
            // A lost device is replaced; its users rebuild on the new one.
            // D3D12 has one device per adapter and process: while anything
            // still holds the removed device, its adapter cannot get a new
            // one and the request falls to another adapter. Users must drop
            // every object of a lost device before acquiring again.
            tracing::warn!(
                "replacing the lost GPU device ({}) while it is still referenced; its adapter may be unavailable",
                live.info.name
            );
        }
        let context = Arc::new(Self::create(request)?);
        *shared = Arc::downgrade(&context);
        Ok(context)
    }

    fn create(request: AdapterRequest) -> Result<Self, GpuError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = if cfg!(windows) {
            wgpu::Backends::DX12
        } else {
            wgpu::Backends::PRIMARY
        };
        // Preview swapchains are DirectComposition visuals: shown 1:1 and
        // clipped by their child window, which allows over-allocating them
        // (ADR 0002). Off-screen work does not depend on it.
        desc.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        let instance = wgpu::Instance::new(desc);
        let adapter = match request {
            AdapterRequest::Any => pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::None,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            }))
            .map_err(|e| GpuError::NoAdapter(e.to_string()))?,
            AdapterRequest::Luid(want) => pollster::block_on(instance.enumerate_adapters(desc_backends()))
                .into_iter()
                .find(|a| adapter_luid(a) == Some(want))
                .ok_or_else(|| GpuError::NoAdapter(format!("no adapter with LUID {want}")))?,
        };

        let nv12 = adapter.features().contains(wgpu::Features::TEXTURE_FORMAT_NV12);
        let required_features = if nv12 {
            wgpu::Features::TEXTURE_FORMAT_NV12
        } else {
            wgpu::Features::empty()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("br-gpu"),
            required_features,
            required_limits: wgpu::Limits {
                max_non_sampler_bindings: MAX_BINDINGS,
                ..wgpu::Limits::default()
            },
            // Small blocks: the default ones reserve hundreds of MB at once.
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        }))?;

        let lost = Arc::new(LostState::default());
        device.set_device_lost_callback({
            let lost = Arc::clone(&lost);
            move |reason, message| {
                if reason == wgpu::DeviceLostReason::Destroyed {
                    tracing::debug!("GPU device destroyed: {message}");
                } else {
                    tracing::error!("GPU device lost ({reason:?}): {message}");
                }
                *lost.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(format!("{reason:?}: {message}"));
                lost.lost.store(true, Ordering::Release);
            }
        });
        // The default handler panics; a validation or out-of-memory error
        // must surface as an error of the operation, never take the app down.
        device.on_uncaptured_error(Arc::new(|e: wgpu::Error| {
            tracing::error!("GPU error: {e}");
        }));

        let a = adapter.get_info();
        let info = GpuInfo {
            name: a.name.clone(),
            backend: format!("{:?}", a.backend),
            device_type: format!("{:?}", a.device_type),
            vendor_id: a.vendor,
            luid: adapter_luid(&adapter),
            nv12,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed) + 1,
        };
        tracing::info!(
            "GPU device on {} ({}, LUID {}), generation {}",
            info.name,
            info.backend,
            info.luid.map_or_else(|| "n/a".to_owned(), |l| l.to_string()),
            info.generation
        );
        Ok(Self {
            device,
            queue,
            adapter,
            instance,
            info,
            lost,
            submitting: Mutex::new(()),
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn adapter(&self) -> &wgpu::Adapter {
        &self.adapter
    }

    /// For creating surfaces (swapchains) on this device's adapter.
    pub fn instance(&self) -> &wgpu::Instance {
        &self.instance
    }

    /// Submits work to the queue. Threads that share the device must all use
    /// this: fences for another API are attached to the *next* submission
    /// (`submit_fenced`), which must not be someone else's.
    pub fn submit(&self, commands: wgpu::CommandBuffer) {
        let _one = self.submitting.lock().unwrap_or_else(PoisonError::into_inner);
        self.queue.submit([commands]);
    }

    /// Submits `commands` to run once `wait` has reached its value, and has
    /// `signal` reach its own when they are done.
    #[cfg(windows)]
    pub(crate) fn submit_fenced(
        &self,
        commands: wgpu::CommandBuffer,
        wait: Option<(ID3D12Fence, u64)>,
        signal: (ID3D12Fence, u64),
    ) -> Result<(), GpuError> {
        let _one = self.submitting.lock().unwrap_or_else(PoisonError::into_inner);
        self.with_d3d12(|_, queue| {
            if let Some((fence, value)) = wait {
                queue.add_wait_fence(fence, value);
            }
            queue.add_signal_fence(signal.0, signal.1);
        })
        .ok_or(GpuError::Unsupported("the shared GPU device is not D3D12"))?;
        self.queue.submit([commands]);
        Ok(())
    }

    pub fn info(&self) -> &GpuInfo {
        &self.info
    }

    /// Lost devices are reported by wgpu on the next submission; on D3D12 a
    /// removal is also seen before any work is submitted.
    pub fn is_lost(&self) -> bool {
        if self.lost.lost.load(Ordering::Acquire) {
            return true;
        }
        #[cfg(windows)]
        if let Some(reason) = self
            .with_d3d12(|device, _| crate::d3d11::removed_reason(device))
            .flatten()
        {
            *self.lost.reason.lock().unwrap_or_else(PoisonError::into_inner) = Some(reason);
            self.lost.lost.store(true, Ordering::Release);
            return true;
        }
        false
    }

    /// `Err(DeviceLost)` once the device is lost.
    pub fn check(&self) -> Result<(), GpuError> {
        if self.is_lost() {
            let reason = self.lost.reason.lock().unwrap_or_else(PoisonError::into_inner).clone();
            return Err(GpuError::DeviceLost(reason.unwrap_or_else(|| "unknown".to_owned())));
        }
        Ok(())
    }

    /// Runs `f` with the native D3D12 device and the queue wgpu submits to.
    /// `None` on other backends.
    #[cfg(windows)]
    pub fn with_d3d12<R>(
        &self,
        f: impl FnOnce(&windows::Win32::Graphics::Direct3D12::ID3D12Device, &wgpu::hal::dx12::Queue) -> R,
    ) -> Option<R> {
        // SAFETY: the raw objects are only borrowed for the call and never
        // destroyed through them; wgpu keeps ownership.
        let device = unsafe { self.device.as_hal::<wgpu::hal::api::Dx12>() }?;
        // SAFETY: as above.
        let queue = unsafe { self.queue.as_hal::<wgpu::hal::api::Dx12>() }?;
        Some(f(device.raw_device(), &queue))
    }

    /// Makes the device lost, as a driver reset would: D3D12 removes the
    /// device (`ID3D12Device5::RemoveDevice`); elsewhere wgpu destroys it.
    /// For tests and diagnostics of the recovery path.
    pub fn simulate_device_loss(&self) {
        #[cfg(windows)]
        if self.with_d3d12(|device, _| crate::d3d11::remove_device(device)) == Some(true) {
            return;
        }
        self.device.destroy();
        // Other systems tell it when they are asked.
        let _ = self.device.poll(wgpu::PollType::Poll);
    }
}

fn desc_backends() -> wgpu::Backends {
    if cfg!(windows) {
        wgpu::Backends::DX12
    } else {
        wgpu::Backends::PRIMARY
    }
}

#[cfg(windows)]
fn adapter_luid(adapter: &wgpu::Adapter) -> Option<Luid> {
    // SAFETY: only reads the adapter description.
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }?;
    // SAFETY: plain getter on a live adapter.
    let desc = unsafe { hal.raw_adapter().GetDesc1() }.ok()?;
    Some(Luid::from_parts(desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart))
}

#[cfg(not(windows))]
fn adapter_luid(_: &wgpu::Adapter) -> Option<Luid> {
    None
}
