//! Fast conversion of captured pictures to I420 (BT.709, limited range), for
//! the systems where frames are in memory. Same colours, within one level,
//! and same placement as the reference in [`crate::nv12`].

use br_core::PhysicalSize;

use crate::nv12::Placement;

/// Fractional bits of the coefficients.
const BITS: u32 = 16;
const KR: f64 = 0.2126;
const KB: f64 = 0.0722;
const KG: f64 = 1.0 - KR - KB;

#[expect(clippy::cast_possible_truncation, reason = "all are between -1 and 1")]
const fn fixed(v: f64) -> i32 {
    let scaled = v * (1 << BITS) as f64;
    (if scaled < 0.0 { scaled - 0.5 } else { scaled + 0.5 }) as i32
}

/// What blue, green and red add to each output value.
const LUMA: [i32; 3] = [
    fixed(KB * 219.0 / 255.0),
    fixed(KG * 219.0 / 255.0),
    fixed(KR * 219.0 / 255.0),
];
const CB_SCALE: f64 = 224.0 / 255.0 / (2.0 * (1.0 - KB));
const CR_SCALE: f64 = 224.0 / 255.0 / (2.0 * (1.0 - KR));
const CB: [i32; 3] = [
    fixed((1.0 - KB) * CB_SCALE),
    fixed(-KG * CB_SCALE),
    fixed(-KR * CB_SCALE),
];
const CR: [i32; 3] = [
    fixed(-KB * CR_SCALE),
    fixed(-KG * CR_SCALE),
    fixed((1.0 - KR) * CR_SCALE),
];

/// Pictures of fewer pixels are converted by one thread.
const PIXELS_PER_THREAD: usize = 1 << 20;
const MAX_THREADS: usize = 4;

#[expect(clippy::cast_sign_loss, reason = "clamped to 0..=255")]
fn byte(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

fn weigh(pixel: [i32; 3], by: [i32; 3]) -> i32 {
    pixel[0] * by[0] + pixel[1] * by[1] + pixel[2] * by[2]
}

/// An I420 picture: `width x height` luma, then the two quarter planes.
pub fn len(size: PhysicalSize) -> usize {
    size.width as usize * size.height as usize * 3 / 2
}

/// Converts pictures one after the other, with the same memory.
#[derive(Debug, Default)]
pub struct Converter {
    /// The picture placed into the frame, when it is not the frame itself.
    placed: Vec<u8>,
}

impl Converter {
    /// Writes into `out` the frame of size `output` (even) that shows the
    /// `valid` BGRX pixels of `source`, whose rows are `stride` bytes apart.
    /// `None` if the source is too small or the size is odd.
    pub fn convert(
        &mut self,
        source: &[u8],
        stride: usize,
        valid: PhysicalSize,
        output: PhysicalSize,
        out: &mut Vec<u8>,
    ) -> Option<()> {
        let row = valid.width as usize * 4;
        let rows = valid.height as usize;
        if output.is_empty()
            || !output.width.is_multiple_of(2)
            || !output.height.is_multiple_of(2)
            || valid.is_empty()
            || stride < row
            || source.len() < stride * (rows - 1) + row
        {
            return None;
        }
        out.resize(len(output), 0);
        let placement = Placement::new(valid, output);
        if placement.size == output && placement.source == output {
            to_i420(source, stride, output, out);
        } else {
            place(source, stride, &placement, output, &mut self.placed);
            to_i420(&self.placed, output.width as usize * 4, output, out);
        }
        Some(())
    }
}

fn threads(size: PhysicalSize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    (size.width as usize * size.height as usize / PIXELS_PER_THREAD + 1)
        .min(MAX_THREADS)
        .min(cores)
}

fn to_i420(source: &[u8], stride: usize, size: PhysicalSize, out: &mut [u8]) {
    let (w, h) = (size.width as usize, size.height as usize);
    // Whole pairs of rows, which share their colour.
    let pairs = (h / 2).div_ceil(threads(size));
    let (y, colour) = out.split_at_mut(w * h);
    let (u, v) = colour.split_at_mut(w / 2 * (h / 2));
    let mut bands = source
        .chunks(stride * 2 * pairs)
        .zip(y.chunks_mut(w * 2 * pairs))
        .zip(u.chunks_mut(w / 2 * pairs).zip(v.chunks_mut(w / 2 * pairs)));
    let first = bands.next();
    std::thread::scope(|s| {
        for ((source, y), (u, v)) in bands {
            s.spawn(move || convert_band(source, stride, w, y, u, v));
        }
        if let Some(((source, y), (u, v))) = first {
            convert_band(source, stride, w, y, u, v);
        }
    });
}

fn convert_band(source: &[u8], stride: usize, w: usize, y: &mut [u8], u: &mut [u8], v: &mut [u8]) {
    const HALF: i32 = 1 << (BITS - 1);
    let pixel = |p: &[u8]| [i32::from(p[0]), i32::from(p[1]), i32::from(p[2])];
    let luma_row = |from: &[u8], to: &mut [u8]| {
        for (p, y) in from.chunks_exact(4).zip(to) {
            *y = byte((weigh(pixel(p), LUMA) + (16 << BITS) + HALF) >> BITS);
        }
    };
    let rows = y
        .chunks_exact_mut(w * 2)
        .zip(u.chunks_exact_mut(w / 2).zip(v.chunks_exact_mut(w / 2)));
    for (pair, (y, (u, v))) in source.chunks(stride * 2).zip(rows) {
        let (top, bottom) = pair.split_at(stride);
        let (top, bottom) = (&top[..w * 4], &bottom[..w * 4]);
        let (y0, y1) = y.split_at_mut(w);
        luma_row(top, y0);
        luma_row(bottom, y1);
        let blocks = top.chunks_exact(8).zip(bottom.chunks_exact(8));
        for ((a, b), (u, v)) in blocks.zip(u.iter_mut().zip(v)) {
            let sum = [0, 1, 2].map(|c| i32::from(a[c]) + i32::from(a[c + 4]) + i32::from(b[c]) + i32::from(b[c + 4]));
            // The sum of four pixels: two more fractional bits.
            let chroma = |by| byte((weigh(sum, by) + (128 << (BITS + 2)) + (HALF << 2)) >> (BITS + 2));
            *u = chroma(CB);
            *v = chroma(CR);
        }
    }
}

/// For each output position along one side: the two source positions around
/// its centre, and the share of the second, in 256ths.
fn samples(from: u32, to: u32) -> Vec<(usize, usize, u32)> {
    let last = u64::from(from.max(1) - 1);
    (0..u64::from(to))
        .map(|i| {
            // Centre of pixel `i`, in 256ths of a source pixel.
            let centre = ((2 * i + 1) * u64::from(from) * 128 / u64::from(to.max(1))).saturating_sub(128);
            let first = (centre / 256).min(last);
            let share = if first == last { 0 } else { centre % 256 };
            #[expect(clippy::cast_possible_truncation, reason = "at most `last`, or 255")]
            let sample = (first as usize, (first + 1).min(last) as usize, share as u32);
            sample
        })
        .collect()
}

/// The whole frame as BGRX: the picture scaled to fit, black elsewhere.
fn place(source: &[u8], stride: usize, p: &Placement, output: PhysicalSize, out: &mut Vec<u8>) {
    let row = output.width as usize * 4;
    out.clear();
    out.resize(row * output.height as usize, 0);
    if p.size.is_empty() {
        return;
    }
    let (left, width) = (p.x as usize * 4, p.size.width as usize * 4);
    let columns = samples(p.source.width, p.size.width);
    let lines = samples(p.source.height, p.size.height);
    let picture = &mut out[p.y as usize * row..(p.y + p.size.height) as usize * row];
    let band = lines.len().div_ceil(threads(p.size));
    let scale = |lines: &[(usize, usize, u32)], picture: &mut [u8]| {
        for (&(y0, y1, ty), to) in lines.iter().zip(picture.chunks_exact_mut(row)) {
            let (top, bottom) = (&source[y0 * stride..], &source[y1 * stride..]);
            for (&(x0, x1, tx), to) in columns.iter().zip(to[left..left + width].chunks_exact_mut(4)) {
                for c in 0..3 {
                    let at = |row: &[u8], x: usize| u32::from(row[x * 4 + c]);
                    let above = at(top, x0) * (256 - tx) + at(top, x1) * tx;
                    let below = at(bottom, x0) * (256 - tx) + at(bottom, x1) * tx;
                    let v = (above * (256 - ty) + below * ty + (1 << 15)) >> 16;
                    to[c] = u8::try_from(v).unwrap_or(u8::MAX);
                }
            }
        }
    };
    std::thread::scope(|s| {
        for (lines, picture) in lines.chunks(band).zip(picture.chunks_mut(band * row)) {
            s.spawn(move || scale(lines, picture));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nv12;

    /// Every colour changes from a pixel to the next, with padded rows.
    fn picture(size: PhysicalSize, stride: usize) -> Vec<u8> {
        let mut seed = 7u32;
        (0..stride * size.height as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect()
    }

    fn assert_like_the_reference(valid: PhysicalSize, output: PhysicalSize, tolerance: u8) {
        let stride = valid.width as usize * 4 + 12;
        let source = picture(valid, stride);
        let mut out = vec![9; 3];
        Converter::default()
            .convert(&source, stride, valid, output, &mut out)
            .unwrap();
        let placed = nv12::place_bgra(&source, stride, valid, output);
        let reference = nv12::bgra_to_nv12(&placed, output.width as usize * 4, output).unwrap();
        let luma = output.width as usize * output.height as usize;
        let (u, v) = out[luma..].split_at(luma / 4);
        let interleaved = u.iter().zip(v).flat_map(|(&u, &v)| [u, v]);
        for (i, (a, &b)) in out[..luma]
            .iter()
            .copied()
            .chain(interleaved)
            .zip(&reference)
            .enumerate()
        {
            assert!(a.abs_diff(b) <= tolerance, "{valid:?} {output:?} at {i}: {a} {b}");
        }
        assert_eq!(out.len(), reference.len());
    }

    #[test]
    fn colours_match_the_reference() {
        let size = PhysicalSize::new;
        assert_like_the_reference(size(64, 34), size(64, 34), 1);
        // An odd row and column are cropped.
        assert_like_the_reference(size(65, 35), size(64, 34), 1);
        // Enough pixels for several threads, not a multiple of their number.
        assert_like_the_reference(size(2050, 1034), size(2050, 1034), 1);
    }

    #[test]
    fn scaled_pictures_match_the_reference() {
        let size = PhysicalSize::new;
        assert_like_the_reference(size(100, 40), size(64, 64), 3);
        assert_like_the_reference(size(33, 21), size(128, 80), 3);
        assert_like_the_reference(size(1, 1), size(16, 16), 3);
    }

    #[test]
    fn bad_pictures_are_refused() {
        let size = PhysicalSize::new;
        let mut out = Vec::new();
        let mut c = Converter::default();
        let source = [0u8; 64];
        assert!(c.convert(&source, 16, size(4, 4), size(3, 4), &mut out).is_none());
        assert!(c.convert(&source, 8, size(4, 4), size(4, 4), &mut out).is_none());
        assert!(c.convert(&source, 16, size(4, 5), size(4, 4), &mut out).is_none());
        assert!(c.convert(&source, 16, size(0, 4), size(4, 4), &mut out).is_none());
        assert!(c.convert(&source, 16, size(4, 4), size(4, 4), &mut out).is_some());
    }
}
