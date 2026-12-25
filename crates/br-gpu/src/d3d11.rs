//! NV12 frames from a D3D11 device (the Media Foundation decoder) into the
//! shared wgpu D3D12 device, with no CPU copy and no CPU wait.
//!
//! - A ring of NV12 textures is created on the D3D11 device as NT-handle
//!   shared resources and opened on the D3D12 device, then wrapped as wgpu
//!   textures. Both devices are on the same adapter (same LUID).
//! - A frame is copied into the next slot on the D3D11 GPU timeline
//!   (`CopySubresourceRegion`: the decoder's surfaces are a texture array that
//!   cannot be shared), then converted to RGB by wgpu.
//! - Two shared fences order the two queues on the GPU:
//!   - `ready`: D3D11 signals after the copy, the wgpu submission waits on it;
//!   - `free`: the wgpu submission signals when the slot has been read, and
//!     D3D11 waits on it before writing the slot again.
//!
//!   The waits are queue waits (`ID3D11DeviceContext4::Wait`,
//!   `ID3D12CommandQueue::Wait` staged on wgpu's queue): the CPU never blocks,
//!   and nothing is read back. In PIX or GPUView they appear as fence
//!   wait/signal pairs between the D3D11 context and the D3D12 direct queue.
//! - D3D12 only reads the slots, in the state they are shared in (common,
//!   implicitly promoted to shader resource and decaying back after each
//!   submission), so wgpu never records a transition on them.

use std::sync::Arc;

use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11Device5,
    ID3D11DeviceContext, ID3D11DeviceContext4, ID3D11Fence, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FENCE_FLAG_SHARED, ID3D12Device, ID3D12Device5, ID3D12Fence, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    DXGI_SHARED_RESOURCE_READ, DXGI_SHARED_RESOURCE_WRITE, IDXGIDevice, IDXGIResource1,
};
use windows::core::{HRESULT, Interface};

use crate::ImportStats;
use crate::yuv::{Nv12Converter, YuvConversion};
use crate::{GpuContext, GpuError, Luid};

fn win32(operation: &'static str) -> impl FnOnce(windows::core::Error) -> GpuError {
    move |source| GpuError::Win32 { operation, source }
}

/// The HRESULTs that mean the device is gone and must be recreated.
pub(crate) fn is_device_removed(hr: HRESULT) -> bool {
    [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ]
    .contains(&hr)
}

pub(crate) fn removed_reason(device: &ID3D12Device) -> Option<String> {
    // SAFETY: plain getter.
    unsafe { device.GetDeviceRemovedReason() }.err().map(|e| e.to_string())
}

pub(crate) fn remove_device(device: &ID3D12Device) -> bool {
    let Ok(device) = device.cast::<ID3D12Device5>() else {
        return false;
    };
    // SAFETY: removes the device on purpose; every later call reports it.
    unsafe { device.RemoveDevice() };
    true
}

/// The adapter a D3D11 device lives on.
pub fn d3d11_luid(device: &ID3D11Device) -> Result<Luid, GpuError> {
    let dxgi: IDXGIDevice = device.cast().map_err(win32("IDXGIDevice"))?;
    // SAFETY: plain getters on live objects.
    let adapter = unsafe { dxgi.GetAdapter() }.map_err(win32("IDXGIDevice::GetAdapter"))?;
    // SAFETY: as above.
    let desc = unsafe { adapter.GetDesc() }.map_err(win32("IDXGIAdapter::GetDesc"))?;
    Ok(Luid::from_parts(desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart))
}

/// A fence created on D3D12 and opened on D3D11.
struct SharedFence {
    d3d12: ID3D12Fence,
    d3d11: ID3D11Fence,
}

impl SharedFence {
    fn new(d3d12: &ID3D12Device, d3d11: &ID3D11Device5) -> Result<Self, GpuError> {
        // SAFETY: plain creation call.
        let fence: ID3D12Fence =
            unsafe { d3d12.CreateFence(0, D3D12_FENCE_FLAG_SHARED) }.map_err(win32("ID3D12Device::CreateFence"))?;
        // SAFETY: the fence was created shareable; the handle is closed below.
        let handle = unsafe { d3d12.CreateSharedHandle(&fence, None, GENERIC_ALL.0, None) }
            .map_err(win32("ID3D12Device::CreateSharedHandle(fence)"))?;
        let opened = open_fence(d3d11, handle);
        close(handle);
        Ok(Self {
            d3d12: fence,
            d3d11: opened?,
        })
    }
}

fn open_fence(d3d11: &ID3D11Device5, handle: HANDLE) -> Result<ID3D11Fence, GpuError> {
    let mut fence: Option<ID3D11Fence> = None;
    // SAFETY: `handle` is a live shared fence handle; `fence` receives a new reference.
    unsafe { d3d11.OpenSharedFence(handle, &mut fence) }.map_err(win32("ID3D11Device5::OpenSharedFence"))?;
    fence.ok_or(GpuError::Unsupported("OpenSharedFence returned no fence"))
}

fn close(handle: HANDLE) {
    // SAFETY: the handle is owned here and not used afterwards.
    if let Err(e) = unsafe { CloseHandle(handle) } {
        tracing::warn!("CloseHandle failed: {e}");
    }
}

struct Slot {
    d3d11: ID3D11Texture2D,
    texture: wgpu::Texture,
    /// `free` fence value reached once this slot has been read; 0 if never used.
    free_after: u64,
}

/// Brings NV12 frames of a D3D11 device into wgpu as RGB.
pub struct Nv12Importer {
    gpu: Arc<GpuContext>,
    d3d11: ID3D11Device5,
    context: ID3D11DeviceContext4,
    width: u32,
    height: u32,
    slots: Vec<Slot>,
    next: usize,
    ready: SharedFence,
    free: SharedFence,
    ready_value: u64,
    free_value: u64,
    converter: Nv12Converter,
    stats: ImportStats,
}

impl std::fmt::Debug for Nv12Importer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Nv12Importer")
            .field("size", &(self.width, self.height))
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Nv12Importer {
    /// `width` and `height` are the frame size (even, as NV12 requires);
    /// `slots` frames can be in flight between the two devices.
    pub fn new(
        gpu: Arc<GpuContext>,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        slots: usize,
        target_format: wgpu::TextureFormat,
    ) -> Result<Self, GpuError> {
        if width == 0 || height == 0 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(GpuError::Unsupported("NV12 frames must have a non-zero even size"));
        }
        if !gpu.info().nv12 {
            return Err(GpuError::Unsupported("NV12 textures (TEXTURE_FORMAT_NV12)"));
        }
        let luid = d3d11_luid(device)?;
        if gpu.info().luid != Some(luid) {
            return Err(GpuError::AdapterMismatch {
                d3d11: luid,
                gpu: gpu.info().luid,
            });
        }
        let d3d11: ID3D11Device5 = device.cast().map_err(win32("ID3D11Device5"))?;
        let context: ID3D11DeviceContext4 = context.cast().map_err(win32("ID3D11DeviceContext4"))?;
        let converter = Nv12Converter::new(gpu.device(), target_format)?;

        let (ready, free, slots) = gpu
            .with_d3d12(|d3d12, _| -> Result<_, GpuError> {
                let ready = SharedFence::new(d3d12, &d3d11)?;
                let free = SharedFence::new(d3d12, &d3d11)?;
                let slots = (0..slots.max(1))
                    .map(|_| create_slot(&gpu, d3d12, &d3d11, width, height, SlotKind::Nv12In))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((ready, free, slots))
            })
            .ok_or(GpuError::Unsupported("the shared GPU device is not D3D12"))??;
        let stats = ImportStats {
            slots: slots.len(),
            ..ImportStats::default()
        };
        Ok(Self {
            gpu,
            d3d11,
            context,
            width,
            height,
            slots,
            next: 0,
            ready,
            free,
            ready_value: 0,
            free_value: 0,
            converter,
            stats,
        })
    }

    pub fn gpu(&self) -> &Arc<GpuContext> {
        &self.gpu
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn stats(&self) -> ImportStats {
        self.stats
    }

    /// `Err(DeviceLost)` if either device is gone.
    pub fn check(&self) -> Result<(), GpuError> {
        self.gpu.check()?;
        // SAFETY: plain getter.
        unsafe { self.d3d11.GetDeviceRemovedReason() }.map_err(win32("D3D11 device removed"))
    }

    /// Converts subresource `subresource` of `source` (an NV12 texture of the
    /// D3D11 device, at least the importer's size) into `target`, a view of a
    /// texture of the importer's size and target format, and submits the work.
    pub fn import(
        &mut self,
        source: &ID3D11Texture2D,
        subresource: u32,
        target: &wgpu::TextureView,
        conversion: YuvConversion,
    ) -> Result<(), GpuError> {
        self.check()?;
        let index = self.next;
        self.next = (self.next + 1) % self.slots.len();
        let slot = &self.slots[index];

        // D3D11 timeline: wait until D3D12 is done with the slot, copy, signal.
        if slot.free_after > 0 {
            // SAFETY: GPU-side wait on a live shared fence.
            unsafe { self.context.Wait(&self.free.d3d11, slot.free_after) }
                .map_err(win32("ID3D11DeviceContext4::Wait"))?;
            self.stats.d3d11_waits += 1;
        }
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: self.width,
            bottom: self.height,
            back: 1,
        };
        // SAFETY: both textures are NV12 on this device; the region fits both.
        unsafe {
            self.context
                .CopySubresourceRegion(&slot.d3d11, 0, 0, 0, 0, source, subresource, Some(&region));
        }
        self.ready_value += 1;
        // SAFETY: GPU-side signal on a live shared fence.
        unsafe { self.context.Signal(&self.ready.d3d11, self.ready_value) }
            .map_err(win32("ID3D11DeviceContext4::Signal"))?;
        // Hands the D3D11 work to the GPU now; the D3D12 wait depends on it.
        // SAFETY: plain call on the immediate context.
        unsafe { self.context.Flush() };

        // wgpu timeline: wait for the copy, convert, signal the slot free.
        let device = self.gpu.device();
        let queue = self.gpu.queue();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("br-gpu: import nv12"),
        });
        self.converter
            .convert(device, queue, &mut encoder, &slot.texture, target, conversion);
        let commands = encoder.finish();
        let free_value = self.free_value + 1;
        self.gpu.submit_fenced(
            commands,
            Some((self.ready.d3d12.clone(), self.ready_value)),
            (self.free.d3d12.clone(), free_value),
        )?;
        self.free_value = free_value;
        self.slots[index].free_after = free_value;
        self.stats.frames += 1;
        // A removal during the submission is reported now rather than at the next frame.
        self.check()
    }
}

/// Which way the frames of a slot go.
#[derive(Clone, Copy)]
enum SlotKind {
    /// NV12, written by D3D11 and sampled by D3D12.
    Nv12In,
    /// BGRA, copied to by D3D12 and read by D3D11.
    BgraOut,
}

struct SlotDescription {
    dxgi: DXGI_FORMAT,
    bind: D3D11_BIND_FLAG,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
    /// Between uses: both are compatible with the shared (common) state.
    state: wgpu::TextureUses,
    label: &'static str,
}

impl SlotKind {
    fn description(self) -> SlotDescription {
        match self {
            Self::Nv12In => SlotDescription {
                dxgi: DXGI_FORMAT_NV12,
                bind: D3D11_BIND_SHADER_RESOURCE,
                format: wgpu::TextureFormat::NV12,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                state: wgpu::TextureUses::RESOURCE,
                label: "br-gpu: shared nv12",
            },
            Self::BgraOut => SlotDescription {
                dxgi: DXGI_FORMAT_B8G8R8A8_UNORM,
                bind: D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET,
                format: wgpu::TextureFormat::Bgra8Unorm,
                usage: wgpu::TextureUsages::COPY_DST,
                state: wgpu::TextureUses::PRESENT,
                label: "br-gpu: shared bgra",
            },
        }
    }
}

/// Brings frames drawn with wgpu to a D3D11 device (the video encoder): the
/// way back of [`Nv12Importer`], with the same two fences and no CPU copy.
pub struct BgraExporter {
    gpu: Arc<GpuContext>,
    d3d11: ID3D11Device5,
    context: ID3D11DeviceContext4,
    width: u32,
    height: u32,
    slots: Vec<Slot>,
    current: usize,
    /// D3D12 signals once a slot is drawn.
    ready: SharedFence,
    /// D3D11 signals once it has read a slot.
    free: SharedFence,
    ready_value: u64,
    free_value: u64,
}

impl std::fmt::Debug for BgraExporter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BgraExporter")
            .field("size", &(self.width, self.height))
            .finish_non_exhaustive()
    }
}

impl BgraExporter {
    /// The format of the textures to send; an sRGB view may draw into them.
    pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8Unorm;

    pub fn new(
        gpu: Arc<GpuContext>,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        width: u32,
        height: u32,
        slots: usize,
    ) -> Result<Self, GpuError> {
        let luid = d3d11_luid(device)?;
        if gpu.info().luid != Some(luid) {
            return Err(GpuError::AdapterMismatch {
                d3d11: luid,
                gpu: gpu.info().luid,
            });
        }
        let d3d11: ID3D11Device5 = device.cast().map_err(win32("ID3D11Device5"))?;
        let context: ID3D11DeviceContext4 = context.cast().map_err(win32("ID3D11DeviceContext4"))?;
        let (ready, free, slots) = gpu
            .with_d3d12(|d3d12, _| -> Result<_, GpuError> {
                let ready = SharedFence::new(d3d12, &d3d11)?;
                let free = SharedFence::new(d3d12, &d3d11)?;
                let slots = (0..slots.max(1))
                    .map(|_| create_slot(&gpu, d3d12, &d3d11, width, height, SlotKind::BgraOut))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((ready, free, slots))
            })
            .ok_or(GpuError::Unsupported("the shared GPU device is not D3D12"))??;
        Ok(Self {
            gpu,
            d3d11,
            context,
            width,
            height,
            slots,
            current: 0,
            ready,
            free,
            ready_value: 0,
            free_value: 0,
        })
    }

    /// `Err(DeviceLost)` if either device is gone.
    fn check(&self) -> Result<(), GpuError> {
        self.gpu.check()?;
        // SAFETY: plain getter.
        unsafe { self.d3d11.GetDeviceRemovedReason() }.map_err(win32("D3D11 device removed"))
    }

    /// Sends `source` (of [`FORMAT`](Self::FORMAT) and the exporter's size,
    /// with `COPY_SRC`; drawing into it is already submitted). `read` queues
    /// the D3D11 work that reads the texture it is given, on the context this
    /// was made with; the texture is reused after that work.
    pub fn send<R>(&mut self, source: &wgpu::Texture, read: impl FnOnce(&ID3D11Texture2D) -> R) -> Result<R, GpuError> {
        self.check()?;
        self.current = (self.current + 1) % self.slots.len();
        let slot = &self.slots[self.current];
        let mut encoder = self
            .gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("br-gpu: export bgra"),
            });
        encoder.copy_texture_to_texture(
            source.as_image_copy(),
            slot.texture.as_image_copy(),
            slot.texture.size(),
        );
        // Another API may only use it in the common state.
        encoder.transition_resources(
            std::iter::empty(),
            std::iter::once(wgpu::TextureTransition {
                texture: &slot.texture,
                selector: None,
                state: wgpu::TextureUses::PRESENT,
            }),
        );
        let wait = (slot.free_after > 0).then(|| (self.free.d3d12.clone(), slot.free_after));
        let ready = self.ready_value + 1;
        self.gpu
            .submit_fenced(encoder.finish(), wait, (self.ready.d3d12.clone(), ready))?;
        self.ready_value = ready;
        // SAFETY: GPU-side wait on a live shared fence.
        unsafe { self.context.Wait(&self.ready.d3d11, ready) }.map_err(win32("ID3D11DeviceContext4::Wait"))?;

        let result = read(&slot.d3d11);

        self.free_value += 1;
        // SAFETY: GPU-side signal on a live shared fence.
        unsafe { self.context.Signal(&self.free.d3d11, self.free_value) }
            .map_err(win32("ID3D11DeviceContext4::Signal"))?;
        // SAFETY: plain call on the immediate context.
        unsafe { self.context.Flush() };
        self.slots[self.current].free_after = self.free_value;
        self.check()?;
        Ok(result)
    }
}

fn create_slot(
    gpu: &GpuContext,
    d3d12: &ID3D12Device,
    d3d11: &ID3D11Device5,
    width: u32,
    height: u32,
    kind: SlotKind,
) -> Result<Slot, GpuError> {
    let k = kind.description();
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: k.dxgi,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: k.bind.0.cast_unsigned(),
        CPUAccessFlags: 0,
        MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0 | D3D11_RESOURCE_MISC_SHARED.0).cast_unsigned(),
    };
    let mut texture: Option<ID3D11Texture2D> = None;
    // SAFETY: valid description, no initial data.
    unsafe { d3d11.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(win32("CreateTexture2D(shared)"))?;
    let texture = texture.ok_or(GpuError::Unsupported("CreateTexture2D returned no texture"))?;
    let resource: IDXGIResource1 = texture.cast().map_err(win32("IDXGIResource1"))?;
    // SAFETY: the texture was created shareable with an NT handle; closed below.
    let handle =
        unsafe { resource.CreateSharedHandle(None, (DXGI_SHARED_RESOURCE_READ | DXGI_SHARED_RESOURCE_WRITE).0, None) }
            .map_err(win32("IDXGIResource1::CreateSharedHandle"))?;
    let mut opened: Option<ID3D12Resource> = None;
    // SAFETY: `handle` is a live shared resource handle of the same adapter.
    let result = unsafe { d3d12.OpenSharedHandle(handle, &mut opened) };
    close(handle);
    result.map_err(win32("ID3D12Device::OpenSharedHandle"))?;
    let opened = opened.ok_or(GpuError::Unsupported("OpenSharedHandle returned no resource"))?;

    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    // SAFETY: `opened` is a single-mip, single-sample 2D texture of `size`.
    let hal = unsafe {
        wgpu::hal::dx12::Device::texture_from_raw(opened, k.format, wgpu::TextureDimension::D2, size, 1, 1, None)
    };
    // SAFETY: the description matches the resource, whose content is defined by
    // one device before the other reads it, in the order the fences give.
    let texture_wgpu = unsafe {
        gpu.device().create_texture_from_hal::<wgpu::hal::api::Dx12>(
            hal,
            &wgpu::TextureDescriptor {
                label: Some(k.label),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: k.format,
                usage: k.usage,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            k.state,
            true,
        )
    };
    Ok(Slot {
        d3d11: texture,
        texture: texture_wgpu,
        free_after: 0,
    })
}
