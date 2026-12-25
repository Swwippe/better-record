//! The words of a picture, by the text recognition of the system where it
//! has one.

use crate::{Line, PrivacyError};

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

#[derive(Debug)]
pub struct Reader(system::Engine);

impl Reader {
    /// What is downloaded the first time, in megabytes: 0 where the system
    /// can read by itself.
    #[cfg(target_os = "linux")]
    pub const DOWNLOAD_MB: u32 = crate::model::DOWNLOAD_MB;
    #[cfg(not(target_os = "linux"))]
    pub const DOWNLOAD_MB: u32 = 0;

    pub fn new() -> Result<Self, PrivacyError> {
        system::Engine::new().map(Self)
    }

    /// The lines of an RGBA picture.
    pub fn read(&self, rgba: &[u8], width: u32, height: u32) -> Result<Vec<Line>, PrivacyError> {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            return Err(PrivacyError::Os("the picture has another size".into()));
        }
        self.0.read(rgba, width, height)
    }
}

/// The shades of grey of an RGBA picture.
#[cfg(not(target_os = "macos"))]
fn grey(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|p| ((u32::from(p[0]) * 77 + u32::from(p[1]) * 150 + u32::from(p[2]) * 29) >> 8) as u8)
        .collect()
}

/// The words of `text`, with the start and the length of each in UTF-16
/// units, as macOS counts.
#[cfg(any(target_os = "macos", test))]
fn split(text: &str) -> Vec<(String, usize, usize)> {
    let mut words: Vec<(String, usize, usize)> = Vec::new();
    let (mut at, mut inside) = (0, false);
    for c in text.chars() {
        let long = c.len_utf16();
        if c.is_whitespace() {
            inside = false;
        } else if let Some(last) = words.last_mut().filter(|_| inside) {
            last.0.push(c);
            last.2 += long;
        } else {
            words.push((c.into(), at, long));
            inside = true;
        }
        at += long;
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_have_their_place_in_utf16() {
        let word = |t: &str, a, b| (t.to_owned(), a, b);
        assert_eq!(split(" a\u{1F600}b  é "), [word("a\u{1F600}b", 1, 4), word("é", 7, 1)]);
        assert!(split("  ").is_empty());
    }
}
