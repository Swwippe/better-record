//! Virtual cameras (OBS, NVIDIA Broadcast…). They are made for DirectShow,
//! the older interface, and Media Foundation does not see them.
//!
//! A graph of three filters: the camera, a "sample grabber" that hands over
//! each picture, and one that discards it.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use br_capture::wgc::D3D11Device;
use br_core::{MonoTime, MonotonicClock, PhysicalSize};
use br_platform::SystemClock;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Media::DirectShow::{
    IAMStreamConfig, IBaseFilter, ICaptureGraphBuilder2, ICreateDevEnum, IGraphBuilder, IMediaControl, IMediaFilter,
    VIDEO_STREAM_CONFIG_CAPS,
};
use windows::Win32::Media::IReferenceClock;
use windows::Win32::Media::MediaFoundation::{
    AM_MEDIA_TYPE, CLSID_CaptureGraphBuilder2, CLSID_FilterGraph, CLSID_SystemDeviceEnum,
    CLSID_VideoInputDeviceCategory, FORMAT_VideoInfo, MEDIASUBTYPE_NV12, MEDIASUBTYPE_RGB32, MEDIASUBTYPE_YUY2,
    MEDIATYPE_Video, PIN_CATEGORY_CAPTURE, VIDEOINFOHEADER,
};
use windows::Win32::System::Com::StructuredStorage::IPropertyBag;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IBindCtx, IMoniker,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BOOL, BSTR, GUID, HRESULT, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, w};

use super::webcam::{PictureSource, WebcamInfo, best_format, bgra_texture, upload};
use super::win32;
use crate::CodecError;

const SAMPLE_GRABBER: GUID = GUID::from_u128(0xC1F400A0_3F08_11D3_9F0B_006008039E37);
const NULL_RENDERER: GUID = GUID::from_u128(0xC1F400A4_3F08_11D3_9F0B_006008039E37);
/// How long to wait for a picture before looking whether to stop.
const PATIENCE: Duration = Duration::from_millis(200);

// Not in the Windows metadata, but still in every Windows (qedit.dll).
#[windows_core::interface("6B652FFF-11FE-4FCE-92AD-0266B5D7C78F")]
unsafe trait ISampleGrabber: IUnknown {
    fn SetOneShot(&self, once: BOOL) -> HRESULT;
    fn SetMediaType(&self, media: *const AM_MEDIA_TYPE) -> HRESULT;
    fn GetConnectedMediaType(&self, media: *mut AM_MEDIA_TYPE) -> HRESULT;
    fn SetBufferSamples(&self, keep: BOOL) -> HRESULT;
    fn GetCurrentBuffer(&self, size: *mut i32, buffer: *mut i32) -> HRESULT;
    fn GetCurrentSample(&self, sample: *mut *mut core::ffi::c_void) -> HRESULT;
    fn SetCallback(&self, callback: *mut core::ffi::c_void, method: i32) -> HRESULT;
}

#[windows_core::interface("0579154A-2B53-4994-B0D0-E773148EFF85")]
unsafe trait ISampleGrabberCB: IUnknown {
    fn SampleCB(&self, time: f64, sample: *mut core::ffi::c_void) -> HRESULT;
    fn BufferCB(&self, time: f64, data: *mut u8, length: i32) -> HRESULT;
}

/// The last picture that came and was not taken yet.
#[derive(Default)]
struct Latest {
    picture: Mutex<Option<(Vec<u8>, MonoTime)>>,
    came: Condvar,
}

#[windows_core::implement(ISampleGrabberCB)]
struct Sink {
    latest: Arc<Latest>,
}

impl ISampleGrabberCB_Impl for Sink_Impl {
    unsafe fn SampleCB(&self, _: f64, _: *mut core::ffi::c_void) -> HRESULT {
        HRESULT(0)
    }

    unsafe fn BufferCB(&self, _: f64, data: *mut u8, length: i32) -> HRESULT {
        let now = SystemClock.now();
        if let (false, Ok(length)) = (data.is_null(), usize::try_from(length)) {
            // SAFETY: the grabber gives a buffer of `length` bytes, valid
            // during the call.
            let bytes = unsafe { std::slice::from_raw_parts(data, length) }.to_vec();
            *self.latest.picture.lock().unwrap_or_else(PoisonError::into_inner) = Some((bytes, now));
            self.latest.came.notify_one();
        }
        HRESULT(0)
    }
}

/// The cameras that only DirectShow has. Does not start them.
pub(super) fn cameras() -> Result<Vec<WebcamInfo>, CodecError> {
    Ok(monikers()?.into_iter().map(|(info, _)| info).collect())
}

fn monikers() -> Result<Vec<(WebcamInfo, IMoniker)>, CodecError> {
    // SAFETY: may be called on any thread; one already initialized otherwise
    // keeps its mode.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let system: ICreateDevEnum = create(&CLSID_SystemDeviceEnum, "listing the cameras")?;
    let mut list = None;
    // SAFETY: valid pointers for the call. Without a camera it gives nothing.
    unsafe { system.CreateClassEnumerator(&CLSID_VideoInputDeviceCategory, &raw mut list, 0) }
        .map_err(win32("ICreateDevEnum::CreateClassEnumerator"))?;
    let Some(list) = list else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    loop {
        let mut next = [None];
        // SAFETY: an array of one element; it may stay empty.
        let _ = unsafe { list.Next(&mut next, None) };
        let [Some(moniker)] = next else { break };
        if let Some(info) = describe(&moniker) {
            found.push((info, moniker));
        }
    }
    Ok(found)
}

/// `None` for a real device, which Media Foundation has too.
fn describe(moniker: &IMoniker) -> Option<WebcamInfo> {
    // SAFETY: a valid moniker; no context is needed.
    let properties: IPropertyBag = unsafe { moniker.BindToStorage(None::<&IBindCtx>, None::<&IMoniker>) }.ok()?;
    let read = |name: PCWSTR| {
        let mut value = VARIANT::default();
        // SAFETY: a NUL-terminated name and a valid out pointer.
        unsafe { properties.Read(name, &raw mut value, None) }.ok()?;
        BSTR::try_from(&value).ok().map(|s| s.to_string())
    };
    if read(w!("DevicePath")).is_some_and(|p| !p.is_empty()) {
        return None;
    }
    let name = read(w!("FriendlyName")).filter(|n| !n.is_empty())?;
    // SAFETY: a valid moniker.
    let id = unsafe { moniker.GetDisplayName(None::<&IBindCtx>, None::<&IMoniker>) }.ok()?;
    // SAFETY: on success, a NUL-terminated string.
    let text = unsafe { id.to_string() }.ok();
    // SAFETY: allocated by the call, not used after.
    unsafe { CoTaskMemFree(Some(id.0.cast())) };
    Some(WebcamInfo { id: text?, name })
}

fn create<T: Interface>(class: &GUID, what: &'static str) -> Result<T, CodecError> {
    // SAFETY: a class identifier and the interface asked of it.
    unsafe { CoCreateInstance(class, None, CLSCTX_INPROC_SERVER) }.map_err(win32(what))
}

/// A media type that DirectShow allocated.
struct MediaType(*mut AM_MEDIA_TYPE);

impl MediaType {
    fn get(&self) -> &AM_MEDIA_TYPE {
        // SAFETY: not null (checked when made) and freed only on drop.
        unsafe { &*self.0 }
    }
}

impl Drop for MediaType {
    fn drop(&mut self) {
        // SAFETY: valid until freed below, and not borrowed any more.
        clear(unsafe { &mut *self.0 });
        // SAFETY: allocated by DirectShow with CoTaskMemAlloc.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

/// Frees what `media` owns.
fn clear(media: &mut AM_MEDIA_TYPE) {
    // SAFETY: allocated by DirectShow with CoTaskMemAlloc, or null.
    unsafe { CoTaskMemFree(Some(media.pbFormat.cast())) };
    media.pbFormat = std::ptr::null_mut();
    media.cbFormat = 0;
    drop(media.pUnk.take());
}

/// How the bytes of a picture are laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pixels {
    Nv12,
    Yuy2,
    /// From the last row to the first.
    Bgrx,
}

impl Pixels {
    fn of(subtype: &GUID) -> Option<Self> {
        match *subtype {
            MEDIASUBTYPE_NV12 => Some(Self::Nv12),
            MEDIASUBTYPE_YUY2 => Some(Self::Yuy2),
            MEDIASUBTYPE_RGB32 => Some(Self::Bgrx),
            _ => None,
        }
    }

    fn bytes(self, size: PhysicalSize) -> usize {
        let (w, h) = (size.width as usize, size.height as usize);
        match self {
            Self::Nv12 => w * h + w.next_multiple_of(2) * h.div_ceil(2),
            Self::Yuy2 => w * h * 2,
            Self::Bgrx => w * h * 4,
        }
    }
}

/// The pixels, size, frame rate and direction of a type; `None` for one that
/// cannot be read.
fn format_of(media: &AM_MEDIA_TYPE) -> Option<(Pixels, PhysicalSize, u32, bool)> {
    let pixels = Pixels::of(&media.subtype)?;
    if media.formattype != FORMAT_VideoInfo
        || media.pbFormat.is_null()
        || (media.cbFormat as usize) < size_of::<VIDEOINFOHEADER>()
    {
        return None;
    }
    // SAFETY: the type says that its format is this, and it is long enough.
    let video = unsafe { media.pbFormat.cast::<VIDEOINFOHEADER>().read_unaligned() };
    let (width, height) = (video.bmiHeader.biWidth, video.bmiHeader.biHeight);
    let size = PhysicalSize::new(u32::try_from(width).ok()?, height.unsigned_abs());
    // 100 ns units; 0 when it does not say.
    let fps = match u64::try_from(video.AvgTimePerFrame) {
        Ok(t) if t > 0 => u32::try_from((10_000_000 + t / 2) / t).unwrap_or(30),
        _ => 30,
    };
    let even = size.width.is_multiple_of(2) && size.height.is_multiple_of(2);
    (even && size.width > 0 && size.height > 0).then_some((pixels, size, fps, height > 0))
}

/// An open virtual camera. Must stay on the thread that opened it.
pub(super) struct VirtualCamera {
    control: IMediaControl,
    grabber: ISampleGrabber,
    latest: Arc<Latest>,
    device: Arc<D3D11Device>,
    texture: ID3D11Texture2D,
    bgra: Vec<u8>,
    pixels: Pixels,
    size: PhysicalSize,
    fps: u32,
    bottom_up: bool,
}

impl Drop for VirtualCamera {
    fn drop(&mut self) {
        // SAFETY: a valid graph; this waits until no picture is being handed over.
        if let Err(e) = unsafe { self.control.Stop() } {
            tracing::warn!("closing the virtual camera: {e}");
        }
        // SAFETY: a valid grabber; without a callback, it releases ours.
        let _ = unsafe { self.grabber.SetCallback(std::ptr::null_mut(), 1) };
    }
}

impl VirtualCamera {
    /// Starts the camera `id` (from [`cameras`]); `None` if there is none.
    pub(super) fn open(id: &str, device: &Arc<D3D11Device>) -> Result<Option<Self>, CodecError> {
        let Some((_, moniker)) = monikers()?.into_iter().find(|(info, _)| info.id == id) else {
            return Ok(None);
        };
        // SAFETY: a valid moniker, asked for the filter it makes.
        let camera: IBaseFilter = unsafe { moniker.BindToObject(None::<&IBindCtx>, None::<&IMoniker>) }
            .map_err(win32("opening the virtual camera"))?;
        let graph: IGraphBuilder = create(&CLSID_FilterGraph, "creating a filter graph")?;
        let builder: ICaptureGraphBuilder2 = create(&CLSID_CaptureGraphBuilder2, "creating a graph builder")?;
        let grab: IBaseFilter = create(&SAMPLE_GRABBER, "creating a sample grabber")?;
        let end: IBaseFilter = create(&NULL_RENDERER, "creating a null renderer")?;
        // SAFETY: both interfaces are valid.
        unsafe { builder.SetFiltergraph(&graph) }.map_err(win32("ICaptureGraphBuilder2::SetFiltergraph"))?;
        for (filter, name) in [(&camera, w!("Camera")), (&grab, w!("Grabber")), (&end, w!("End"))] {
            // SAFETY: a valid filter and a NUL-terminated name.
            unsafe { graph.AddFilter(filter, name) }.map_err(win32("IFilterGraph::AddFilter"))?;
        }
        let subtype = choose_format(&builder, &camera)?.unwrap_or(MEDIASUBTYPE_RGB32);
        let grabber: ISampleGrabber = grab.cast().map_err(win32("ISampleGrabber"))?;
        let wanted = AM_MEDIA_TYPE {
            majortype: MEDIATYPE_Video,
            subtype,
            formattype: FORMAT_VideoInfo,
            ..Default::default()
        };
        // SAFETY: a valid type, copied by the call.
        unsafe { grabber.SetMediaType(&raw const wanted) }
            .ok()
            .map_err(win32("ISampleGrabber::SetMediaType"))?;
        // SAFETY: valid filters of this graph. It adds converters if needed.
        unsafe { builder.RenderStream(Some(&PIN_CATEGORY_CAPTURE), &MEDIATYPE_Video, &camera, &grab, &end) }
            .map_err(win32("connecting the virtual camera"))?;

        let mut connected = AM_MEDIA_TYPE::default();
        // SAFETY: a valid out pointer; what it receives is freed below.
        unsafe { grabber.GetConnectedMediaType(&raw mut connected) }
            .ok()
            .map_err(win32("ISampleGrabber::GetConnectedMediaType"))?;
        let format = format_of(&connected);
        clear(&mut connected);
        let (pixels, size, fps, upwards) =
            format.ok_or(CodecError::Unsupported("the virtual camera's format is not supported"))?;

        // Pictures as they come: they are timed here, not by the graph.
        let filter: IMediaFilter = graph.cast().map_err(win32("IMediaFilter"))?;
        // SAFETY: a valid graph, which may have no clock.
        unsafe { filter.SetSyncSource(None::<&IReferenceClock>) }.map_err(win32("IMediaFilter::SetSyncSource"))?;
        let latest = Arc::new(Latest::default());
        let sink: ISampleGrabberCB = Sink {
            latest: Arc::clone(&latest),
        }
        .into();
        // SAFETY: a valid callback, of which the grabber takes a reference;
        // 1 selects `BufferCB`.
        unsafe { grabber.SetCallback(sink.as_raw(), 1) }
            .ok()
            .map_err(win32("ISampleGrabber::SetCallback"))?;
        let camera = Self {
            control: graph.cast().map_err(win32("IMediaControl"))?,
            grabber,
            latest,
            texture: bgra_texture(device, size)?,
            device: Arc::clone(device),
            bgra: vec![0; Pixels::Bgrx.bytes(size)],
            pixels,
            size,
            fps,
            bottom_up: upwards && pixels == Pixels::Bgrx,
        };
        // SAFETY: a valid, connected graph.
        unsafe { camera.control.Run() }.map_err(win32("starting the virtual camera"))?;
        tracing::info!(
            "virtual camera: {}x{} at {fps} fps, {pixels:?}",
            size.width,
            size.height
        );
        Ok(Some(camera))
    }
}

/// Sets the best of the camera's formats that can be read as they are.
fn choose_format(builder: &ICaptureGraphBuilder2, camera: &IBaseFilter) -> Result<Option<GUID>, CodecError> {
    let mut config = std::ptr::null_mut();
    // SAFETY: a filter of the builder's graph, and a valid out pointer.
    let found = unsafe {
        builder.FindInterface(
            Some(&PIN_CATEGORY_CAPTURE),
            Some(&MEDIATYPE_Video),
            camera,
            &IAMStreamConfig::IID,
            &raw mut config,
        )
    };
    if found.is_err() || config.is_null() {
        // It has one format: take it.
        return Ok(None);
    }
    // SAFETY: a reference to this interface, given to us by the call.
    let config = unsafe { IAMStreamConfig::from_raw(config) };
    let (mut count, mut size) = (0, 0);
    // SAFETY: valid out pointers.
    unsafe { config.GetNumberOfCapabilities(&raw mut count, &raw mut size) }
        .map_err(win32("IAMStreamConfig::GetNumberOfCapabilities"))?;
    if usize::try_from(size).ok() != Some(size_of::<VIDEO_STREAM_CONFIG_CAPS>()) {
        return Ok(None);
    }
    let (mut types, mut formats) = (Vec::new(), Vec::new());
    for i in 0..count {
        let (mut media, mut caps) = (std::ptr::null_mut(), VIDEO_STREAM_CONFIG_CAPS::default());
        // SAFETY: valid out pointers; `caps` has the size it said.
        let got = unsafe { config.GetStreamCaps(i, &raw mut media, (&raw mut caps).cast()) };
        if got.is_err() || media.is_null() {
            continue;
        }
        let media = MediaType(media);
        if let Some((_, size, fps, _)) = format_of(media.get()) {
            types.push(media);
            formats.push((size, fps));
        }
    }
    let Some(best) = best_format(&formats).map(|i| types.swap_remove(i)) else {
        return Ok(None);
    };
    // SAFETY: one of the camera's own types.
    unsafe { config.SetFormat(best.get()) }.map_err(win32("choosing the virtual camera's format"))?;
    Ok(Some(best.get().subtype))
}

impl PictureSource for VirtualCamera {
    fn size(&self) -> PhysicalSize {
        self.size
    }

    fn fps(&self) -> u32 {
        self.fps
    }

    fn next_picture(&mut self) -> Result<Option<(&ID3D11Texture2D, MonoTime)>, CodecError> {
        let taken = {
            let picture = self.latest.picture.lock().unwrap_or_else(PoisonError::into_inner);
            let (mut picture, _) = self
                .latest
                .came
                .wait_timeout_while(picture, PATIENCE, |p| p.is_none())
                .unwrap_or_else(PoisonError::into_inner);
            picture.take()
        };
        let Some((bytes, time)) = taken else {
            return Ok(None);
        };
        if bytes.len() < self.pixels.bytes(self.size) {
            return Ok(None);
        }
        to_bgra(self.pixels, self.bottom_up, self.size, &bytes, &mut self.bgra);
        upload(&self.device, &self.texture, self.size, &self.bgra);
        Ok(Some((&self.texture, time)))
    }
}

/// `bytes` holds a whole picture of an even `size`; `out` has 4 bytes a pixel.
fn to_bgra(pixels: Pixels, bottom_up: bool, size: PhysicalSize, bytes: &[u8], out: &mut [u8]) {
    let width = size.width as usize;
    let rows = out.chunks_exact_mut(width * 4);
    // What cameras that do not say it use: BT.709 for HD, else BT.601.
    let k = if size.height >= 720 {
        [459, 55, 136, 541]
    } else {
        [409, 100, 208, 516]
    };
    match pixels {
        Pixels::Nv12 => {
            let (luma, chroma) = bytes.split_at(width * size.height as usize);
            for (y, row) in rows.enumerate() {
                let (l, c) = (&luma[y * width..][..width], &chroma[y / 2 * width..][..width]);
                for ((px, l), c) in row.chunks_exact_mut(8).zip(l.chunks_exact(2)).zip(c.chunks_exact(2)) {
                    let (first, second) = px.split_at_mut(4);
                    first.copy_from_slice(&bgra(l[0], c[0], c[1], k));
                    second.copy_from_slice(&bgra(l[1], c[0], c[1], k));
                }
            }
        }
        Pixels::Yuy2 => {
            for (row, from) in rows.zip(bytes.chunks_exact(width * 2)) {
                for (px, p) in row.chunks_exact_mut(8).zip(from.chunks_exact(4)) {
                    let (first, second) = px.split_at_mut(4);
                    first.copy_from_slice(&bgra(p[0], p[1], p[3], k));
                    second.copy_from_slice(&bgra(p[2], p[1], p[3], k));
                }
            }
        }
        Pixels::Bgrx => {
            let last = size.height as usize - 1;
            for (y, row) in rows.enumerate() {
                let y = if bottom_up { last - y } else { y };
                row.copy_from_slice(&bytes[y * width * 4..][..width * 4]);
                // Unused in this format, and often 0.
                row.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
            }
        }
    }
}

/// One limited-range pixel; `k` is the matrix in 256ths.
#[inline]
fn bgra(y: u8, u: u8, v: u8, k: [i32; 4]) -> [u8; 4] {
    let y = 298 * (i32::from(y) - 16) + 128;
    let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
    #[expect(clippy::cast_sign_loss, reason = "clamped to the range of u8")]
    let byte = |v: i32| (v >> 8).clamp(0, 255) as u8;
    [
        byte(y + k[3] * u),
        byte(y - k[1] * u - k[2] * v),
        byte(y + k[0] * v),
        255,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_bgra() {
        let size = PhysicalSize::new(2, 2);
        let mut out = [0; 16];
        // BT.601 red, then black and white.
        to_bgra(Pixels::Nv12, false, size, &[81, 81, 16, 235, 90, 240], &mut out);
        assert!(out[2] > 250 && out[1] < 4 && out[0] < 4, "{out:?}");
        to_bgra(Pixels::Nv12, false, size, &[81, 81, 16, 235, 128, 128], &mut out);
        assert_eq!(out[8..], [0, 0, 0, 255, 255, 255, 255, 255]);
        to_bgra(
            Pixels::Yuy2,
            false,
            size,
            &[16, 128, 235, 128, 81, 90, 81, 240],
            &mut out,
        );
        assert_eq!(out[..8], [0, 0, 0, 255, 255, 255, 255, 255]);
        assert!(out[10] > 250 && out[9] < 4 && out[8] < 4, "{out:?}");
        let rows = [1, 1, 1, 0, 1, 1, 1, 0, 2, 2, 2, 0, 2, 2, 2, 0];
        to_bgra(Pixels::Bgrx, true, size, &rows, &mut out);
        assert_eq!((out[0], out[3], out[8]), (2, 255, 1));
    }

    #[test]
    fn an_unknown_camera_is_not_opened() {
        let device = D3D11Device::create(&br_capture::wgc::AdapterSelection::Default).unwrap();
        assert!(VirtualCamera::open("@device:sw:none", &device).unwrap().is_none());
    }

    /// Reads the camera whose name contains `BR_TEST_CAMERA`; says only how
    /// many pictures came.
    #[test]
    #[ignore = "starts a camera of this computer"]
    fn a_virtual_camera_gives_pictures() {
        let wanted = std::env::var("BR_TEST_CAMERA").unwrap();
        let camera = cameras()
            .unwrap()
            .into_iter()
            .find(|c| c.name.contains(&wanted))
            .unwrap();
        let device = D3D11Device::create(&br_capture::wgc::AdapterSelection::Default).unwrap();
        let mut open = VirtualCamera::open(&camera.id, &device).unwrap().unwrap();
        let start = std::time::Instant::now();
        let mut count = 0;
        while start.elapsed() < Duration::from_secs(2) {
            count += u32::from(open.next_picture().unwrap().is_some());
        }
        eprintln!(
            "{:?} {} fps {:?}: {count} pictures in 2 s",
            open.size, open.fps, open.pixels
        );
        assert!(count >= 20);
    }
}
