//! The D3D11 device that capture frames live on. Created once per recording
//! and shared with the encoder (Media Foundation needs a D3D11 device too),
//! so that frames never cross devices or adapters.

use std::fmt;
use std::sync::Arc;

use br_core::DisplayId;
use serde::Serialize;
use windows::Win32::Foundation::{HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIAdapter1, IDXGIDevice, IDXGIDevice3,
    IDXGIFactory1,
};
use windows::core::Interface;

use super::win32;
use crate::CaptureError;

/// Locally unique identifier of a GPU adapter, valid until reboot. The same
/// value identifies the adapter in DXGI, D3D12 and wgpu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct AdapterLuid {
    pub low: u32,
    pub high: i32,
}

impl From<LUID> for AdapterLuid {
    fn from(l: LUID) -> Self {
        Self {
            low: l.LowPart,
            high: l.HighPart,
        }
    }
}

impl From<AdapterLuid> for LUID {
    fn from(l: AdapterLuid) -> Self {
        Self {
            LowPart: l.low,
            HighPart: l.high,
        }
    }
}

impl fmt::Display for AdapterLuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08x}:{:08x}", self.high, self.low)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterInfo {
    pub name: String,
    pub luid: AdapterLuid,
    pub vendor_id: u32,
    pub dedicated_video_memory_mb: u64,
    /// The device supports `ID3D11VideoDevice` (video processor, hardware
    /// encoders). False on some basic or virtual drivers.
    pub video_support: bool,
}

/// Which adapter to create the device on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterSelection {
    /// The adapter that scans out this display. Capturing there avoids a
    /// cross-adapter copy of every frame on hybrid-GPU laptops.
    ForDisplay(DisplayId),
    Luid(AdapterLuid),
    /// The system default adapter.
    Default,
}

/// A hardware D3D11 device with multithread protection, shareable across
/// threads and with Media Foundation.
pub struct D3D11Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    adapter: AdapterInfo,
}

impl fmt::Debug for D3D11Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("D3D11Device")
            .field("adapter", &self.adapter)
            .finish_non_exhaustive()
    }
}

impl Drop for D3D11Device {
    fn drop(&mut self) {
        // SAFETY: plain call on the immediate context.
        unsafe { self.context.ClearState() };
        self.trim();
    }
}

impl D3D11Device {
    pub fn create(selection: &AdapterSelection) -> Result<Arc<Self>, CaptureError> {
        // SAFETY: no preconditions.
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(win32("CreateDXGIFactory1"))?;
        let adapter = match selection {
            AdapterSelection::ForDisplay(id) => adapter_for_display(&factory, id)?,
            AdapterSelection::Luid(luid) => find_adapter(&factory, |a| AdapterLuid::from(desc_luid(a)) == *luid)?
                .ok_or_else(|| CaptureError::TargetNotFound(format!("adapter {luid}")))?,
            AdapterSelection::Default => {
                // SAFETY: index 0 is the default adapter when any adapter exists.
                unsafe { factory.EnumAdapters1(0) }.map_err(win32("IDXGIFactory1::EnumAdapters1"))?
            }
        };

        // Video support is needed by the encoder; retry without it rather than
        // fail on drivers that lack it, and report it.
        let base = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        let (device, context, video_support) = match create_device(&adapter, base | D3D11_CREATE_DEVICE_VIDEO_SUPPORT) {
            Ok((d, c)) => (d, c, true),
            Err(_) => {
                let (d, c) = create_device(&adapter, base)?;
                (d, c, false)
            }
        };

        // Media Foundation and our capture callback use the immediate context
        // from different threads.
        let multithread: ID3D11Multithread = context.cast().map_err(win32("ID3D11Multithread"))?;
        // SAFETY: plain setter on a valid interface.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };

        // SAFETY: `adapter` is a valid adapter.
        let desc = unsafe { adapter.GetDesc1() }.map_err(win32("IDXGIAdapter1::GetDesc1"))?;
        let adapter = AdapterInfo {
            name: super::from_wide(&desc.Description),
            luid: desc.AdapterLuid.into(),
            vendor_id: desc.VendorId,
            dedicated_video_memory_mb: (desc.DedicatedVideoMemory / (1024 * 1024)) as u64,
            video_support,
        };
        Ok(Arc::new(Self {
            device,
            context,
            adapter,
        }))
    }

    /// Its work goes before that of other devices on the same card: what is
    /// recorded cannot wait, a preview or an export can.
    pub fn go_first(&self) {
        let set = self
            .device
            .cast::<IDXGIDevice>()
            // SAFETY: plain setter on a valid interface, within its range.
            .and_then(|d| unsafe { d.SetGPUThreadPriority(7) });
        if let Err(e) = set {
            tracing::info!("the graphics card gives the recording no priority: {e}");
        }
    }

    pub fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Thread-safe thanks to multithread protection, but every use still
    /// serializes on it: keep work submitted through it short.
    pub fn immediate_context(&self) -> &ID3D11DeviceContext {
        &self.context
    }

    pub fn adapter(&self) -> &AdapterInfo {
        &self.adapter
    }

    /// Gives back the memory the driver keeps for later. It does not do so by
    /// itself, not even when the device goes away: 100 MB and more after a
    /// recording. What is in use stays; what is needed again is made again,
    /// so this is for quiet moments.
    pub fn trim(&self) {
        // SAFETY: plain call on the immediate context. Released objects are
        // only destroyed once their work is submitted.
        unsafe { self.context.Flush() };
        match self.device.cast::<IDXGIDevice3>() {
            // SAFETY: plain call; the device stays usable.
            Ok(device) => unsafe { device.Trim() },
            Err(e) => tracing::debug!("no IDXGIDevice3: {e}"),
        }
    }
}

fn create_device(
    adapter: &IDXGIAdapter1,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext), CaptureError> {
    const LEVELS: [D3D_FEATURE_LEVEL; 4] = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut device = None;
    let mut context = None;
    // SAFETY: an explicit adapter requires D3D_DRIVER_TYPE_UNKNOWN and no software module;
    // the out-pointers are valid Options.
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            flags,
            Some(&LEVELS),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(win32("D3D11CreateDevice"))?;
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(CaptureError::Unsupported("D3D11CreateDevice returned no device")),
    }
}

/// The graphics cards of this computer, the default one first. Windows' own
/// software adapter is left out.
pub fn graphics_cards() -> Result<Vec<AdapterLuid>, CaptureError> {
    // SAFETY: no preconditions.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(win32("CreateDXGIFactory1"))?;
    let mut cards = Vec::new();
    find_adapter(&factory, |adapter| {
        // SAFETY: `adapter` is a valid adapter.
        if let Ok(desc) = unsafe { adapter.GetDesc1() }
            && desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0.cast_unsigned() == 0
        {
            cards.push(desc.AdapterLuid.into());
        }
        false
    })?;
    Ok(cards)
}

fn desc_luid(adapter: &IDXGIAdapter1) -> LUID {
    // SAFETY: `adapter` is a valid adapter.
    unsafe { adapter.GetDesc1() }.map(|d| d.AdapterLuid).unwrap_or_default()
}

fn find_adapter(
    factory: &IDXGIFactory1,
    mut pred: impl FnMut(&IDXGIAdapter1) -> bool,
) -> Result<Option<IDXGIAdapter1>, CaptureError> {
    for i in 0.. {
        // SAFETY: enumeration stops at DXGI_ERROR_NOT_FOUND.
        match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) if pred(&a) => return Ok(Some(a)),
            Ok(_) => {}
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => return Ok(None),
            Err(e) => {
                return Err(CaptureError::Win32 {
                    operation: "IDXGIFactory1::EnumAdapters1",
                    source: e,
                });
            }
        }
    }
    Ok(None)
}

/// The adapter owning the DXGI output of `id`, matched by GDI device name.
fn adapter_for_display(factory: &IDXGIFactory1, id: &DisplayId) -> Result<IDXGIAdapter1, CaptureError> {
    let found = find_adapter(factory, |adapter| {
        (0..)
            .map_while(|i| {
                // SAFETY: enumeration stops at the first error (DXGI_ERROR_NOT_FOUND).
                unsafe { adapter.EnumOutputs(i) }.ok()
            })
            .any(|output| {
                // SAFETY: `output` is a valid output.
                unsafe { output.GetDesc() }.is_ok_and(|d| super::from_wide(&d.DeviceName) == id.as_str())
            })
    })?;
    found.ok_or_else(|| CaptureError::TargetNotFound(format!("no adapter drives display {id}")))
}
