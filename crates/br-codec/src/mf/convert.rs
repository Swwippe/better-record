//! BGRA → NV12 conversion, and the CPU read-backs used by fallback paths.

use std::mem::ManuallyDrop;

use br_core::PhysicalSize;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR, D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA,
    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
    D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
    D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
    D3D11_VIDEO_USAGE_OPTIMAL_SPEED, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
    ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorOutputView,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709, DXGI_FORMAT,
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::win32;
use crate::{CodecError, nv12};

/// Converts BGRA frames into NV12 surfaces with the GPU video processor.
///
/// Colour is explicit on both sides: input full-range RGB (BT.709 primaries,
/// gamma 2.2), output BT.709 limited-range YCbCr with left-sited chroma, the
/// H.264 default. The encoder output type signals the same values.
pub struct VideoConverter {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    input_size: PhysicalSize,
    output_size: PhysicalSize,
    fps: u32,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    /// One cached output view per NV12 surface, keyed by its pointer.
    output_views: Vec<(usize, ID3D11VideoProcessorOutputView)>,
}

impl std::fmt::Debug for VideoConverter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoConverter")
            .field("input_size", &self.input_size)
            .field("output_size", &self.output_size)
            .finish_non_exhaustive()
    }
}

impl VideoConverter {
    /// `Unsupported` when the device has no video processor or it cannot
    /// convert BGRA to NV12 (basic display adapters).
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        input_size: PhysicalSize,
        output_size: PhysicalSize,
        fps: u32,
    ) -> Result<Self, CodecError> {
        let video_device: ID3D11VideoDevice = device
            .cast()
            .map_err(|_| CodecError::Unsupported("the device has no video processor"))?;
        let video_context: ID3D11VideoContext1 = context
            .cast()
            .map_err(|_| CodecError::Unsupported("ID3D11VideoContext1 requires Windows 10"))?;
        let (enumerator, processor) = create_processor(&video_device, input_size, output_size, fps)?;
        let converter = Self {
            video_device,
            video_context,
            input_size,
            output_size,
            fps,
            enumerator,
            processor,
            output_views: Vec::new(),
        };
        converter.configure();
        Ok(converter)
    }

    pub fn output_size(&self) -> PhysicalSize {
        self.output_size
    }

    fn configure(&self) {
        let vc = &self.video_context;
        let p = &self.processor;
        let black = D3D11_VIDEO_COLOR {
            Anonymous: D3D11_VIDEO_COLOR_0 {
                RGBA: D3D11_VIDEO_COLOR_RGBA {
                    R: 0.0,
                    G: 0.0,
                    B: 0.0,
                    A: 1.0,
                },
            },
        };
        // SAFETY: plain state setters on a valid processor; pointers outlive the calls.
        unsafe {
            vc.VideoProcessorSetStreamColorSpace1(p, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
        }
        // SAFETY: as above.
        unsafe { vc.VideoProcessorSetOutputColorSpace1(p, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709) };
        // SAFETY: as above.
        unsafe { vc.VideoProcessorSetStreamFrameFormat(p, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE) };
        // No denoise, edge enhancement or other driver "improvements" on screen content.
        // SAFETY: as above.
        unsafe { vc.VideoProcessorSetStreamAutoProcessingMode(p, 0, false) };
        // SAFETY: `black` lives across the call.
        unsafe { vc.VideoProcessorSetOutputBackgroundColor(p, false, &black) };
    }

    /// Converts the top-left `valid` region of `source` into `target` (an NV12
    /// surface of [`output_size`](Self::output_size)).
    ///
    /// When `valid` matches the output size up to an odd last row or column,
    /// that row or column is cropped (never scaled). A source of another size
    /// (the captured window was resized) is scaled to fit, centred, with black
    /// bars, so the encoded size never changes within a stream.
    pub fn convert(
        &mut self,
        source: &ID3D11Texture2D,
        valid: PhysicalSize,
        target: &ID3D11Texture2D,
    ) -> Result<(), CodecError> {
        let source_size = texture_size(source);
        if source_size != self.input_size {
            let (enumerator, processor) =
                create_processor(&self.video_device, source_size, self.output_size, self.fps)?;
            self.enumerator = enumerator;
            self.processor = processor;
            self.input_size = source_size;
            self.output_views.clear();
            self.configure();
        }
        let output_view = self.output_view(target)?;

        let input_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV {
                    MipSlice: 0,
                    ArraySlice: 0,
                },
            },
        };
        let mut input_view = None;
        // SAFETY: `source` is a BGRA texture of this device; the descriptor is valid.
        unsafe {
            self.video_device.CreateVideoProcessorInputView(
                source,
                &self.enumerator,
                &input_desc,
                Some(&mut input_view),
            )
        }
        .map_err(win32("CreateVideoProcessorInputView"))?;

        let valid = PhysicalSize::new(valid.width.min(source_size.width), valid.height.min(source_size.height));
        let placement = nv12::Placement::new(valid, self.output_size);
        let src = rect(0, 0, placement.source);
        let dst = rect(placement.x, placement.y, placement.size);
        let vc = &self.video_context;
        let p = &self.processor;
        // SAFETY: the rectangles live across the calls.
        unsafe { vc.VideoProcessorSetStreamSourceRect(p, 0, true, Some(&src)) };
        // SAFETY: as above.
        unsafe { vc.VideoProcessorSetStreamDestRect(p, 0, true, Some(&dst)) };
        let full = rect(0, 0, self.output_size);
        // SAFETY: as above.
        unsafe { vc.VideoProcessorSetOutputTargetRect(p, true, Some(&full)) };

        let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
            Enable: true.into(),
            pInputSurface: ManuallyDrop::new(input_view),
            ..Default::default()
        };
        // SAFETY: the stream references a live input view; one stream, one output view.
        let result = unsafe { vc.VideoProcessorBlt(p, &output_view, 0, std::slice::from_ref(&stream)) };
        // SAFETY: releases the reference moved into the stream above, exactly once.
        unsafe { ManuallyDrop::drop(&mut stream.pInputSurface) };
        result.map_err(win32("VideoProcessorBlt"))
    }

    fn output_view(&mut self, target: &ID3D11Texture2D) -> Result<ID3D11VideoProcessorOutputView, CodecError> {
        let key = target.as_raw() as usize;
        if let Some((_, v)) = self.output_views.iter().find(|(k, _)| *k == key) {
            return Ok(v.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
            },
        };
        let mut view = None;
        // SAFETY: `target` is an NV12 render target of this device.
        unsafe {
            self.video_device
                .CreateVideoProcessorOutputView(target, &self.enumerator, &desc, Some(&mut view))
        }
        .map_err(win32("CreateVideoProcessorOutputView"))?;
        let view = view.ok_or(CodecError::Unsupported("no video processor output view"))?;
        self.output_views.push((key, view.clone()));
        Ok(view)
    }
}

fn create_processor(
    device: &ID3D11VideoDevice,
    input: PhysicalSize,
    output: PhysicalSize,
    fps: u32,
) -> Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor), CodecError> {
    let rate = DXGI_RATIONAL {
        Numerator: fps.max(1),
        Denominator: 1,
    };
    let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
        InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
        InputFrameRate: rate,
        InputWidth: input.width,
        InputHeight: input.height,
        OutputFrameRate: rate,
        OutputWidth: output.width,
        OutputHeight: output.height,
        Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
    };
    // SAFETY: `content` is a valid descriptor.
    let enumerator = unsafe { device.CreateVideoProcessorEnumerator(&content) }
        .map_err(|_| CodecError::Unsupported("the video processor rejected this size"))?;
    let supports = |format: DXGI_FORMAT, flag: i32| {
        // SAFETY: plain query.
        unsafe { enumerator.CheckVideoProcessorFormat(format) }.is_ok_and(|f| f & flag.cast_unsigned() != 0)
    };
    if !supports(DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_INPUT.0)
        || !supports(DXGI_FORMAT_NV12, D3D11_VIDEO_PROCESSOR_FORMAT_SUPPORT_OUTPUT.0)
    {
        return Err(CodecError::Unsupported(
            "the video processor cannot convert BGRA to NV12",
        ));
    }
    // SAFETY: `enumerator` was created on this device.
    let processor = unsafe { device.CreateVideoProcessor(&enumerator, 0) }.map_err(win32("CreateVideoProcessor"))?;
    Ok((enumerator, processor))
}

fn rect(x: u32, y: u32, size: PhysicalSize) -> RECT {
    let i = |v: u32| i32::try_from(v).unwrap_or(i32::MAX);
    RECT {
        left: i(x),
        top: i(y),
        right: i(x.saturating_add(size.width)),
        bottom: i(y.saturating_add(size.height)),
    }
}

pub(crate) fn texture_size(texture: &ID3D11Texture2D) -> PhysicalSize {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` is a valid out-pointer.
    unsafe { texture.GetDesc(&mut desc) };
    PhysicalSize::new(desc.Width, desc.Height)
}

/// A CPU-readable copy of a texture region, created on demand and reused.
pub(crate) struct Readback {
    staging: Option<(ID3D11Texture2D, PhysicalSize, DXGI_FORMAT)>,
}

impl Readback {
    pub(crate) fn new() -> Self {
        Self { staging: None }
    }

    /// Copies the top-left `size` region of `texture` (of `format`) to the
    /// CPU and calls `f(bytes, row_pitch)` with the mapped data.
    pub(crate) fn read<R>(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        texture: &ID3D11Texture2D,
        format: DXGI_FORMAT,
        size: PhysicalSize,
        f: impl FnOnce(&[u8], usize) -> R,
    ) -> Result<R, CodecError> {
        let staging = self.staging(device, format, size)?;
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: size.width,
            bottom: size.height,
            back: 1,
        };
        // SAFETY: both textures belong to `device`; the box lies inside both.
        unsafe { context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, Some(&region)) };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a staging texture with CPU read access; unmapped below.
        unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .map_err(win32("ID3D11DeviceContext::Map"))?;
        let pitch = mapped.RowPitch as usize;
        let rows = if format == DXGI_FORMAT_NV12 {
            size.height as usize * 3 / 2
        } else {
            size.height as usize
        };
        // SAFETY: a mapped staging texture holds `rows` rows of `pitch` bytes (NV12: the
        // interleaved chroma plane follows the luma plane) until Unmap.
        let bytes = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch * rows) };
        let out = f(bytes, pitch);
        // SAFETY: matches the Map above.
        unsafe { context.Unmap(&staging, 0) };
        Ok(out)
    }

    fn staging(
        &mut self,
        device: &ID3D11Device,
        format: DXGI_FORMAT,
        size: PhysicalSize,
    ) -> Result<ID3D11Texture2D, CodecError> {
        if let Some((t, s, f)) = &self.staging
            && *s == size
            && *f == format
        {
            return Ok(t.clone());
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.width,
            Height: size.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..Default::default()
        };
        let mut texture = None;
        // SAFETY: `desc` is valid.
        unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .map_err(win32("CreateTexture2D(staging)"))?;
        let texture = texture.ok_or(CodecError::Unsupported("no staging texture"))?;
        self.staging = Some((texture.clone(), size, format));
        Ok(texture)
    }
}

/// Packs a mapped NV12 picture (rows of `pitch` bytes) into a tight buffer.
pub(crate) fn pack_nv12(mapped: &[u8], pitch: usize, size: PhysicalSize) -> Vec<u8> {
    let w = size.width as usize;
    let rows = size.height as usize * 3 / 2;
    let mut out = Vec::with_capacity(w * rows);
    for row in mapped.chunks(pitch).take(rows) {
        out.extend_from_slice(&row[..w]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_padded_rows() {
        let size = PhysicalSize::new(2, 2);
        let mapped = [1, 2, 0, 0, 3, 4, 0, 0, 5, 6, 0, 0];
        assert_eq!(pack_nv12(&mapped, 4, size), vec![1, 2, 3, 4, 5, 6]);
    }
}
