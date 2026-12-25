//! Cursor images, ready to composite: premultiplied, linear light.
//!
//! - Standard shapes (arrow, text, pointer, crosshair, resize, move,
//!   not-allowed) are re-drawn from vector descriptions of our own, at the
//!   exact size they are shown at, so they stay sharp at any zoom. They are
//!   described as signed distance fields in a 32 x 32 unit box: the size of
//!   a Windows cursor at 100 % (the captured image's size divides into it).
//!   A [`CursorPack`] gives them their outline, colours and shadow. All of
//!   this is original artwork: no pack copies a system's cursors.
//! - Every other shape (custom cursors, and the standard shapes without a
//!   description here: wait, progress, help) uses the bitmap captured into
//!   `cursors/`.
//!
//! Premultiplied alpha in linear light is what makes filtering and blending
//! free of dark fringes: a transparent texel is (0, 0, 0, 0) and contributes
//! nothing when it is averaged with an opaque one.

use br_project::schema::CursorPack;
use br_project::tracks::CursorKind;

use crate::RenderError;

/// Side of the design box, in units (and in pixels of a 100 % cursor).
pub const DESIGN_SIZE: f64 = 32.0;

/// A cursor bitmap: premultiplied RGBA in linear light.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorImage {
    pub width: u32,
    pub height: u32,
    /// Row-major, `width * height` texels.
    pub pixels: Vec<[f32; 4]>,
    /// The hotspot pixel's top-left corner, in image pixels.
    pub hotspot: [f64; 2],
}

impl CursorImage {
    /// A captured cursor (PNG, straight alpha, sRGB).
    pub fn from_png(bytes: &[u8], hotspot: [u32; 2]) -> Result<Self, RenderError> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let mut reader = decoder.read_info().map_err(|e| RenderError::Image(e.to_string()))?;
        let mut buffer = vec![
            0;
            reader
                .output_buffer_size()
                .ok_or(RenderError::Image("PNG too large".into()))?
        ];
        let info = reader
            .next_frame(&mut buffer)
            .map_err(|e| RenderError::Image(e.to_string()))?;
        let channels = match info.color_type {
            png::ColorType::Rgba => 4,
            png::ColorType::Rgb => 3,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Grayscale => 1,
            png::ColorType::Indexed => return Err(RenderError::Image("indexed PNG after expansion".into())),
        };
        let row = info.line_size;
        let pixels = (0..info.height as usize)
            .flat_map(|y| (0..info.width as usize).map(move |x| (x, y)))
            .map(|(x, y)| {
                let p = &buffer[y * row + x * channels..y * row + (x + 1) * channels];
                let (r, g, b, a) = match channels {
                    4 => (p[0], p[1], p[2], p[3]),
                    3 => (p[0], p[1], p[2], u8::MAX),
                    2 => (p[0], p[0], p[0], p[1]),
                    _ => (p[0], p[0], p[0], u8::MAX),
                };
                let a = f32::from(a) / 255.0;
                [srgb_to_linear(r) * a, srgb_to_linear(g) * a, srgb_to_linear(b) * a, a]
            })
            .collect();
        Ok(Self {
            width: info.width,
            height: info.height,
            pixels,
            hotspot: [f64::from(hotspot[0]), f64::from(hotspot[1])],
        })
    }
}

impl CursorImage {
    /// The image as a PNG (straight alpha, sRGB), for previews in the UI.
    pub fn to_png(&self) -> Result<Vec<u8>, RenderError> {
        let encode = |c: f32| {
            let c = c.clamp(0.0, 1.0);
            if c <= 0.003_130_8 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 0..=255"
        )]
        let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
        let data: Vec<u8> = self
            .pixels
            .iter()
            .flat_map(|&[r, g, b, a]| {
                let straight = |c: f32| if a > 0.0 { byte(encode(c / a)) } else { 0 };
                [straight(r), straight(g), straight(b), byte(a)]
            })
            .collect();
        let mut out = Vec::new();
        let failed = |e: png::EncodingError| RenderError::Image(e.to_string());
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&data).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(out)
    }
}

fn srgb_to_linear(v: u8) -> f32 {
    let c = f32::from(v) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// A primitive of a cursor description, in design units.
#[derive(Debug, Clone)]
enum Part {
    Polygon(Vec<[f64; 2]>),
    /// Segment with round ends.
    Capsule {
        a: [f64; 2],
        b: [f64; 2],
        radius: f64,
    },
    Ring {
        centre: [f64; 2],
        radius: f64,
        half_width: f64,
    },
    RoundedBox {
        centre: [f64; 2],
        half: [f64; 2],
        radius: f64,
    },
}

impl Part {
    fn distance(&self, p: [f64; 2]) -> f64 {
        match self {
            Self::Polygon(points) => polygon_distance(points, p),
            Self::Capsule { a, b, radius } => segment_distance(*a, *b, p) - radius,
            Self::Ring {
                centre,
                radius,
                half_width,
            } => (length([p[0] - centre[0], p[1] - centre[1]]) - radius).abs() - half_width,
            Self::RoundedBox { centre, half, radius } => {
                let q = [
                    (p[0] - centre[0]).abs() - half[0] + radius,
                    (p[1] - centre[1]).abs() - half[1] + radius,
                ];
                length([q[0].max(0.0), q[1].max(0.0)]) + q[0].max(q[1]).min(0.0) - radius
            }
        }
    }
}

fn length(v: [f64; 2]) -> f64 {
    v[0].hypot(v[1])
}

fn segment_distance(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let ap = [p[0] - a[0], p[1] - a[1]];
    let len2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if len2 > 0.0 {
        ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    length([ap[0] - ab[0] * t, ap[1] - ab[1] * t])
}

/// Signed distance to a simple polygon: negative inside (even-odd rule).
fn polygon_distance(points: &[[f64; 2]], p: [f64; 2]) -> f64 {
    let mut distance = f64::INFINITY;
    let mut inside = false;
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        distance = distance.min(segment_distance(a, b, p));
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) {
            inside = !inside;
        }
    }
    if inside { -distance } else { distance }
}

/// Smooth union of two distances: joints are filleted over about `k`.
fn blend(a: f64, b: f64, k: f64) -> f64 {
    let h = (k - (a - b).abs()).max(0.0);
    a.min(b) - if k > 0.0 { h * h / (4.0 * k) } else { 0.0 }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Family {
    /// Straight edges and an arrow with a tail.
    Classic,
    /// Heavier, with round corners.
    Round,
}

/// The colours of a pack: sRGB, straight alpha, 0 to 1.
#[derive(Debug, Clone, Copy)]
struct Look {
    family: Family,
    /// Top and bottom of the body.
    fill: [[f64; 4]; 2],
    outline: [f64; 4],
    /// Design units.
    outline_width: f64,
    shadow: Shade,
}

#[derive(Debug, Clone, Copy)]
struct Shade {
    color: [f64; 4],
    /// How far below the cursor, and over what distance it fades (design units).
    drop: f64,
    softness: f64,
}

const fn rgba(hex: u32, alpha: f64) -> [f64; 4] {
    [
        ((hex >> 16) & 0xFF) as f64 / 255.0,
        ((hex >> 8) & 0xFF) as f64 / 255.0,
        (hex & 0xFF) as f64 / 255.0,
        alpha,
    ]
}

fn look(pack: CursorPack) -> Look {
    let soft = Shade {
        color: rgba(0, 0.34),
        drop: 1.1,
        softness: 2.6,
    };
    let round = |top, bottom| Look {
        family: Family::Round,
        fill: [rgba(top, 1.0), rgba(bottom, 1.0)],
        outline: rgba(0xFF_FFFF, 1.0),
        outline_width: 1.6,
        shadow: soft,
    };
    match pack {
        CursorPack::Graphite | CursorPack::System => Look {
            family: Family::Classic,
            outline_width: 1.25,
            ..round(0x00_0000, 0x00_0000)
        },
        CursorPack::Snow => Look {
            family: Family::Classic,
            outline: rgba(0x16_161A, 1.0),
            outline_width: 1.15,
            ..round(0xFF_FFFF, 0xEC_ECF2)
        },
        CursorPack::Bubble => round(0x2C_2C33, 0x08_080A),
        CursorPack::Cloud => Look {
            outline: rgba(0x20_2028, 0.22),
            outline_width: 0.7,
            shadow: Shade {
                color: rgba(0, 0.46),
                drop: 1.3,
                softness: 3.2,
            },
            ..round(0xFF_FFFF, 0xE6_E6EE)
        },
        CursorPack::Iris => round(0xA5_82FF, 0x54_29DB),
        CursorPack::Sunset => round(0xFF_B454, 0xEE_3C7D),
        CursorPack::Ocean => round(0x59_C8FF, 0x0F_57E0),
        CursorPack::Mint => round(0x7C_F2BF, 0x0C_9C94),
        CursorPack::Candy => round(0xFF_A3D1, 0xE8_4AA6),
        CursorPack::Gold => round(0xFF_E08A, 0xD1_8A12),
        CursorPack::Glass => Look {
            fill: [rgba(0xFF_FFFF, 0.46), rgba(0xFF_FFFF, 0.16)],
            outline: rgba(0xFF_FFFF, 0.95),
            outline_width: 1.2,
            ..round(0, 0)
        },
        CursorPack::Neon => Look {
            family: Family::Round,
            fill: [rgba(0x1A_0B33, 1.0), rgba(0x08_0412, 1.0)],
            outline: rgba(0xC8_8BFF, 1.0),
            outline_width: 1.3,
            shadow: Shade {
                color: rgba(0x9A_3DFF, 0.85),
                drop: 0.0,
                softness: 4.0,
            },
        },
    }
}

/// A standard cursor drawn from parts.
#[derive(Debug, Clone)]
pub struct VectorCursor {
    parts: Vec<Part>,
    /// Lines over the body, in the outline's colour (between fingers).
    creases: Vec<Part>,
    /// Joints between parts are filleted over about this much.
    fillet: f64,
    /// Added around every part, which rounds its corners.
    inflate: f64,
    /// Rotation about the box centre, radians.
    rotation: f64,
    /// Design units.
    pub hotspot: [f64; 2],
    look: Look,
}

/// Room around the design box for the outline and the shadow, in units.
const MARGIN: f64 = 4.0;

impl VectorCursor {
    /// Our drawing of a standard shape in the style of `pack`; `None` for
    /// shapes drawn from their captured bitmap.
    pub fn standard(kind: CursorKind, pack: CursorPack) -> Option<Self> {
        let look = look(pack);
        let round = look.family == Family::Round;
        let centre = [16.0, 16.0];
        let capsule = |a, b, radius| Part::Capsule { a, b, radius };
        // Two heads `head` long, twice as wide, joined by a line.
        let arrows = |head: f64| {
            let (left, right) = (4.5 + head, 27.5 - head);
            vec![
                capsule([left, 16.0], [right, 16.0], 1.0),
                Part::Polygon(vec![[4.5, 16.0], [left, 16.0 - head], [left, 16.0 + head]]),
                Part::Polygon(vec![[27.5, 16.0], [right, 16.0 - head], [right, 16.0 + head]]),
            ]
        };
        let double_arrow = || arrows(5.5);
        let shape = |parts, rotation: f64, hotspot| Self {
            parts,
            creases: Vec::new(),
            fillet: 0.0,
            inflate: if round { 0.6 } else { 0.0 },
            rotation,
            hotspot,
            look,
        };
        let quarter = std::f64::consts::FRAC_PI_4;
        Some(match kind {
            CursorKind::Arrow if round => Self {
                inflate: 2.3,
                ..shape(
                    vec![Part::Polygon(vec![
                        [4.4, 4.4],
                        [22.6, 11.2],
                        [14.0, 14.3],
                        [10.8, 23.0],
                    ])],
                    0.0,
                    [3.0, 3.0],
                )
            },
            CursorKind::Arrow => shape(
                vec![Part::Polygon(vec![
                    [2.0, 2.0],
                    [2.0, 21.0],
                    [6.5, 16.5],
                    [10.0, 24.5],
                    [13.0, 23.2],
                    [9.6, 15.4],
                    [15.6, 15.4],
                ])],
                0.0,
                [2.0, 2.0],
            ),
            CursorKind::Text => shape(
                vec![
                    capsule([16.0, 8.0], [16.0, 24.0], 0.75),
                    capsule([12.5, 7.5], [19.5, 7.5], 0.75),
                    capsule([12.5, 24.5], [19.5, 24.5], 0.75),
                ],
                0.0,
                centre,
            ),
            CursorKind::Pointer => Self {
                creases: vec![
                    capsule([14.0, 14.8], [14.0, 18.2], 0.3),
                    capsule([17.8, 15.4], [17.8, 18.6], 0.3),
                    capsule([21.4, 16.4], [21.4, 19.2], 0.3),
                ],
                fillet: 1.2,
                inflate: if round { 0.3 } else { 0.0 },
                ..shape(
                    vec![
                        capsule([12.0, 5.4], [12.0, 17.0], 2.0),
                        capsule([15.9, 12.6], [15.9, 18.0], 1.95),
                        capsule([19.6, 13.4], [19.6, 18.5], 1.85),
                        capsule([23.0, 14.8], [23.0, 19.5], 1.7),
                        capsule([6.8, 16.4], [10.8, 21.6], 1.9),
                        Part::RoundedBox {
                            centre: [17.2, 21.4],
                            half: [7.4, 6.0],
                            radius: 4.6,
                        },
                    ],
                    0.0,
                    [12.0, 3.4],
                )
            },
            CursorKind::Crosshair => shape(
                vec![
                    capsule([16.0, 5.0], [16.0, 27.0], 0.6),
                    capsule([5.0, 16.0], [27.0, 16.0], 0.6),
                ],
                0.0,
                centre,
            ),
            CursorKind::ResizeEw => shape(double_arrow(), 0.0, centre),
            CursorKind::ResizeNs => shape(double_arrow(), 2.0 * quarter, centre),
            CursorKind::ResizeNwse => shape(double_arrow(), quarter, centre),
            CursorKind::ResizeNesw => shape(double_arrow(), -quarter, centre),
            CursorKind::Move => {
                let mut parts = arrows(3.4);
                parts.extend(arrows(3.4).into_iter().map(|p| rotate_part(&p, 2.0 * quarter)));
                shape(parts, 0.0, centre)
            }
            CursorKind::NotAllowed => shape(
                vec![
                    Part::Ring {
                        centre,
                        radius: 8.5,
                        half_width: 1.4,
                    },
                    capsule([10.2, 10.2], [21.8, 21.8], 1.4),
                ],
                0.0,
                centre,
            ),
            CursorKind::Wait | CursorKind::Progress | CursorKind::Help | CursorKind::Custom => return None,
        })
    }

    /// Signed distance to the body, `p` in the design box.
    fn distance(&self, p: [f64; 2]) -> f64 {
        let (sin, cos) = (-self.rotation).sin_cos();
        let (x, y) = (p[0] - 16.0, p[1] - 16.0);
        let p = [x * cos - y * sin + 16.0, x * sin + y * cos + 16.0];
        self.parts
            .iter()
            .map(|part| part.distance(p))
            .fold(
                f64::INFINITY,
                |a, b| if a.is_finite() { blend(a, b, self.fillet) } else { b },
            )
            - self.inflate
    }

    /// Draws the cursor with its 32-unit design box `size` pixels wide; the
    /// image is larger, with a margin for the outline and the shadow.
    pub fn raster(&self, size: u32) -> CursorImage {
        let size = size.max(1);
        let scale = f64::from(size) / DESIGN_SIZE;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "at most 1.25 times `size`"
        )]
        let side = ((DESIGN_SIZE + 2.0 * MARGIN) * scale).ceil() as u32;
        let Look {
            fill,
            outline,
            outline_width,
            shadow,
            ..
        } = self.look;
        let linear = |c: [f64; 4]| [decode(c[0]), decode(c[1]), decode(c[2]), c[3]];
        let (outline, shade) = (linear(outline), linear(shadow.color));
        let coverage = |d: f64| (0.5 - d * scale).clamp(0.0, 1.0);

        let mut pixels = Vec::with_capacity((side * side) as usize);
        for y in 0..side {
            for x in 0..side {
                let p = [
                    (f64::from(x) + 0.5) / scale - MARGIN,
                    (f64::from(y) + 0.5) / scale - MARGIN,
                ];
                let d = self.distance(p);
                let outer = coverage(d - outline_width);
                let crease = self.creases.iter().map(|c| coverage(c.distance(p))).fold(0.0, f64::max);
                let body = coverage(d) * (1.0 - crease);
                let ring = outer - body;
                // Mixed in sRGB, like the scene's gradients.
                let t = ((p[1] - 3.0) / 23.0).clamp(0.0, 1.0);
                let inside = linear(std::array::from_fn(|i| fill[0][i] + (fill[1][i] - fill[0][i]) * t));
                // Nothing of the shadow under the cursor: it would dirty translucent ones.
                let depth = self.distance([p[0], p[1] - shadow.drop]) - outline_width;
                let k = (0.5 - depth / (2.0 * shadow.softness)).clamp(0.0, 1.0);
                let around = k * k * (3.0 - 2.0 * k) * (1.0 - outer);
                #[expect(clippy::cast_possible_truncation, reason = "values in 0..=1")]
                pixels.push(std::array::from_fn(|i| {
                    let layer = |c: [f64; 4], amount: f64| amount * c[3] * if i < 3 { c[i] } else { 1.0 };
                    (layer(outline, ring) + layer(inside, body) + layer(shade, around)) as f32
                }));
            }
        }
        CursorImage {
            width: side,
            height: side,
            pixels,
            hotspot: self.hotspot.map(|h| (h + MARGIN) * scale),
        }
    }
}

fn decode(c: f64) -> f64 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn rotate_part(part: &Part, angle: f64) -> Part {
    let (sin, cos) = angle.sin_cos();
    let r = |p: [f64; 2]| {
        let (x, y) = (p[0] - 16.0, p[1] - 16.0);
        [x * cos - y * sin + 16.0, x * sin + y * cos + 16.0]
    };
    match part {
        Part::Polygon(points) => Part::Polygon(points.iter().map(|&p| r(p)).collect()),
        Part::Capsule { a, b, radius } => Part::Capsule {
            a: r(*a),
            b: r(*b),
            radius: *radius,
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(img: &CursorImage, x: u32, y: u32) -> f32 {
        img.pixels[(y * img.width + x) as usize][3]
    }

    #[test]
    fn arrow_tip_is_the_hotspot_in_every_pack_and_size() {
        for pack in CursorPack::ALL {
            let arrow = VectorCursor::standard(CursorKind::Arrow, pack).unwrap();
            for size in [32, 48, 64, 128] {
                let img = arrow.raster(size);
                let scale = f64::from(size) / 32.0;
                assert_eq!(img.hotspot, arrow.hotspot.map(|h| (h + MARGIN) * scale));
                // The pixel at the hotspot is drawn; the corners are empty:
                // nothing is cut off, shadow included.
                #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "small sizes")]
                let h = img.hotspot[0] as u32;
                assert!(alpha(&img, h, h) > 0.4, "{pack:?}, size {size}");
                for i in 0..img.width {
                    let last = img.width - 1;
                    for (x, y) in [(i, 0), (i, last), (0, i), (last, i)] {
                        assert!(alpha(&img, x, y) < 0.02, "{pack:?}, size {size}: cut at ({x}, {y})");
                    }
                }
            }
        }
    }

    #[test]
    fn every_standard_shape_is_drawn_and_premultiplied_in_every_pack() {
        for pack in CursorPack::ALL {
            for kind in [
                CursorKind::Text,
                CursorKind::Pointer,
                CursorKind::Crosshair,
                CursorKind::ResizeNs,
                CursorKind::ResizeEw,
                CursorKind::ResizeNwse,
                CursorKind::ResizeNesw,
                CursorKind::Move,
                CursorKind::NotAllowed,
            ] {
                let img = VectorCursor::standard(kind, pack).unwrap().raster(64);
                let drawn = img.pixels.iter().filter(|p| p[3] > 0.1).count();
                assert!(drawn > 64, "{pack:?} {kind:?} is almost empty");
                for p in &img.pixels {
                    assert!(p[3] <= 1.0 + 1e-6, "{pack:?} {kind:?}: alpha {}", p[3]);
                    assert!(
                        p[..3].iter().all(|&c| c <= p[3] + 1e-6),
                        "{pack:?} {kind:?} is not premultiplied"
                    );
                }
            }
        }
        for kind in [CursorKind::Custom, CursorKind::Wait] {
            assert!(VectorCursor::standard(kind, CursorPack::Iris).is_none());
        }
    }

    #[test]
    fn png_round_trip() {
        let img = VectorCursor::standard(CursorKind::Pointer, CursorPack::Sunset)
            .unwrap()
            .raster(48);
        let back = CursorImage::from_png(&img.to_png().unwrap(), [0, 0]).unwrap();
        assert_eq!((back.width, back.height), (img.width, img.height));
        for (a, b) in img.pixels.iter().flatten().zip(back.pixels.iter().flatten()) {
            assert!((a - b).abs() < 0.012, "{a} became {b}");
        }
    }

    #[test]
    fn captured_png_becomes_premultiplied_linear() {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            // Opaque white, then half-transparent sRGB 50 % grey.
            writer
                .write_image_data(&[255, 255, 255, 255, 188, 188, 188, 128])
                .unwrap();
        }
        let img = CursorImage::from_png(&bytes, [1, 0]).unwrap();
        assert_eq!((img.width, img.height, img.hotspot), (2, 1, [1.0, 0.0]));
        assert_eq!(img.pixels[0], [1.0, 1.0, 1.0, 1.0]);
        let [r, _, _, a] = img.pixels[1];
        assert!((a - 128.0 / 255.0).abs() < 1e-6);
        // sRGB 188 is about 0.5 in linear light, times alpha.
        assert!((r / a - 0.5).abs() < 0.01, "{}", r / a);
    }
}
