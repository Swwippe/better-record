//! Identifiers of capture sources.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Identifies a display for the lifetime of the current OS session.
///
/// Opaque: on Windows it is the GDI device name (`\\.\DISPLAY1`), which can
/// change when monitors are reconnected. Persisted projects store the display
/// name and geometry alongside it, never the id alone.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DisplayId(String);

impl DisplayId {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DisplayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identifies a top-level window while it exists.
///
/// Opaque: on Windows it is the `HWND` value. Handles are recycled by the OS,
/// so an id must never be persisted or reused after the window closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WindowId(u64);

impl WindowId {
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn as_raw(self) -> u64 {
        self.0
    }
}

impl fmt::Display for WindowId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#x}", self.0)
    }
}
