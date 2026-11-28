//! Batch operations on the pixels of a frame: replacing a colour, clearing the specks, and outlining what shows.
//!
//! Each is decided on the pixels as they stand before anything is changed, and then carried out on a [`Surface`]:
//! the top layer of a frame, as the tools draw on, or a copy of it, to see what an operation would do.

use std::collections::{HashMap, HashSet};

use crate::{
    colour::{Colour, Matcher},
    export::Picture,
    frame::Frame,
    paint::{self, Surface},
    palette::{self, Palette},
    rect::Rect,
};

/// What a batch operation does to the pixels of a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Batch {
    /// Every pixel within `tolerance` of the colour `from`, each channel from its own, takes the colour `to`.
    Replace {
        from: Colour,
        to: Colour,
        tolerance: u8,
    },
    /// Specks go, a speck being fewer than `min` pixels. A blob of pixels that show, joined edge to edge, that
    /// stands apart from every other is cleared. A blob of one colour, joined edge to edge, whose neighbours of
    /// other colours are all one colour takes that colour. Both are decided on the pixels as they stood, and
    /// each blob whole: one that lies partly outside where the operation reaches is left alone.
    Despeckle { min: u32 },
    /// The pixels that show nothing, joined edge to edge to one that shows, take the colour; joined only at a
    /// corner too when `corners`.
    Outline { colour: Colour, corners: bool },
}

/// A change to carry out: the pixel at (`x`, `y`) as it is to be.
type Taken = Vec<(i32, i32, [u8; 4])>;

/// Carries `batch` out on `surface`, reaching no pixel outside `clip` when there is one; what each takes a
/// speck or an edge to be is said with it. How many pixels it sets.
pub fn apply<S: Surface>(batch: &Batch, surface: &mut S, clip: Option<Rect>) -> usize {
    let field = Field::of(surface);
    let bounds = field.within(clip);
    let taken = match *batch {
        Batch::Replace {
            from,
            to,
            tolerance,
        } => replace(&field, bounds, Matcher::new(from, tolerance), to.0),
        Batch::Despeckle { min } => despeckle(&field, bounds, min),
        Batch::Outline { colour, corners } => outline(&field, bounds, colour.0, corners),
    };
    for (x, y, pixel) in &taken {
        surface.set(*x, *y, *pixel);
    }
    taken.len()
}

/// `frame` as `batch` leaves it, and how many pixels the batch sets: its top layer drawn on, over the layers under
/// it, as [`crate::Document::batch`] leaves it in a document. With a `palette`, the pixels take its colours, as
/// the indexed mode would have them.
pub fn previewed(
    frame: &Frame,
    batch: &Batch,
    clip: Option<Rect>,
    palette: Option<&Palette>,
) -> (Picture, usize) {
    let Some(top) = frame.top() else {
        return (frame.picture(), 0);
    };
    let mut pixels = Pixels {
        w: frame.w,
        h: frame.h,
        bgra: top.bgra.clone(),
    };
    let changed = apply(batch, &mut pixels, clip);
    if let Some(palette) = palette {
        palette::snap(&mut pixels, frame.rect(), palette);
    }
    let mut shown = frame.clone();
    let last = shown.layers.len() - 1;
    shown.layers[last].bgra = pixels.bgra;
    (shown.picture(), changed)
}

/// [`Batch::Replace`]: the pixels of `bounds` that are of the colour and not already the other one.
fn replace(field: &Field, bounds: Rect, from: Matcher, to: [u8; 4]) -> Taken {
    field
        .pixels(bounds)
        .filter(|(_, _, pixel)| *pixel != to && from.matches(*pixel))
        .map(|(x, y, _)| (x, y, to))
        .collect()
}

/// [`Batch::Outline`]: the pixels of `bounds` that show nothing beside one that shows.
fn outline(field: &Field, bounds: Rect, colour: [u8; 4], corners: bool) -> Taken {
    field
        .pixels(bounds)
        .filter(|(x, y, pixel)| pixel[3] == 0 && beside(field, *x, *y, corners))
        .map(|(x, y, _)| (x, y, colour))
        .collect()
}

/// The four ways off a pixel edge to edge.
const EDGES: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// The four ways off a pixel at a corner.
const CORNERS: [(i32, i32); 4] = [(-1, -1), (1, -1), (-1, 1), (1, 1)];

/// Whether a pixel that shows nothing at (`x`, `y`) has one that shows beside it: edge to edge, and at a corner
/// too when `corners`.
fn beside(field: &Field, x: i32, y: i32, corners: bool) -> bool {
    EDGES
        .iter()
        .chain(corners.then_some(CORNERS.as_slice()).unwrap_or(&[]))
        .any(|&(dx, dy)| field.shows(x + dx, y + dy))
}

/// [`Batch::Despeckle`]: the blobs of one colour take their neighbours' first, and the blobs that stand apart are
/// cleared over them, so that where both take a pixel it is cleared.
fn despeckle(field: &Field, bounds: Rect, min: u32) -> Taken {
    let shown = |x: i32, y: i32| field.pixel(x, y).filter(|pixel| pixel[3] != 0);
    let mut taken: HashMap<(i32, i32), [u8; 4]> = HashMap::new();
    for blob in blobs(field, bounds, min, shown, |a, b| a == b) {
        if blob.speck(min)
            && let Some(colour) = blob.takes(field)
        {
            taken.extend(blob.at.iter().map(|&at| (at, colour)));
        }
    }
    for blob in blobs(field, bounds, min, shown, |_, _| true) {
        if blob.speck(min) {
            taken.extend(blob.at.iter().map(|&at| (at, paint::CLEAR)));
        }
    }
    taken
        .into_iter()
        .map(|((x, y), pixel)| (x, y, pixel))
        .collect()
}

/// A blob of pixels that are alike, each joined edge to edge to the next.
struct Blob {
    /// Where its pixels lie, for as long as the blob is smaller than the least that makes it no speck; then no
    /// longer, since nothing is done to it.
    at: Vec<(i32, i32)>,
    /// How many pixels it has.
    pixels: u32,
    /// Whether every pixel lies inside where the operation reaches.
    inside: bool,
}

impl Blob {
    /// Whether it is a speck: fewer than `min` pixels, all of them where the operation reaches.
    fn speck(&self, min: u32) -> bool {
        self.pixels < min && self.inside
    }

    /// The colour a blob of one colour takes: that of its neighbours of other colours, when they are all one
    /// colour and there are any. What shows nothing is one colour, whatever it stores.
    fn takes(&self, field: &Field) -> Option<[u8; 4]> {
        let (x, y) = self.at[0];
        let mine = field.pixel(x, y).expect("a pixel of the field");
        let at: HashSet<(i32, i32)> = self.at.iter().copied().collect();
        let mut around: Option<Option<[u8; 4]>> = None;
        for &(x, y) in &self.at {
            for (dx, dy) in EDGES.iter().chain(&CORNERS) {
                let (nx, ny) = (x + dx, y + dy);
                if at.contains(&(nx, ny)) {
                    continue;
                }
                let Some(pixel) = field.pixel(nx, ny) else {
                    continue;
                };
                // A neighbour of the blob's own colour, joined to it only at a corner, is no other colour.
                if pixel == mine {
                    continue;
                }
                let shown = if pixel[3] == 0 { paint::CLEAR } else { pixel };
                around = match (around, shown) {
                    (None, shown) => Some(Some(shown)),
                    (Some(Some(so_far)), shown) if so_far == shown => Some(Some(shown)),
                    _ => return None,
                };
            }
        }
        around.flatten()
    }
}

/// The blobs of the field's pixels that `one` says are of a kind, each joined edge to edge to the ones that
/// `same` says are alike.
fn blobs(
    field: &Field,
    bounds: Rect,
    min: u32,
    one: impl Fn(i32, i32) -> Option<[u8; 4]>,
    same: impl Fn([u8; 4], [u8; 4]) -> bool,
) -> Vec<Blob> {
    let mut seen = vec![false; (field.w * field.h) as usize];
    let mut blobs = Vec::new();
    for y in 0..field.h {
        for x in 0..field.w {
            let seed = (y * field.w + x) as usize;
            if seen[seed] {
                continue;
            }
            seen[seed] = true;
            let Some(colour) = one(x, y) else {
                continue;
            };
            let mut blob = Blob {
                at: Vec::new(),
                pixels: 0,
                inside: true,
            };
            let mut stack = vec![(x, y)];
            while let Some((x, y)) = stack.pop() {
                blob.pixels += 1;
                blob.inside &= bounds.contains(x, y);
                if blob.pixels < min {
                    blob.at.push((x, y));
                }
                for (dx, dy) in EDGES {
                    let (nx, ny) = (x + dx, y + dy);
                    // A pixel not of the kind, or of the kind but not alike, is left alone: the latter to be
                    // the start of another blob.
                    if !one(nx, ny).is_some_and(|next| same(colour, next)) {
                        continue;
                    }
                    let at = (ny * field.w + nx) as usize;
                    if seen[at] {
                        continue;
                    }
                    seen[at] = true;
                    stack.push((nx, ny));
                }
            }
            blobs.push(blob);
        }
    }
    blobs
}

/// The pixels of a surface as they stand, to decide on while nothing is changed yet.
struct Field {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
}

impl Field {
    fn of<S: Surface>(surface: &S) -> Self {
        let (w, h) = surface.size();
        let mut bgra = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(&surface.get(x, y).expect("on the surface"));
            }
        }
        Self { w, h, bgra }
    }

    /// Where an operation reaches: `clip`, and the whole field, cut to the field.
    fn within(&self, clip: Option<Rect>) -> Rect {
        clip.unwrap_or(Rect::new(0, 0, self.w, self.h))
            .clip_to(Rect::new(0, 0, self.w, self.h))
    }

    /// The pixel at (`x`, `y`); `None` off the field.
    fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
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

    /// Whether the pixel at (`x`, `y`) shows; off the field nothing does.
    fn shows(&self, x: i32, y: i32) -> bool {
        self.pixel(x, y).is_some_and(|pixel| pixel[3] != 0)
    }

    /// Each pixel of `rect`, which lies on the field, with where it lies.
    fn pixels(&self, rect: Rect) -> impl Iterator<Item = (i32, i32, [u8; 4])> + '_ {
        (rect.y..rect.bottom()).flat_map(move |y| {
            (rect.x..rect.right())
                .map(move |x| (x, y, self.pixel(x, y).expect("the rect lies on the field")))
        })
    }
}

/// A layer's pixels to draw on apart from any document.
struct Pixels {
    w: i32,
    h: i32,
    bgra: Vec<u8>,
}

impl Surface for Pixels {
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
        if let Some(at) = self.get(x, y).map(|_| ((y * self.w + x) * 4) as usize) {
            self.bgra[at..at + 4].copy_from_slice(&bgra);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Batch, apply, previewed};
    use crate::{
        colour::Colour,
        frame::{Frame, Layer},
        paint::{self, Surface},
        palette::Palette,
        rect::Rect,
        testkit::{Bitmap, INK, KEY, PAPER},
    };

    /// Colours to draw with that the sheet does not hold.
    const RED: Colour = Colour::rgb(0xFF, 0x00, 0x00);
    const BLUE: Colour = Colour::rgb(0x00, 0x00, 0xFF);

    /// The pixels of a bitmap, a row a string: `i` the ink, `k` the key colour, `p` the paper, `r` red, `b` blue,
    /// `.` nothing showing, and `?` anything else.
    fn rows(bitmap: &Bitmap) -> Vec<String> {
        (0..bitmap.size().1)
            .map(|y| {
                (0..bitmap.size().0)
                    .map(|x| match bitmap.pixel(x, y) {
                        Some(pixel) if pixel == INK.0 => 'i',
                        Some(pixel) if pixel == KEY.0 => 'k',
                        Some(pixel) if pixel == PAPER.0 => 'p',
                        Some(pixel) if pixel == RED.0 => 'r',
                        Some(pixel) if pixel == BLUE.0 => 'b',
                        Some(pixel) if pixel[3] == 0 => '.',
                        Some(_) => '?',
                        None => ' ',
                    })
                    .collect()
            })
            .collect()
    }

    /// A bitmap from rows of those characters.
    fn field(rows: &[&str]) -> Bitmap {
        let mut bitmap = Bitmap::new(rows[0].len() as i32, rows.len() as i32, paint::CLEAR);
        for (y, row) in rows.iter().enumerate() {
            for (x, mark) in row.bytes().enumerate() {
                let pixel = match mark {
                    b'i' => INK.0,
                    b'k' => KEY.0,
                    b'p' => PAPER.0,
                    b'r' => RED.0,
                    b'b' => BLUE.0,
                    _ => continue,
                };
                bitmap.set(x as i32, y as i32, pixel);
            }
        }
        bitmap
    }

    /// A layer of `w x h` pixels, each `pixel`.
    fn layer(w: i32, h: i32, pixel: [u8; 4]) -> Layer {
        Layer {
            bgra: pixel
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
        }
    }

    #[test]
    fn a_colour_is_replaced_where_it_is_within_the_tolerance_and_nowhere_else() {
        let replace = Batch::Replace {
            from: INK,
            to: RED,
            tolerance: 0,
        };
        let mut bitmap = field(&["iikpp", "ki...", "iiikk"]);
        assert_eq!(apply(&replace, &mut bitmap, None), 6);
        assert_eq!(rows(&bitmap), ["rrkpp", "kr...", "rrrkk"]);
        // A pixel already the other colour is not set again.
        assert_eq!(apply(&replace, &mut bitmap, None), 0);

        // Kept to a selection, and cut to the surface.
        let mut bitmap = field(&["iikpp", "ki...", "iiikk"]);
        assert_eq!(apply(&replace, &mut bitmap, Some(Rect::new(1, 1, 4, 4))), 3);
        assert_eq!(rows(&bitmap), ["iikpp", "kr...", "irrkk"]);
        let mut bitmap = field(&["iikpp", "ki...", "iiikk"]);
        assert_eq!(apply(&replace, &mut bitmap, Some(Rect::new(9, 9, 2, 2))), 0);

        // Each channel may be as far off as the tolerance, the alpha too; one further is another colour.
        let mut bitmap = Bitmap::new(5, 1, INK.0);
        bitmap.set(1, 0, [0x82, 0x42, 0x22, 255]);
        bitmap.set(2, 0, [0x81, 0x41, 0x21, 255]);
        bitmap.set(3, 0, [0x80, 0x40, 0x20, 253]);
        bitmap.set(4, 0, [0x80, 0x40, 0x20, 251]);
        let near = Batch::Replace {
            from: INK,
            to: RED,
            tolerance: 2,
        };
        assert_eq!(
            apply(&near, &mut bitmap, None),
            4,
            "the ink itself, the two a little off, and the one a little see-through"
        );
        assert_eq!(bitmap.count(RED.0), 4);
        assert_eq!(bitmap.pixel(4, 0), Some([0x80, 0x40, 0x20, 251]));
    }

    #[test]
    fn an_outline_takes_the_pixels_that_show_nothing_beside_what_shows() {
        let outline = |corners| Batch::Outline {
            colour: RED,
            corners,
        };
        // A two by two block of ink in the middle.
        let mut bitmap = field(&[".....", ".ii..", ".ii..", "....."]);
        assert_eq!(apply(&outline(false), &mut bitmap, None), 8);
        assert_eq!(
            rows(&bitmap),
            [".rr..", "riir.", "riir.", ".rr.."],
            "edge to edge with the block"
        );
        let mut bitmap = field(&[".....", ".ii..", ".ii..", "....."]);
        assert_eq!(apply(&outline(true), &mut bitmap, None), 12);
        assert_eq!(
            rows(&bitmap),
            ["rrrr.", "riir.", "riir.", "rrrr."],
            "and at its corners"
        );
        // What shows is left as it is.
        assert_eq!(bitmap.count(INK.0), 4);

        // One pixel alone, with its corners: all eight around it, the four it touches only at a corner among
        // them.
        let mut bitmap = field(&[".....", ".....", "..i..", ".....", "....."]);
        assert_eq!(apply(&outline(true), &mut bitmap, None), 8);
        assert_eq!(rows(&bitmap), [".....", ".rrr.", ".rir.", ".rrr.", "....."]);

        // Off the edge of the frame there is nothing to take.
        let mut bitmap = field(&["ii...", "....."]);
        assert_eq!(apply(&outline(false), &mut bitmap, None), 3);
        assert_eq!(rows(&bitmap), ["iir..", "rr..."]);
        // Kept to a selection, the pixels inside it are taken, beside what shows inside or out. The selection
        // here holds none that show, and (1, 1) is taken all the same; (2, 0) shows nothing beside what shows,
        // and lies outside.
        let mut bitmap = field(&["ii...", "....."]);
        assert_eq!(
            apply(&outline(false), &mut bitmap, Some(Rect::new(1, 1, 4, 1))),
            1
        );
        assert_eq!(rows(&bitmap), ["ii...", ".r..."]);
        // One that shows in part is one that shows.
        let mut bitmap = Bitmap::new(3, 1, paint::CLEAR);
        bitmap.set(1, 0, [0, 0, 0, 128]);
        assert_eq!(apply(&outline(false), &mut bitmap, None), 2);
    }

    #[test]
    fn specks_go_and_what_is_no_speck_stays() {
        // A block of ink with a blue pixel inside it and a paper one on its edge, and two of paper apart.
        let specked = || {
            let mut bitmap = field(&["iiip..", "ibi...", "iii...", "...pp.", "......"]);
            bitmap.set(1, 1, BLUE.0);
            bitmap
        };
        let specks = |min| Batch::Despeckle { min };

        // Under two pixels: the blue one takes the ink around it. The paper one on the edge has more than one
        // colour around it, and the two apart are no speck.
        let mut bitmap = specked();
        assert_eq!(apply(&specks(2), &mut bitmap, None), 1);
        assert_eq!(
            rows(&bitmap),
            ["iiip..", "iii...", "iii...", "...pp.", "......"]
        );

        // Under three: the two apart go too.
        let mut bitmap = specked();
        assert_eq!(apply(&specks(3), &mut bitmap, None), 3);
        assert_eq!(
            rows(&bitmap),
            ["iiip..", "iii...", "iii...", "......", "......"]
        );

        // Under eleven the block is a speck itself, ten pixels that show joined edge to edge.
        let mut bitmap = specked();
        assert_eq!(apply(&specks(11), &mut bitmap, None), 12);
        assert_eq!(
            bitmap.count(paint::CLEAR),
            30,
            "every pixel of the five by six"
        );

        // One pixel is no speck.
        let mut bitmap = specked();
        assert_eq!(apply(&specks(1), &mut bitmap, None), 0);
    }

    #[test]
    fn a_speck_is_judged_on_the_pixels_as_they_stood() {
        // Two specks of different colours inside the ink, side by side: each has two colours around it, and each
        // stays.
        let mut bitmap = field(&["iii", "irk", "iii"]);
        assert_eq!(apply(&Batch::Despeckle { min: 2 }, &mut bitmap, None), 0);
        assert_eq!(rows(&bitmap), ["iii", "irk", "iii"]);

        // Two of one colour joined only at a corner are two specks, and each takes the colour around them both.
        let mut bitmap = field(&["ppp", "pip", "ppp"]);
        bitmap.set(2, 2, INK.0);
        assert_eq!(apply(&Batch::Despeckle { min: 2 }, &mut bitmap, None), 2);
        assert_eq!(rows(&bitmap), ["ppp", "ppp", "ppp"]);

        // A blob that shows with nothing but what shows nothing around it goes, under either rule.
        let mut bitmap = field(&["..i..", "....."]);
        assert_eq!(apply(&Batch::Despeckle { min: 2 }, &mut bitmap, None), 1);
        assert_eq!(rows(&bitmap), [".....", "....."]);
        let mut bitmap = Bitmap::new(3, 1, [9, 9, 9, 0]);
        bitmap.set(1, 0, INK.0);
        assert_eq!(
            apply(&Batch::Despeckle { min: 2 }, &mut bitmap, None),
            1,
            "what shows nothing is one colour, whatever it stores"
        );
        assert_eq!(bitmap.pixel(1, 0), Some(paint::CLEAR));
    }

    #[test]
    fn a_speck_partly_outside_where_the_operation_reaches_is_left_alone() {
        let under_three = Batch::Despeckle { min: 3 };
        // Two of blue inside the ink. The selection holds one of them and not the other: the blob is not whole
        // inside it, and stays.
        let mut bitmap = field(&["iiii", "ibbi", "iiii"]);
        assert_eq!(
            apply(&under_three, &mut bitmap, Some(Rect::new(2, 1, 2, 2))),
            0
        );
        assert_eq!(bitmap.pixel(2, 1), Some(BLUE.0));
        // The selection holds both: they take the ink, which is looked for outside the selection too.
        assert_eq!(
            apply(&under_three, &mut bitmap, Some(Rect::new(1, 1, 2, 1))),
            2
        );
        assert_eq!(rows(&bitmap), ["iiii", "iiii", "iiii"]);

        // Two of red joined, standing apart. The selection over one of them leaves the blob, being partly
        // outside; over both, the blob goes.
        let mut bitmap = field(&["rr..", "...."]);
        assert_eq!(
            apply(&under_three, &mut bitmap, Some(Rect::new(1, 0, 3, 2))),
            0,
            "the blob of two is partly outside"
        );
        assert_eq!(
            apply(&under_three, &mut bitmap, Some(Rect::new(0, 0, 2, 1))),
            2,
            "and whole inside, goes"
        );
        assert_eq!(rows(&bitmap), ["....", "...."]);
    }

    #[test]
    fn a_frame_is_previewed_as_the_batch_leaves_it_and_its_lower_layers_show_through() {
        // The lower layer all paper. The top one, ink in a two by two at the frame's corner and nothing else.
        let mut top = layer(5, 5, paint::CLEAR);
        for y in 0..2 {
            for x in 0..2 {
                let at = ((y * 5 + x) * 4) as usize;
                top.bgra[at..at + 4].copy_from_slice(&INK.0);
            }
        }
        let frame = Frame {
            w: 5,
            h: 5,
            layers: vec![layer(5, 5, PAPER.0), top],
            name: "two".into(),
            version: 0,
        };
        let outline = Batch::Outline {
            colour: RED,
            corners: true,
        };
        let (shown, changed) = previewed(&frame, &outline, None, None);
        // Around a two by two block at the frame's corner: three beside an edge, and two at a corner.
        assert_eq!(changed, 5);
        assert_eq!((shown.w, shown.h), (5, 5));
        assert_eq!(shown.pixel(2, 0), Some(RED.0));
        assert_eq!(shown.pixel(2, 2), Some(RED.0), "at the corner");
        assert_eq!(
            shown.pixel(3, 3),
            Some(PAPER.0),
            "the lower layer shows where the top one shows nothing"
        );
        assert_eq!(shown.pixel(0, 0), Some(INK.0));
        assert_eq!(
            frame.picture().pixel(2, 0),
            Some(PAPER.0),
            "the frame itself stands"
        );

        // Kept to a selection.
        let (shown, changed) = previewed(&frame, &outline, Some(Rect::new(2, 0, 3, 2)), None);
        assert_eq!(changed, 2, "(2, 0) and (2, 1)");
        assert_eq!(
            (shown.pixel(2, 2), shown.pixel(0, 2)),
            (Some(PAPER.0), Some(PAPER.0)),
            "outside the selection nothing is drawn"
        );

        // With a palette, the top layer takes its colours, the pixels drawn and the rest alike.
        let palette = Palette::of([KEY.0].into_iter(), 255);
        let (shown, _) = previewed(&frame, &outline, None, Some(&palette));
        assert_eq!(
            shown.pixel(2, 0),
            Some(KEY.0),
            "the red goes to the key colour, the only one"
        );
        assert_eq!(shown.pixel(0, 0), Some(KEY.0), "and the ink with it");
        assert_eq!(
            shown.pixel(3, 3),
            Some(PAPER.0),
            "what shows nothing on the top layer still shows the one under it"
        );
    }
}
