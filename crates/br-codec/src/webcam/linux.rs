//! Webcams through V4L2, the kernel's interface. Virtual cameras (OBS, or
//! anything on v4l2loopback) are ordinary devices there.

use std::path::{Path, PathBuf};
use std::time::Duration;

use br_core::{MonoTime, PhysicalSize};
use v4l::buffer::{Flags, Type};
use v4l::format::{Colorspace, FourCC, Quantization};
use v4l::frameinterval::FrameIntervalEnum;
use v4l::framesize::FrameSizeEnum;
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::video::capture::Parameters;
use v4l::{Device as Camera, Format};
use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use super::{Device, PictureSource, WebcamInfo, plausible};
use crate::CodecError;

/// The largest picture asked for. Pictures are encoded on the processor here.
const LARGEST: PhysicalSize = PhysicalSize::new(1280, 720);
/// Slower formats are used only when there is nothing else.
const SMOOTH: u32 = 24;
/// More pictures than this are not worth their cost.
const WANTED_FPS: u32 = 30;
const BUFFERS: u32 = 4;
/// A camera that gives nothing for this long is gone.
const SILENCE: Duration = Duration::from_secs(4);
const BY_ID: &str = "/dev/v4l/by-id";

fn failed(operation: &'static str) -> impl Fn(std::io::Error) -> CodecError {
    move |e| CodecError::Webcam(format!("{operation}: {e}"))
}

/// How the pixels come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pixels {
    /// 4:2:2, luma first.
    Yuyv,
    /// 4:2:0 in two planes.
    Nv12,
    /// 4:2:0 in three planes.
    I420,
    Jpeg,
}

impl Pixels {
    fn of(code: FourCC) -> Option<Self> {
        match &code.repr {
            b"YUYV" => Some(Self::Yuyv),
            b"NV12" => Some(Self::Nv12),
            b"YU12" => Some(Self::I420),
            b"MJPG" | b"JPEG" => Some(Self::Jpeg),
            _ => None,
        }
    }
}

/// The cameras plugged in and the virtual ones. Does not turn them on.
pub fn webcams() -> Result<Vec<WebcamInfo>, CodecError> {
    let links = links();
    let mut nodes: Vec<_> = v4l::context::enum_devices();
    nodes.sort_by_key(v4l::context::Node::index);
    Ok(nodes
        .into_iter()
        .filter_map(|node| {
            let camera = Camera::with_path(node.path()).ok()?;
            // A camera has other devices too, that give no picture.
            let formats = camera.enum_formats().ok()?;
            if !formats.iter().any(|f| Pixels::of(f.fourcc).is_some()) {
                return None;
            }
            let path = links
                .iter()
                .find(|(_, device)| device == node.path())
                .map_or_else(|| node.path().to_owned(), |(link, _)| link.clone());
            let name = camera.query_caps().ok()?.card;
            Some(WebcamInfo {
                id: path.to_str()?.to_owned(),
                name: name.trim().to_owned(),
            })
        })
        .collect())
}

/// Names that stay the same when a camera is plugged in elsewhere or after
/// another one, and the device each stands for.
fn links() -> Vec<(PathBuf, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(BY_ID) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| {
            let link = e.ok()?.path();
            let device = std::fs::canonicalize(&link).ok()?;
            Some((link, device))
        })
        .collect()
}

/// Turns on the camera `id` (from [`webcams`]).
pub fn open_webcam(id: &str, _: Device) -> Result<Box<dyn PictureSource>, CodecError> {
    Ok(Box::new(Webcam::open(Path::new(id))?))
}

/// One way in which a camera can film.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mode {
    code: FourCC,
    pixels: Pixels,
    size: PhysicalSize,
    /// Unknown for some cameras.
    fps: Option<u32>,
}

/// The best way to film, if there is a choice.
fn choose(modes: &[Mode]) -> Option<Mode> {
    let fits = |m: &Mode| m.size.width <= LARGEST.width && m.size.height <= LARGEST.height;
    let rate = |m: &Mode| m.fps.unwrap_or(WANTED_FPS);
    modes
        .iter()
        .filter(|m| fits(m))
        .max_by_key(|m| {
            (
                rate(m) >= SMOOTH,
                m.size.area(),
                std::cmp::Reverse(rate(m).abs_diff(WANTED_FPS)),
                m.pixels != Pixels::Jpeg,
            )
        })
        // Only larger ones.
        .or_else(|| modes.iter().min_by_key(|m| (rate(m) < SMOOTH, m.size.area())))
        .copied()
}

fn modes(camera: &Camera) -> Vec<Mode> {
    let mut modes = Vec::new();
    for format in camera.enum_formats().unwrap_or_default() {
        let Some(pixels) = Pixels::of(format.fourcc) else {
            continue;
        };
        for sizes in camera.enum_framesizes(format.fourcc).unwrap_or_default() {
            let size = match sizes.size {
                FrameSizeEnum::Discrete(s) => PhysicalSize::new(s.width, s.height),
                FrameSizeEnum::Stepwise(s) => PhysicalSize::new(
                    within(LARGEST.width, s.min_width, s.max_width, s.step_width),
                    within(LARGEST.height, s.min_height, s.max_height, s.step_height),
                ),
            };
            let mode = |fps| Mode {
                code: format.fourcc,
                pixels,
                size,
                fps,
            };
            let intervals = camera
                .enum_frameintervals(format.fourcc, size.width, size.height)
                .unwrap_or_default();
            if intervals.is_empty() {
                modes.push(mode(None));
            }
            for i in intervals {
                let fps = match i.interval {
                    FrameIntervalEnum::Discrete(f) => rate(f),
                    // The shortest interval is the highest rate.
                    FrameIntervalEnum::Stepwise(s) => rate(s.min).map(|fps| fps.min(WANTED_FPS)),
                };
                modes.push(mode(fps));
            }
        }
    }
    modes
}

/// The value closest to `wanted` that is `step`s away from `min`, up to `max`.
fn within(wanted: u32, min: u32, max: u32, step: u32) -> u32 {
    let wanted = wanted.clamp(min, max.max(min));
    min + (wanted - min) / step.max(1) * step.max(1)
}

/// Pictures per second for a time between two of them.
fn rate(interval: v4l::Fraction) -> Option<u32> {
    (interval.numerator > 0).then(|| (interval.denominator + interval.numerator / 2) / interval.numerator)
}

/// How to get red, green and blue from luma and colour, in 16.16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Matrix {
    black: i32,
    luma: i32,
    red_v: i32,
    green_u: i32,
    green_v: i32,
    blue_u: i32,
}

impl Matrix {
    fn new(space: Colorspace, range: Quantization) -> Self {
        // What V4L2 says is used when the camera does not tell.
        let (kr, kb) = match space {
            Colorspace::Rec709 => (0.2126, 0.0722),
            _ => (0.299, 0.114),
        };
        let kg = 1.0 - kr - kb;
        let full = matches!(range, Quantization::FullRange);
        let (black, luma, colour) = if full {
            (0, 1.0, 1.0)
        } else {
            (16, 255.0 / 219.0, 255.0 / 224.0)
        };
        #[expect(clippy::cast_possible_truncation, reason = "all are between -3 and 3")]
        let fixed = |v: f64| (v * 65536.0).round() as i32;
        Self {
            black,
            luma: fixed(luma),
            red_v: fixed(2.0 * (1.0 - kr) * colour),
            green_u: fixed(-2.0 * (1.0 - kb) * kb / kg * colour),
            green_v: fixed(-2.0 * (1.0 - kr) * kr / kg * colour),
            blue_u: fixed(2.0 * (1.0 - kb) * colour),
        }
    }

    fn bgrx(&self, y: u8, u: u8, v: u8) -> [u8; 4] {
        #[expect(clippy::cast_sign_loss, reason = "clamped to 0..=255")]
        let byte = |v: i32| ((v + 0x8000) >> 16).clamp(0, 255) as u8;
        let y = (i32::from(y) - self.black) * self.luma;
        let (u, v) = (i32::from(u) - 128, i32::from(v) - 128);
        [
            byte(y + u * self.blue_u),
            byte(y + u * self.green_u + v * self.green_v),
            byte(y + v * self.red_v),
            255,
        ]
    }
}

/// Fills `out` (`size` BGRX pixels) from `source`, whose rows are `stride`
/// bytes apart. `None` if there are not enough bytes.
fn convert(
    pixels: Pixels,
    source: &[u8],
    stride: usize,
    size: PhysicalSize,
    matrix: &Matrix,
    out: &mut [u8],
) -> Option<()> {
    let (w, h) = (size.width as usize, size.height as usize);
    if w == 0 || h == 0 || out.len() != w * h * 4 {
        return None;
    }
    let rows = out.chunks_exact_mut(w * 4).enumerate();
    match pixels {
        Pixels::Yuyv => {
            let row = w.div_ceil(2) * 4;
            let needed = stride.max(row) * (h - 1) + row;
            let source = source.get(..needed)?;
            for (y, out) in rows {
                let line = &source[y * stride.max(row)..][..row];
                for (pair, out) in line.chunks_exact(4).zip(out.chunks_mut(8)) {
                    for (out, luma) in out.chunks_exact_mut(4).zip([pair[0], pair[2]]) {
                        out.copy_from_slice(&matrix.bgrx(luma, pair[1], pair[3]));
                    }
                }
            }
        }
        Pixels::Nv12 | Pixels::I420 => {
            let stride = stride.max(w);
            let (luma, colour) = source.split_at_checked(stride * h)?;
            let half = h.div_ceil(2);
            // In two planes, a row of colour is as long as one of luma; in
            // three, half as long.
            let (u, v, colour_stride, step) = if pixels == Pixels::Nv12 {
                (colour, colour.get(1..)?, stride, 2)
            } else {
                (colour, colour.get(stride / 2 * half..)?, stride / 2, 1)
            };
            let row = (w.div_ceil(2) - 1) * step + 1;
            let needed = colour_stride * (half - 1) + row;
            let (u, v) = (u.get(..needed)?, v.get(..needed)?);
            for (y, out) in rows {
                let luma = &luma[y * stride..][..w];
                let at = y / 2 * colour_stride;
                let (u, v) = (&u[at..][..row], &v[at..][..row]);
                for (x, (out, &luma)) in out.chunks_exact_mut(4).zip(luma).enumerate() {
                    let c = x / 2 * step;
                    out.copy_from_slice(&matrix.bgrx(luma, u[c], v[c]));
                }
            }
        }
        Pixels::Jpeg => {
            let options = DecoderOptions::new_fast().jpeg_set_out_colorspace(ColorSpace::BGRA);
            let mut decoder = JpegDecoder::new_with_options(ZCursor::new(source), options);
            decoder.decode_headers().ok()?;
            if decoder.output_buffer_size()? != out.len() {
                return None;
            }
            decoder.decode_into(out).ok()?;
        }
    }
    Some(())
}

struct Webcam {
    stream: Stream<'static>,
    pixels: Pixels,
    matrix: Matrix,
    stride: usize,
    size: PhysicalSize,
    fps: u32,
    picture: Vec<u8>,
}

impl std::fmt::Debug for Webcam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webcam")
            .field("pixels", &self.pixels)
            .field("size", &self.size)
            .field("fps", &self.fps)
            .finish_non_exhaustive()
    }
}

impl Webcam {
    fn open(path: &Path) -> Result<Self, CodecError> {
        let camera = Camera::with_path(path).map_err(failed("opening the camera"))?;
        let chosen = choose(&modes(&camera));
        let wanted = match chosen {
            Some(m) => Format::new(m.size.width, m.size.height, m.code),
            // It films in one way only, and does not list it.
            None => camera.format().map_err(failed("reading the camera's format"))?,
        };
        // The camera answers with what it will really do.
        let format = camera
            .set_format(&wanted)
            .map_err(failed("choosing the camera's format"))?;
        let pixels = Pixels::of(format.fourcc).ok_or(CodecError::Unsupported(
            "this camera's pictures are in an unknown format",
        ))?;
        let size = PhysicalSize::new(format.width, format.height);
        if size.is_empty() {
            return Err(CodecError::Unsupported("the camera gives empty pictures"));
        }
        let asked = chosen.and_then(|m| m.fps).unwrap_or(WANTED_FPS);
        // Some cameras have one rate, and refuse to be asked.
        let fps = camera
            .set_params(&Parameters::with_fps(asked))
            .ok()
            .and_then(|p| rate(p.interval))
            .filter(|&fps| fps > 0)
            .unwrap_or(asked);
        let mut stream = Stream::with_buffers(&camera, Type::VideoCapture, BUFFERS)
            .map_err(failed("getting memory for the camera's pictures"))?;
        stream.set_timeout(SILENCE);
        tracing::info!("camera: {size:?} {pixels:?}, {fps} pictures per second");
        Ok(Self {
            stream,
            pixels,
            matrix: Matrix::new(format.colorspace, format.quantization),
            stride: format.stride as usize,
            size,
            fps,
            picture: vec![0; size.width as usize * size.height as usize * 4],
        })
    }
}

impl PictureSource for Webcam {
    fn size(&self) -> PhysicalSize {
        self.size
    }

    fn fps(&self) -> u32 {
        self.fps
    }

    fn next_picture(&mut self) -> Result<Option<(&[u8], MonoTime)>, CodecError> {
        let (bytes, about) = self
            .stream
            .next()
            .map_err(failed("waiting for the camera's next picture"))?;
        if about.flags.contains(Flags::ERROR) {
            return Ok(None);
        }
        let on_our_clock = about.flags.contains(Flags::TIMESTAMP_MONOTONIC);
        let taken = on_our_clock
            .then(|| {
                let (s, us) = (u64::try_from(about.timestamp.sec), u64::try_from(about.timestamp.usec));
                Some(MonoTime::from_nanos(s.ok()? * 1_000_000_000 + us.ok()? * 1000))
            })
            .flatten();
        let used = bytes.get(..about.bytesused as usize).unwrap_or(bytes);
        let whole = convert(
            self.pixels,
            used,
            self.stride,
            self.size,
            &self.matrix,
            &mut self.picture,
        );
        // Webcams cut a picture short now and then.
        Ok(whole.map(|()| (&*self.picture, plausible(taken))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mode(code: &[u8; 4], w: u32, h: u32, fps: u32) -> Mode {
        let code = FourCC::new(code);
        Mode {
            code,
            pixels: Pixels::of(code).unwrap(),
            size: PhysicalSize::new(w, h),
            fps: Some(fps),
        }
    }

    #[test]
    fn the_largest_smooth_picture_is_chosen() {
        // What most webcams offer.
        let usual = [
            mode(b"YUYV", 640, 480, 30),
            mode(b"YUYV", 1280, 720, 10),
            mode(b"YUYV", 1920, 1080, 5),
            mode(b"MJPG", 640, 480, 30),
            mode(b"MJPG", 1280, 720, 60),
            mode(b"MJPG", 1280, 720, 30),
            mode(b"MJPG", 1920, 1080, 30),
        ];
        assert_eq!(choose(&usual), Some(usual[5]));
        // Without compression, when it is as good.
        let both = [mode(b"YUYV", 1280, 720, 30), mode(b"MJPG", 1280, 720, 30)];
        assert_eq!(choose(&both), Some(both[0]));
        let slow = [mode(b"YUYV", 640, 480, 5), mode(b"YUYV", 1280, 720, 5)];
        assert_eq!(choose(&slow), Some(slow[1]));
        let large = [mode(b"MJPG", 3840, 2160, 30), mode(b"MJPG", 1920, 1080, 30)];
        assert_eq!(choose(&large), Some(large[1]));
        assert_eq!(choose(&[]), None);
    }

    #[test]
    fn sizes_and_rates_are_read_as_they_are_given() {
        assert_eq!(within(1280, 48, 4096, 8), 1280);
        assert_eq!(within(1280, 100, 640, 7), 639);
        assert_eq!(within(720, 1080, 1080, 0), 1080);
        assert_eq!(rate(v4l::Fraction::new(1001, 30_000)), Some(30));
        assert_eq!(rate(v4l::Fraction::new(0, 30)), None);
    }

    /// Red of BT.601 limited range, and the BGRX that it stands for.
    const RED: [u8; 3] = [81, 90, 240];

    fn is_red(out: &[u8]) {
        for p in out.chunks_exact(4) {
            assert!(p[0] < 4 && p[1] < 4 && p[2] > 251, "{p:?}");
        }
    }

    #[test]
    fn every_layout_gives_the_same_picture() {
        let matrix = Matrix::new(Colorspace::SRGB, Quantization::Default);
        let size = PhysicalSize::new(6, 4);
        let [y, u, v] = RED;
        // Rows of 16 bytes, more than they need.
        let line: Vec<u8> = [y, u, y, v].repeat(4);
        let yuyv = line.repeat(4);
        let mut nv12 = vec![y; 16 * 4];
        nv12.extend([u, v].repeat(8 * 2));
        let mut i420 = vec![y; 16 * 4];
        i420.extend([u; 8 * 2]);
        i420.extend([v; 8 * 2]);
        for (pixels, source) in [(Pixels::Yuyv, yuyv), (Pixels::Nv12, nv12), (Pixels::I420, i420)] {
            let mut out = vec![0; 6 * 4 * 4];
            convert(pixels, &source, 16, size, &matrix, &mut out).unwrap();
            is_red(&out);
            // Cut short.
            let short = &source[..source.len() - 16];
            assert_eq!(convert(pixels, short, 16, size, &matrix, &mut out), None, "{pixels:?}");
        }
    }

    #[test]
    fn a_broken_jpeg_is_left_out() {
        let matrix = Matrix::new(Colorspace::SRGB, Quantization::Default);
        let mut out = vec![0; 16 * 16 * 4];
        let size = PhysicalSize::new(16, 16);
        assert_eq!(convert(Pixels::Jpeg, b"\xff\xd8\xff", 0, size, &matrix, &mut out), None);
    }

    #[test]
    fn full_range_keeps_black_and_white() {
        let full = Matrix::new(Colorspace::SRGB, Quantization::FullRange);
        assert_eq!(full.bgrx(0, 128, 128), [0, 0, 0, 255]);
        assert_eq!(full.bgrx(255, 128, 128), [255, 255, 255, 255]);
        let limited = Matrix::new(Colorspace::Rec709, Quantization::LimitedRange);
        assert_eq!(limited.bgrx(16, 128, 128), [0, 0, 0, 255]);
        assert_eq!(limited.bgrx(235, 128, 128), [255, 255, 255, 255]);
    }
}
