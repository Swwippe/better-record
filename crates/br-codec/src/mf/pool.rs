//! A fixed set of NV12 surfaces shared by the converter (writes) and the
//! encoder (reads). A surface is busy from conversion until Media Foundation
//! releases the sample built on it, so an asynchronous encoder can never read
//! a surface that is being overwritten.

use std::sync::atomic::{AtomicBool, Ordering};

use br_core::PhysicalSize;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET, D3D11_BIND_VIDEO_ENCODER, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    ID3D11Device, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC};

use super::win32;
use crate::CodecError;

pub(crate) struct Nv12Pool {
    surfaces: Vec<ID3D11Texture2D>,
    busy: Vec<AtomicBool>,
    size: PhysicalSize,
}

impl Nv12Pool {
    pub(crate) fn new(device: &ID3D11Device, size: PhysicalSize, count: usize) -> Result<Self, CodecError> {
        let create = |bind: D3D11_BIND_FLAG| -> Result<ID3D11Texture2D, CodecError> {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.width,
                Height: size.height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_NV12,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: bind.0.cast_unsigned(),
                ..Default::default()
            };
            let mut texture = None;
            // SAFETY: `desc` is valid and no initial data is given.
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(win32("CreateTexture2D(NV12)"))?;
            texture.ok_or(CodecError::Unsupported("CreateTexture2D returned no NV12 texture"))
        };
        // The encoder bind flag lets drivers skip an internal copy; not every
        // device accepts it, so fall back to render target only.
        let bind = if create(D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER).is_ok() {
            D3D11_BIND_RENDER_TARGET | D3D11_BIND_VIDEO_ENCODER
        } else {
            D3D11_BIND_RENDER_TARGET
        };
        let surfaces = (0..count).map(|_| create(bind)).collect::<Result<Vec<_>, _>>()?;
        let busy = (0..count).map(|_| AtomicBool::new(false)).collect();
        Ok(Self { surfaces, busy, size })
    }

    pub(crate) fn len(&self) -> usize {
        self.surfaces.len()
    }

    pub(crate) fn size(&self) -> PhysicalSize {
        self.size
    }

    pub(crate) fn surface(&self, slot: usize) -> &ID3D11Texture2D {
        &self.surfaces[slot]
    }

    /// A free surface, now marked busy, or `None` if all are in use.
    pub(crate) fn acquire(&self) -> Option<usize> {
        self.busy.iter().position(|b| {
            b.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        })
    }

    pub(crate) fn release(&self, slot: usize) {
        if let Some(b) = self.busy.get(slot) {
            b.store(false, Ordering::Release);
        }
    }

    pub(crate) fn in_use(&self) -> usize {
        self.busy.iter().filter(|b| b.load(Ordering::Acquire)).count()
    }
}
