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

    /// The rectangle between two corners, whichever order they come in; (`x1`, `y1`) is the first pixel outside it.
    pub const fn from_corners(x0: i32, y0: i32, x1: i32, y1: i32) -> Self {
        let (left, right) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
        let (top, bottom) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
        Self::new(left, top, right - left, bottom - top)
    }

    /// The smallest rectangle holding the pixels (`ax`, `ay`) and (`bx`, `by`), whichever lies up or left of the
    /// other: a drag from one to the other.
    pub const fn spanning(ax: i32, ay: i32, bx: i32, by: i32) -> Self {
        Self::from_corners(
            if ax <= bx { ax } else { bx },
            if ay <= by { ay } else { by },
            if ax <= bx { bx + 1 } else { ax + 1 },
            if ay <= by { by + 1 } else { ay + 1 },
        )
    }

    /// How many pixels the rectangle covers.
    pub const fn area(&self) -> u32 {
        if self.is_empty() {
            0
        } else {
            (self.w as u32) * (self.h as u32)
        }
    }

    /// Whether the two rectangles share a pixel.
    pub fn intersects(&self, other: Rect) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && (self.x as i64) < other.right() as i64
            && (other.x as i64) < self.right() as i64
            && (self.y as i64) < other.bottom() as i64
            && (other.y as i64) < self.bottom() as i64
    }

    /// The smallest rectangle holding both; an empty one counts for nothing.
    pub fn union(&self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Rect::new(
            x,
            y,
            self.right().max(other.right()) - x,
            self.bottom().max(other.bottom()) - y,
        )
    }

    /// The rectangle moved by (`dx`, `dy`).
    pub const fn translated(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    /// The rectangle moved to lie inside `outer` as far as it goes; one that is as large as `outer` keeps what overlaps.
    pub fn moved_inside(&self, outer: Rect) -> Rect {
        let axis = |start: i32, length: i32, low: i32, high: i32| {
            if length >= high - low {
                low
            } else {
                start.clamp(low, high - length)
            }
        };
        Rect::new(
            axis(self.x, self.w, outer.x, outer.right()),
            axis(self.y, self.h, outer.y, outer.bottom()),
            self.w,
            self.h,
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

    #[test]
    fn corners_come_in_either_order_and_the_far_one_is_outside() {
        assert_eq!(Rect::from_corners(5, 9, 2, 4), Rect::new(2, 4, 3, 5));
        assert_eq!(Rect::from_corners(2, 4, 5, 9), Rect::new(2, 4, 3, 5));
        assert!(Rect::from_corners(3, 3, 3, 8).is_empty(), "no width");
    }

    #[test]
    fn a_drag_from_one_pixel_to_another_takes_them_both_whichever_way_it_goes() {
        assert_eq!(Rect::spanning(2, 3, 5, 7), Rect::new(2, 3, 4, 5));
        // Back up and to the left: the first pixel is the far corner now.
        assert_eq!(Rect::spanning(5, 7, 2, 3), Rect::new(2, 3, 4, 5));
        assert_eq!(Rect::spanning(5, 3, 2, 7), Rect::new(2, 3, 4, 5));
        // One pixel, or one row.
        assert_eq!(Rect::spanning(4, 4, 4, 4), Rect::new(4, 4, 1, 1));
        assert_eq!(Rect::spanning(6, 2, 1, 2), Rect::new(1, 2, 6, 1));
    }

    #[test]
    fn area_intersects_union_and_move() {
        let a = Rect::new(0, 0, 4, 3);
        let b = Rect::new(3, 2, 4, 3);
        assert_eq!(a.area(), 12);
        assert_eq!(Rect::new(0, 0, 0, 5).area(), 0);
        assert!(a.intersects(b));
        assert!(
            !a.intersects(Rect::new(4, 0, 4, 3)),
            "sharing an edge is not sharing a pixel"
        );
        assert!(
            !a.intersects(Rect::new(1, 1, 0, 0)),
            "an empty rectangle meets nothing"
        );
        assert_eq!(a.union(b), Rect::new(0, 0, 7, 5));
        assert_eq!(a.union(Rect::default()), a);
        assert_eq!(b.translated(-3, 1), Rect::new(0, 3, 4, 3));
    }

    #[test]
    fn moving_inside_stops_at_the_edges() {
        let sheet = Rect::new(0, 0, 10, 8);
        assert_eq!(
            Rect::new(-3, 6, 4, 3).moved_inside(sheet),
            Rect::new(0, 5, 4, 3)
        );
        assert_eq!(
            Rect::new(9, -1, 4, 3).moved_inside(sheet),
            Rect::new(6, 0, 4, 3)
        );
        assert_eq!(
            Rect::new(3, 2, 12, 9).moved_inside(sheet),
            Rect::new(0, 0, 12, 9)
        );
    }
}
