//! Recognises the standard pointers. A Wayland desktop sends their picture
//! without their name: it is looked up among the installed cursor themes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use br_platform::PointerShape;
use br_project::tracks::CursorKind;

use crate::x11::cursor_kind;

/// Theme files are small; what is larger is something else.
const MAX_FILE: u64 = 16 * 1024 * 1024;

/// A picture without its transparent border.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Trimmed {
    width: usize,
    rgba: Vec<u8>,
}

#[derive(Debug, Default)]
pub(super) struct Theme(HashMap<Trimmed, CursorKind>);

/// Read once: it takes a moment.
pub(super) static INSTALLED: LazyLock<Theme> = LazyLock::new(|| Theme::of(&icon_dirs()));

impl Theme {
    fn of(dirs: &[PathBuf]) -> Self {
        let mut known = HashMap::new();
        // Most names of a theme are links to a few files.
        let mut read = HashSet::new();
        let themes = dirs
            .iter()
            .flat_map(|dir| entries(dir))
            .map(|theme| theme.join("cursors"));
        for path in themes.flat_map(|cursors| entries(&cursors)) {
            let kind = path
                .file_name()
                .map_or(CursorKind::Custom, |n| cursor_kind(&n.to_string_lossy()));
            let Ok(file) = path.canonicalize() else { continue };
            if kind == CursorKind::Custom || !read.insert(file.clone()) {
                continue;
            }
            if std::fs::metadata(&file).is_ok_and(|m| m.is_file() && m.len() <= MAX_FILE)
                && let Ok(content) = std::fs::read(&file)
            {
                for image in xcursor::parser::parse_xcursor(&content).unwrap_or_default() {
                    if let Some(picture) = trim(&image.pixels_rgba, image.width as usize) {
                        known.entry(picture).or_insert(kind);
                    }
                }
            }
        }
        Self(known)
    }

    pub(super) fn kind_of(&self, shape: &PointerShape) -> CursorKind {
        trim(&shape.rgba, shape.width as usize)
            .and_then(|picture| self.0.get(&picture).copied())
            .unwrap_or(CursorKind::Custom)
    }
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    // The same answer every time.
    paths.sort_unstable();
    paths
}

fn icon_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let shared = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let shared = if shared.is_empty() {
        "/usr/local/share:/usr/share"
    } else {
        &shared
    };
    home.iter()
        .flat_map(|home| [home.join(".icons"), home.join(".local/share/icons")])
        .chain(shared.split(':').map(|dir| Path::new(dir).join("icons")))
        .collect()
}

fn trim(rgba: &[u8], width: usize) -> Option<Trimmed> {
    let (pixels, _) = rgba.as_chunks::<4>();
    if width == 0 {
        return None;
    }
    let seen = |i: usize| pixels[i][3] != 0;
    let inked = (0..pixels.len()).filter(|&i| seen(i));
    let (mut left, mut right, mut top, mut bottom) = (usize::MAX, 0, usize::MAX, 0);
    for i in inked {
        (left, right) = (left.min(i % width), right.max(i % width));
        (top, bottom) = (top.min(i / width), bottom.max(i / width));
    }
    if left > right {
        return None;
    }
    let rgba = (top..=bottom)
        .flat_map(|y| &pixels[y * width + left..=y * width + right])
        .flatten()
        .copied()
        .collect();
    Some(Trimmed {
        width: right - left + 1,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borders_do_not_count() {
        let ink = [9, 8, 7, 255];
        let none = [0; 4];
        let small = trim(&[ink, ink].concat(), 2);
        let large = trim(&[none, none, none, none, none, ink, ink, none, none].concat(), 3);
        assert!(small.is_some());
        assert_eq!(small, trim(&[none, none, none, none, ink, ink].concat(), 3));
        assert_ne!(small, large, "the two pixels are not on the same row");
        assert_eq!(trim(&none, 1), None);
    }
}
