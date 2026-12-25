use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A file path inside a bundle, as stored in `project.json`: relative, with
/// `/` separators, e.g. `seg_000/screen.mp4`.
///
/// Project files may come from anywhere, so the format is strict enough that
/// a path can never escape the bundle or mean different things on different
/// OSes: no absolute paths, drive letters, `..`, `.`, empty components,
/// backslashes, colons, control characters, trailing dots or spaces, or
/// Windows device names.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct BundlePath(String);

const MAX_LEN: usize = 512;
const FORBIDDEN: &[char] = &['\\', ':', '*', '?', '"', '<', '>', '|'];
const WINDOWS_DEVICES: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

impl BundlePath {
    pub fn new(path: impl Into<String>) -> Result<Self, InvalidBundlePath> {
        let path = path.into();
        match check(&path) {
            Ok(()) => Ok(Self(path)),
            Err(reason) => Err(InvalidBundlePath { path, reason }),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path on disk under `root`.
    pub fn resolve(&self, root: &Path) -> PathBuf {
        self.0.split('/').fold(root.to_path_buf(), |acc, part| acc.join(part))
    }
}

fn check(path: &str) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("empty");
    }
    if path.len() > MAX_LEN {
        return Err("too long");
    }
    if path.contains(FORBIDDEN) || path.chars().any(char::is_control) {
        return Err("forbidden character");
    }
    for part in path.split('/') {
        if part.is_empty() {
            return Err("absolute path or empty component");
        }
        if part == "." || part == ".." {
            return Err("relative component");
        }
        if part.ends_with('.') || part.ends_with(' ') || part.starts_with(' ') {
            return Err("leading or trailing dot or space");
        }
        let stem = part.split('.').next().unwrap_or(part);
        if WINDOWS_DEVICES.iter().any(|d| d.eq_ignore_ascii_case(stem)) {
            return Err("reserved device name");
        }
    }
    Ok(())
}

impl fmt::Display for BundlePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for BundlePath {
    type Error = InvalidBundlePath;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(s)
    }
}

impl From<BundlePath> for String {
    fn from(p: BundlePath) -> Self {
        p.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid bundle path {path:?}: {reason}")]
pub struct InvalidBundlePath {
    pub path: String,
    pub reason: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_normal_paths() {
        for ok in [
            "project.json",
            "seg_000/screen.mp4",
            "seg_000/cursors/0001.png",
            "média/écran 1.mp4",
        ] {
            assert!(BundlePath::new(ok).is_ok(), "{ok:?} rejected");
        }
    }

    #[test]
    fn rejects_escapes_and_os_specific_forms() {
        for bad in [
            "",
            "/etc/passwd",
            "../outside.mp4",
            "seg_000/../../x",
            "./a",
            "a//b",
            "a/",
            "C:/Windows/x",
            "C:x",
            "a\\b",
            "\\\\server\\share",
            "nul",
            "seg_000/CON.txt",
            "com1",
            "trailing.",
            "trailing ",
            " leading",
            "tab\there",
            "new\nline",
            "what?",
        ] {
            assert!(BundlePath::new(bad).is_err(), "{bad:?} accepted");
        }
        assert!(BundlePath::new("a".repeat(MAX_LEN + 1)).is_err());
    }

    #[test]
    fn resolves_under_root() {
        let p = BundlePath::new("seg_000/screen.mp4").unwrap();
        let root = Path::new("bundle.brec");
        assert_eq!(p.resolve(root), root.join("seg_000").join("screen.mp4"));
    }

    #[test]
    fn serde_validates() {
        assert!(serde_json::from_str::<BundlePath>("\"../x\"").is_err());
        assert_eq!(serde_json::from_str::<BundlePath>("\"a/b\"").unwrap().as_str(), "a/b");
    }
}
