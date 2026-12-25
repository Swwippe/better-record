//! Cursor shapes: identification, image capture and de-duplication.
//!
//! A shape is captured once. Later sightings are resolved by handle, and new
//! handles with the same image (animated cursors, apps reloading the same
//! cursor) are resolved by image hash, so a cursor that does not change never
//! touches the disk again.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use crate::{HIDDEN_CURSOR, InputError};
use br_core::{PhysicalPoint, ScaleFactor};
use br_project::BundlePath;
use br_project::tracks::{CursorIndex, CursorKind, CursorShape};

/// What a system knows about its cursors.
pub(crate) trait CursorSource {
    /// The standard shape that `handle` is, or `Custom`.
    fn kind(&mut self, handle: usize) -> CursorKind;
    /// Its picture, if it can still be read.
    fn capture(&mut self, handle: usize) -> Option<CursorImage>;
    /// The display scale at a point, which is the scale of the pictures there.
    fn scale_at(&self, at: PhysicalPoint) -> ScaleFactor;
}

/// A captured cursor image, straight (not premultiplied) RGBA.
pub(crate) struct CursorImage {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) hotspot: [u32; 2],
    pub(crate) rgba: Vec<u8>,
}

/// From colours multiplied by the opacity (RGBA) to the ones of a PNG file.
#[cfg(unix)]
pub(crate) fn straight([r, g, b, alpha]: [u8; 4]) -> [u8; 4] {
    let [r, g, b] = [r, g, b].map(|c| {
        let v = (u32::from(c) * 255 + u32::from(alpha) / 2)
            .checked_div(alpha.into())
            .unwrap_or(0);
        u8::try_from(v).unwrap_or(u8::MAX)
    });
    [r, g, b, alpha]
}

pub(crate) struct CursorCache<S> {
    source: S,
    by_handle: HashMap<usize, u16>,
    by_image: HashMap<u64, u16>,
    index: CursorIndex,
    next_id: u16,
    /// Where PNGs go on disk, and the same directory as a bundle path.
    dir: PathBuf,
    bundle_dir: String,
    dirty: bool,
    exported: u64,
}

impl<S: CursorSource> CursorCache<S> {
    pub(crate) fn new(source: S, dir: PathBuf, bundle_dir: String) -> Self {
        Self {
            source,
            by_handle: HashMap::new(),
            by_image: HashMap::new(),
            index: CursorIndex::default(),
            next_id: 1,
            dir,
            bundle_dir,
            dirty: false,
            exported: 0,
        }
    }

    /// The id of the cursor `handle`, capturing its image the first time.
    /// `at` (the cursor position) gives the display scale of the image.
    pub(crate) fn resolve(&mut self, handle: usize, visible: bool, at: PhysicalPoint) -> Result<u16, InputError> {
        if !visible || handle == 0 {
            return Ok(HIDDEN_CURSOR);
        }
        if let Some(&id) = self.by_handle.get(&handle) {
            return Ok(id);
        }
        let kind = self.source.kind(handle);
        let Some(image) = self.source.capture(handle) else {
            // Unreadable (destroyed between poll and capture): keep the kind, no image.
            return Ok(self.register(handle, None, kind, [0, 0], at, None));
        };
        let mut hasher = DefaultHasher::new();
        (kind as u8, image.width, image.height, image.hotspot, &image.rgba).hash(&mut hasher);
        let digest = hasher.finish();
        if let Some(&id) = self.by_image.get(&digest) {
            self.by_handle.insert(handle, id);
            return Ok(id);
        }

        let id = self.next_id;
        let file = format!("{id:04}.png");
        let png = encode_png(&image)?;
        br_project::write_atomically(&self.dir.join(&file), &png)?;
        let path =
            BundlePath::new(format!("{}/{file}", self.bundle_dir)).map_err(|e| InputError::Invalid(e.to_string()))?;
        self.exported += 1;
        Ok(self.register(handle, Some(digest), kind, image.hotspot, at, Some(path)))
    }

    fn register(
        &mut self,
        handle: usize,
        digest: Option<u64>,
        kind: CursorKind,
        hotspot: [u32; 2],
        at: PhysicalPoint,
        image: Option<BundlePath>,
    ) -> u16 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1).min(HIDDEN_CURSOR - 1);
        self.by_handle.insert(handle, id);
        if let Some(d) = digest {
            self.by_image.insert(d, id);
        }
        // A custom cursor without an image would fail validation: record it as an arrow.
        let kind = if kind == CursorKind::Custom && image.is_none() {
            CursorKind::Arrow
        } else {
            kind
        };
        self.index.cursors.push(CursorShape {
            id,
            kind,
            hotspot,
            image,
            scale: self.source.scale_at(at),
        });
        self.dirty = true;
        id
    }

    /// The index, if it changed since the last call.
    pub(crate) fn take_dirty_index(&mut self) -> Option<&CursorIndex> {
        std::mem::take(&mut self.dirty).then_some(&self.index)
    }

    pub(crate) fn exported(&self) -> u64 {
        self.exported
    }

    pub(crate) fn shapes(&self) -> usize {
        self.index.cursors.len()
    }
}

fn encode_png(image: &CursorImage) -> Result<Vec<u8>, InputError> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| InputError::Invalid(e.to_string()))?;
    writer
        .write_image_data(&image.rgba)
        .map_err(|e| InputError::Invalid(e.to_string()))?;
    writer.finish().map_err(|e| InputError::Invalid(e.to_string()))?;
    Ok(out)
}
