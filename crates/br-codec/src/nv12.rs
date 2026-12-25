//! NV12 helpers: encoded frame size and a reference BGRA → NV12 converter.
//!
//! Colour: the desktop is full-range sRGB (BT.709 primaries, sRGB transfer).
//! Video is BT.709 limited range ("studio swing": Y in 16..=235, Cb/Cr in
//! 16..=240), the format every player and platform expects. The conversion
//! works on gamma-encoded values, as broadcast practice and the GPU video
//! processor do.
//!
//! The CPU converter is the fallback when no video processor exists (basic
//! display adapters, CI) and the reference the GPU path is tested against.

use br_core::PhysicalSize;

/// The longest side of an H.264 picture that graphics cards encode.
const MAX_SIDE: u32 = 4096;
/// The most 16 x 16 blocks in a picture up to level 5.2 (4096 x 2304).
const MAX_BLOCKS: u32 = 36_864;

fn encodable(size: PhysicalSize) -> bool {
    size.width <= MAX_SIDE
        && size.height <= MAX_SIDE
        && size.width.div_ceil(16) * size.height.div_ceil(16) <= MAX_BLOCKS
}

/// Size of the encoded picture for a source of `size`: 4:2:0 chroma needs
/// even dimensions, so an odd width or height loses its last column or row.
/// The lost pixel is at the right or bottom edge, never scaled.
///
/// Only a source larger than H.264 encoders take (5K and very wide displays)
/// is scaled down, to the largest size of the same shape that they do.
///
/// The muxer writes this size; the source geometry keeps the true size.
pub fn encoded_size(size: PhysicalSize) -> PhysicalSize {
    let even = PhysicalSize::new(size.width & !1, size.height & !1);
    if encodable(even) {
        return even;
    }
    let longest = u64::from(even.width.max(even.height));
    let scaled = |side: u32, to: u32| {
        // At most `to`, itself at most `MAX_SIDE`.
        let v = (u64::from(side) * u64::from(to) + longest / 2) / longest;
        (u32::try_from(v).unwrap_or(MAX_SIDE) & !1).max(2)
    };
    (1..=MAX_SIDE / 2)
        .rev()
        .map(|half| PhysicalSize::new(scaled(even.width, half * 2), scaled(even.height, half * 2)))
        .find(|&s| encodable(s))
        .unwrap_or(even)
}

/// Where a captured picture lands in the encoded frame. The encoded size is
/// fixed for a stream (the source's size when it started, see
/// [`encoded_size`]); a source of another size (a captured window was
/// resized) is scaled to fit, centred, on even coordinates, with black bars.
///
/// Both conversion paths (GPU video processor, CPU fallback) place pictures
/// with this, and the renderer maps captured coordinates with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The part of the source that is used: all of it, except an odd last
    /// column or row when the source is the stream's own size and not scaled.
    pub source: PhysicalSize,
    /// Top-left corner of the picture in the encoded frame.
    pub x: u32,
    pub y: u32,
    /// Size of the picture in the encoded frame.
    pub size: PhysicalSize,
}

impl Placement {
    /// `valid` is the size of the captured picture, `output` the encoded size.
    pub fn new(valid: PhysicalSize, output: PhysicalSize) -> Self {
        if encoded_size(valid) == output {
            // Same picture: odd last row or column cropped, or, when it is
            // too large to encode, all of it scaled down.
            let even = PhysicalSize::new(valid.width & !1, valid.height & !1);
            return Self {
                source: if even == output { output } else { valid },
                x: 0,
                y: 0,
                size: output,
            };
        }
        // Aspect-preserving fit, centred, on even coordinates.
        let scale = (f64::from(output.width) / f64::from(valid.width.max(1)))
            .min(f64::from(output.height) / f64::from(valid.height.max(1)));
        let fit = |v: u32, max: u32| {
            // Bounded by `max`, so it fits u32.
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to 0..=max"
            )]
            let n = (f64::from(v) * scale).round().clamp(0.0, f64::from(max)) as u32;
            n & !1
        };
        let size = PhysicalSize::new(fit(valid.width, output.width), fit(valid.height, output.height));
        Self {
            source: valid,
            x: ((output.width - size.width) / 2) & !1,
            y: ((output.height - size.height) / 2) & !1,
            size,
        }
    }

    /// Horizontal and vertical encoded pixels per source pixel.
    pub fn scale(&self) -> (f64, f64) {
        (
            f64::from(self.size.width) / f64::from(self.source.width.max(1)),
            f64::from(self.size.height) / f64::from(self.source.height.max(1)),
        )
    }

    /// A position in source pixels (continuous: pixel `i` spans `i..i+1`)
    /// to the same position in the encoded frame.
    pub fn to_encoded(&self, x: f64, y: f64) -> (f64, f64) {
        let (sx, sy) = self.scale();
        (f64::from(self.x) + x * sx, f64::from(self.y) + y * sy)
    }
}

/// The BGRA picture of an encoded frame: the `valid` pixels of `src` (row
/// pitch `stride` bytes) placed by [`Placement`] into `output`, black
/// elsewhere. Scaling, when needed, is bilinear at pixel centres, as the
/// video processor does.
pub fn place_bgra(src: &[u8], stride: usize, valid: PhysicalSize, output: PhysicalSize) -> Vec<u8> {
    let p = Placement::new(valid, output);
    let (ow, oh) = (output.width as usize, output.height as usize);
    let mut out = [0u8, 0, 0, 255].repeat(ow * oh);
    let (sw, sh) = (p.source.width as usize, p.source.height as usize);
    if sw == 0 || sh == 0 {
        return out;
    }
    let at = |x: usize, y: usize, c: usize| f64::from(src.get(y * stride + x * 4 + c).copied().unwrap_or(0));
    let (scale_x, scale_y) = p.scale();
    for dy in 0..p.size.height as usize {
        for dx in 0..p.size.width as usize {
            let o = ((p.y as usize + dy) * ow + p.x as usize + dx) * 4;
            if p.size == p.source {
                for c in 0..3 {
                    out[o + c] = src.get(dy * stride + dx * 4 + c).copied().unwrap_or(0);
                }
                continue;
            }
            // Centre of the destination pixel, in source pixels.
            let fx = ((dx as f64 + 0.5) / scale_x - 0.5).clamp(0.0, (sw - 1) as f64);
            let fy = ((dy as f64 + 0.5) / scale_y - 0.5).clamp(0.0, (sh - 1) as f64);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped to the source"
            )]
            let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
            let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
            let (tx, ty) = (fx - x0 as f64, fy - y0 as f64);
            for c in 0..3 {
                let top = at(x0, y0, c) * (1.0 - tx) + at(x1, y0, c) * tx;
                let bottom = at(x0, y1, c) * (1.0 - tx) + at(x1, y1, c) * tx;
                #[expect(clippy::cast_possible_truncation, reason = "f64 to f32 for rounding only")]
                let v = (top * (1.0 - ty) + bottom * ty) as f32;
                out[o + c] = clamp_u8(v);
            }
        }
    }
    out
}

/// Bytes of an NV12 picture without row padding.
pub fn nv12_len(size: PhysicalSize) -> usize {
    let luma = size.width as usize * size.height as usize;
    luma + luma / 2
}

const KR: f32 = 0.2126;
const KB: f32 = 0.0722;
const KG: f32 = 1.0 - KR - KB;

fn luma(r: f32, g: f32, b: f32) -> f32 {
    KR * r + KG * g + KB * b
}

fn to_y(l: f32) -> u8 {
    clamp_u8(16.0 + 219.0 * l / 255.0)
}

fn to_chroma(diff: f32, scale: f32) -> u8 {
    clamp_u8(128.0 + 224.0 * diff / (scale * 255.0))
}

fn clamp_u8(v: f32) -> u8 {
    // Rounded and clamped, so the cast cannot truncate or wrap.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "value clamped to 0..=255"
    )]
    let out = v.round().clamp(0.0, 255.0) as u8;
    out
}

/// Converts the top-left `size` pixels of a BGRA image to NV12, BT.709
/// limited range. `size` must be even (see [`encoded_size`]); `stride` is the
/// source row pitch in bytes. Chroma is the average of each 2x2 block.
///
/// Returns `None` if the source is too small for `size` and `stride`.
pub fn bgra_to_nv12(bgra: &[u8], stride: usize, size: PhysicalSize) -> Option<Vec<u8>> {
    let (w, h) = (size.width as usize, size.height as usize);
    if w % 2 != 0 || h % 2 != 0 || stride < w * 4 || bgra.len() < stride * h.saturating_sub(1) + w * 4 {
        return None;
    }
    let mut out = vec![0u8; nv12_len(size)];
    let (y_plane, uv_plane) = out.split_at_mut(w * h);

    let px = |x: usize, y: usize| {
        let i = y * stride + x * 4;
        (f32::from(bgra[i + 2]), f32::from(bgra[i + 1]), f32::from(bgra[i]))
    };

    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = px(x, y);
            y_plane[y * w + x] = to_y(luma(r, g, b));
        }
    }
    for cy in 0..h / 2 {
        for cx in 0..w / 2 {
            let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (pr, pg, pb) = px(cx * 2 + dx, cy * 2 + dy);
                r += pr / 4.0;
                g += pg / 4.0;
                b += pb / 4.0;
            }
            let l = luma(r, g, b);
            let i = cy * w + cx * 2;
            uv_plane[i] = to_chroma(b - l, 2.0 * (1.0 - KB));
            uv_plane[i + 1] = to_chroma(r - l, 2.0 * (1.0 - KR));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(b: u8, g: u8, r: u8, size: PhysicalSize) -> Vec<u8> {
        [b, g, r, 255].repeat(size.width as usize * size.height as usize)
    }

    fn convert_solid(b: u8, g: u8, r: u8) -> (u8, u8, u8) {
        let size = PhysicalSize::new(4, 2);
        let nv12 = bgra_to_nv12(&solid(b, g, r, size), 16, size).unwrap();
        (nv12[0], nv12[8], nv12[9])
    }

    #[test]
    fn studio_swing_reference_values() {
        // ITU-R BT.709 limited range: black 16, white 235, neutral chroma 128.
        assert_eq!(convert_solid(0, 0, 0), (16, 128, 128));
        assert_eq!(convert_solid(255, 255, 255), (235, 128, 128));
        assert_eq!(convert_solid(128, 128, 128), (126, 128, 128));
        // Primaries: Y and the extreme chroma values of 100 % colour bars.
        assert_eq!(convert_solid(0, 0, 255), (63, 102, 240)); // red
        assert_eq!(convert_solid(0, 255, 0), (173, 42, 26)); // green
        assert_eq!(convert_solid(255, 0, 0), (32, 240, 118)); // blue
    }

    #[test]
    fn chroma_is_averaged_per_block() {
        let size = PhysicalSize::new(2, 2);
        // Left column red, right column blue.
        let mut img = Vec::new();
        for _ in 0..2 {
            img.extend_from_slice(&[0, 0, 255, 255, 255, 0, 0, 255]);
        }
        let nv12 = bgra_to_nv12(&img, 8, size).unwrap();
        assert_eq!(&nv12[..4], &[63, 32, 63, 32]);
        let purple = convert_solid(128, 0, 128);
        assert!(nv12[4].abs_diff(purple.1) <= 1 && nv12[5].abs_diff(purple.2) <= 1);
    }

    #[test]
    fn odd_size_is_cropped_not_scaled() {
        let p = Placement::new(PhysicalSize::new(641, 481), PhysicalSize::new(640, 480));
        assert_eq!(p.source, PhysicalSize::new(640, 480));
        assert_eq!((p.x, p.y, p.size), (0, 0, PhysicalSize::new(640, 480)));
        assert_eq!(p.to_encoded(10.5, 20.25), (10.5, 20.25));
    }

    #[test]
    fn other_sizes_fit_centred_on_even_coordinates() {
        // Window grew from 640x480 to 960x480: scaled to 640x320, centred vertically.
        let p = Placement::new(PhysicalSize::new(960, 480), PhysicalSize::new(640, 480));
        assert_eq!((p.x, p.y, p.size), (0, 80, PhysicalSize::new(640, 320)));
        assert_eq!(p.to_encoded(480.0, 240.0), (320.0, 240.0));
        // Shrunk to 321x241: scaled up, odd sizes kept even.
        let p = Placement::new(PhysicalSize::new(321, 241), PhysicalSize::new(640, 480));
        assert!(
            [p.x, p.y, p.size.width, p.size.height]
                .iter()
                .all(|v| v.is_multiple_of(2))
        );
    }

    #[test]
    fn cpu_placement_matches_the_geometry() {
        // A 4x2 source with a white pixel at (2, 1), into an 8x8 frame:
        // scaled x2, centred vertically (rows 2..6).
        let valid = PhysicalSize::new(4, 2);
        let mut src = [0u8, 0, 0, 255].repeat(8);
        src[(4 + 2) * 4..(4 + 2) * 4 + 3].copy_from_slice(&[255, 255, 255]);
        let out = place_bgra(&src, 16, valid, PhysicalSize::new(8, 8));
        let p = Placement::new(valid, PhysicalSize::new(8, 8));
        assert_eq!((p.x, p.y, p.size), (0, 2, PhysicalSize::new(8, 4)));
        // Source pixel (2, 1) covers encoded (4..6, 4..6).
        assert_eq!(p.to_encoded(2.5, 1.5), (5.0, 5.0));
        let px = |x: usize, y: usize| out[(y * 8 + x) * 4];
        assert!(px(4, 4) > 100 && px(5, 5) > 100, "{:?}", (px(4, 4), px(5, 5)));
        assert!(px(2, 4) < 60 && px(7, 5) < 60);
        assert_eq!((px(0, 0), px(0, 7)), (0, 0)); // letterbox bars
        // Same size: copied as is.
        assert_eq!(place_bgra(&src, 16, valid, valid), src);
    }

    #[test]
    fn sizes_and_validation() {
        assert_eq!(encoded_size(PhysicalSize::new(641, 481)), PhysicalSize::new(640, 480));
        assert_eq!(
            encoded_size(PhysicalSize::new(1920, 1080)),
            PhysicalSize::new(1920, 1080)
        );
        assert_eq!(encoded_size(PhysicalSize::new(1, 1)), PhysicalSize::new(0, 0));
    }

    #[test]
    fn only_what_encoders_refuse_is_scaled_down() {
        let size = PhysicalSize::new;
        for kept in [
            size(3840, 2160),
            size(3840, 2400),
            size(4096, 2304),
            size(2160, 3840),
            size(3440, 1440),
        ] {
            assert_eq!(encoded_size(kept), kept);
        }
        assert_eq!(encoded_size(size(5120, 2880)), size(4096, 2304));
        assert_eq!(encoded_size(size(5120, 1440)), size(4096, 1152));
        assert_eq!(encoded_size(size(1440, 5120)), size(1152, 4096));
        for wide in [
            size(7680, 4320),
            size(6016, 3384),
            size(5121, 1441),
            size(4096, 4096),
            size(12_000, 40),
        ] {
            let to = encoded_size(wide);
            assert!(
                encodable(to) && to.width.is_multiple_of(2) && to.height.is_multiple_of(2),
                "{wide:?} {to:?}"
            );
            let (sx, sy) = (
                f64::from(to.width) / f64::from(wide.width),
                f64::from(to.height) / f64::from(wide.height),
            );
            assert!((f64::from(wide.height) * (sx - sy)).abs() <= 2.0, "{wide:?} {to:?}");
            // The whole picture fills the frame: the far corner stays a corner.
            let p = Placement::new(wide, to);
            assert_eq!((p.source, p.x, p.y, p.size), (wide, 0, 0, to));
        }
        assert_eq!(nv12_len(PhysicalSize::new(4, 2)), 12);
        let size = PhysicalSize::new(4, 2);
        let img = solid(0, 0, 0, size);
        assert!(bgra_to_nv12(&img, 16, PhysicalSize::new(3, 2)).is_none(), "odd width");
        assert!(bgra_to_nv12(&img, 8, size).is_none(), "stride shorter than a row");
        assert!(bgra_to_nv12(&img[..20], 16, size).is_none(), "buffer too short");
        // Padded rows (stride > width * 4) are accepted.
        let mut padded = Vec::new();
        for _ in 0..2 {
            padded.extend_from_slice(&solid(255, 255, 255, PhysicalSize::new(4, 1)));
            padded.extend_from_slice(&[0; 8]);
        }
        assert_eq!(bgra_to_nv12(&padded, 24, size).unwrap()[..8], [235; 8]);
    }
}
