//! Places on a page.

/// A rectangle. On pages, `x` grows to the right and `y` upwards, in points of 1/72 inch.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    /// The left side.
    pub x0: f64,
    /// The lower side.
    pub y0: f64,
    /// The right side.
    pub x1: f64,
    /// The upper side.
    pub y1: f64,
}

impl Rect {
    /// The distance from left to right.
    pub fn width(&self) -> f64 {
        self.x1 - self.x0
    }

    /// The distance from bottom to top.
    pub fn height(&self) -> f64 {
        self.y1 - self.y0
    }

    /// The area. It is zero for the intersection of rectangles that do not overlap.
    pub fn area(&self) -> f64 {
        self.width().max(0.0) * self.height().max(0.0)
    }

    /// What two rectangles have in common.
    pub fn intersection(&self, other: &Rect) -> Rect {
        let (x0, y0) = (self.x0.max(other.x0), self.y0.max(other.y0));
        // Without overlap this is empty, but not inside out.
        Rect { x0, y0, x1: self.x1.min(other.x1).max(x0), y1: self.y1.min(other.y1).max(y0) }
    }

    /// Whether they have something in common. Lines without width count as well.
    pub(crate) fn touches(&self, other: &Rect) -> bool {
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    /// The smallest rectangle around some points, or `None` without points.
    pub(crate) fn around(points: impl IntoIterator<Item = (f64, f64)>) -> Option<Rect> {
        let mut points = points.into_iter();
        let (x, y) = points.next()?;
        Some(points.fold(Rect { x0: x, y0: y, x1: x, y1: y }, |rect, (x, y)| Rect {
            x0: rect.x0.min(x),
            y0: rect.y0.min(y),
            x1: rect.x1.max(x),
            y1: rect.y1.max(y),
        }))
    }

    pub(crate) fn corners(&self) -> [(f64, f64); 4] {
        [(self.x0, self.y0), (self.x1, self.y0), (self.x0, self.y1), (self.x1, self.y1)]
    }
}

/// Moves, scales and rotates: a point (x, y) goes to (ax + cy + e, bx + dy + f).
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(missing_docs)]
pub struct Matrix {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
}

impl Matrix {
    /// Leaves everything where it is.
    pub const IDENTITY: Matrix = Matrix::new([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub(crate) const fn new([a, b, c, d, e, f]: [f64; 6]) -> Self {
        Matrix { a, b, c, d, e, f }
    }

    /// Does this first, and then the other.
    pub fn then(&self, next: &Matrix) -> Matrix {
        let (a, b) = next.apply_to_vector(self.a, self.b);
        let (c, d) = next.apply_to_vector(self.c, self.d);
        let (e, f) = next.apply(self.e, self.f);
        Matrix { a, b, c, d, e, f }
    }

    /// Where a point goes.
    pub fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = self.apply_to_vector(x, y);
        (dx + self.e, dy + self.f)
    }

    fn apply_to_vector(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y, self.b * x + self.d * y)
    }

    /// The smallest rectangle around where a rectangle goes.
    pub fn bounds(&self, rect: &Rect) -> Rect {
        Rect::around(rect.corners().map(|(x, y)| self.apply(x, y))).unwrap_or_default()
    }
}
