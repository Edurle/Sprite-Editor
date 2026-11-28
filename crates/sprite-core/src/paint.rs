//! Rasterizing onto pixels: lines, rectangles, ellipses, floods and flips, as the tools draw them.
//!
//! Each takes a [`Surface`], which says what stands at a pixel and changes it, and stays off every pixel outside
//! `clip` when there is one. What they say back is the box of the pixels they changed.

use crate::{colour::{Colour, Matcher}, rect::Rect};

/// What a rasterizer draws on.
pub trait Surface {
    /// How large it is, in pixels.
    fn size(&self) -> (i32, i32);
    /// The pixel at (`x`, `y`); `None` outside.
    fn get(&self, x: i32, y: i32) -> Option<[u8; 4]>;
    /// Makes the pixel at (`x`, `y`) this colour, blue, green, red, alpha; outside it changes nothing.
    fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]);
}

/// What shows nothing: the colour the eraser leaves.
pub const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// A line from one pixel to another, one pixel a step however steep: the pencil's stroke and the line tool. Off
/// the surface it paints nothing, and its box is cut to what lies on it.
pub fn line<S: Surface>(
    surface: &mut S,
    from: (i32, i32),
    to: (i32, i32),
    colour: [u8; 4],
    clip: Option<Rect>,
) -> Rect {
    let (mut x, mut y) = from;
    let (x1, y1) = to;
    let across = (x1 - x).abs();
    let down = -(y1 - y).abs();
    let (step_x, step_y) = (if x < x1 { 1 } else { -1 }, if y < y1 { 1 } else { -1 });
    let mut error = across + down;
    let mut changed = Rect::default();
    loop {
        // Off the surface nothing is painted, and the box says nothing of it.
        if surface.get(x, y).is_some() && clip.is_none_or(|clip| clip.contains(x, y)) {
            surface.set(x, y, colour);
            changed = changed.union(Rect::new(x, y, 1, 1));
        }
        if x == x1 && y == y1 {
            break;
        }
        let twice = 2 * error;
        if twice >= down {
            error += down;
            x += step_x;
        }
        if twice <= across {
            error += across;
            y += step_y;
        }
    }
    changed
}

/// A rectangle: its four sides, or all of it when `filled`.
pub fn rectangle<S: Surface>(
    surface: &mut S,
    rect: Rect,
    colour: [u8; 4],
    filled: bool,
    clip: Option<Rect>,
) -> Rect {
    let (w, h) = surface.size();
    let rect = rect.clip_to(Rect::new(0, 0, w, h));
    let rect = clip.map_or(rect, |clip| rect.clip_to(clip));
    if rect.is_empty() {
        return Rect::default();
    }
    let last_x = rect.right() - 1;
    let last_y = rect.bottom() - 1;
    for y in rect.y..=last_y {
        for x in rect.x..=last_x {
            if filled || x == rect.x || x == last_x || y == rect.y || y == last_y {
                surface.set(x, y, colour);
            }
        }
    }
    rect
}

/// The ellipse that fills `rect`: the ring of its pixels one pixel thick, or all of it when `filled`.
///
/// A pixel is in the ellipse when its centre lies in the one through the middles of the rectangle's sides, so it
/// comes out the same on both sides of each of the rectangle's axes. The ring is the pixels in it with a side to
/// one outside it.
pub fn ellipse<S: Surface>(
    surface: &mut S,
    rect: Rect,
    colour: [u8; 4],
    filled: bool,
    clip: Option<Rect>,
) -> Rect {
    let (w, h) = surface.size();
    let rect = rect.clip_to(Rect::new(0, 0, w, h));
    let rect = clip.map_or(rect, |clip| rect.clip_to(clip));
    if rect.is_empty() {
        return Rect::default();
    }
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            if !inside(rect, x, y) {
                continue;
            }
            // A pixel of the ring has a neighbour edge to edge that lies outside it.
            let ringed = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                .into_iter()
                .any(|(nx, ny)| !inside(rect, nx, ny));
            if filled || ringed {
                surface.set(x, y, colour);
            }
        }
    }
    rect
}

/// Whether the centre of the pixel (`x`, `y`) lies in the ellipse through the middles of `rect`'s sides.
fn inside(rect: Rect, x: i32, y: i32) -> bool {
    // Twice the pixel centre's distance from the ellipse's centre, along each axis.
    let dx = 2 * i64::from(x) + 1 - i64::from(2 * rect.x + rect.w);
    let dy = 2 * i64::from(y) + 1 - i64::from(2 * rect.y + rect.h);
    let (w, h) = (i64::from(rect.w), i64::from(rect.h));
    dx * dx * h * h + dy * dy * w * w <= w * w * h * h
}

/// Fills, with `colour`, the pixels of one colour that (`x`, `y`) is part of: those joined to it edge to edge.
///
/// The colour is matched exactly. Nothing changes when the pixel is already `colour` or lies outside `clip`.
pub fn fill<S: Surface>(
    surface: &mut S,
    at: (i32, i32),
    colour: [u8; 4],
    clip: Option<Rect>,
) -> Rect {
    fill_within(surface, at, colour, 0, clip)
}

/// Fills, with `colour`, the pixels that (`x`, `y`) is among, those joined to it edge to edge: each within
/// `tolerance` of the colour the pixel has when the fill begins, every channel from its own.
///
/// Nothing changes when the pixel is already `colour` or lies outside `clip`.
pub fn fill_within<S: Surface>(
    surface: &mut S,
    at: (i32, i32),
    colour: [u8; 4],
    tolerance: u8,
    clip: Option<Rect>,
) -> Rect {
    let (w, h) = surface.size();
    let bounds = clip.unwrap_or(Rect::new(0, 0, w, h)).clip_to(Rect::new(0, 0, w, h));
    let Some(seed) = surface.get(at.0, at.1) else {
        return Rect::default();
    };
    if seed == colour || !bounds.contains(at.0, at.1) {
        return Rect::default();
    }
    // A pixel still to fill: within the tolerance of the seed's colour, and inside the bounds.
    let within = Matcher::new(Colour(seed), tolerance);
    let alike = |surface: &S, x: i32, y: i32| {
        bounds.contains(x, y)
            && surface
                .get(x, y)
                .is_some_and(|pixel| pixel != colour && within.matches(pixel))
    };
    let mut changed = Rect::default();
    let mut stack = vec![at];
    while let Some((x, y)) = stack.pop() {
        if !alike(surface, x, y) {
            continue;
        }
        // Back to the left end of the run of pixels, then along it to the right, filling as it goes and
        // marking where the runs above and below begin. What is filled is no longer alike, the colour it
        // took being left out of it, so nothing is marked twice: where the colour is itself within the
        // tolerance, as it may be, it would be marked for ever otherwise.
        let mut left = x;
        while left > bounds.x && alike(surface, left - 1, y) {
            left -= 1;
        }
        let mut x = left;
        while x < bounds.right() && alike(surface, x, y) {
            surface.set(x, y, colour);
            changed = changed.union(Rect::new(x, y, 1, 1));
            if y > bounds.y && alike(surface, x, y - 1) {
                stack.push((x, y - 1));
            }
            if y + 1 < bounds.bottom() && alike(surface, x, y + 1) {
                stack.push((x, y + 1));
            }
            x += 1;
        }
    }
    changed
}

/// Turns `rect` over: left from right, or top from bottom.
pub fn flip<S: Surface>(surface: &mut S, rect: Rect, horizontal: bool) -> Rect {
    let (w, h) = surface.size();
    let rect = rect.clip_to(Rect::new(0, 0, w, h));
    if rect.is_empty() {
        return Rect::default();
    }
    let last_x = rect.right() - 1;
    let last_y = rect.bottom() - 1;
    if horizontal {
        for y in rect.y..=last_y {
            for x in rect.x..rect.x + rect.w / 2 {
                swap(surface, (x, y), (last_x - (x - rect.x), y));
            }
        }
    } else {
        for x in rect.x..=last_x {
            for y in rect.y..rect.y + rect.h / 2 {
                swap(surface, (x, y), (x, last_y - (y - rect.y)));
            }
        }
    }
    rect
}

/// Trades the two pixels.
fn swap<S: Surface>(surface: &mut S, a: (i32, i32), b: (i32, i32)) {
    let (Some(pa), Some(pb)) = (surface.get(a.0, a.1), surface.get(b.0, b.1)) else {
        return;
    };
    surface.set(a.0, a.1, pb);
    surface.set(b.0, b.1, pa);
}

#[cfg(test)]
mod tests {
    use super::{CLEAR, ellipse, fill, fill_within, flip, line, rectangle};
    use crate::{
        colour::Colour,
        paint::Surface,
        rect::Rect,
        testkit::{INK, KEY},
    };

    /// A `w x h` field of one colour, to draw on.
    struct Bitmap {
        w: i32,
        h: i32,
        bgra: Vec<u8>,
    }

    impl Bitmap {
        fn new(w: i32, h: i32, colour: [u8; 4]) -> Self {
            Self {
                w,
                h,
                bgra: colour.iter().copied().cycle().take((w * h * 4) as usize).collect(),
            }
        }

        /// Where its pixels are `colour`: a row of marks for each row, a mark for each pixel.
        fn marks(&self, colour: [u8; 4]) -> Vec<String> {
            (0..self.h)
                .map(|y| {
                    (0..self.w)
                        .map(|x| if self.get(x, y) == Some(colour) { '#' } else { '.' })
                        .collect()
                })
                .collect()
        }

        /// How many pixels are `colour`.
        fn count(&self, colour: [u8; 4]) -> usize {
            self.bgra.chunks_exact(4).filter(|pixel| *pixel == colour).count()
        }
    }

    impl Surface for Bitmap {
        fn size(&self) -> (i32, i32) {
            (self.w, self.h)
        }

        fn get(&self, x: i32, y: i32) -> Option<[u8; 4]> {
            if !Rect::new(0, 0, self.w, self.h).contains(x, y) {
                return None;
            }
            let at = ((y * self.w + x) * 4) as usize;
            Some([
                self.bgra[at],
                self.bgra[at + 1],
                self.bgra[at + 2],
                self.bgra[at + 3],
            ])
        }

        fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]) {
            if let Some(at) = self
                .get(x, y)
                .map(|_| ((y * self.w + x) * 4) as usize)
            {
                self.bgra[at..at + 4].copy_from_slice(&bgra);
            }
        }
    }

    const GROUND: [u8; 4] = [0, 0, 0, 255];
    const OTHER: [u8; 4] = [9, 9, 9, 255];
    /// What the tests draw with.
    const PAINT: [u8; 4] = INK.0;

    #[test]
    fn a_line_paints_once_a_pixel_however_steep_and_ends_where_told() {
        // From the middle of a 12 x 12 field to every pixel of it.
        for x1 in 0..12 {
            for y1 in 0..12 {
                let mut bitmap = Bitmap::new(12, 12, GROUND);
                let changed = line(&mut bitmap, (5, 5), (x1, y1), PAINT, None);
                let steps = (x1 - 5).abs().max((y1 - 5).abs()) as usize + 1;
                assert_eq!(bitmap.count(PAINT), steps, "to ({x1}, {y1}): one pixel a step");
                assert_eq!(
                    (bitmap.get(5, 5), bitmap.get(x1, y1)),
                    (Some(PAINT), Some(PAINT))
                );
                let (x0, x2) = (5.min(x1), 5.max(x1) + 1);
                let (y0, y2) = (5.min(y1), 5.max(y1) + 1);
                assert_eq!(changed, Rect::from_corners(x0, y0, x2, y2), "to ({x1}, {y1})");
            }
        }

        // The pixels it finds from (0, 0) to (5, 3): one in each column.
        let mut bitmap = Bitmap::new(8, 8, GROUND);
        line(&mut bitmap, (0, 0), (5, 3), PAINT, None);
        assert_eq!(
            bitmap.marks(PAINT)[..4],
            ["#.......", ".##.....", "...##...", ".....#.."]
        );
    }

    #[test]
    fn a_line_past_the_field_paints_only_what_lies_on_it() {
        let mut bitmap = Bitmap::new(10, 10, GROUND);
        assert_eq!(line(&mut bitmap, (2, 3), (-2, 1), PAINT, None), Rect::new(0, 2, 3, 2));
        assert_eq!(bitmap.count(PAINT), 3);
        let mut bitmap = Bitmap::new(10, 10, GROUND);
        assert_eq!(line(&mut bitmap, (2, 3), (4, -1), PAINT, None), Rect::new(2, 0, 3, 4));
        assert_eq!(bitmap.count(PAINT), 4);
        let mut bitmap = Bitmap::new(10, 10, GROUND);
        assert_eq!(line(&mut bitmap, (2, 3), (4, 8), PAINT, None), Rect::new(2, 3, 3, 6));
        assert_eq!(bitmap.count(PAINT), 6);
        // Right across it, from beyond one corner to beyond the other: the part that lies on it.
        let mut bitmap = Bitmap::new(10, 10, GROUND);
        assert_eq!(
            line(&mut bitmap, (-5, -5), (30, 40), PAINT, None),
            Rect::new(0, 1, 7, 9)
        );
        assert_eq!(bitmap.count(PAINT), 9);
    }

    #[test]
    fn a_clip_keeps_the_tools_off_the_pixels_outside_it() {
        let clip = Some(Rect::new(2, 2, 3, 3));
        let mut bitmap = Bitmap::new(8, 8, GROUND);
        assert_eq!(line(&mut bitmap, (0, 0), (7, 7), PAINT, clip), Rect::new(2, 2, 3, 3));
        assert_eq!(bitmap.count(PAINT), 3);
        assert_eq!(
            (bitmap.get(1, 1), bitmap.get(5, 5)),
            (Some(GROUND), Some(GROUND))
        );

        let mut bitmap = Bitmap::new(8, 8, GROUND);
        assert_eq!(
            rectangle(&mut bitmap, Rect::new(0, 0, 8, 8), PAINT, true, clip),
            Rect::new(2, 2, 3, 3)
        );
        assert_eq!(bitmap.count(PAINT), 9);

        let mut bitmap = Bitmap::new(8, 8, GROUND);
        assert_eq!(
            ellipse(&mut bitmap, Rect::new(0, 0, 8, 8), PAINT, true, clip),
            Rect::new(2, 2, 3, 3)
        );
        let inside = bitmap.count(PAINT);
        assert!(inside > 0 && inside <= 9, "{inside} pixels of the ellipse in the clip");
    }

    #[test]
    fn a_rectangle_is_its_sides_or_all_of_it() {
        let mut bitmap = Bitmap::new(8, 6, GROUND);
        assert_eq!(
            rectangle(&mut bitmap, Rect::new(1, 1, 5, 3), PAINT, false, None),
            Rect::new(1, 1, 5, 3)
        );
        assert_eq!(bitmap.count(PAINT), 2 * (5 + 3) - 4, "only the sides");
        assert_eq!(
            bitmap.marks(PAINT),
            [
                "........",
                ".#####..",
                ".#...#..",
                ".#####..",
                "........",
                "........"
            ]
        );

        let mut bitmap = Bitmap::new(8, 6, GROUND);
        rectangle(&mut bitmap, Rect::new(1, 1, 5, 3), PAINT, true, None);
        assert_eq!(bitmap.count(PAINT), 15, "all of it");

        // One wide or one tall is all side.
        let mut bitmap = Bitmap::new(8, 6, GROUND);
        rectangle(&mut bitmap, Rect::new(2, 1, 1, 4), PAINT, false, None);
        rectangle(&mut bitmap, Rect::new(4, 1, 3, 1), OTHER, false, None);
        assert_eq!((bitmap.count(PAINT), bitmap.count(OTHER)), (4, 3));

        // Past the surface it is cut to what lies on it; off it altogether, to nothing.
        let mut bitmap = Bitmap::new(8, 6, GROUND);
        assert_eq!(
            rectangle(&mut bitmap, Rect::new(-3, -3, 6, 5), PAINT, true, None),
            Rect::new(0, 0, 3, 2)
        );
        assert_eq!(bitmap.count(PAINT), 6);
        assert_eq!(
            rectangle(&mut bitmap, Rect::new(20, 20, 4, 4), PAINT, true, None),
            Rect::default()
        );
    }

    #[test]
    fn an_ellipse_is_alike_on_both_sides_of_its_rectangle_and_its_ring_is_thin() {
        for (w, h) in [
            (1, 1),
            (2, 2),
            (3, 3),
            (5, 4),
            (7, 5),
            (8, 6),
            (13, 9),
            (16, 16),
            (1, 6),
            (6, 1),
            (2, 9),
        ] {
            for filled in [true, false] {
                let mut bitmap = Bitmap::new(w + 4, h + 4, GROUND);
                let rect = Rect::new(2, 2, w, h);
                assert_eq!(ellipse(&mut bitmap, rect, PAINT, filled, None), rect);
                let said = format!("{w} x {h}, filled {filled}");
                assert!(bitmap.count(PAINT) > 0, "{said}: something is in it");
                let marks = bitmap.marks(PAINT);
                for (y, row) in marks.iter().enumerate() {
                    assert_eq!(
                        *row,
                        row.chars().rev().collect::<String>(),
                        "{said}, row {y}: alike left from right"
                    );
                    assert_eq!(
                        *row,
                        marks[(h + 3 - y as i32) as usize],
                        "{said}, row {y}: alike top from bottom"
                    );
                    assert!(
                        !row[..2].contains('#') && !row[(2 + w) as usize..].contains('#'),
                        "{said}, row {y}: nothing outside the rectangle"
                    );
                }
                if filled {
                    continue;
                }
                // The ring is one pixel thick: no pixel of it has its four neighbours edge to edge in it too.
                for y in 0..bitmap.h {
                    for x in 0..bitmap.w {
                        let inked = |x: i32, y: i32| bitmap.get(x, y) == Some(PAINT);
                        let around = [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)];
                        assert!(
                            !(inked(x, y) && around.iter().all(|&(nx, ny)| inked(nx, ny))),
                            "{said}: ({x}, {y}) is inked with all its neighbours"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn ellipses_small_and_large() {
        // A 7 x 5 ellipse: its ring one pixel thick all round, and what it holds.
        let mut bitmap = Bitmap::new(7, 5, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 7, 5), PAINT, false, None);
        assert_eq!(
            bitmap.marks(PAINT),
            [".#####.", "#.....#", "#.....#", "#.....#", ".#####."]
        );
        let mut bitmap = Bitmap::new(7, 5, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 7, 5), PAINT, true, None);
        assert_eq!(
            bitmap.marks(PAINT),
            [".#####.", "#######", "#######", "#######", ".#####."]
        );

        // Small, an ellipse is nearly a box: 5 x 5 comes to an octagon, 3 x 3 to the box itself.
        let mut bitmap = Bitmap::new(5, 5, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 5, 5), PAINT, false, None);
        assert_eq!(bitmap.marks(PAINT), [".###.", "#...#", "#...#", "#...#", ".###."]);
        let mut bitmap = Bitmap::new(3, 3, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 3, 3), PAINT, false, None);
        assert_eq!(bitmap.marks(PAINT), ["###", "#.#", "###"]);
        let mut bitmap = Bitmap::new(3, 3, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 3, 3), PAINT, true, None);
        assert_eq!(bitmap.count(PAINT), 9);

        // One wide is a row, one pixel a pixel.
        let mut bitmap = Bitmap::new(6, 1, GROUND);
        ellipse(&mut bitmap, Rect::new(0, 0, 6, 1), PAINT, false, None);
        assert_eq!(bitmap.count(PAINT), 6);
        let mut bitmap = Bitmap::new(2, 2, GROUND);
        assert_eq!(
            ellipse(&mut bitmap, Rect::new(0, 0, 1, 1), PAINT, false, None),
            Rect::new(0, 0, 1, 1)
        );
        assert_eq!(bitmap.count(PAINT), 1);
    }

    #[test]
    fn a_fill_spreads_over_one_colour_edge_to_edge_and_no_further() {
        // A field with a box's outline in it, and a pixel of another colour in a corner.
        let mut bitmap = Bitmap::new(9, 7, GROUND);
        rectangle(&mut bitmap, Rect::new(3, 1, 4, 3), PAINT, false, None);
        bitmap.set(8, 0, KEY.0);
        assert_eq!(fill(&mut bitmap, (0, 0), OTHER, None), Rect::new(0, 0, 9, 7));
        // The field all round the box: all but the outline's ten pixels, the two inside it, and the corner.
        assert_eq!(bitmap.count(OTHER), 9 * 7 - 10 - 2 - 1);
        assert_eq!((bitmap.get(4, 2), bitmap.get(8, 0)), (Some(GROUND), Some(KEY.0)));

        // Inside the box: only that.
        assert_eq!(fill(&mut bitmap, (4, 2), PAINT, None), Rect::new(4, 2, 2, 1));
        assert_eq!(bitmap.get(4, 2), Some(PAINT));

        // The outline is now joined to the ink inside it, being the same colour: a fill takes both.
        assert_eq!(fill(&mut bitmap, (3, 1), OTHER, None), Rect::new(3, 1, 4, 3));
        assert_eq!(bitmap.count(PAINT), 0);

        // A pixel touched on the diagonal is no part of it: the fill goes edge to edge.
        let mut bitmap = Bitmap::new(4, 2, GROUND);
        bitmap.set(2, 0, PAINT);
        bitmap.set(3, 1, PAINT);
        fill(&mut bitmap, (2, 0), OTHER, None);
        assert_eq!(
            (bitmap.get(2, 0), bitmap.get(3, 1)),
            (Some(OTHER), Some(PAINT))
        );
    }

    #[test]
    fn a_fill_that_would_change_nothing_changes_nothing() {
        let mut bitmap = Bitmap::new(4, 4, GROUND);
        assert_eq!(
            fill(&mut bitmap, (1, 1), GROUND, None),
            Rect::default(),
            "already the colour"
        );
        assert_eq!(fill(&mut bitmap, (9, 9), OTHER, None), Rect::default(), "outside");
        assert_eq!(
            fill(&mut bitmap, (1, 1), OTHER, Some(Rect::new(2, 2, 1, 1))),
            Rect::default(),
            "outside the clip"
        );
        assert_eq!(bitmap.count(OTHER), 0);
    }

    #[test]
    fn a_clip_bounds_the_fill() {
        let mut bitmap = Bitmap::new(6, 4, GROUND);
        let clip = Some(Rect::new(1, 1, 3, 2));
        assert_eq!(fill(&mut bitmap, (2, 1), OTHER, clip), clip.unwrap());
        assert_eq!(bitmap.count(OTHER), 6);
        assert_eq!(
            bitmap.get(0, 1),
            Some(GROUND),
            "the same colour, but outside the clip"
        );
    }

    #[test]
    fn a_fill_within_a_tolerance_takes_the_colours_near_the_seed_s() {
        let grey = |shade: u8| [shade, shade, shade, 255];
        // Three bands of grey a little apart, then one a step further than ten, then one far off.
        let mut bitmap = Bitmap::new(8, 1, grey(100));
        for x in 3..5 {
            bitmap.set(x, 0, grey(105));
        }
        bitmap.set(5, 0, grey(110));
        bitmap.set(6, 0, grey(111));
        bitmap.set(7, 0, grey(200));
        assert_eq!(
            fill_within(&mut bitmap, (0, 0), OTHER, 10, None),
            Rect::new(0, 0, 6, 1),
            "within ten of the seed: the three bands are one region"
        );
        assert_eq!(
            (bitmap.count(OTHER), bitmap.get(6, 0), bitmap.get(7, 0)),
            (6, Some(grey(111)), Some(grey(200)))
        );

        // Exactly, which is a tolerance of nothing: the first band alone.
        let mut bitmap = Bitmap::new(8, 1, grey(100));
        for x in 3..8 {
            bitmap.set(x, 0, grey(105));
        }
        assert_eq!(fill(&mut bitmap, (0, 0), OTHER, None), Rect::new(0, 0, 3, 1));
        assert_eq!(bitmap.get(3, 0), Some(grey(105)));

        // A colour to fill with that is itself within the tolerance: it comes to an end all the same, since
        // what it filled is no longer taken, and it takes the bands near the seed and not only the seed.
        let mut bitmap = Bitmap::new(6, 1, grey(100));
        for x in 3..6 {
            bitmap.set(x, 0, grey(105));
        }
        let near = grey(98);
        assert_eq!(
            fill_within(&mut bitmap, (0, 0), near, 10, None),
            Rect::new(0, 0, 6, 1)
        );
        assert_eq!(bitmap.count(near), 6);

        // Kept to a clip, as any fill.
        let mut bitmap = Bitmap::new(8, 1, grey(100));
        let clip = Rect::new(2, 0, 3, 1);
        assert_eq!(
            fill_within(&mut bitmap, (3, 0), OTHER, 10, Some(clip)),
            clip
        );
    }

    #[test]
    fn a_fill_reaches_a_large_field_once_a_pixel() {
        let mut bitmap = Bitmap::new(300, 200, GROUND);
        assert_eq!(
            fill(&mut bitmap, (150, 100), OTHER, None),
            Rect::new(0, 0, 300, 200)
        );
        assert_eq!(bitmap.count(OTHER), 300 * 200);
    }

    #[test]
    fn flipping_trades_sides_inside_the_rectangle_and_leaves_the_rest() {
        // 1 2 3 over 4 5 6, turned left from right.
        let mut bitmap = Bitmap::new(3, 2, GROUND);
        for (x, y, n) in [(0, 0, 1), (1, 0, 2), (2, 0, 3), (0, 1, 4), (1, 1, 5), (2, 1, 6)] {
            bitmap.set(x, y, [n, 0, 0, 255]);
        }
        let number = |bitmap: &Bitmap, x: i32, y: i32| bitmap.get(x, y).map(|pixel| pixel[0]);
        assert_eq!(flip(&mut bitmap, Rect::new(0, 0, 3, 2), true), Rect::new(0, 0, 3, 2));
        assert_eq!(
            [
                number(&bitmap, 0, 0),
                number(&bitmap, 1, 0),
                number(&bitmap, 2, 0),
                number(&bitmap, 0, 1)
            ],
            [Some(3), Some(2), Some(1), Some(6)]
        );

        // Top from bottom as well, which is half round: 6 5 4 over 3 2 1.
        flip(&mut bitmap, Rect::new(0, 0, 3, 2), false);
        assert_eq!(
            [
                number(&bitmap, 0, 0),
                number(&bitmap, 1, 0),
                number(&bitmap, 2, 1)
            ],
            [Some(6), Some(5), Some(1)]
        );

        // Only the rectangle: a 2 x 2 box inside a 4 x 4 field.
        let mut bitmap = Bitmap::new(4, 4, GROUND);
        bitmap.set(1, 1, PAINT);
        assert_eq!(
            flip(&mut bitmap, Rect::new(1, 1, 2, 2), true),
            Rect::new(1, 1, 2, 2)
        );
        assert_eq!(
            (bitmap.get(1, 1), bitmap.get(2, 1)),
            (Some(GROUND), Some(PAINT))
        );
        flip(&mut bitmap, Rect::new(1, 1, 2, 2), false);
        assert_eq!(
            (bitmap.get(2, 1), bitmap.get(2, 2)),
            (Some(GROUND), Some(PAINT))
        );
        assert_eq!(flip(&mut bitmap, Rect::new(9, 9, 2, 2), true), Rect::default());
    }

    #[test]
    fn clearing_is_a_rectangle_of_nothing() {
        let mut bitmap = Bitmap::new(4, 4, GROUND);
        rectangle(&mut bitmap, Rect::new(1, 1, 2, 2), CLEAR, true, None);
        assert_eq!(bitmap.count(CLEAR), 4);
        assert_eq!(bitmap.get(0, 0), Some(GROUND));
    }

    #[test]
    fn colours_reach_the_surface_as_they_are_stored() {
        let mut bitmap = Bitmap::new(2, 1, GROUND);
        line(&mut bitmap, (0, 0), (1, 0), Colour::rgb(0x12, 0x34, 0x56).0, None);
        assert_eq!(bitmap.get(0, 0), Some([0x56, 0x34, 0x12, 255]), "blue first");
    }
}
