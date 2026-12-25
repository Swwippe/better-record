//! Linux has no text recognition of its own: `ocrs` reads, on the processor,
//! with the models of [`crate::model`].

use ocrs::{ImageSource, OcrEngine, OcrEngineParams, TextItem};
use rten_imageproc::{RectF, RotatedRect};
use rten_tensor::prelude::*;

use crate::{Area, Line, PrivacyError, Word, model};

/// What the model that finds the words looks at. It shrinks larger pictures,
/// where small text is lost: they are given to it in tiles.
const TILE: (usize, usize) = (600, 800);
/// Shared by neighbouring tiles.
const OVERLAP: usize = 120;
/// How sure the model must be that a pixel is in a text. The flat colours of
/// a screen are about 0.2 for it, which is the limit that `ocrs` has.
const SURE: f32 = 0.5;
/// Fewer pixels than this are no word.
const SMALLEST: usize = 10;
/// Added around the words, in pixels, and above and below in parts of their
/// height.
const MARGIN: f32 = 3.0;
const TALLER: f32 = 0.35;

pub(super) struct Engine(OcrEngine);

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Engine")
    }
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
fn failed(e: impl ToString) -> PrivacyError {
    PrivacyError::Os(e.to_string())
}

impl Engine {
    /// Downloads the models the first time.
    pub(super) fn new() -> Result<Self, PrivacyError> {
        let (detection, recognition) = model::load()?;
        let params = OcrEngineParams {
            detection_model: Some(rten::Model::load(detection).map_err(failed)?),
            recognition_model: Some(rten::Model::load(recognition).map_err(failed)?),
            ..Default::default()
        };
        Ok(Self(OcrEngine::new(params).map_err(failed)?))
    }

    pub(super) fn read(&self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<Line>, PrivacyError> {
        let (wide, high) = (width as usize, height as usize);
        let grey = super::grey(rgba);
        // Where the model sees text; the tiles agree where they overlap.
        let mut text = vec![false; grey.len()];
        for top in starts(high, TILE.1) {
            for left in starts(wide, TILE.0) {
                let (w, h) = (TILE.0.min(wide - left), TILE.1.min(high - top));
                let tile: Vec<u8> = grey
                    .chunks_exact(wide)
                    .skip(top)
                    .take(h)
                    .flat_map(|row| &row[left..left + w])
                    .copied()
                    .collect();
                let tile = self.prepare(&tile, w, h)?;
                let seen = self.0.detect_text_pixels(&tile).map_err(failed)?;
                for (i, sure) in seen.iter().enumerate() {
                    text[(top + i / w) * wide + left + i % w] |= *sure > SURE;
                }
            }
        }
        let lines: Vec<_> = lines(words(text, wide))
            .into_iter()
            .map(|[l, t, r, b]| vec![RotatedRect::from_rect(RectF::from_tlbr(t, l, b, r))])
            .collect();
        let whole = self.prepare(&grey, wide, high)?;
        let lines = self.0.recognize_text(&whole, &lines).map_err(failed)?;
        let part = |v: i32, whole: u32| (f64::from(v) / f64::from(whole)).clamp(0.0, 1.0);
        Ok(lines
            .iter()
            .flatten()
            .map(|line| {
                line.words()
                    .map(|word| {
                        let r = word.bounding_rect();
                        Word {
                            text: word.to_string(),
                            area: Area([
                                part(r.left(), width),
                                part(r.top(), height),
                                part(r.right(), width),
                                part(r.bottom(), height),
                            ]),
                        }
                    })
                    .collect()
            })
            .collect())
    }

    fn prepare(&self, grey: &[u8], width: usize, height: usize) -> Result<ocrs::OcrInput, PrivacyError> {
        let size = (width as u32, height as u32);
        let source = ImageSource::from_bytes(grey, size).map_err(failed)?;
        self.0.prepare_input(source).map_err(failed)
    }
}

/// Where the tiles start, the last one ending where the picture does.
fn starts(whole: usize, tile: usize) -> Vec<usize> {
    let last = whole.saturating_sub(tile);
    let mut starts: Vec<_> = (0..last).step_by(tile - OVERLAP).collect();
    starts.push(last);
    starts
}

/// The rectangles around what touches in `text`, whose rows are `wide`.
fn words(mut text: Vec<bool>, wide: usize) -> Vec<[f32; 4]> {
    let high = text.len() / wide;
    let mut words = Vec::new();
    let mut next = Vec::new();
    for first in 0..text.len() {
        if !std::mem::take(&mut text[first]) {
            continue;
        }
        let mut count = 0;
        let (mut left, mut top, mut right, mut bottom) = (wide, high, 0, 0);
        next.push(first);
        while let Some(at) = next.pop() {
            let (x, y) = (at % wide, at / wide);
            count += 1;
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
            let around = [
                (x > 0).then(|| at - 1),
                (x + 1 < wide).then_some(at + 1),
                at.checked_sub(wide),
                (y + 1 < high).then_some(at + wide),
            ];
            for near in around.into_iter().flatten() {
                if std::mem::take(&mut text[near]) {
                    next.push(near);
                }
            }
        }
        if count >= SMALLEST {
            // The model marks the middle of the letters.
            let around = MARGIN.max((bottom - top) as f32 * TALLER);
            words.push([
                (left as f32 - MARGIN).max(0.0),
                (top as f32 - around).max(0.0),
                (right as f32 + MARGIN).min(wide as f32),
                (bottom as f32 + around).min(high as f32),
            ]);
        }
    }
    words
}

/// The words that follow each other become one. What `ocrs` has for this can
/// put the end of a word on a line of its own, and it would not be hidden.
fn lines(words: Vec<[f32; 4]>) -> Vec<[f32; 4]> {
    let mut lines: Vec<[f32; 4]> = Vec::new();
    for mut line in words {
        // Growing, it can reach others.
        while let Some(i) = lines.iter().position(|l| follow(*l, line)) {
            let [a, b, c, d] = lines.swap_remove(i);
            line = [a.min(line[0]), b.min(line[1]), c.max(line[2]), d.max(line[3])];
        }
        lines.push(line);
    }
    lines
}

/// Whether they are at the same height, with no more than a space between, or
/// a digit that was not seen.
fn follow(a: [f32; 4], b: [f32; 4]) -> bool {
    let small = (a[3] - a[1]).min(b[3] - b[1]);
    let apart = a[0].max(b[0]) - a[2].min(b[2]);
    let shared = a[3].min(b[3]) - a[1].max(b[1]);
    apart < 1.5 * small && shared > 0.5 * small
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_picture() {
        assert_eq!(starts(400, 600), [0]);
        assert_eq!(starts(600, 600), [0]);
        assert_eq!(starts(1920, 600), [0, 480, 960, 1320]);
        assert_eq!(starts(1080, 800), [0, 280]);
    }

    #[test]
    fn what_touches_is_a_word() {
        let mut text = vec![false; 100 * 60];
        let mut fill = |x: std::ops::Range<usize>, y: std::ops::Range<usize>| {
            for y in y {
                text[y * 100..][x.clone()].fill(true);
            }
        };
        fill(20..50, 20..30);
        // Another one next to it, down to the corner.
        fill(52..100, 25..60);
        // Too small.
        fill(5..8, 5..8);
        let around = 10.0 * TALLER;
        assert_eq!(
            words(text, 100),
            [
                [
                    20.0 - MARGIN,
                    20.0 - around.max(MARGIN),
                    50.0 + MARGIN,
                    30.0 + around.max(MARGIN)
                ],
                [52.0 - MARGIN, 25.0 - 35.0 * TALLER, 100.0, 60.0],
            ]
        );
    }

    #[test]
    fn words_of_a_line_are_together() {
        let found = lines(vec![
            [10.0, 10.0, 60.0, 30.0],
            [90.0, 12.0, 120.0, 30.0],
            // The line below touches it a little.
            [10.0, 28.0, 60.0, 48.0],
            // Another column.
            [160.0, 10.0, 200.0, 30.0],
            // Between the first two.
            [62.0, 11.0, 85.0, 29.0],
        ]);
        assert_eq!(
            found,
            [
                [160.0, 10.0, 200.0, 30.0],
                [10.0, 28.0, 60.0, 48.0],
                [10.0, 10.0, 120.0, 30.0]
            ]
        );
    }
}
