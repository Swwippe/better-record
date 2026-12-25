//! The pictures that come with the app as backgrounds: original artwork made
//! by `tools/wallpapers/generate.py`, 2560 x 1440 JPEG, part of the binary so
//! that the preview, the export and the command line all have them.

use std::path::Path;

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;

use crate::RenderError;

/// Larger pictures are made smaller.
const MAX_SIDE: u32 = 4096;
/// Widths of the copies made for a canvas are multiples of this.
const STEP: u32 = 512;

macro_rules! wallpapers {
    ($($name:literal),* $(,)?) => {
        /// Name (as in `project.json`) and JPEG file, in display order.
        const FILES: &[(&str, &[u8])] =
            &[$(($name, include_bytes!(concat!("../assets/wallpapers/", $name, ".jpg")))),*];
    };
}

wallpapers![
    "dusk", "iris", "summit", "orbit", "tide", "prism", "coast", "ember", "aurora", "fjord", "lagoon", "desert",
    "grove", "bloom", "eclipse", "pearl", "onyx", "smoke",
];

/// The names, in display order.
pub fn names() -> impl Iterator<Item = &'static str> {
    FILES.iter().map(|(name, _)| *name)
}

/// One size of a decoded picture: opaque sRGB RGBA, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Level {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The picture `name`; `None` if there is no such wallpaper.
pub(crate) fn decode(name: &str) -> Option<Result<Level, RenderError>> {
    let (_, file) = FILES.iter().find(|(n, _)| *n == name)?;
    Some(decode_jpeg(file))
}

/// A picture of the user, like [`decode`]: a JPEG or a PNG.
pub(crate) fn read(path: &Path) -> Result<Level, RenderError> {
    let file = std::fs::read(path).map_err(|e| RenderError::Image(format!("{}: {e}", path.display())))?;
    decode_picture(&file)
}

/// The picture at `path` as a PNG at most twice `width` wide.
pub fn sample(path: &Path, width: u32) -> Result<Vec<u8>, RenderError> {
    let levels = mips(read(path)?);
    let level = levels
        .iter()
        .find(|l| l.width < 2 * width)
        .or(levels.last())
        .ok_or_else(|| RenderError::Image("an empty picture".into()))?;
    let error = |e: png::EncodingError| RenderError::Image(e.to_string());
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, level.width, level.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(error)?;
    writer.write_image_data(&level.rgba).map_err(error)?;
    writer.finish().map_err(error)?;
    Ok(file)
}

/// Whether `file` is a picture that can be a background.
pub fn check(file: &[u8]) -> Result<(), RenderError> {
    decode_picture(file).map(|_| ())
}

fn decode_picture(file: &[u8]) -> Result<Level, RenderError> {
    let mut picture = if file.starts_with(b"\x89PNG") {
        decode_png(file)?
    } else {
        decode_jpeg(file)?
    };
    if picture.width == 0 || picture.height == 0 {
        return Err(RenderError::Image("an empty picture".into()));
    }
    while picture.width.max(picture.height) > MAX_SIDE {
        picture = halve(&picture);
    }
    Ok(picture)
}

/// `picture` no larger than it must be to cover `canvas`, in steps so that
/// a window being resized seldom needs another one, with its halved copies
/// down to a few pixels (a mip chain).
pub(crate) fn fitted(mut picture: Level, canvas: (u32, u32)) -> Vec<Level> {
    let needed = f64::max(
        f64::from(canvas.0) / f64::from(picture.width),
        f64::from(canvas.1) / f64::from(picture.height),
    );
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a size in pixels"
    )]
    let width = ((f64::from(picture.width) * needed).ceil() as u32).next_multiple_of(STEP);
    while picture.width / 2 >= width {
        picture = halve(&picture);
    }
    if width < picture.width {
        picture = shrink(&picture, width);
    }
    mips(picture)
}

/// `picture` at `width`, more than half of its own.
fn shrink(picture: &Level, width: u32) -> Level {
    let height = (u64::from(picture.height) * u64::from(width)).div_ceil(u64::from(picture.width));
    let height = u32::try_from(height).unwrap_or(picture.height).clamp(1, picture.height);
    // For each pixel of a side: the two it is between, and the share (of 256) of the second.
    let places = |from: u32, to: u32| -> Vec<(usize, usize, u32)> {
        (0..to)
            .map(|i| {
                let at = (u64::from(2 * i + 1) * u64::from(from) * 128 / u64::from(to)).saturating_sub(128);
                let first = (at / 256) as usize;
                (first, (first + 1).min(from as usize - 1), (at % 256) as u32)
            })
            .collect()
    };
    let columns = places(picture.width, width);
    let stride = picture.width as usize * 4;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for (top, bottom, v) in places(picture.height, height) {
        let (top, bottom) = (
            &picture.rgba[top * stride..][..stride],
            &picture.rgba[bottom * stride..][..stride],
        );
        for &(left, right, u) in &columns {
            for c in 0..4 {
                let across = |row: &[u8]| u32::from(row[4 * left + c]) * (256 - u) + u32::from(row[4 * right + c]) * u;
                let sum = across(top) * (256 - v) + across(bottom) * v;
                rgba.push(u8::try_from((sum + 32_768) >> 16).unwrap_or(u8::MAX));
            }
        }
    }
    Level { width, height, rgba }
}

fn decode_png(file: &[u8]) -> Result<Level, RenderError> {
    let error = |e: png::DecodingError| RenderError::Image(e.to_string());
    let mut decoder = png::Decoder::new(std::io::Cursor::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(error)?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| RenderError::Image("a PNG too large".into()))?;
    let mut bytes = vec![0; size];
    let info = reader.next_frame(&mut bytes).map_err(error)?;
    let pixels = &bytes[..info.buffer_size()];
    // Without transparency: over black.
    let over = |c: u8, a: u8| u8::try_from(u16::from(c) * u16::from(a) / 255).unwrap_or(u8::MAX);
    let rgba = match info.color_type {
        png::ColorType::Rgba => pixels
            .chunks_exact(4)
            .flat_map(|p| [over(p[0], p[3]), over(p[1], p[3]), over(p[2], p[3]), 255])
            .collect(),
        png::ColorType::Rgb => pixels.chunks_exact(3).flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|p| {
                let v = over(p[0], p[1]);
                [v, v, v, 255]
            })
            .collect(),
        png::ColorType::Grayscale => pixels.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::Indexed => return Err(RenderError::Unsupported("an indexed PNG")),
    };
    Ok(Level {
        width: info.width,
        height: info.height,
        rgba,
    })
}

fn mips(full: Level) -> Vec<Level> {
    let mut levels = vec![full];
    while let Some(last) = levels.last()
        && last.width.min(last.height) >= 16
    {
        levels.push(halve(last));
    }
    levels
}

fn decode_jpeg(file: &[u8]) -> Result<Level, RenderError> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(file), options);
    let rgba = decoder.decode().map_err(|e| RenderError::Image(e.to_string()))?;
    let (width, height) = decoder
        .dimensions()
        .and_then(|(w, h)| Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?)))
        .ok_or_else(|| RenderError::Image("a JPEG without a size".into()))?;
    Ok(Level { width, height, rgba })
}

/// Half the size, as wgpu sizes the next mip level (rounded down).
fn halve(level: &Level) -> Level {
    let (width, height) = (level.width / 2, level.height / 2);
    let stride = level.width as usize * 4;
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height as usize {
        let top = &level.rgba[2 * y * stride..][..stride];
        let bottom = &level.rgba[(2 * y + 1) * stride..][..stride];
        for (a, b) in top.chunks_exact(8).zip(bottom.chunks_exact(8)) {
            for c in 0..4 {
                let sum = u16::from(a[c]) + u16::from(a[c + 4]) + u16::from(b[c]) + u16::from(b[c + 4]);
                rgba.push(u8::try_from((sum + 2) / 4).unwrap_or(u8::MAX));
            }
        }
    }
    Level { width, height, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_wallpaper_decodes_with_its_smaller_copies() {
        for name in names() {
            let levels = fitted(decode(name).unwrap().unwrap(), (3840, 2160));
            assert_eq!((levels[0].width, levels[0].height), (2560, 1440), "{name}");
            for (i, l) in levels.iter().enumerate() {
                assert_eq!((l.width, l.height), (2560 >> i, 1440 >> i), "{name}");
                assert_eq!(l.rgba.len(), l.width as usize * l.height as usize * 4, "{name}");
                assert!(l.rgba.iter().skip(3).step_by(4).all(|&a| a == 255), "{name}");
            }
        }
        assert!(decode("no-such-picture").is_none());
    }

    #[test]
    fn a_picture_is_no_larger_than_its_canvas_needs() {
        let gradient = |width: u32, height: u32| Level {
            width,
            height,
            rgba: (0..height)
                .flat_map(|y| (0..width).map(move |x| (x, y)))
                .flat_map(|(x, y)| [(x * 255 / width) as u8, (y * 255 / height) as u8, 7, 255])
                .collect(),
        };
        for (canvas, expected) in [
            ((1400, 788), (1536, 864)),
            ((1536, 864), (1536, 864)),
            ((1537, 864), (2048, 1152)),
            ((600, 340), (1024, 576)),
            // Upright: as high as the canvas.
            ((608, 1080), (2048, 1152)),
            ((2560, 1440), (2560, 1440)),
            ((3840, 2160), (2560, 1440)),
        ] {
            let levels = fitted(gradient(2560, 1440), canvas);
            let first = &levels[0];
            assert_eq!((first.width, first.height), expected, "{canvas:?}");
            assert_eq!(first.rgba.len(), (first.width * first.height * 4) as usize);
            for (x, y) in [
                (0, 0),
                (first.width / 3, first.height / 2),
                (first.width - 1, first.height - 1),
            ] {
                let p = &first.rgba[((y * first.width + x) * 4) as usize..][..4];
                assert!(p[0].abs_diff((x * 255 / first.width) as u8) <= 1, "{canvas:?} {p:?}");
                assert!(p[1].abs_diff((y * 255 / first.height) as u8) <= 1, "{canvas:?} {p:?}");
                assert_eq!(&p[2..], [7, 255]);
            }
        }
    }
}
