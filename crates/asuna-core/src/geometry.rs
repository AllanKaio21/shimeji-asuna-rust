//! Lightweight integer 2D geometry primitives used across windowing, physics, and cursor logic.

use serde::{Deserialize, Serialize};

/// Integer screen-space coordinate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

impl Point {
    /// Creates a new point.
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }

    /// Euclidean distance between two points.
    pub fn distance_to(self, other: Self) -> f64 {
        let dx = (self.x as f64) - (other.x as f64);
        let dy = (self.y as f64) - (other.y as f64);
        dx.hypot(dy)
    }
}

/// Integer axis-aligned screen-space rectangle (`[x, x + width)` × `[y, y + height)`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    /// Creates a new rectangle.
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Exclusive right edge (`x + width`).
    pub const fn right(self) -> i32 {
        self.x + self.width
    }

    /// Exclusive bottom edge (`y + height`).
    pub const fn bottom(self) -> i32 {
        self.y + self.height
    }

    /// Returns `true` when width or height is non-positive.
    pub const fn is_empty(self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    /// Floating-point center coordinate of the rectangle.
    pub fn center(self) -> (f64, f64) {
        (
            self.x as f64 + self.width as f64 / 2.0,
            self.y as f64 + self.height as f64 / 2.0,
        )
    }

    /// Returns `true` if `p` lies inside `[x, right)` × `[y, bottom)`.
    pub fn contains(self, p: Point) -> bool {
        !self.is_empty()
            && p.x >= self.x
            && p.x < self.right()
            && p.y >= self.y
            && p.y < self.bottom()
    }

    /// Exact Liang-Barsky intersection test between segment `p1..p2` and `[x, right]` × `[y, bottom]`.
    pub fn intersects_segment(self, p1: Point, p2: Point) -> bool {
        if self.is_empty() {
            return false;
        }

        let x_min = self.x as f64;
        let x_max = self.right() as f64;
        let y_min = self.y as f64;
        let y_max = self.bottom() as f64;

        let x1 = p1.x as f64;
        let y1 = p1.y as f64;
        let dx = (p2.x as f64) - x1;
        let dy = (p2.y as f64) - y1;

        let mut t0 = 0.0_f64;
        let mut t1 = 1.0_f64;

        let checks = [
            (-dx, x1 - x_min),
            (dx, x_max - x1),
            (-dy, y1 - y_min),
            (dy, y_max - y1),
        ];

        for (p, q) in checks {
            if p == 0.0 {
                if q < 0.0 {
                    return false;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    if r > t1 {
                        return false;
                    }
                    if r > t0 {
                        t0 = r;
                    }
                } else {
                    if r < t0 {
                        return false;
                    }
                    if r < t1 {
                        t1 = r;
                    }
                }
            }
        }

        t0 <= t1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_and_distance_behave_as_expected() {
        let r = Rect::new(100, 200, 50, 40);
        assert!(r.contains(Point::new(100, 200)));
        assert!(r.contains(Point::new(149, 239)));
        assert!(!r.contains(Point::new(150, 200)));
        assert!(!r.contains(Point::new(100, 240)));
        assert!(!Rect::new(0, 0, 0, 10).contains(Point::new(0, 0)));

        let d = Point::new(0, 0).distance_to(Point::new(3, 4));
        assert!((d - 5.0).abs() < 1e-9);
        assert_eq!(r.center(), (125.0, 220.0));
    }

    #[test]
    fn intersects_segment_handles_crossing_inside_outside_tangent_and_axes() {
        let r = Rect::new(100, 100, 100, 100);

        // Horizontal crossing through the box
        assert!(r.intersects_segment(Point::new(50, 150), Point::new(250, 150)));
        // Vertical crossing through the box
        assert!(r.intersects_segment(Point::new(150, 50), Point::new(150, 250)));
        // Diagonal crossing through the box
        assert!(r.intersects_segment(Point::new(0, 0), Point::new(300, 300)));
        // Fully inside
        assert!(r.intersects_segment(Point::new(120, 120), Point::new(180, 180)));
        // Tangent on top edge
        assert!(r.intersects_segment(Point::new(50, 100), Point::new(250, 100)));
        // Outside parallel horizontal
        assert!(!r.intersects_segment(Point::new(50, 99), Point::new(250, 99)));
        // Outside diagonal missing corner
        assert!(!r.intersects_segment(Point::new(0, 150), Point::new(150, 0)));
        // Empty rect never intersects
        assert!(!Rect::new(0, 0, 0, 100).intersects_segment(Point::new(-5, 50), Point::new(5, 50)));
    }
}
