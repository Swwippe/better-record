//! Screen geometry.
//!
//! Capture, input and layout work in **physical pixels** of the virtual
//! desktop. Coordinates are signed because a monitor left of or above the
//! primary one has negative coordinates. Logical (DPI-scaled) units only exist
//! at the UI boundary, through [`ScaleFactor`].

use serde::{Deserialize, Serialize};

/// Reference DPI for a scale factor of 1.0 on Windows.
pub const BASE_DPI: u32 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PhysicalPoint {
    pub x: i32,
    pub y: i32,
}

impl PhysicalPoint {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PhysicalSize {
    pub width: u32,
    pub height: u32,
}

impl PhysicalSize {
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn to_logical(self, scale: ScaleFactor) -> LogicalSize {
        LogicalSize {
            width: f64::from(self.width) / scale.get(),
            height: f64::from(self.height) / scale.get(),
        }
    }
}

/// Axis-aligned rectangle; `right()` and `bottom()` are exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self { x, y, width, height }
    }

    /// From exclusive left/top/right/bottom edges, as in a Win32 `RECT`.
    /// Returns `None` if the edges are inverted.
    pub fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
        let width = u32::try_from(i64::from(right) - i64::from(left)).ok()?;
        let height = u32::try_from(i64::from(bottom) - i64::from(top)).ok()?;
        Some(Self {
            x: left,
            y: top,
            width,
            height,
        })
    }

    pub const fn origin(self) -> PhysicalPoint {
        PhysicalPoint { x: self.x, y: self.y }
    }

    pub const fn size(self) -> PhysicalSize {
        PhysicalSize {
            width: self.width,
            height: self.height,
        }
    }

    pub const fn is_empty(self) -> bool {
        self.size().is_empty()
    }

    /// Exclusive right edge. `i64` because `x + width` can exceed `i32`.
    pub const fn right(self) -> i64 {
        self.x as i64 + self.width as i64
    }

    /// Exclusive bottom edge.
    pub const fn bottom(self) -> i64 {
        self.y as i64 + self.height as i64
    }

    pub fn contains(self, p: PhysicalPoint) -> bool {
        let (x, y) = (i64::from(p.x), i64::from(p.y));
        x >= i64::from(self.x) && x < self.right() && y >= i64::from(self.y) && y < self.bottom()
    }

    /// True if `other` lies entirely inside `self`.
    pub fn contains_rect(self, other: Self) -> bool {
        other.x >= self.x && other.y >= self.y && other.right() <= self.right() && other.bottom() <= self.bottom()
    }

    /// Overlapping area, or `None` if the rectangles do not overlap.
    pub fn intersection(self, other: Self) -> Option<Self> {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        let width = u32::try_from(right - i64::from(left)).ok().filter(|&w| w > 0)?;
        let height = u32::try_from(bottom - i64::from(top)).ok().filter(|&h| h > 0)?;
        Some(Self {
            x: left,
            y: top,
            width,
            height,
        })
    }

    /// Position of a desktop point relative to this rectangle: `(0, 0)` at the
    /// top-left corner, `(1, 1)` at the bottom-right. Points outside the
    /// rectangle fall outside `[0, 1]`. Returns `None` for an empty rectangle.
    pub fn normalize(self, x: f64, y: f64) -> Option<(f64, f64)> {
        if self.is_empty() {
            return None;
        }
        Some((
            (x - f64::from(self.x)) / f64::from(self.width),
            (y - f64::from(self.y)) / f64::from(self.height),
        ))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct LogicalSize {
    pub width: f64,
    pub height: f64,
}

/// Ratio of physical to logical pixels (1.0 at 96 DPI, 1.5 at 144 DPI).
///
/// Always finite and strictly positive.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct ScaleFactor(f64);

impl ScaleFactor {
    pub const IDENTITY: Self = Self(1.0);

    pub fn new(value: f64) -> Option<Self> {
        (value.is_finite() && value > 0.0).then_some(Self(value))
    }

    pub fn from_dpi(dpi: u32) -> Option<Self> {
        (dpi > 0).then(|| Self(f64::from(dpi) / f64::from(BASE_DPI)))
    }

    pub const fn get(self) -> f64 {
        self.0
    }

    /// Logical length to physical pixels, rounded to the nearest pixel (half
    /// away from zero). Rounding each edge independently, rather than the size,
    /// matches how browsers snap layout boxes.
    pub fn round_to_physical(self, logical: f64) -> i64 {
        // Saturating float-to-int conversion is the intended behaviour here.
        #[allow(clippy::cast_possible_truncation)]
        let px = (logical * self.0).round() as i64;
        px
    }
}

impl TryFrom<f64> for ScaleFactor {
    type Error = InvalidScaleFactor;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value).ok_or(InvalidScaleFactor(value))
    }
}

impl From<ScaleFactor> for f64 {
    fn from(s: ScaleFactor) -> Self {
        s.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("scale factor must be finite and positive, got {0}")]
pub struct InvalidScaleFactor(pub f64);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_from_win32_edges() {
        assert_eq!(
            PhysicalRect::from_ltrb(-1920, 0, 0, 1080),
            Some(PhysicalRect::new(-1920, 0, 1920, 1080))
        );
        assert_eq!(PhysicalRect::from_ltrb(10, 10, 5, 20), None);
        let huge = PhysicalRect::from_ltrb(i32::MIN, 0, i32::MAX, 1).unwrap();
        assert_eq!(huge.width, u32::MAX);
        assert_eq!(huge.right(), i64::from(i32::MAX));
    }

    #[test]
    fn rect_contains_uses_exclusive_edges() {
        let r = PhysicalRect::new(-100, -50, 100, 50);
        assert!(r.contains(PhysicalPoint::new(-100, -50)));
        assert!(r.contains(PhysicalPoint::new(-1, -1)));
        assert!(!r.contains(PhysicalPoint::new(0, -1)));
        assert!(!r.contains(PhysicalPoint::new(-1, 0)));
    }

    #[test]
    fn rect_intersection() {
        let a = PhysicalRect::new(0, 0, 100, 100);
        assert_eq!(
            a.intersection(PhysicalRect::new(50, -10, 100, 30)),
            Some(PhysicalRect::new(50, 0, 50, 20))
        );
        // Touching edges do not overlap.
        assert_eq!(a.intersection(PhysicalRect::new(100, 0, 10, 10)), None);
        assert!(a.contains_rect(PhysicalRect::new(10, 10, 90, 90)));
        assert!(!a.contains_rect(PhysicalRect::new(10, 10, 91, 90)));
    }

    #[test]
    fn normalize_on_secondary_monitor() {
        let left_monitor = PhysicalRect::new(-2560, 0, 2560, 1440);
        assert_eq!(left_monitor.normalize(-1280.0, 720.0), Some((0.5, 0.5)));
        let (x, _) = left_monitor.normalize(10.0, 0.0).unwrap();
        assert!(x > 1.0);
        assert_eq!(PhysicalRect::new(0, 0, 0, 10).normalize(0.0, 0.0), None);
    }

    #[test]
    fn scale_factor_validation_and_rounding() {
        assert_eq!(ScaleFactor::from_dpi(144).map(ScaleFactor::get), Some(1.5));
        assert_eq!(ScaleFactor::from_dpi(0), None);
        assert_eq!(ScaleFactor::new(f64::NAN), None);
        assert_eq!(ScaleFactor::new(-1.0), None);
        let s = ScaleFactor::new(1.25).unwrap();
        assert_eq!(s.round_to_physical(260.0), 325);
        assert_eq!(s.round_to_physical(0.4), 1); // 0.5 rounds away from zero
        assert_eq!(
            PhysicalSize::new(3840, 2160).to_logical(ScaleFactor::new(1.5).unwrap()),
            LogicalSize {
                width: 2560.0,
                height: 1440.0
            }
        );
    }

    #[test]
    fn scale_factor_serde_rejects_invalid() {
        assert!(serde_json::from_str::<ScaleFactor>("1.5").is_ok());
        assert!(serde_json::from_str::<ScaleFactor>("0").is_err());
        assert_eq!(serde_json::to_string(&ScaleFactor::IDENTITY).unwrap(), "1.0");
    }
}
