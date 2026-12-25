//! The cursor shapes of a segment, and the cursor layer of a frame.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use br_core::MediaTime;
use br_project::schema::{CursorPack, CursorStyle};
use br_project::tracks::{CursorIndex, CursorKind};

use crate::RenderError;
use crate::compositor::CursorDraw;
use crate::cursor::CursorTrack;
use crate::cursor_art::{CursorImage, DESIGN_SIZE, VectorCursor};
use crate::layout::Layout;
use crate::mapping::CaptureMapping;

/// Vector cursors are drawn at most this large (canvas pixels).
const MAX_RASTER: u32 = 512;

/// About a frame: a pointer that does not move within it is still.
const FRAME_NS: i64 = 16_000_000;

/// Rasters kept before starting over (dragging the size slider makes many).
const MAX_RASTERS: usize = 64;

#[derive(Debug)]
struct Shape {
    kind: CursorKind,
    /// The captured bitmap, one image pixel per physical pixel.
    bitmap: Option<Arc<CursorImage>>,
    /// Physical size of the 32-unit design box: the captured bitmap's width
    /// when there is one (it reflects the user's cursor size setting), else
    /// 32 times the display scale.
    box_px: f64,
}

#[derive(Debug)]
pub struct CursorSet {
    shapes: HashMap<u16, Shape>,
    rasters: Mutex<HashMap<(u16, u32, CursorPack), Arc<CursorImage>>>,
}

/// Half the time over which the speed that makes the cursor lean is measured
/// (ns), the speed it ignores and the one it is three quarters over at (video
/// widths per second), and how far it can lean (radians).
const LEAN_TIME: i64 = 80_000_000;
const LEAN_FROM: f64 = 0.18;
const LEAN_SPEED: f64 = 0.8;
const MAX_LEAN: f64 = 0.62;

/// How far the pointer leans at `time`, 1 being the most: into where it goes,
/// like something held at its tip.
fn lean(time: MediaTime, track: &CursorTrack, mapping: &CaptureMapping, smoothing: f64) -> f64 {
    let x = |t: i64| {
        let t = MediaTime::from_nanos(t);
        let p = track.smoothed(t, smoothing)?;
        Some(mapping.to_video(t, p.x, p.y).x)
    };
    let t = time.as_nanos();
    let (Some(a), Some(b)) = (x(t - LEAN_TIME), x(t + LEAN_TIME)) else {
        return 0.0;
    };
    #[expect(clippy::cast_precision_loss, reason = "a short time")]
    let seconds = 2.0 * LEAN_TIME as f64 / 1e9;
    let speed = (b - a) / f64::from(mapping.encoded_size().width.max(1)) / seconds;
    ((speed.abs() - LEAN_FROM).max(0.0) / LEAN_SPEED).tanh().copysign(speed)
}

impl CursorSet {
    /// Whether the cursor points with a tip, and can lean.
    fn has_tip(&self, id: u16) -> bool {
        self.shapes
            .get(&id)
            .is_some_and(|s| matches!(s.kind, CursorKind::Arrow | CursorKind::Pointer))
    }

    /// Loads the shapes of `index`; bitmap paths are relative to `bundle_root`.
    /// A shape whose bitmap cannot be read is drawn from our art, or skipped
    /// with a warning (it is not drawn) rather than failing the whole segment.
    pub fn load(index: &CursorIndex, bundle_root: &Path) -> Self {
        let mut shapes = HashMap::new();
        for shape in &index.cursors {
            let bitmap = shape.image.as_ref().and_then(|path| {
                let file = bundle_root.join(path.as_str());
                std::fs::read(&file)
                    .map_err(|e| RenderError::Image(format!("{}: {e}", file.display())))
                    .and_then(|bytes| CursorImage::from_png(&bytes, shape.hotspot))
                    .inspect_err(|e| tracing::warn!("cursor {}: {e}", shape.id))
                    .ok()
                    .map(Arc::new)
            });
            if bitmap.is_none() && VectorCursor::standard(shape.kind, CursorPack::default()).is_none() {
                tracing::warn!("cursor {} ({:?}) has no usable image", shape.id, shape.kind);
                continue;
            }
            shapes.insert(
                shape.id,
                Shape {
                    kind: shape.kind,
                    box_px: bitmap
                        .as_ref()
                        .map_or(DESIGN_SIZE * shape.scale.get(), |b| f64::from(b.width)),
                    bitmap,
                },
            );
        }
        Self {
            shapes,
            rasters: Mutex::default(),
        }
    }

    /// The image for shape `id` in the style of `pack`, shown at
    /// `physical_to_canvas` canvas pixels per physical pixel, and its canvas
    /// pixels per image pixel. Vector art is drawn at the size it is shown at,
    /// or up to a fifth larger while a camera `zoom` (included in
    /// `physical_to_canvas`) changes it, so that one drawing serves many frames.
    pub fn image(
        &self,
        id: u16,
        pack: CursorPack,
        physical_to_canvas: f64,
        zoom: f64,
    ) -> Option<(Arc<CursorImage>, f64)> {
        let shape = self.shapes.get(&id)?;
        let art = VectorCursor::standard(shape.kind, pack);
        if let Some(bitmap) = &shape.bitmap
            && (pack == CursorPack::System || art.is_none())
        {
            return Some((Arc::clone(bitmap), physical_to_canvas));
        }
        let wanted = shape.box_px * physical_to_canvas;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "clamped to 1..=512"
        )]
        let size = (wanted / zoom * zoom_step(zoom))
            .round()
            .clamp(1.0, f64::from(MAX_RASTER)) as u32;
        let art = art?;
        let mut rasters = self.rasters.lock().unwrap_or_else(PoisonError::into_inner);
        if rasters.len() >= MAX_RASTERS {
            rasters.clear();
        }
        let image = rasters
            .entry((id, size, pack))
            .or_insert_with(|| Arc::new(art.raster(size)));
        Some((Arc::clone(image), wanted / f64::from(size)))
    }
}

/// `zoom` rounded up to a quarter of an octave; 1.0 stays 1.0.
fn zoom_step(zoom: f64) -> f64 {
    ((zoom.max(1.0).log2() * 4.0 - 1e-6).ceil() / 4.0).exp2()
}

/// The cursor layer at `time`: the pointer from `track`, mapped into the
/// video by `mapping`, placed on the canvas by `layout`, drawn in the pack of
/// `style`, smoothed and enlarged as it says. `None` while hidden or unused,
/// outside the captured area, or of an unknown shape.
pub fn cursor_at(
    time: MediaTime,
    track: &CursorTrack,
    mapping: &CaptureMapping,
    layout: &Layout,
    set: &CursorSet,
    style: &CursorStyle,
) -> Option<CursorDraw> {
    let opacity = style.hide_when_idle_ms.map_or(1.0, |ms| {
        track.visibility(time, MediaTime::from_nanos(i64::from(ms) * 1_000_000))
    });
    if opacity <= 0.0 {
        return None;
    }
    let pointer = track.smoothed(time, style.smoothing)?;
    let shape = pointer.shape?;
    let video = mapping.to_video(time, pointer.x, pointer.y);
    if !video.inside {
        return None;
    }
    let (image, scale) = set.image(
        shape,
        style.pack,
        video.scale * layout.scale() * style.scale,
        layout.zoom,
    )?;
    let (x, y, closer) = layout.place(video.x, video.y);
    let still = [-FRAME_NS, FRAME_NS].into_iter().all(|d| {
        track
            .smoothed(MediaTime::from_nanos(time.as_nanos() + d), style.smoothing)
            .is_some_and(|p| (p.x - pointer.x).abs() < 1e-3 && (p.y - pointer.y).abs() < 1e-3)
    });
    Some(CursorDraw {
        image,
        x,
        y,
        scale: scale * closer,
        opacity,
        motion: [0.0; 2],
        tilt: [0.0; 2],
        lean: if style.lean > 0.0 && set.has_tip(shape) {
            lean(time, track, mapping, style.smoothing) * style.lean * MAX_LEAN
        } else {
            0.0
        },
        snap: still && layout.zoom <= 1.0,
    })
}
