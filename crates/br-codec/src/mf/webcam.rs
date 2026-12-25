//! Webcams, read through a Media Foundation source reader. Virtual cameras are
//! in [`super::dshow`].
//!
//! Frames arrive in system memory at 30 fps or so, are converted to BGRA by
//! the reader, and uploaded to a texture for the encoder.

use std::sync::Arc;

use br_capture::wgc::D3D11Device;
use br_core::{MonoTime, MonotonicClock, PhysicalSize};
use br_platform::SystemClock;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFActivate, IMFAttributes, IMFMediaBuffer, IMFMediaSource, IMFMediaType, IMFSample, IMFSourceReader,
    MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
    MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFMediaType_Video, MFSampleExtension_DeviceTimestamp,
    MFVideoFormat_RGB32,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::{GUID, Interface, PWSTR};

use super::{pack, startup, win32};
use crate::CodecError;
pub use crate::webcam::{PictureSource, WebcamInfo};

/// The largest picture asked for: a webcam is rarely shown larger.
const LARGEST: PhysicalSize = PhysicalSize::new(1920, 1080);
/// Slower formats are used only when there is nothing else.
const SMOOTH: u32 = 24;
/// A device time further than this from now is not on our clock.
const PLAUSIBLE_NS: u64 = 1_000_000_000;

/// The webcams plugged in and the virtual cameras. Does not turn them on.
pub fn webcams() -> Result<Vec<WebcamInfo>, CodecError> {
    let mut all = plugged_in()?;
    match super::dshow::cameras() {
        // One that has both kinds is listed once.
        Ok(others) => {
            for c in others {
                if !all.iter().any(|w| w.name == c.name) {
                    all.push(c);
                }
            }
        }
        Err(e) => tracing::warn!("listing the virtual cameras: {e}"),
    }
    Ok(all)
}

/// Turns on the webcam or virtual camera `id` (from [`webcams`]).
pub fn open_webcam(id: &str, device: Arc<D3D11Device>) -> Result<Box<dyn PictureSource>, CodecError> {
    if let Some(camera) = super::dshow::VirtualCamera::open(id, &device)? {
        return Ok(Box::new(camera));
    }
    Ok(Box::new(Webcam::open(id, device)?))
}

fn plugged_in() -> Result<Vec<WebcamInfo>, CodecError> {
    Ok(devices()?
        .iter()
        .filter_map(|d| {
            Some(WebcamInfo {
                id: text(d, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK)?,
                name: text(d, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)?,
            })
        })
        .collect())
}

fn devices() -> Result<Vec<IMFActivate>, CodecError> {
    startup()?;
    // SAFETY: may be called on any thread; a thread already initialized
    // otherwise keeps its mode, which is fine for these free-threaded objects.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let attributes = attributes(1)?;
    // SAFETY: plain setter on a valid interface.
    unsafe {
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .map_err(win32("IMFAttributes::SetGUID"))?;
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: both out pointers are valid for the call.
    unsafe { MFEnumDeviceSources(&attributes, &raw mut list, &raw mut count) }.map_err(win32("MFEnumDeviceSources"))?;
    if list.is_null() {
        return Ok(Vec::new());
    }
    let found = (0..count as usize)
        .filter_map(|i| {
            // SAFETY: the call returned `count` elements.
            let element = unsafe { list.add(i) };
            // SAFETY: as above, and each is taken once.
            unsafe { element.read() }
        })
        .collect();
    // SAFETY: allocated by the call with CoTaskMemAlloc; its elements were moved out.
    unsafe { CoTaskMemFree(Some(list.cast())) };
    Ok(found)
}

fn attributes(count: u32) -> Result<IMFAttributes, CodecError> {
    let mut attributes = None;
    // SAFETY: the out pointer is valid for the call.
    unsafe { MFCreateAttributes(&raw mut attributes, count) }.map_err(win32("MFCreateAttributes"))?;
    attributes.ok_or(CodecError::Unsupported("no attribute store"))
}

fn text(device: &IMFActivate, key: &GUID) -> Option<String> {
    let mut value = PWSTR::null();
    let mut length = 0;
    // SAFETY: both out pointers are valid for the call.
    unsafe { device.GetAllocatedString(key, &raw mut value, &raw mut length) }.ok()?;
    // SAFETY: on success, a NUL-terminated string.
    let text = unsafe { value.to_string() }.ok();
    // SAFETY: allocated by the call with CoTaskMemAlloc, not used after.
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    text
}

/// An open webcam. Must stay on the thread that opened it.
pub struct Webcam {
    source: IMFMediaSource,
    reader: IMFSourceReader,
    device: Arc<D3D11Device>,
    texture: ID3D11Texture2D,
    size: PhysicalSize,
    fps: u32,
    /// Bytes from a row to the next, for buffers that do not say it.
    stride: i32,
}

impl std::fmt::Debug for Webcam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webcam")
            .field("size", &self.size)
            .field("fps", &self.fps)
            .finish_non_exhaustive()
    }
}

impl Drop for Webcam {
    fn drop(&mut self) {
        // SAFETY: a valid source, not used after. This turns the webcam off.
        if let Err(e) = unsafe { self.source.Shutdown() } {
            tracing::warn!("closing the webcam: {e}");
        }
    }
}

const STREAM: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0.cast_unsigned();

impl Webcam {
    /// Turns on the webcam `id` (from [`webcams`]).
    pub fn open(id: &str, device: Arc<D3D11Device>) -> Result<Self, CodecError> {
        let activate = devices()?
            .into_iter()
            .find(|d| text(d, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK).as_deref() == Some(id))
            .ok_or(CodecError::Unsupported("the webcam is not plugged in"))?;
        // SAFETY: a valid activation object, asked for the interface it makes.
        let source: IMFMediaSource = unsafe { activate.ActivateObject() }.map_err(win32(
            "turning on the webcam (is it used by another app, or are apps not allowed to use it?)",
        ))?;
        Self::read(&source, device).inspect_err(|_| {
            // SAFETY: a valid source, not used after.
            let _ = unsafe { source.Shutdown() };
        })
    }

    fn read(source: &IMFMediaSource, device: Arc<D3D11Device>) -> Result<Self, CodecError> {
        let options = attributes(1)?;
        // SAFETY: plain setter on a valid interface.
        unsafe { options.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1) }
            .map_err(win32("IMFAttributes::SetUINT32"))?;
        // SAFETY: both interfaces are valid.
        let reader = unsafe { MFCreateSourceReaderFromMediaSource(source, &options) }
            .map_err(win32("MFCreateSourceReaderFromMediaSource"))?;

        let mut formats = Vec::new();
        // SAFETY: a valid reader; the first index past the end gives an error.
        while let Ok(t) = unsafe { reader.GetNativeMediaType(STREAM, u32::try_from(formats.len()).unwrap_or(u32::MAX)) }
        {
            formats.push(t);
        }
        let sizes: Vec<_> = formats.iter().map(format_of).collect();
        let best = best_format(&sizes).ok_or(CodecError::Unsupported("the webcam has no video format"))?;
        // SAFETY: one of the reader's own types.
        unsafe { reader.SetCurrentMediaType(STREAM, None, &formats[best]) }
            .map_err(win32("choosing the webcam's format"))?;
        let (size, fps) = sizes[best];
        // SAFETY: no preconditions.
        let output = unsafe { MFCreateMediaType() }.map_err(win32("MFCreateMediaType"))?;
        let set = |r: windows::core::Result<()>| r.map_err(win32("describing the webcam's pictures"));
        // SAFETY: plain setter on a valid interface.
        set(unsafe { output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video) })?;
        // SAFETY: as above.
        set(unsafe { output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32) })?;
        // SAFETY: as above.
        set(unsafe { output.SetUINT64(&MF_MT_FRAME_SIZE, pack(size.width, size.height)) })?;
        // SAFETY: a valid reader and type.
        unsafe { reader.SetCurrentMediaType(STREAM, None, &output) }
            .map_err(win32("converting the webcam's pictures"))?;
        // SAFETY: a valid reader.
        let actual = unsafe { reader.GetCurrentMediaType(STREAM) }.map_err(win32("reading the webcam's format"))?;
        let (size, _) = format_of(&actual);
        let row = i32::try_from(size.width * 4).map_err(|_| CodecError::Unsupported("webcam picture too wide"))?;
        // SAFETY: a valid type. A stride, stored as unsigned, is signed.
        let stride = unsafe { actual.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.map_or(row, u32::cast_signed);
        let texture = bgra_texture(&device, size)?;
        tracing::info!("webcam: {}x{} at {fps} fps", size.width, size.height);
        Ok(Self {
            source: source.clone(),
            reader,
            device,
            texture,
            size,
            fps,
            stride,
        })
    }

    fn upload(&self, sample: &IMFSample) -> Result<(), CodecError> {
        // SAFETY: a valid sample.
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(win32("reading a webcam picture"))?;
        if let Ok(planar) = buffer.cast::<IMF2DBuffer>() {
            let (mut top, mut pitch) = (std::ptr::null_mut(), 0);
            // SAFETY: both out pointers are valid for the call.
            unsafe { planar.Lock2D(&raw mut top, &raw mut pitch) }.map_err(win32("IMF2DBuffer::Lock2D"))?;
            // SAFETY: locked until `Unlock2D`: `height` rows from `top`, `pitch` apart.
            let result = unsafe { self.copy(top, pitch) };
            // SAFETY: locked above.
            let _ = unsafe { planar.Unlock2D() };
            return result;
        }
        self.upload_flat(&buffer)
    }

    fn upload_flat(&self, buffer: &IMFMediaBuffer) -> Result<(), CodecError> {
        let (mut data, mut length) = (std::ptr::null_mut(), 0);
        // SAFETY: the out pointers are valid for the call.
        unsafe { buffer.Lock(&raw mut data, None, Some(&raw mut length)) }.map_err(win32("IMFMediaBuffer::Lock"))?;
        let pitch = self.stride.unsigned_abs() as usize;
        let rows = self.size.height as usize;
        let result = if length as usize >= pitch * rows && pitch >= self.size.width as usize * 4 {
            // A picture stored from the bottom up starts at its last row.
            let first = if self.stride < 0 { pitch * (rows - 1) } else { 0 };
            // SAFETY: inside the buffer, whose length was just checked.
            let top = unsafe { data.add(first) };
            // SAFETY: every row is inside the locked buffer.
            unsafe { self.copy(top, self.stride) }
        } else {
            Err(CodecError::Unsupported("a webcam picture is incomplete"))
        };
        // SAFETY: locked above.
        let _ = unsafe { buffer.Unlock() };
        result
    }

    /// # Safety
    /// `size.height` rows of `size.width * 4` bytes must be readable, the
    /// first at `top`, each `pitch` bytes after the previous one.
    unsafe fn copy(&self, top: *const u8, pitch: i32) -> Result<(), CodecError> {
        let row = self.size.width as usize * 4;
        let mut pixels = Vec::with_capacity(row * self.size.height as usize);
        for y in 0..self.size.height as usize {
            let at = isize::try_from(y).unwrap_or(0) * pitch as isize;
            // SAFETY: a row of the picture (see above).
            let start = unsafe { top.offset(at) };
            // SAFETY: as above, and nothing writes to it while it is locked.
            pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row) });
        }
        upload(&self.device, &self.texture, self.size, &pixels);
        Ok(())
    }
}

/// Copies a tightly packed BGRA picture into `texture`, which has its `size`.
pub(super) fn upload(device: &D3D11Device, texture: &ID3D11Texture2D, size: PhysicalSize, pixels: &[u8]) {
    assert!(pixels.len() >= size.width as usize * size.height as usize * 4);
    // SAFETY: `pixels` holds the whole picture (checked above).
    unsafe {
        device
            .immediate_context()
            .UpdateSubresource(texture, 0, None, pixels.as_ptr().cast(), size.width * 4, 0);
    }
}

impl PictureSource for Webcam {
    fn size(&self) -> PhysicalSize {
        self.size
    }

    fn fps(&self) -> u32 {
        self.fps
    }

    fn next_picture(&mut self) -> Result<Option<(&ID3D11Texture2D, MonoTime)>, CodecError> {
        let (mut flags, mut sample) = (0u32, None);
        // SAFETY: the out pointers are valid for the call, which waits for a picture.
        unsafe {
            self.reader
                .ReadSample(STREAM, 0, None, Some(&raw mut flags), None, Some(&raw mut sample))
        }
        .map_err(win32("reading the webcam"))?;
        let ended = (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0).cast_unsigned();
        if flags & ended != 0 {
            return Err(CodecError::Unsupported("the webcam was unplugged"));
        }
        let Some(sample) = sample else {
            return Ok(None);
        };
        let now = SystemClock.now();
        // SAFETY: a valid sample.
        let taken = unsafe { sample.GetUINT64(&MFSampleExtension_DeviceTimestamp) }.ok();
        let time = picture_time(taken, now);
        self.upload(&sample)?;
        Ok(Some((&self.texture, time)))
    }
}

/// When a picture was taken: what the device says (100 ns units of the
/// performance counter) if it makes sense, else now.
fn picture_time(taken: Option<u64>, now: MonoTime) -> MonoTime {
    taken
        .and_then(|t| t.checked_mul(100))
        .filter(|t| *t <= now.as_nanos() && now.as_nanos() - t < PLAUSIBLE_NS)
        .map_or(now, MonoTime::from_nanos)
}

fn format_of(t: &IMFMediaType) -> (PhysicalSize, u32) {
    // SAFETY: a valid type; a missing attribute is an error.
    let size = unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(0);
    // SAFETY: as above.
    let rate = unsafe { t.GetUINT64(&MF_MT_FRAME_RATE) }.unwrap_or(0);
    let halves = |v: u64| ((v >> 32) as u32, (v & 0xFFFF_FFFF) as u32);
    let (width, height) = halves(size);
    let (num, den) = halves(rate);
    // 29.97 is 30.
    let fps = (num + den / 2).checked_div(den).unwrap_or(0);
    (PhysicalSize::new(width, height), fps)
}

/// The largest picture up to [`LARGEST`] that is smooth, near 30 fps.
pub(super) fn best_format(formats: &[(PhysicalSize, u32)]) -> Option<usize> {
    let score = |(size, fps): (PhysicalSize, u32)| {
        let fits = size.width <= LARGEST.width && size.height <= LARGEST.height;
        // Among those too large, the smallest.
        let area = i64::try_from(size.area()).unwrap_or(i64::MAX);
        let near = -i64::from(fps.abs_diff(30));
        (fps >= SMOOTH, fits, if fits { area } else { -area }, near)
    };
    formats
        .iter()
        .enumerate()
        .filter(|(_, (size, _))| size.width >= 2 && size.height >= 2)
        // The first of equal ones, which the webcam prefers.
        .rev()
        .max_by_key(|(_, f)| score(**f))
        .map(|(i, _)| i)
}

pub(super) fn bgra_texture(device: &D3D11Device, size: PhysicalSize) -> Result<ID3D11Texture2D, CodecError> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: size.width,
        Height: size.height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0).cast_unsigned(),
        ..Default::default()
    };
    let mut texture = None;
    // SAFETY: a valid description and out pointer.
    unsafe {
        device
            .device()
            .CreateTexture2D(&raw const desc, None, Some(&raw mut texture))
    }
    .map_err(win32("CreateTexture2D (webcam)"))?;
    texture.ok_or(CodecError::Unsupported("no texture for the webcam"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_format_is_large_and_smooth() {
        let f = |w, h, fps| (PhysicalSize::new(w, h), fps);
        let formats = [
            f(640, 480, 30),
            f(1920, 1080, 5),
            f(1280, 720, 30),
            f(1280, 720, 60),
            f(3840, 2160, 30),
        ];
        assert_eq!(best_format(&formats), Some(2));
        assert_eq!(best_format(&[f(1920, 1080, 5), f(640, 480, 15)]), Some(0));
        assert_eq!(best_format(&[f(3840, 2160, 30), f(2560, 1440, 30)]), Some(1));
        assert_eq!(best_format(&[f(0, 0, 30)]), None);
    }

    #[test]
    fn webcams_are_listed_without_an_error() {
        for w in webcams().unwrap() {
            assert!(!w.id.is_empty() && !w.name.is_empty());
        }
    }

    #[test]
    fn device_times_are_used_only_when_plausible() {
        let now = MonoTime::from_nanos(50_000_000_000);
        assert_eq!(picture_time(Some(499_000_000), now).as_nanos(), 49_900_000_000);
        for odd in [None, Some(0), Some(501_000_000), Some(u64::MAX)] {
            assert_eq!(picture_time(odd, now), now);
        }
    }
}
