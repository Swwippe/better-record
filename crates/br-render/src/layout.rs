//! Where the video sits on the canvas.

use br_core::PhysicalSize;
use br_project::schema::Frame;

use crate::camera::View;

/// A rectangle in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub canvas: PhysicalSize,
    pub video: PhysicalSize,
    /// The rectangle on the canvas in which the video is seen.
    pub content: Rect,
    /// The part of the video in it, in fractions of the video.
    pub crop: Rect,
    /// Corner radius, shadow blur (Gaussian sigma) and offset, canvas pixels.
    pub corner_radius: f64,
    pub shadow_sigma: f64,
    pub shadow_offset_y: f64,
    pub shadow_opacity: f64,
    /// How much a camera enlarged the video (1.0: as laid out).
    pub zoom: f64,
    /// Rotation of the video about the canvas's vertical and horizontal
    /// axes, radians. Positive: the right side, the bottom come closer.
    pub tilt: [f64; 2],
    /// The tilt a view of full tilt gives.
    max_tilt: f64,
}

/// The tilt of a camera at full speed, at full strength.
const MAX_TILT: f64 = 14.0 * std::f64::consts::PI / 180.0;
/// Distance of the eye, in canvas diagonals.
const EYE: f64 = 1.3;

/// A projective map of the plane, row by row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection(pub [[f64; 3]; 3]);

impl Projection {
    /// A plane turned by `angles` (radians) about the vertical and horizontal
    /// axes through `centre`, seen from `eye` away. Positive: the right side,
    /// the bottom come closer.
    pub fn turn(angles: [f64; 2], centre: (f64, f64), eye: f64) -> Self {
        let (sin_a, cos_a) = angles[0].sin_cos();
        let (sin_b, cos_b) = (-angles[1]).sin_cos();
        let (x, y) = centre;
        let to_centre = Self([[1.0, 0.0, -x], [0.0, 1.0, -y], [0.0, 0.0, 1.0]]);
        let turn = Self([
            [cos_a, 0.0, 0.0],
            [sin_a * sin_b, cos_b, 0.0],
            [-sin_a * cos_b / eye, sin_b / eye, 1.0],
        ]);
        let back = Self([[1.0, 0.0, x], [0.0, 1.0, y], [0.0, 0.0, 1.0]]);
        to_centre.then(&turn).then(&back)
    }

    /// The same map after a rotation in the plane about `centre` (radians,
    /// clockwise on screen).
    #[must_use]
    pub fn spun(&self, angle: f64, (x, y): (f64, f64)) -> Self {
        let (sin, cos) = angle.sin_cos();
        Self([
            [cos, -sin, x - cos * x + sin * y],
            [sin, cos, y - sin * x - cos * y],
            [0.0, 0.0, 1.0],
        ])
        .then(self)
    }

    fn then(&self, next: &Self) -> Self {
        let (a, b) = (&next.0, &self.0);
        Self(std::array::from_fn(|i| {
            std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum())
        }))
    }

    /// Of an invertible map (those made here are).
    #[must_use]
    pub fn inverse(&self) -> Self {
        let m = &self.0;
        let minor = |r: usize, c: usize| {
            let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
            let (c1, c2) = ((c + 1) % 3, (c + 2) % 3);
            m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1]
        };
        let determinant: f64 = (0..3).map(|c| m[0][c] * minor(0, c)).sum();
        Self(std::array::from_fn(|i| {
            std::array::from_fn(|j| minor(j, i) / determinant)
        }))
    }

    /// The image of a point, and how much is enlarged there by perspective.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64, f64) {
        let [px, py, w] = self.0.map(|r| r[0] * x + r[1] * y + r[2]);
        (px / w, py / w, 1.0 / w)
    }
}

/// All of a video.
const WHOLE: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1.0,
    height: 1.0,
};

impl Layout {
    /// The video fitted inside the canvas minus the frame's padding, centred.
    /// Lengths of `frame` are fractions of the canvas's shorter side.
    pub fn new(canvas: PhysicalSize, video: PhysicalSize, frame: &Frame) -> Self {
        let (cw, ch) = (f64::from(canvas.width), f64::from(canvas.height));
        let (vw, vh) = (f64::from(video.width.max(1)), f64::from(video.height.max(1)));
        let short = cw.min(ch);
        let padding = (frame.padding.max(0.0) * short).min(short / 2.0);
        let scale = ((cw - 2.0 * padding) / vw).min((ch - 2.0 * padding) / vh).max(0.0);
        let (width, height) = (vw * scale, vh * scale);
        let content = Rect {
            x: (cw - width) / 2.0,
            y: (ch - height) / 2.0,
            width,
            height,
        };
        Self {
            canvas,
            video,
            content,
            crop: WHOLE,
            corner_radius: (frame.corner_radius.max(0.0) * short).min(width.min(height) / 2.0),
            shadow_sigma: frame.shadow.sigma.max(0.0) * short,
            shadow_offset_y: frame.shadow.offset_y * short,
            shadow_opacity: frame.shadow.opacity.clamp(0.0, 1.0),
            zoom: 1.0,
            tilt: [0.0; 2],
            max_tilt: frame.tilt.clamp(0.0, 1.0) * MAX_TILT,
        }
    }

    /// The video covering the canvas minus the padding, cut to what is around
    /// `centre` (fractions of the video).
    pub fn cover(canvas: PhysicalSize, video: PhysicalSize, frame: &Frame, centre: [f64; 2]) -> Self {
        let [w, h] = Self::cover_part(canvas, video, frame);
        // Laid out like a video of the frame's own shape.
        let fitted = Self::new(canvas, video, frame);
        let (cw, ch) = (f64::from(canvas.width), f64::from(canvas.height));
        let padding = (frame.padding.max(0.0) * cw.min(ch)).min(cw.min(ch) / 2.0);
        let content = Rect {
            x: padding,
            y: padding,
            width: (cw - 2.0 * padding).max(1.0),
            height: (ch - 2.0 * padding).max(1.0),
        };
        Self {
            content,
            crop: Rect {
                x: (centre[0] - w / 2.0).clamp(0.0, 1.0 - w),
                y: (centre[1] - h / 2.0).clamp(0.0, 1.0 - h),
                width: w,
                height: h,
            },
            corner_radius: (frame.corner_radius.max(0.0) * cw.min(ch)).min(content.width.min(content.height) / 2.0),
            ..fitted
        }
    }

    /// A video that fills `rect`, cut around its middle. `mirror` swaps its
    /// left and right: its crop then has a negative width.
    pub fn filled(canvas: PhysicalSize, video: PhysicalSize, rect: Rect, corner_radius: f64, mirror: bool) -> Self {
        let short = f64::from(canvas.width.min(canvas.height));
        let shape = rect.width.max(1e-6) / rect.height.max(1e-6);
        let own = f64::from(video.width.max(1)) / f64::from(video.height.max(1));
        let (w, h) = ((shape / own).min(1.0), (own / shape).min(1.0));
        let (x, width) = if mirror {
            ((1.0 + w) / 2.0, -w)
        } else {
            ((1.0 - w) / 2.0, w)
        };
        Self {
            canvas,
            video,
            corner_radius: corner_radius.min(rect.width.min(rect.height) / 2.0),
            content: rect,
            crop: Rect {
                x,
                y: (1.0 - h) / 2.0,
                width,
                height: h,
            },
            shadow_sigma: 0.018 * short,
            shadow_offset_y: 0.008 * short,
            shadow_opacity: 0.35,
            zoom: 1.0,
            tilt: [0.0; 2],
            max_tilt: 0.0,
        }
    }

    /// The same view in `area` instead of the canvas: what the camera shows
    /// is cut to it, instead of going over the rest. `fill` cuts the video to
    /// the area's shape; otherwise all of its height and width fit.
    #[must_use]
    pub fn in_area(&self, area: Rect, view: &View, fill: bool, frame: &Frame) -> Self {
        let (vw, vh) = (f64::from(self.video.width.max(1)), f64::from(self.video.height.max(1)));
        let part = [area.width / vw, area.height / vh];
        let scale = if fill {
            part[0].max(part[1])
        } else {
            part[0].min(part[1])
        };
        let (width, height) = ((vw * scale).min(area.width), (vh * scale).min(area.height));
        let zoom = view.scale.max(1.0);
        // What is seen in the middle of `self`, then through the camera.
        let along = |start: f64, length: f64, pan: f64, seen: f64| {
            let middle = start + length * (0.5 + pan * (1.0 - 1.0 / zoom) / 2.0);
            (middle - seen / 2.0).clamp(0.0, 1.0 - seen)
        };
        let seen = [width / (vw * scale) / zoom, height / (vh * scale) / zoom];
        let short = f64::from(self.canvas.width.min(self.canvas.height));
        Self {
            content: Rect {
                x: area.x + (area.width - width) / 2.0,
                y: area.y + (area.height - height) / 2.0,
                width,
                height,
            },
            crop: Rect {
                x: along(self.crop.x, self.crop.width, view.pan[0], seen[0]),
                y: along(self.crop.y, self.crop.height, view.pan[1], seen[1]),
                width: seen[0],
                height: seen[1],
            },
            corner_radius: (frame.corner_radius.max(0.0) * short).min(width.min(height) / 2.0),
            zoom,
            tilt: [0.0; 2],
            ..*self
        }
    }

    /// On the way from this layout (`share` 0) to `other` (1).
    #[must_use]
    pub fn towards(&self, other: &Self, share: f64) -> Self {
        let mix = |a: f64, b: f64| a + (b - a) * share;
        let rect = |a: &Rect, b: &Rect| Rect {
            x: mix(a.x, b.x),
            y: mix(a.y, b.y),
            width: mix(a.width, b.width),
            height: mix(a.height, b.height),
        };
        Self {
            content: rect(&self.content, &other.content),
            crop: rect(&self.crop, &other.crop),
            corner_radius: mix(self.corner_radius, other.corner_radius),
            shadow_sigma: mix(self.shadow_sigma, other.shadow_sigma),
            shadow_offset_y: mix(self.shadow_offset_y, other.shadow_offset_y),
            shadow_opacity: mix(self.shadow_opacity, other.shadow_opacity),
            zoom: mix(self.zoom, other.zoom),
            tilt: std::array::from_fn(|i| mix(self.tilt[i], other.tilt[i])),
            ..*self
        }
    }

    /// The width and height [`cover`](Self::cover) shows, in fractions of the
    /// video.
    pub fn cover_part(canvas: PhysicalSize, video: PhysicalSize, frame: &Frame) -> [f64; 2] {
        let (cw, ch) = (f64::from(canvas.width), f64::from(canvas.height));
        let padding = (frame.padding.max(0.0) * cw.min(ch)).min(cw.min(ch) / 2.0);
        let shape = (cw - 2.0 * padding).max(1.0) / (ch - 2.0 * padding).max(1.0);
        let video = f64::from(video.width.max(1)) / f64::from(video.height.max(1));
        [(shape / video).min(1.0), (video / shape).min(1.0)]
    }

    /// The same layout enlarged `scale` times about the canvas position
    /// (`x`, `y`), without tilt: what a magnifying glass there shows.
    #[must_use]
    pub fn magnified(&self, scale: f64, (x, y): (f64, f64)) -> Self {
        let c = &self.content;
        Self {
            content: Rect {
                x: x + (c.x - x) * scale,
                y: y + (c.y - y) * scale,
                width: c.width * scale,
                height: c.height * scale,
            },
            corner_radius: self.corner_radius * scale,
            shadow_sigma: self.shadow_sigma * scale,
            shadow_offset_y: self.shadow_offset_y * scale,
            zoom: self.zoom * scale,
            tilt: [0.0; 2],
            ..*self
        }
    }

    /// The same layout seen through a camera: the video, its corners and its
    /// shadow are enlarged, moved and tilted, the background stays.
    #[must_use]
    pub fn with_view(&self, view: &View) -> Self {
        let zoom = view.scale;
        let c = &self.content;
        let (width, height) = (c.width * zoom, c.height * zoom);
        // From the left edges aligned (pan -1) to the right ones (pan 1).
        let along = |start: f64, grown: f64, pan: f64| start - grown * (pan + 1.0) / 2.0;
        Self {
            content: Rect {
                x: along(c.x, width - c.width, view.pan[0]),
                y: along(c.y, height - c.height, view.pan[1]),
                width,
                height,
            },
            corner_radius: self.corner_radius * zoom,
            shadow_sigma: self.shadow_sigma * zoom,
            shadow_offset_y: self.shadow_offset_y * zoom,
            zoom: self.zoom * zoom,
            tilt: view.tilt.map(|t| t * self.max_tilt),
            ..*self
        }
    }

    /// The same layout on its way out of the canvas: out of sight on the right
    /// at 1, on the left at -1 (`by[0]`), at the bottom and the top (`by[1]`).
    #[must_use]
    pub fn slid(&self, by: [f64; 2]) -> Self {
        let c = &self.content;
        let (w, h) = (f64::from(self.canvas.width), f64::from(self.canvas.height));
        // With its shadow, and what a tilt brings closer.
        let margin = 3.0 * self.shadow_sigma + self.shadow_offset_y.abs() + 0.06 * w.max(h);
        let along = |by: f64, start: f64, length: f64, canvas: f64| {
            by * if by > 0.0 {
                canvas - start + margin
            } else {
                start + length + margin
            }
        };
        Self {
            content: Rect {
                x: c.x + along(by[0], c.x, c.width, w),
                y: c.y + along(by[1], c.y, c.height, h),
                ..*c
            },
            ..*self
        }
    }

    /// Canvas pixels per video pixel.
    pub fn scale(&self) -> f64 {
        self.content.width / (f64::from(self.video.width.max(1)) * self.crop.width.abs())
    }

    /// A video position (encoded pixels, continuous) on the canvas.
    pub fn video_to_canvas(&self, x: f64, y: f64) -> (f64, f64) {
        let (x, y, _) = self.place(x, y);
        (x, y)
    }

    /// Like [`video_to_canvas`](Self::video_to_canvas), with how much the
    /// tilt enlarges things there.
    pub fn place(&self, x: f64, y: f64) -> (f64, f64, f64) {
        let s = self.scale();
        let (left, top) = (
            self.crop.x * f64::from(self.video.width),
            self.crop.y * f64::from(self.video.height),
        );
        let (x, y) = (self.content.x + (x - left) * s, self.content.y + (y - top) * s);
        if self.tilt == [0.0; 2] {
            return (x, y, 1.0);
        }
        self.tilted().apply(x, y)
    }

    /// From the canvas as laid out to the canvas as seen.
    fn tilted(&self) -> Projection {
        let (w, h) = (f64::from(self.canvas.width), f64::from(self.canvas.height));
        let eye = EYE * w.hypot(h).max(1.0);
        Projection::turn(self.tilt, (w / 2.0, h / 2.0), eye)
    }

    /// From the canvas as seen to the canvas as laid out.
    pub fn canvas_to_flat(&self) -> Projection {
        if self.tilt == [0.0; 2] {
            return Projection([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        }
        self.tilted().inverse()
    }

    /// From the canvas as seen to fractions of `content`.
    pub fn canvas_to_fraction(&self) -> Projection {
        let c = &self.content;
        let (w, h) = (c.width.max(1e-6), c.height.max(1e-6));
        self.canvas_to_flat().then(&Projection([
            [1.0 / w, 0.0, -c.x / w],
            [0.0, 1.0 / h, -c.y / h],
            [0.0, 0.0, 1.0],
        ]))
    }

    /// The corners of what is seen of the video, on the canvas.
    pub fn corners(&self) -> [(f64, f64); 4] {
        let (w, h) = (f64::from(self.video.width), f64::from(self.video.height));
        let (left, top) = (self.crop.x * w, self.crop.y * h);
        let (right, bottom) = (left + self.crop.width * w, top + self.crop.height * h);
        [(left, top), (right, top), (left, bottom), (right, bottom)].map(|(x, y)| self.video_to_canvas(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(padding: f64, corner_radius: f64) -> Frame {
        Frame {
            padding,
            corner_radius,
            ..Frame::default()
        }
    }

    #[test]
    fn no_padding_is_one_to_one() {
        let l = Layout::new(
            PhysicalSize::new(640, 360),
            PhysicalSize::new(640, 360),
            &frame(0.0, 0.0),
        );
        assert_eq!(
            l.content,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 640.0,
                height: 360.0
            }
        );
        assert_eq!(l.video_to_canvas(12.5, 3.0), (12.5, 3.0));
    }

    #[test]
    fn a_tilted_video_maps_there_and_back() {
        let l = Layout::new(
            PhysicalSize::new(1600, 900),
            PhysicalSize::new(1920, 1080),
            &frame(0.05, 0.0),
        );
        let tilted = l.with_view(&View {
            scale: 1.5,
            pan: [0.3, -0.4],
            tilt: [0.8, -0.5],
        });
        let back = tilted.canvas_to_fraction();
        for (x, y) in [(0.0, 0.0), (1920.0, 0.0), (700.0, 900.0), (1920.0, 1080.0)] {
            let (cx, cy) = tilted.video_to_canvas(x, y);
            let (u, v, _) = back.apply(cx, cy);
            assert!((u * 1920.0 - x).abs() < 1e-6 && (v * 1080.0 - y).abs() < 1e-6);
        }
        // The right side comes closer: it is taller.
        let turned = l.with_view(&View {
            tilt: [1.0, 0.0],
            ..View::WHOLE
        });
        let [a, b, c, d] = turned.corners();
        assert!(d.1 - b.1 > c.1 - a.1 + 20.0, "{:?}", turned.corners());
        assert!(turned.place(1920.0, 540.0).2 > 1.0 && turned.place(0.0, 540.0).2 < 1.0);
        // The middle of the canvas does not move.
        let (x, y) = turned.video_to_canvas(960.0, 540.0);
        assert!((x - 800.0).abs() < 1e-9 && (y - 450.0).abs() < 1e-9);
    }

    #[test]
    fn a_portrait_canvas_can_be_covered() {
        let (canvas, video) = (PhysicalSize::new(1080, 1920), PhysicalSize::new(1920, 1080));
        let l = Layout::cover(canvas, video, &frame(0.0, 0.0), [0.5, 0.5]);
        assert!((l.crop.width - 0.316_406_25).abs() < 1e-9 && l.crop.height == 1.0);
        assert!((l.scale() - 1920.0 / 1080.0).abs() < 1e-9);
        let (x, y) = l.video_to_canvas(960.0, 540.0);
        assert!((x - 540.0).abs() < 1e-6 && (y - 960.0).abs() < 1e-6);
        // Never beyond the video's edge.
        assert_eq!(Layout::cover(canvas, video, &frame(0.0, 0.0), [0.0, 0.5]).crop.x, 0.0);
        let glass = l.magnified(2.0, (540.0, 960.0));
        let (x, y) = glass.video_to_canvas(960.0, 540.0);
        assert!((x - 540.0).abs() < 1e-6 && (y - 960.0).abs() < 1e-6);
        assert!((glass.scale() / l.scale() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn padding_and_fit_on_a_portrait_canvas() {
        // 1080x1920 canvas, 5 % padding (54 px), 16:9 video: fitted to the width.
        let l = Layout::new(
            PhysicalSize::new(1080, 1920),
            PhysicalSize::new(1920, 1080),
            &frame(0.05, 0.02),
        );
        assert!((l.content.width - 972.0).abs() < 1e-9);
        assert!((l.content.x - 54.0).abs() < 1e-9);
        assert!((l.content.y - (1920.0 - 546.75) / 2.0).abs() < 1e-9);
        assert!((l.scale() - 972.0 / 1920.0).abs() < 1e-12);
        assert!((l.corner_radius - 21.6).abs() < 1e-9);
    }
}
