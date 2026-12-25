//! Small JSON side files of a segment.

use std::collections::HashSet;

use br_core::{MediaTime, PhysicalRect, ScaleFactor};
use serde::{Deserialize, Serialize};

use crate::path::BundlePath;

/// `cursor_id` of input events while the cursor is hidden. Not in the cursor index.
pub const HIDDEN_CURSOR: u16 = u16::MAX;

/// `cursors/index.json`: every cursor shape seen during the segment.
/// `cursor_id` in the input log refers to [`CursorShape::id`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CursorIndex {
    pub cursors: Vec<CursorShape>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CursorShape {
    pub id: u16,
    /// Standard shapes are re-rendered from vector assets at any zoom level.
    pub kind: CursorKind,
    /// Hotspot in pixels of the captured image.
    pub hotspot: [u32; 2],
    /// Captured bitmap; required for [`CursorKind::Custom`].
    pub image: Option<BundlePath>,
    /// Display scale the bitmap was captured at.
    pub scale: ScaleFactor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorKind {
    Arrow,
    Text,
    Pointer,
    Wait,
    Progress,
    Crosshair,
    Move,
    NotAllowed,
    Help,
    ResizeNs,
    ResizeEw,
    ResizeNwse,
    ResizeNesw,
    Custom,
}

impl CursorIndex {
    pub fn validate(&self) -> Result<(), String> {
        let mut ids = HashSet::new();
        for c in &self.cursors {
            if !ids.insert(c.id) {
                return Err(format!("duplicate cursor id {}", c.id));
            }
            if c.kind == CursorKind::Custom && c.image.is_none() {
                return Err(format!("custom cursor {} has no image", c.id));
            }
        }
        Ok(())
    }
}

/// `geometry.json`: changes of the captured area after the segment started
/// (a captured window moved, was resized, or changed monitor; the recording
/// went on with another display).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GeometryTrack {
    pub changes: Vec<GeometryChange>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GeometryChange {
    #[serde(rename = "time_ns")]
    pub time: MediaTime,
    pub rect: PhysicalRect,
    pub scale: ScaleFactor,
    /// From here on another display is recorded.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut: bool,
}

impl GeometryTrack {
    pub fn validate(&self) -> Result<(), String> {
        let mut last = MediaTime::ZERO;
        for (i, c) in self.changes.iter().enumerate() {
            if c.time.is_negative() || c.time < last {
                return Err(format!("changes[{i}]: time before origin or out of order"));
            }
            last = c.time;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_index_rules() {
        let shape = |id, kind, image: Option<&str>| CursorShape {
            id,
            kind,
            hotspot: [0, 0],
            image: image.map(|p| BundlePath::new(p).unwrap()),
            scale: ScaleFactor::IDENTITY,
        };
        let ok = CursorIndex {
            cursors: vec![
                shape(0, CursorKind::Arrow, None),
                shape(1, CursorKind::Custom, Some("seg_000/cursors/1.png")),
            ],
        };
        assert!(ok.validate().is_ok());
        assert!(
            CursorIndex {
                cursors: vec![shape(0, CursorKind::Arrow, None), shape(0, CursorKind::Text, None)]
            }
            .validate()
            .is_err()
        );
        assert!(
            CursorIndex {
                cursors: vec![shape(2, CursorKind::Custom, None)]
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn geometry_track_must_be_ordered() {
        let change = |t| GeometryChange {
            time: MediaTime::from_nanos(t),
            rect: PhysicalRect::new(0, 0, 10, 10),
            scale: ScaleFactor::IDENTITY,
            cut: false,
        };
        assert!(
            GeometryTrack {
                changes: vec![change(0), change(5), change(5)]
            }
            .validate()
            .is_ok()
        );
        assert!(
            GeometryTrack {
                changes: vec![change(5), change(4)]
            }
            .validate()
            .is_err()
        );
        assert!(
            GeometryTrack {
                changes: vec![change(-1)]
            }
            .validate()
            .is_err()
        );
    }
}
