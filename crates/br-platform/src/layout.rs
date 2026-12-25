//! From the points of macOS to the physical pixels used everywhere else.
//!
//! macOS places everything in points, and each display has its own number of
//! pixels per point. Here a display has its true size in pixels, and is placed
//! as far from the others as the largest scale asks: displays never overlap,
//! and a position inside one is exact.

use br_core::{PhysicalPoint, PhysicalRect, ScaleFactor};

/// A rectangle in points, from the top left of the main display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PointRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PointRect {
    fn shared_area(&self, other: &Self) -> f64 {
        let width = (self.x + self.width).min(other.x + other.width) - self.x.max(other.x);
        let height = (self.y + self.height).min(other.y + other.height) - self.y.max(other.y);
        width.max(0.0) * height.max(0.0)
    }

    /// The square of the distance to a point, 0 inside.
    fn distance(&self, x: f64, y: f64) -> f64 {
        let dx = (self.x - x).max(x - (self.x + self.width)).max(0.0);
        let dy = (self.y - y).max(y - (self.y + self.height)).max(0.0);
        dx * dx + dy * dy
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Screen {
    pub points: PointRect,
    /// Pixels per point.
    pub scale: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Layout {
    screens: Vec<Screen>,
    spread: f64,
}

#[expect(clippy::cast_possible_truncation, reason = "the size of a desktop")]
fn pixels(v: f64) -> i32 {
    v.round() as i32
}

impl Layout {
    /// The first screen is used for what is on none.
    pub(crate) fn new(screens: Vec<Screen>) -> Self {
        let spread = screens.iter().fold(1.0, |s: f64, x| s.max(x.scale));
        Self { screens, spread }
    }

    fn place(&self, screen: &Screen, x: f64, y: f64) -> (f64, f64) {
        let at = |origin: f64, v: f64| origin * self.spread + (v - origin) * screen.scale;
        (at(screen.points.x, x), at(screen.points.y, y))
    }

    /// The pixel that holds the point.
    pub(crate) fn point(&self, x: f64, y: f64) -> PhysicalPoint {
        let near = |s: &&Screen| s.points.distance(x, y);
        let Some(screen) = self.screens.iter().min_by(|a, b| near(a).total_cmp(&near(b))) else {
            return PhysicalPoint::new(pixels(x), pixels(y));
        };
        let (x, y) = self.place(screen, x, y);
        PhysicalPoint::new(pixels(x.floor()), pixels(y.floor()))
    }

    /// The screen that shows the largest part of `rect`, by its index.
    pub(crate) fn screen_of(&self, rect: &PointRect) -> Option<usize> {
        let area = |s: &Screen| s.points.shared_area(rect);
        (0..self.screens.len())
            .filter(|&i| area(&self.screens[i]) > 0.0)
            .max_by(|&a, &b| area(&self.screens[a]).total_cmp(&area(&self.screens[b])))
    }

    pub(crate) fn rect(&self, rect: &PointRect) -> (PhysicalRect, ScaleFactor) {
        let Some(screen) = self.screens.get(self.screen_of(rect).unwrap_or(0)) else {
            return (PhysicalRect::default(), ScaleFactor::IDENTITY);
        };
        let (left, top) = self.place(screen, rect.x, rect.y);
        let size = |v: f64| pixels(v * screen.scale).max(0).unsigned_abs();
        (
            PhysicalRect::new(pixels(left), pixels(top), size(rect.width), size(rect.height)),
            ScaleFactor::new(screen.scale).unwrap_or(ScaleFactor::IDENTITY),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> PointRect {
        PointRect { x, y, width, height }
    }

    /// A Retina laptop with an ordinary display on its left.
    fn two() -> Layout {
        Layout::new(vec![
            Screen {
                points: rect(0.0, 0.0, 1512.0, 982.0),
                scale: 2.0,
            },
            Screen {
                points: rect(-1920.0, -98.0, 1920.0, 1080.0),
                scale: 1.0,
            },
        ])
    }

    #[test]
    fn a_position_is_exact_inside_each_display() {
        let layout = two();
        let (retina, _) = layout.rect(&rect(0.0, 0.0, 1512.0, 982.0));
        assert_eq!(retina, PhysicalRect::new(0, 0, 3024, 1964));
        assert_eq!(layout.point(100.5, 20.0), PhysicalPoint::new(201, 40));
        let (plain, scale) = layout.rect(&rect(-1920.0, -98.0, 1920.0, 1080.0));
        assert_eq!((plain.width, plain.height, scale.get()), (1920, 1080, 1.0));
        let at = layout.point(-1820.0, 2.0);
        assert_eq!((at.x - plain.x, at.y - plain.y), (100, 100));
    }

    #[test]
    fn displays_do_not_overlap() {
        let layout = two();
        let (a, _) = layout.rect(&rect(0.0, 0.0, 1512.0, 982.0));
        let (b, _) = layout.rect(&rect(-1920.0, -98.0, 1920.0, 1080.0));
        assert!(b.right() <= i64::from(a.x));
    }

    #[test]
    fn a_window_belongs_to_the_display_that_shows_most_of_it() {
        let layout = two();
        let window = rect(-100.0, 100.0, 400.0, 300.0);
        assert_eq!(layout.screen_of(&window), Some(0));
        assert_eq!(layout.rect(&window).0, PhysicalRect::new(-200, 200, 800, 600));
        assert_eq!(layout.screen_of(&rect(9000.0, 0.0, 10.0, 10.0)), None);
    }
}
