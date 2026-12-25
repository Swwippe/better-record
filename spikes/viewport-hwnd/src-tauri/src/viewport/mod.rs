//! Native wgpu viewport hosted as a child HWND of the Tauri window.
//!
//! Layout contract: the web UI describes the viewport as *insets* (CSS px) from
//! the edges of the window client area. Insets do not change when the window is
//! resized or moved across monitors, so the native side can reposition the child
//! synchronously inside `WM_SIZE` / `WM_DPICHANGED` without an IPC round trip.
//! The web UI only sends new insets when its own layout changes (panel toggles).

mod host;
mod renderer;
mod stats;

use serde::{Deserialize, Serialize};

pub use host::Viewport;

/// Distance in CSS pixels between each viewport edge and the matching edge of
/// the window client area.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Insets {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Insets {
    const MAX: f64 = 16_384.0;

    pub fn validate(self) -> Result<Self, ViewportError> {
        let all = [self.left, self.top, self.right, self.bottom];
        if all.iter().all(|v| v.is_finite() && (0.0..=Self::MAX).contains(v)) {
            Ok(self)
        } else {
            Err(ViewportError::InvalidInsets(self))
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ViewportError {
    #[error("invalid viewport insets: {0:?}")]
    InvalidInsets(Insets),
    #[error("viewport is not attached to this window")]
    NotAttached,
    #[error("win32 call failed: {0}")]
    Win32(#[from] windows::core::Error),
    #[error("could not create a wgpu surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    #[error("no compatible GPU adapter: {0}")]
    RequestAdapter(#[from] wgpu::RequestAdapterError),
    #[error("could not create the GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    #[error("the surface does not support this adapter")]
    SurfaceUnsupported,
    #[error("could not spawn the render thread: {0}")]
    SpawnThread(#[source] std::io::Error),
    #[error("main thread dispatch failed: {0}")]
    Dispatch(#[from] tauri::Error),
}

/// Stable error shape for the frontend.
impl Serialize for ViewportError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let code = match self {
            Self::InvalidInsets(_) => "invalid_insets",
            Self::NotAttached => "not_attached",
            Self::Win32(_) => "win32",
            Self::CreateSurface(_) | Self::SurfaceUnsupported => "surface",
            Self::RequestAdapter(_) | Self::RequestDevice(_) => "gpu",
            Self::SpawnThread(_) => "thread",
            Self::Dispatch(_) => "dispatch",
        };
        let mut s = serializer.serialize_struct("ViewportError", 2)?;
        s.serialize_field("code", code)?;
        s.serialize_field("message", &self.to_string())?;
        s.end()
    }
}
