//! `Windows.Media.Ocr`, part of Windows 10 and later.

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

use crate::{Area, Line, PrivacyError, Word};

/// Pictures are enlarged up to this width: small text is read much better.
const WIDTH: u32 = 3840;

#[derive(Debug)]
pub(super) struct Engine {
    engine: OcrEngine,
    largest: u32,
}

#[expect(clippy::needless_pass_by_value, reason = "for `map_err`")]
fn os(e: windows::core::Error) -> PrivacyError {
    PrivacyError::Os(e.to_string())
}

impl Engine {
    pub(super) fn new() -> Result<Self, PrivacyError> {
        // SAFETY: plain call. It fails when the thread already has another
        // kind of apartment, which works too; it ends with the thread.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        Ok(Self {
            engine: OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| PrivacyError::NoLanguage)?,
            largest: OcrEngine::MaxImageDimension().map_err(os)?,
        })
    }

    pub(super) fn read(&self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<Line>, PrivacyError> {
        let times = (WIDTH / width).clamp(1, 2);
        if width * times > self.largest || height * times > self.largest {
            return Err(PrivacyError::Os("the picture is too large".into()));
        }
        let (wide, high) = (width * times, height * times);
        let grey = enlarged(rgba, width as usize, times as usize);
        let writer = DataWriter::new().map_err(os)?;
        writer.WriteBytes(&grey).map_err(os)?;
        let buffer = writer.DetachBuffer().map_err(os)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &buffer,
            BitmapPixelFormat::Gray8,
            wide.cast_signed(),
            high.cast_signed(),
        )
        .map_err(os)?;
        let result = self
            .engine
            .RecognizeAsync(&bitmap)
            .and_then(|found| found.join())
            .map_err(os)?;
        let mut lines = Vec::new();
        for line in result.Lines().map_err(os)? {
            let mut words = Line::new();
            for word in line.Words().map_err(os)? {
                let r = word.BoundingRect().map_err(os)?;
                let part = |v: f32, whole: u32| (f64::from(v) / f64::from(whole)).clamp(0.0, 1.0);
                words.push(Word {
                    text: word.Text().map_err(os)?.to_string_lossy(),
                    area: Area([
                        part(r.X, wide),
                        part(r.Y, high),
                        part(r.X + r.Width, wide),
                        part(r.Y + r.Height, high),
                    ]),
                });
            }
            lines.push(words);
        }
        Ok(lines)
    }
}

/// In shades of grey, `times` (1 or 2) as large.
fn enlarged(rgba: &[u8], width: usize, times: usize) -> Vec<u8> {
    let grey = super::grey(rgba);
    if times < 2 {
        return grey;
    }
    let rows = grey.len() / width;
    let mut large = Vec::with_capacity(grey.len() * 4);
    for y in 0..rows * 2 {
        // Between the two rows and columns around it.
        let top = &grey[y / 2 * width..][..width];
        let bottom = &grey[(y / 2 + y % 2).min(rows - 1) * width..][..width];
        for x in 0..width {
            let next = (x + 1).min(width - 1);
            let [a, b, c, d] = [top[x], top[next], bottom[x], bottom[next]].map(u32::from);
            large.push(((a + c) / 2) as u8);
            large.push(((a + b + c + d) / 4) as u8);
        }
    }
    large
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_twice_as_large_keeps_its_shades() {
        let rgba = [
            [0, 0, 0, 255],
            [200, 200, 200, 255],
            [100, 100, 100, 255],
            [100, 100, 100, 255],
        ]
        .concat();
        let large = enlarged(&rgba, 2, 2);
        assert_eq!(large.len(), 16);
        assert_eq!((large[0], large[1]), (0, 100));
        assert_eq!(&large[12..], [100; 4]);
        assert_eq!(enlarged(&rgba, 2, 1).len(), 4);
    }

    #[test]
    fn an_empty_picture_has_no_words() {
        // Some computers have no language to read with.
        let Ok(engine) = Engine::new() else { return };
        assert!(engine.read(&vec![255; 320 * 200 * 4], 320, 200).unwrap().is_empty());
    }
}
