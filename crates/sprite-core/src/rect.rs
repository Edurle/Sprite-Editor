//! Integer rectangles in sheet pixels.

/// A rectangle in sheet pixels; `x + w` and `y + h` are exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// A rectangle with its top-left corner at (`x`, `y`).
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    /// The first column to the right of the rectangle.
    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    /// The first row below the rectangle.
    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    /// Whether the rectangle covers no pixel.
    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Whether (`x`, `y`) lies inside.
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// The part of this rectangle inside `outer`, empty when they do not meet.
    pub fn clip_to(&self, outer: Rect) -> Rect {
        let x = self.x.max(outer.x);
        let y = self.y.max(outer.y);
        Rect::new(
            x,
            y,
            self.right().min(outer.right()) - x,
            self.bottom().min(outer.bottom()) - y,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Rect;

    #[test]
    fn contains_is_half_open() {
        let r = Rect::new(2, 3, 4, 5);
        assert!(r.contains(2, 3));
        assert!(r.contains(5, 7));
        assert!(!r.contains(6, 7));
        assert!(!r.contains(5, 8));
    }

    #[test]
    fn clip_keeps_the_meeting_part() {
        let inner = Rect::new(-3, -3, 6, 6).clip_to(Rect::new(0, 0, 10, 10));
        assert_eq!(inner, Rect::new(0, 0, 3, 3));
        let apart = Rect::new(20, 20, 2, 2).clip_to(Rect::new(0, 0, 10, 10));
        assert!(apart.is_empty());
    }
}
