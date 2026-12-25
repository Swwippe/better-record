//! The process-wide wgpu device (exactly one D3D12 device on Windows), adapter
//! selection, zero-copy interop with native textures, and device-loss recovery.
//!
//! - [`GpuContext`]: the shared device. [`GpuContext::acquire`] hands out the
//!   live one, so preview, decode and export never create a second device (a
//!   second D3D12 device costs about 260 MB on NVIDIA, ADR 0002).
//! - [`yuv`]: NV12 to RGBA conversion on the GPU, from the stream's colour
//!   description (BT.709 limited range for our recordings).
//! - [`memory`]: pictures from memory into the GPU, and back, for the systems
//!   that decode and encode there.
//! - `d3d11` (Windows): NV12 frames from a D3D11 device (the video decoder)
//!   into wgpu, synchronized by shared fences, with no CPU copy or wait.

mod context;
#[cfg(windows)]
pub mod d3d11;
pub mod memory;
pub mod yuv;

use std::fmt;

use br_core::ErrorCode;
use serde::Serialize;

pub use context::{AdapterRequest, GpuContext, GpuInfo};
/// The wgpu version every crate of the workspace builds against.
pub use wgpu;

/// What bringing decoded frames into the GPU took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportStats {
    pub frames: u64,
    /// GPU-side waits queued on D3D11 before reusing a slot still being read.
    pub d3d11_waits: u64,
    /// Always 0: importing never waits on the CPU. Reported so that a
    /// profile and the counters can be checked against each other.
    pub cpu_waits: u64,
    pub slots: usize,
}

/// Locally unique identifier of a GPU adapter, valid until reboot: the same
/// value in DXGI, D3D11, D3D12 and wgpu. Packed as `high << 32 | low`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct Luid(pub u64);

impl Luid {
    pub fn from_parts(high: i32, low: u32) -> Self {
        Self((u64::from(high.cast_unsigned()) << 32) | u64::from(low))
    }
}

impl fmt::Display for Luid {
    /// Same form as `br_capture::wgc::AdapterLuid`: `high:low` in hex.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08x}:{:08x}", self.0 >> 32, self.0 & 0xFFFF_FFFF)
    }
}

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum GpuError {
    #[error("no GPU adapter matches the request: {0}")]
    NoAdapter(String),
    #[error("could not create the GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    /// One device per process: another adapter's device is still alive.
    #[error("the GPU device on adapter {in_use} is in use; adapter {requested} was requested")]
    AdapterInUse { in_use: Luid, requested: Luid },
    /// Shared textures cannot cross adapters.
    #[error("the D3D11 device is on adapter {d3d11}, the GPU device on {gpu:?}")]
    AdapterMismatch { d3d11: Luid, gpu: Option<Luid> },
    #[error("the GPU device was lost: {0}")]
    DeviceLost(String),
    #[error("not supported by this GPU: {0}")]
    Unsupported(&'static str),
    #[cfg(windows)]
    #[error("{operation} failed: {source}")]
    Win32 {
        operation: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

impl GpuError {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::NoAdapter(_) | Self::Unsupported(_) => ErrorCode::Unsupported,
            Self::RequestDevice(_) => ErrorCode::Os,
            Self::AdapterInUse { .. } | Self::AdapterMismatch { .. } => ErrorCode::Internal,
            Self::DeviceLost(_) => ErrorCode::DeviceLost,
            #[cfg(windows)]
            Self::Win32 { source, .. } => {
                if d3d11::is_device_removed(source.code()) {
                    ErrorCode::DeviceLost
                } else {
                    ErrorCode::Os
                }
            }
        }
    }

    /// The device must be rebuilt (see [`GpuContext::acquire`]).
    pub fn is_device_lost(&self) -> bool {
        self.code() == ErrorCode::DeviceLost
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luid_packs_like_dxgi() {
        let l = Luid::from_parts(0, 0x0001_84f0);
        assert_eq!(l.to_string(), "00000000:000184f0");
        assert_eq!(Luid::from_parts(-1, 2).0, 0xFFFF_FFFF_0000_0002);
    }
}
