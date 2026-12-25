//! Text drawn on the video: keyboard shortcuts as key caps, captions.

use std::collections::HashMap;
use std::sync::Arc;

use cosmic_text::{Align, Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};

use crate::cursor_art::CursorImage;

/// Images kept before starting over.
const MAX_IMAGES: usize = 64;
/// Of the text, in parts of its size.
const LINE: f32 = 1.3;
/// The first one the machine has is used: the "sans serif" a bare Linux names may not be installed, and
/// any font at all then takes its place.
const FAMILIES: &[&str] = &[
    "Segoe UI",
    "Helvetica Neue",
    "Inter",
    "Adwaita Sans",
    "Cantarell",
    "Noto Sans",
    "Ubuntu Sans",
    "Ubuntu",
    "Open Sans",
    "DejaVu Sans",
    "Liberation Sans",
];

struct Fonts {
    system: FontSystem,
    cache: SwashCache,
    family: Family<'static>,
}

impl Fonts {
    fn load() -> Self {
        let system = FontSystem::new();
        let installed = |name: &str| {
            let mut faces = system.db().faces();
            faces.any(|face| face.families.iter().any(|(family, _)| family == name))
        };
        let family = FAMILIES
            .iter()
            .find(|name| installed(name))
            .map_or(Family::SansSerif, |name| Family::Name(name));
        Self {
            system,
            cache: SwashCache::new(),
            family,
        }
    }
}

/// Draws texts, and remembers the last ones.
#[derive(Default)]
pub struct Typesetter {
    /// Reading the system's fonts takes a moment: only when needed.
    fonts: Option<Box<Fonts>>,
    images: HashMap<Key, Arc<CursorImage>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Caps(Vec<String>, u32),
    /// Words and their opacity (percent), text size, widest line.
    Caption(Vec<(String, u8)>, u32, u32),
}

impl std::fmt::Debug for Typesetter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typesetter")
            .field("images", &self.images.len())
            .finish_non_exhaustive()
    }
}

/// How much a text covers each pixel.
struct Ink {
    width: usize,
    height: usize,
    alpha: Vec<f32>,
}

impl Typesetter {
    /// `keys` as key caps next to each other, their text `size` pixels tall.
    pub fn key_caps(&mut self, keys: &[String], size: u32) -> Arc<CursorImage> {
        self.kept(Key::Caps(keys.to_vec(), size), |this| {
            let em = size as f32;
            let inks: Vec<Ink> = keys
                .iter()
                .map(|k| this.ink(&[(k.as_str(), 100)], em, f32::MAX))
                .collect();
            let (pad, gap) = (pixels(em * 0.62), pixels(em * 0.28));
            let height = pixels(em * 1.95);
            let widths: Vec<usize> = inks.iter().map(|i| (i.width + 2 * pad).max(height)).collect();
            let total = widths.iter().sum::<usize>() + gap * inks.len().saturating_sub(1);
            let mut image = Painter::new(total, height);
            let mut x = 0;
            for (ink, width) in inks.iter().zip(&widths) {
                let cap = [x as f32, 0.0, *width as f32, height as f32];
                image.rounded(cap, em * 0.5, [0.055, 0.055, 0.065], 0.88);
                image.text(ink, x + (width - ink.width) / 2, (height - ink.height) / 2);
                x += width + gap;
            }
            image.finish()
        })
    }

    /// `words` on one or more centred lines at most `widest` pixels wide, on
    /// a dark plate. Each word has its opacity in percent.
    pub fn caption(&mut self, words: &[(String, u8)], size: u32, widest: u32) -> Arc<CursorImage> {
        self.kept(Key::Caption(words.to_vec(), size, widest), |this| {
            let em = size as f32;
            let spans: Vec<(&str, u8)> = words.iter().map(|(w, o)| (w.as_str(), *o)).collect();
            let ink = this.ink(&spans, em, widest as f32);
            let (across, down) = (pixels(em * 0.5), pixels(em * 0.26));
            let mut image = Painter::new(ink.width + 2 * across, ink.height + 2 * down);
            let plate = [0.0, 0.0, image.width as f32, image.height as f32];
            image.rounded(plate, em * 0.36, [0.0, 0.0, 0.0], 0.93);
            image.text(&ink, across, down);
            image.finish()
        })
    }

    fn kept(&mut self, key: Key, draw: impl FnOnce(&mut Self) -> CursorImage) -> Arc<CursorImage> {
        if let Some(image) = self.images.get(&key) {
            return Arc::clone(image);
        }
        let image = Arc::new(draw(self));
        if self.images.len() >= MAX_IMAGES {
            self.images.clear();
        }
        self.images.insert(key, Arc::clone(&image));
        image
    }

    fn ink(&mut self, words: &[(&str, u8)], em: f32, widest: f32) -> Ink {
        let Fonts {
            system: fonts,
            cache,
            family,
        } = &mut **self.fonts.get_or_insert_with(|| Box::new(Fonts::load()));
        let attrs = Attrs::new().family(*family).weight(Weight::SEMIBOLD);
        let mut buffer = Buffer::new(fonts, Metrics::new(em, em * LINE));
        let spans: Vec<(String, u8)> = words
            .iter()
            .enumerate()
            .map(|(i, (word, opacity))| (format!("{}{word}", if i == 0 { "" } else { " " }), *opacity))
            .collect();
        let mut lay_out = |width: Option<f32>, align| {
            buffer.set_size(width, None);
            buffer.set_rich_text(
                spans.iter().map(|(text, opacity)| {
                    let alpha = u8::try_from(u16::from(*opacity).min(100) * 255 / 100).unwrap_or(u8::MAX);
                    (text.as_str(), attrs.clone().color(Color::rgba(255, 255, 255, alpha)))
                }),
                &attrs,
                Shaping::Advanced,
                align,
            );
            buffer.shape_until_scroll(fonts, false);
            let runs = buffer.layout_runs();
            runs.fold((0.0_f32, 0.0_f32), |(w, h), r| {
                (w.max(r.line_w), h.max(r.line_top + r.line_height))
            })
        };
        let limit = (widest < f32::MAX).then_some(widest);
        let (width, _) = lay_out(limit, None);
        // Again at the width it took, to centre its lines in it.
        let width = width.ceil() + 1.0;
        let (_, height) = lay_out(Some(width), Some(Align::Center));
        let (width, height) = (pixels(width), pixels(height).max(1));
        let mut alpha = vec![0.0; width * height];
        buffer.draw(fonts, cache, Color::rgb(255, 255, 255), |x, y, w, h, color| {
            for y in y..y.saturating_add_unsigned(h) {
                for x in x..x.saturating_add_unsigned(w) {
                    if let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y))
                        && x < width
                        && y < height
                    {
                        let a: &mut f32 = &mut alpha[y * width + x];
                        *a = a.max(f32::from(color.a()) / 255.0);
                    }
                }
            }
        });
        Ink { width, height, alpha }
    }
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "small positive lengths"
)]
fn pixels(length: f32) -> usize {
    length.ceil().clamp(0.0, 16_384.0) as usize
}

/// Premultiplied linear-light pixels.
struct Painter {
    width: usize,
    height: usize,
    pixels: Vec<[f32; 4]>,
}

impl Painter {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            pixels: vec![[0.0; 4]; width * height],
        }
    }

    fn over(&mut self, x: usize, y: usize, color: [f32; 3], alpha: f32) {
        let p = &mut self.pixels[y * self.width + x];
        for (p, c) in p.iter_mut().zip([color[0], color[1], color[2], 1.0]) {
            *p = c * alpha + *p * (1.0 - alpha);
        }
    }

    /// A rounded box (x, y, width, height) of a linear-light colour.
    fn rounded(&mut self, [x, y, w, h]: [f32; 4], radius: f32, color: [f32; 3], alpha: f32) {
        let radius = radius.min(w / 2.0).min(h / 2.0);
        for row in pixels(y)..pixels(y + h).min(self.height) {
            for column in pixels(x)..pixels(x + w).min(self.width) {
                let distance = |at: usize, start: f32, length: f32| {
                    ((at as f32 + 0.5 - start - length / 2.0).abs() - length / 2.0 + radius).max(0.0)
                };
                let d = distance(column, x, w).hypot(distance(row, y, h)) - radius;
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.over(column, row, color, alpha * coverage);
                }
            }
        }
    }

    fn text(&mut self, ink: &Ink, left: usize, top: usize) {
        for y in 0..ink.height.min(self.height.saturating_sub(top)) {
            for x in 0..ink.width.min(self.width.saturating_sub(left)) {
                let alpha = ink.alpha[y * ink.width + x];
                if alpha > 0.0 {
                    // Light text on dark looks thin when blended in linear light.
                    self.over(left + x, top + y, [1.0; 3], alpha.powf(0.8));
                }
            }
        }
    }

    fn finish(self) -> CursorImage {
        CursorImage {
            width: u32::try_from(self.width).unwrap_or(1),
            height: u32::try_from(self.height).unwrap_or(1),
            pixels: self.pixels,
            hotspot: [0.0; 2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_become_images_once() {
        let mut set = Typesetter::default();
        let keys = ["Ctrl".to_owned(), "S".to_owned()];
        let caps = set.key_caps(&keys, 32);
        assert!(
            caps.width > caps.height && caps.height == 63,
            "{}x{}",
            caps.width,
            caps.height
        );
        assert!(Arc::ptr_eq(&caps, &set.key_caps(&keys, 32)));
        // Between the two caps nothing is drawn; the corner is round.
        assert_eq!(caps.pixels[0][3], 0.0);
        let words: Vec<(String, u8)> = ["one", "two", "three", "four", "five"]
            .map(|w| (w.to_owned(), 100))
            .into();
        let (line, lines) = (set.caption(&words, 32, 4000), set.caption(&words, 32, 150));
        assert!(lines.width < line.width && lines.height > line.height);
        // On a machine without any font there is only the plate.
        let faint: Vec<_> = words.iter().map(|(w, _)| (w.clone(), 30)).collect();
        let brightest = |image: &CursorImage| image.pixels.iter().map(|p| p[0]).fold(0.0, f32::max);
        assert!(brightest(&set.caption(&faint, 32, 4000)) <= brightest(&line));
    }
}
