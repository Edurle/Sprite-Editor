//! Shrinking a model's picture to a sprite's size, and cleaning up what shows.
//!
//! A picture from an image model looks like pixel art but is an ordinary large image: blocks of pixels with
//! anti-aliased edges, 256 levels of alpha and thousands of colours. [`pixelate`] makes a small sprite of it in
//! steps, each switched by [`Pixelate`] and none by default, since what a model gives is used as it stands unless
//! asked: shrunk, one bit of alpha, the colours kept to a number or to the document's palette, and the fringe
//! cleared.

use anyhow::{Context as _, Result, bail};

use crate::{SheetImage, paint::Surface, palette::{self, Palette}};

/// How the shrink takes each pixel of the small picture from the big one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Resample {
    /// The average of the pixels each small pixel covers.
    #[default]
    Area,
    /// The one pixel at the centre of what each small pixel covers.
    Nearest,
}

/// What is done to a picture; the default does nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pixelate {
    /// The size asked; `None` leaves the picture the size it is.
    pub size: Option<(i32, i32)>,
    pub resample: Resample,
    /// Alpha under this becomes clear and the rest opaque; `None` leaves alpha alone.
    pub alpha: Option<u8>,
    /// Whether the colour under a clear pixel becomes that of the nearest pixel that shows, so that nothing bleeds
    /// out when the sprite is filtered later.
    pub defringe: bool,
    /// The number of colours to keep, taken from the picture's own; `None` leaves the colours alone.
    pub colours: Option<u16>,
    /// Whether the colours that show become the nearest of the document's palette.
    pub to_palette: bool,
}

impl Default for Pixelate {
    fn default() -> Self {
        Self {
            size: None,
            resample: Resample::Area,
            alpha: None,
            defringe: false,
            colours: None,
            to_palette: false,
        }
    }
}

impl Pixelate {
    /// Whether anything would be done.
    pub fn is_off(&self) -> bool {
        self.size.is_none()
            && self.alpha.is_none()
            && !self.defringe
            && self.colours.is_none()
            && !self.to_palette
    }

    /// The preset for pixel art: the size asked (when there is one), one bit of alpha at 128, the fringe cleared
    /// and 16 colours; not the palette.
    pub fn pixel_art(size: Option<(i32, i32)>) -> Self {
        Self {
            size,
            resample: Resample::Area,
            alpha: Some(128),
            defringe: true,
            colours: Some(16),
            to_palette: false,
        }
    }
}

/// Shrinks `big` to the size asked, keeps one bit of alpha, keeps the colours to a number or to a palette, and
/// clears the fringe, each as `how` asks and in that order. `palette` is the document's, for `to_palette`.
///
/// Asked for both, the colours are first kept to the number and then snapped to the palette. A picture with no
/// pixel comes back clear, at the size asked.
pub fn pixelate(big: &SheetImage, how: &Pixelate, palette: Option<&Palette>) -> Result<SheetImage> {
    if let Some((w, h)) = how.size
        && (w < 1 || h < 1)
    {
        bail!("the size asked, {w} x {h}, needs a pixel on each side");
    }
    if how.colours == Some(0) {
        bail!("0 colours were asked for, and at least one is needed");
    }
    let document = if how.to_palette {
        Some(palette.context("the document's palette was asked for and there is none")?)
    } else {
        None
    };
    if how.is_off() {
        return Ok(big.clone());
    }
    let mut small = match how.size {
        Some((w, h)) => resized(big, w, h, how.resample),
        None => big.clone(),
    };
    if let Some(under) = how.alpha {
        one_bit(&mut small.bgra, under);
    }
    if let Some(n) = how.colours {
        // The picture's own colours. A palette holds at most `palette::MOST`, so more asked than that keeps that
        // many.
        let own = Palette::of(palette::pixels(&small.bgra), usize::from(n));
        // With nothing showing there is no colour to keep, and nothing to snap.
        if !own.is_empty() {
            snapped(&mut small, &own);
        }
    }
    if let Some(palette) = document {
        snapped(&mut small, palette);
    }
    if how.defringe {
        defringe(&mut small);
    }
    Ok(small)
}

/// `image` at `w x h`, smaller or larger, and nothing else done: each pixel the average of the ones it covers
/// with [`Resample::Area`], or the one at the centre of them with [`Resample::Nearest`]. A picture with no pixel
/// gives a clear one.
pub fn resized(image: &SheetImage, w: i32, h: i32, how: Resample) -> SheetImage {
    match how {
        Resample::Area => averaged(image, w, h),
        Resample::Nearest => centred(image, w, h),
    }
}

/// `big` at `w x h`, each pixel the average of the ones it covers: its alpha the plain average of theirs, and its
/// colour theirs counted by their alpha. That is the average of the colours premultiplied by alpha divided back by
/// the alpha, so what lies under a pixel that shows nothing counts for nothing; where nothing shows, the colour is
/// black. A picture with no pixel gives a clear one.
fn averaged(big: &SheetImage, w: i32, h: i32) -> SheetImage {
    if big.w < 1 || big.h < 1 {
        return SheetImage::new(w, h);
    }
    // What each small line lies over, in wths and hths of a big line, so that the sums below are whole numbers
    // and every average comes out the same whatever the ratio.
    let columns: Vec<Vec<(usize, i64)>> = (0..w as i64)
        .map(|x| cover(x, w as i64, big.w as i64))
        .collect();
    let rows: Vec<Vec<(usize, i64)>> = (0..h as i64)
        .map(|y| cover(y, h as i64, big.h as i64))
        .collect();
    // What each small pixel covers, in those units.
    let whole = i64::from(big.w) * i64::from(big.h);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for (y, rows) in rows.iter().enumerate() {
        for (x, columns) in columns.iter().enumerate() {
            let (mut shown, mut colour) = (0i64, [0i64; 3]);
            for &(sy, down) in rows {
                for &(sx, across) in columns {
                    let at = (sy * big.w as usize + sx) * 4;
                    let pixel = &big.bgra[at..at + 4];
                    // The pixel's share of the small pixel, by how much of it shows.
                    let share = down * across * i64::from(pixel[3]);
                    for channel in 0..3 {
                        colour[channel] += share * i64::from(pixel[channel]);
                    }
                    shown += share;
                }
            }
            let to = (y * w as usize + x) * 4;
            bgra[to..to + 4].copy_from_slice(&mixed(colour, shown, whole));
        }
    }
    SheetImage { w, h, bgra }
}

/// The pixel that shows `shown` of the `whole` a small pixel covers, in the colour `colour` that shows with it:
/// each to the nearest, half up. Where nothing shows the colour is black, there being nothing to divide by.
fn mixed(colour: [i64; 3], shown: i64, whole: i64) -> [u8; 4] {
    let nearest = |part: i64, of: i64| ((2 * part + of) / (2 * of)) as u8;
    let mut pixel = [0, 0, 0, nearest(shown, whole)];
    if shown > 0 {
        for channel in 0..3 {
            pixel[channel] = nearest(colour[channel], shown);
        }
    }
    pixel
}

/// The lines of `length` that the line `at` of `count` lines lies over, each with how much of `at` it takes, in
/// `count`ths of a line; together they take all of it.
fn cover(at: i64, count: i64, length: i64) -> Vec<(usize, i64)> {
    let from = at * length;
    let to = from + length;
    let mut lines = Vec::new();
    let mut line = from / count;
    while line * count < to {
        let share = to.min((line + 1) * count) - from.max(line * count);
        lines.push((line as usize, share));
        line += 1;
    }
    lines
}

/// `big` at `w x h`, each pixel the one at the centre of what it covers. A picture with no pixel gives a clear one.
fn centred(big: &SheetImage, w: i32, h: i32) -> SheetImage {
    if big.w < 1 || big.h < 1 {
        return SheetImage::new(w, h);
    }
    let columns: Vec<usize> = (0..w).map(|x| centre(x, w, big.w)).collect();
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let row = centre(y, h, big.h) * big.w as usize;
        for column in &columns {
            let at = (row + column) * 4;
            bgra.extend_from_slice(&big.bgra[at..at + 4]);
        }
    }
    SheetImage { w, h, bgra }
}

/// The line of `length` at the centre of what the line `at` of `count` lines covers.
fn centre(at: i32, count: i32, length: i32) -> usize {
    (i64::from(2 * at + 1) * i64::from(length) / i64::from(2 * count)) as usize
}

/// Makes every alpha under `under` 0 and every other 255; the colours stay.
fn one_bit(bgra: &mut [u8], under: u8) {
    for pixel in bgra.chunks_exact_mut(4) {
        pixel[3] = if pixel[3] < under { 0 } else { 255 };
    }
}

/// Makes every pixel of `image` that shows the nearest colour of `palette`, as [`palette::snap`] does.
fn snapped(image: &mut SheetImage, palette: &Palette) {
    let whole = image.rect();
    palette::snap(&mut Pixels(image), whole, palette);
}

/// A picture's pixels to draw on apart from any document, for the palette to snap.
struct Pixels<'a>(&'a mut SheetImage);

impl Surface for Pixels<'_> {
    fn size(&self) -> (i32, i32) {
        (self.0.w, self.0.h)
    }

    fn get(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        self.0.pixel(x, y)
    }

    fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]) {
        let image = &mut *self.0;
        if let Some(at) = image.pixel(x, y).map(|_| ((y * image.w + x) * 4) as usize) {
            image.bgra[at..at + 4].copy_from_slice(&bgra);
        }
    }
}

/// Makes the colour under each pixel that shows nothing that of the nearest pixel that shows, joined edge to edge;
/// of two as near, the one first in reading order. Where nothing shows, black lies under everything.
fn defringe(image: &mut SheetImage) {
    let (w, h) = (image.w as usize, image.h as usize);
    // Each colour spreads from its pixel over the pixels that show nothing, a step at a time, so the nearest
    // reaches a pixel first. The pixels that show stand in the queue in reading order, and so do those each step
    // out, each having taken its colour from the first to reach it: of two as near, the first in reading order.
    let mut spread = vec![false; w * h];
    let mut queue = Vec::new();
    for (at, pixel) in image.bgra.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            spread[at] = true;
            queue.push(at);
        }
    }
    if queue.is_empty() {
        for pixel in image.bgra.chunks_exact_mut(4) {
            pixel[..3].fill(0);
        }
        return;
    }
    let mut head = 0;
    while let Some(&from) = queue.get(head) {
        head += 1;
        let at = from * 4;
        let colour = [image.bgra[at], image.bgra[at + 1], image.bgra[at + 2]];
        let (x, y) = (from % w, from / w);
        let mut reach = |to: usize| {
            if !spread[to] {
                spread[to] = true;
                let at = to * 4;
                image.bgra[at..at + 3].copy_from_slice(&colour);
                queue.push(to);
            }
        };
        if x > 0 {
            reach(from - 1);
        }
        if x + 1 < w {
            reach(from + 1);
        }
        if y > 0 {
            reach(from - w);
        }
        if y + 1 < h {
            reach(from + w);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::{Pixelate, Resample, pixelate, resized};
    use crate::{
        SheetImage,
        colour::Colour,
        palette::Palette,
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    const BLACK: Colour = Colour::rgb(0, 0, 0);
    const WHITE: Colour = Colour::rgb(0xFF, 0xFF, 0xFF);
    const RED: Colour = Colour::rgb(0xFF, 0x00, 0x00);

    /// Nothing showing over magenta: what must never show, whatever is done to the picture.
    const CLEAR: Colour = Colour([0xFF, 0x00, 0xFF, 0x00]);

    /// A grey of `level`.
    const fn grey(level: u8) -> Colour {
        Colour::rgb(level, level, level)
    }

    /// A colour from red, green, blue and alpha.
    const fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Colour {
        Colour([blue, green, red, alpha])
    }

    /// `colour` as it lies under a pixel that shows nothing.
    fn hidden(colour: Colour) -> [u8; 4] {
        let [blue, green, red, _] = colour.0;
        [blue, green, red, 0]
    }

    /// The shrink to `size` and nothing else, by area.
    fn shrink(size: (i32, i32)) -> Pixelate {
        Pixelate { size: Some(size), ..Pixelate::default() }
    }

    /// The shrink to `size` and nothing else, the nearest way.
    fn nearest(size: (i32, i32)) -> Pixelate {
        Pixelate { size: Some(size), resample: Resample::Nearest, ..Pixelate::default() }
    }

    /// The fringe cleared, and nothing else.
    fn defringed() -> Pixelate {
        Pixelate { defringe: true, ..Pixelate::default() }
    }

    /// `big` through `how`, with no document's palette.
    fn through(big: &SheetImage, how: &Pixelate) -> SheetImage {
        pixelate(big, how, None).expect("pixelated")
    }

    /// The pixels of `image`, blue, green, red, alpha each.
    fn pixels(image: &SheetImage) -> Vec<[u8; 4]> {
        crate::palette::pixels(&image.bgra).collect()
    }

    /// The colours `image` shows, each once.
    fn colours(image: &SheetImage) -> Vec<[u8; 4]> {
        let mut shown: Vec<[u8; 4]> = pixels(image)
            .into_iter()
            .filter(|pixel| pixel[3] != 0)
            .collect();
        shown.sort_unstable();
        shown.dedup();
        shown
    }

    /// The colour of the block at place `at` of a 4 x 4 pattern; no two alike.
    fn block(at: usize) -> Colour {
        Colour::rgb((at * 17) as u8, (at * 43 + 100) as u8, (255 - at * 15) as u8)
    }

    /// A 64 x 64 picture of 4 x 4 blocks of 16 pixels, each in the colour of its place.
    fn blocks() -> SheetImage {
        let mut image = SheetImage::new(64, 64);
        for at in 0..16 {
            let (x, y) = ((at % 4) * 16, (at / 4) * 16);
            testkit::fill(&mut image, Rect::new(x as i32, y as i32, 16, 16), block(at));
        }
        image
    }

    #[test]
    fn the_default_changes_nothing() {
        let big = blocks();
        let off = Pixelate::default();
        assert!(off.is_off());
        let back = through(&big, &off);
        assert_eq!((back.w, back.h), (64, 64));
        assert_eq!(back, big, "the same picture, bytes and all");
    }

    #[test]
    fn equal_blocks_shrink_to_exactly_their_colours_whichever_way_the_pixels_are_taken() {
        let big = blocks();
        let pattern: Vec<[u8; 4]> = (0..16).map(|at| block(at).0).collect();
        for how in [shrink((4, 4)), nearest((4, 4))] {
            let small = through(&big, &how);
            assert_eq!((small.w, small.h), (4, 4));
            assert_eq!(pixels(&small), pattern, "{how:?}");

            // Shrunk to the size it has, it comes back as it is: each pixel covers itself alone.
            let own = Pixelate { size: Some((64, 64)), ..how };
            assert_eq!(through(&big, &own), big, "{how:?} at its own size");
        }
    }

    #[test]
    fn a_picture_is_resized_on_its_own_both_ways_and_what_grew_by_the_nearest_shrinks_back_exactly() {
        let big = blocks();
        let grown = resized(&big, 256, 256, Resample::Nearest);
        assert_eq!((grown.w, grown.h), (256, 256));
        assert_eq!(grown.pixel(0, 0), Some(block(0).0));
        assert_eq!(grown.pixel(255, 255), Some(block(15).0));
        // Grown by the nearest and shrunk by the nearest is the picture it was, pixel for pixel.
        assert_eq!(resized(&grown, 64, 64, Resample::Nearest), big);
        // Grown by the area: every pixel covers one whole one, and is that one.
        assert_eq!(resized(&big, 256, 256, Resample::Area), grown);
        // Shrunk to one pixel and to a size that is no multiple of the picture's.
        let one = resized(&big, 1, 1, Resample::Area);
        assert_eq!((one.w, one.h, one.bgra.len()), (1, 1, 4));
        let odd = resized(&big, 3, 5, Resample::Nearest);
        assert_eq!((odd.w, odd.h, odd.bgra.len()), (3, 5, 60));
        // A picture with no pixel gives a clear one of the size asked.
        assert_eq!(resized(&SheetImage::new(0, 1), 4, 2, Resample::Nearest).bgra, vec![0; 32]);
        assert_eq!(resized(&SheetImage::new(1, 0), 4, 2, Resample::Area).bgra, vec![0; 32]);
    }

    #[test]
    fn a_ratio_that_is_not_whole_averages_exactly_what_each_pixel_covers() {
        // Black, black, white, at 2 wide: the first covers black and black, the second half a black and the white,
        // two thirds of which show: 170.
        let mut big = testkit::sheet(3, 1, BLACK);
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), WHITE);
        let small = through(&big, &shrink((2, 1)));
        assert_eq!(pixels(&small), [BLACK.0, grey(170).0]);

        // The same across and down, black along the top and the left and white elsewhere: of the pixel at (0, 0) a
        // ninth shows white, of (1, 0) a third, of (0, 1) as much, and of (1, 1) all.
        let mut big = testkit::sheet(3, 3, WHITE);
        testkit::fill(&mut big, Rect::new(0, 0, 3, 1), BLACK);
        testkit::fill(&mut big, Rect::new(0, 0, 1, 3), BLACK);
        let small = through(&big, &shrink((2, 2)));
        assert_eq!(pixels(&small), [grey(28).0, grey(85).0, grey(85).0, WHITE.0]);
    }

    #[test]
    fn neither_side_a_whole_multiple_of_the_other_shrinks_just_as_exactly() {
        // 1302 x 5 at 12 x 2: a pixel covers 108.5 columns and 2.5 rows. White from column 700 and row 3 on, so in
        // the last row the seventh pixel shows 59.5 of its 108.5 columns and 2 of its 2.5 rows, 255 x 119/217 x 4/5
        // = 111.9, and the rest of the row four fifths, 204. The first row shows nothing.
        let mut big = testkit::sheet(1302, 5, BLACK);
        testkit::fill(&mut big, Rect::new(700, 3, 602, 2), WHITE);
        let small = through(&big, &shrink((12, 2)));
        let expected: Vec<[u8; 4]> = [BLACK.0; 12]
            .into_iter()
            .chain([
                BLACK.0,
                BLACK.0,
                BLACK.0,
                BLACK.0,
                BLACK.0,
                BLACK.0,
                grey(112).0,
                grey(204).0,
                grey(204).0,
                grey(204).0,
                grey(204).0,
                grey(204).0,
            ])
            .collect();
        assert_eq!((small.w, small.h), (12, 2));
        assert_eq!(pixels(&small), expected);
    }

    #[test]
    fn nearest_takes_the_pixel_at_the_centre_of_what_each_covers() {
        let mut big = testkit::sheet(4, 1, BLACK);
        testkit::fill(&mut big, Rect::new(1, 0, 1, 1), RED);
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), WHITE);
        testkit::fill(&mut big, Rect::new(3, 0, 1, 1), INK);
        // The centre of the first is at 1 and of the second at 3.
        assert_eq!(pixels(&through(&big, &nearest((2, 1)))), [RED.0, INK.0]);
    }

    #[test]
    fn a_size_larger_than_the_picture_grows_it() {
        let mut big = testkit::sheet(2, 1, BLACK);
        testkit::fill(&mut big, Rect::new(1, 0, 1, 1), WHITE);
        let grown = [
            BLACK.0, BLACK.0, WHITE.0, WHITE.0, //
            BLACK.0, BLACK.0, WHITE.0, WHITE.0,
        ];
        for how in [shrink((4, 2)), nearest((4, 2))] {
            let small = through(&big, &how);
            assert_eq!((small.w, small.h), (4, 2));
            assert_eq!(pixels(&small), grown, "{how:?}");
        }

        // Grown to three by area, the middle one covers a third of each: 127.5, which rounds up.
        let small = through(&big, &shrink((3, 1)));
        assert_eq!(pixels(&small), [BLACK.0, grey(128).0, WHITE.0]);

        // A picture with no pixel has nothing to grow: clear, at the size asked, both ways.
        for how in [shrink((3, 2)), nearest((3, 2))] {
            let small = through(&SheetImage::new(0, 1), &how);
            assert_eq!(small.bgra, vec![0; 3 * 2 * 4], "{how:?}");
        }
    }

    #[test]
    fn alpha_under_the_threshold_shows_nothing_the_rest_shows_whole_and_the_colours_stay() {
        let mut big = testkit::sheet(4, 1, CLEAR);
        testkit::fill(&mut big, Rect::new(1, 0, 1, 1), rgba(1, 2, 3, 127));
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), rgba(4, 5, 6, 128));
        testkit::fill(&mut big, Rect::new(3, 0, 1, 1), rgba(7, 8, 9, 255));
        let small = through(&big, &Pixelate { alpha: Some(128), ..Pixelate::default() });
        assert_eq!((small.w, small.h), (4, 1), "no size was asked");
        assert_eq!(
            pixels(&small),
            [
                CLEAR.0,        // 0 is under 128
                [3, 2, 1, 0],   // 127 is under 128
                [6, 5, 4, 255], // 128 is not
                [9, 8, 7, 255],
            ],
            "the colours stay under whatever alpha"
        );

        // The alpha is cut after the shrink: 200 and 40 average to 120, under 128. Cut first, they would have been
        // 255 and 0, and averaged 128.
        let ink = rgba(0x20, 0x40, 0x80, 200);
        let faint = rgba(0x20, 0x40, 0x80, 40);
        let mut big = testkit::sheet(2, 1, ink);
        testkit::fill(&mut big, Rect::new(1, 0, 1, 1), faint);
        let small = through(&big, &Pixelate { alpha: Some(128), ..shrink((1, 1)) });
        assert_eq!(pixels(&small), [[0x80, 0x40, 0x20, 0]]);
    }

    #[test]
    fn the_area_average_counts_a_pixel_by_its_alpha_so_nothing_bleeds_out() {
        // Opaque red, opaque red and clear over magenta, at 2 wide: the second pixel covers half a red and the
        // clear one, so shows 85 of 255, every bit of it red. Counted plain, a third of it would be magenta.
        let mut big = testkit::sheet(3, 1, RED);
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), CLEAR);
        let small = through(&big, &shrink((2, 1)));
        assert_eq!(pixels(&small), [RED.0, [0, 0, 255, 85]]);

        // With one bit of alpha at 128 the pixel shows nothing, and still no magenta lies under it.
        let small = through(&big, &Pixelate { alpha: Some(128), ..shrink((2, 1)) });
        assert_eq!(pixels(&small), [RED.0, [0, 0, 255, 0]]);

        // The alpha is the plain average, whatever shows: half of 128. The colour is the one's that shows.
        let mut big = testkit::sheet(4, 1, INK);
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), rgba(0x10, 0x20, 0x30, 128));
        testkit::fill(&mut big, Rect::new(3, 0, 1, 1), CLEAR);
        let small = through(&big, &shrink((2, 1)));
        assert_eq!(pixels(&small), [INK.0, [0x30, 0x20, 0x10, 64]]);
    }

    #[test]
    fn the_colours_kept_are_the_pictures_own_and_a_picture_of_fewer_keeps_them_all() {
        // Two hundred colours, a pixel each.
        let mut big = SheetImage::new(200, 1);
        for at in 0..200 {
            let colour = Colour::rgb(at as u8, (255 - at) as u8, (at * 7) as u8);
            testkit::fill(&mut big, Rect::new(at, 0, 1, 1), colour);
        }
        assert_eq!(colours(&big).len(), 200);
        let keep = Pixelate { colours: Some(16), ..Pixelate::default() };
        let kept = colours(&through(&big, &keep));
        assert!(kept.len() <= 16, "{} colours are shown", kept.len());
        assert!(
            kept.iter().all(|colour| colours(&big).contains(colour)),
            "each of the picture's own: {kept:?}"
        );

        // Eight kept to 16: every one, and the picture as it was.
        let mut eight = SheetImage::new(8, 1);
        for at in 0..8 {
            testkit::fill(&mut eight, Rect::new(at, 0, 1, 1), block(at as usize));
        }
        assert_eq!(through(&eight, &keep), eight);

        // With nothing showing there is no colour to keep, and the picture stands, hidden colours and all.
        let clear = testkit::sheet(3, 1, CLEAR);
        assert_eq!(through(&clear, &keep), clear);
    }

    #[test]
    fn the_document_palette_takes_the_colours_that_show_and_only_those() {
        let palette = Palette::of([INK.0, KEY.0, PAPER.0].into_iter(), 255);
        let mut big = testkit::sheet(4, 2, CLEAR);
        // Nearer the ink; nearer the key, and showing in part; nearer the paper; then one that shows nothing over
        // a colour of its own.
        testkit::fill(&mut big, Rect::new(0, 0, 1, 1), rgba(0x21, 0x41, 0x81, 255));
        testkit::fill(&mut big, Rect::new(1, 0, 1, 1), rgba(0xF0, 0x10, 0xF0, 128));
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), rgba(0x70, 0xF0, 0x70, 255));
        testkit::fill(&mut big, Rect::new(0, 1, 1, 1), rgba(90, 80, 70, 0));
        let how = Pixelate { to_palette: true, ..Pixelate::default() };
        let small = pixelate(&big, &how, Some(&palette)).expect("snapped to the palette");
        assert_eq!(
            pixels(&small),
            [
                INK.0,           // near the ink
                KEY.0,           // near the key, and whole now
                PAPER.0,         //
                CLEAR.0,         //
                [70, 80, 90, 0], // the colour under what shows nothing stays
                CLEAR.0,         //
                CLEAR.0,         //
                CLEAR.0,
            ]
        );

        // Asked for both, the colours are kept to the number first. Of two greys the darker is kept, which is black
        // to the palette, and so the lighter ends black too; the palette alone would have taken it to white.
        let palette = Palette::of([BLACK.0, WHITE.0].into_iter(), 255);
        let mut greys = testkit::sheet(2, 1, grey(100));
        testkit::fill(&mut greys, Rect::new(1, 0, 1, 1), grey(200));
        let both = Pixelate { colours: Some(1), ..how };
        let small = pixelate(&greys, &both, Some(&palette)).expect("snapped to the palette");
        assert_eq!(pixels(&small), [BLACK.0, BLACK.0]);
        let small = pixelate(&greys, &how, Some(&palette)).expect("snapped to the palette");
        assert_eq!(pixels(&small), [BLACK.0, WHITE.0]);
    }

    #[test]
    fn a_clear_pixel_takes_the_colour_of_the_nearest_pixel_that_shows_by_edges() {
        // Ink in the corner, key at the middle of the far side. The middle pixel touches the ink at a corner only:
        // two steps from it by edges, one from the key.
        let mut big = testkit::sheet(3, 3, CLEAR);
        testkit::fill(&mut big, Rect::new(0, 0, 1, 1), INK);
        testkit::fill(&mut big, Rect::new(2, 1, 1, 1), KEY);
        let (ink, key) = (hidden(INK), hidden(KEY));
        assert_eq!(
            pixels(&through(&big, &defringed())),
            [
                INK.0, ink, key, //
                ink, key, KEY.0, //
                ink, key, key,
            ],
            "the pixels that show stay as they are"
        );
    }

    #[test]
    fn of_two_pixels_as_near_the_one_first_in_reading_order_gives_its_colour() {
        let (ink, key) = (hidden(INK), hidden(KEY));
        // Ink at the top left and key at the top right: the pixel between them is a step from each, and the one
        // under that two from each. The ink comes first.
        let mut big = testkit::sheet(3, 2, CLEAR);
        testkit::fill(&mut big, Rect::new(0, 0, 1, 1), INK);
        testkit::fill(&mut big, Rect::new(2, 0, 1, 1), KEY);
        assert_eq!(
            pixels(&through(&big, &defringed())),
            [INK.0, ink, KEY.0, ink, ink, key]
        );

        // The key above and to the right of the ink: the pixels as near each take the key's colour, though the
        // ink's has spread along the bottom row to lie beside them.
        let mut big = testkit::sheet(4, 3, CLEAR);
        testkit::fill(&mut big, Rect::new(3, 1, 1, 1), KEY);
        testkit::fill(&mut big, Rect::new(0, 2, 1, 1), INK);
        assert_eq!(
            pixels(&through(&big, &defringed())),
            [
                ink, key, key, key,   //
                ink, key, key, KEY.0, //
                INK.0, ink, key, key,
            ]
        );
    }

    #[test]
    fn every_picture_of_a_small_grid_takes_from_the_nearest_pixel_that_shows() {
        // Each of the 511 ways a 3 x 3 picture can show something, each pixel in a red of its own, worked out from
        // the rule itself: the least steps by edges, and of two as near the first in reading order.
        for shown in 1..1 << 9 {
            let mut big = testkit::sheet(3, 3, CLEAR);
            for at in 0..9i32 {
                if shown >> at & 1 == 1 {
                    let red = Colour::rgb(20 * at as u8 + 5, 0, 0);
                    testkit::fill(&mut big, Rect::new(at % 3, at / 3, 1, 1), red);
                }
            }
            let steps = |a: i32, b: i32| (a % 3).abs_diff(b % 3) + (a / 3).abs_diff(b / 3);
            let expected: Vec<[u8; 4]> = (0..9i32)
                .map(|at| {
                    let (_, nearest) = (0..9i32)
                        .filter(|other| shown >> other & 1 == 1)
                        .map(|other| (steps(at, other), other))
                        .min()
                        .expect("something shows");
                    [0, 0, 20 * nearest as u8 + 5, if shown >> at & 1 == 1 { 255 } else { 0 }]
                })
                .collect();
            let small = through(&big, &defringed());
            assert_eq!(pixels(&small), expected, "the pixels that show: {shown:09b}");
        }
    }

    #[test]
    fn with_nothing_showing_the_fringe_becomes_black() {
        let big = testkit::sheet(3, 2, CLEAR);
        let small = through(&big, &defringed());
        assert_eq!(small.bgra, vec![0; 3 * 2 * 4]);
    }

    #[test]
    fn the_preset_does_what_it_says_and_no_step_is_off_on_its_own() {
        let preset = Pixelate::pixel_art(Some((4, 4)));
        assert_eq!(
            preset,
            Pixelate {
                size: Some((4, 4)),
                resample: Resample::Area,
                alpha: Some(128),
                defringe: true,
                colours: Some(16),
                to_palette: false,
            }
        );
        assert!(!preset.is_off());
        assert_eq!(Pixelate::pixel_art(None).size, None);
        for step in [
            shrink((2, 2)),
            Pixelate { alpha: Some(128), ..Pixelate::default() },
            defringed(),
            Pixelate { colours: Some(16), ..Pixelate::default() },
            Pixelate { to_palette: true, ..Pixelate::default() },
            nearest((2, 2)),
        ] {
            assert!(!step.is_off(), "{step:?}");
        }

        // The blocks with the one among them clear over magenta: 4 x 4 of the fifteen colours, one bit of alpha,
        // and under the clear one the colour of the block over it, the first of those as near.
        let mut big = blocks();
        testkit::fill(&mut big, Rect::new(16, 16, 16, 16), CLEAR);
        let small = through(&big, &preset);
        let expected: Vec<[u8; 4]> = (0..16)
            .map(|at| if at == 5 { hidden(block(1)) } else { block(at).0 })
            .collect();
        assert_eq!((small.w, small.h), (4, 4));
        assert_eq!(pixels(&small), expected);
    }

    #[test]
    fn what_cannot_be_done_is_an_error_that_says_what_was_asked() {
        let big = testkit::sheet(4, 4, PAPER);
        for (w, h) in [(0, 8), (8, 0), (-2, 8), (8, -3)] {
            let error = pixelate(&big, &shrink((w, h)), None).expect_err("a side with no pixel");
            assert!(error.to_string().contains(&format!("{w} x {h}")), "{error}");
        }
        let none = Pixelate { colours: Some(0), ..Pixelate::default() };
        let error = pixelate(&big, &none, None).expect_err("no colour to keep");
        assert!(error.to_string().contains('0'), "{error}");
        let to_palette = Pixelate { to_palette: true, ..Pixelate::default() };
        let error = pixelate(&big, &to_palette, None).expect_err("no palette to snap to");
        assert!(error.to_string().contains("palette"), "{error}");
    }

    /// A picture as a model gives them: `w x w`, in blocks of 16 pixels each in a colour of its own under a
    /// pixel's noise, the pixels along a block's top and left edges half transparent, and a block's margin that
    /// shows nothing over colours of its own.
    fn modelled(w: i32) -> SheetImage {
        let noise = |n: u32| (n.wrapping_mul(0x9E37_79B1) >> 13) as u8;
        let mut image = SheetImage::new(w, w);
        for y in 0..w {
            for x in 0..w {
                let (bx, by) = (x / 16, y / 16);
                let edge = x % 16 == 0 || y % 16 == 0;
                let margin = bx == 0 || by == 0 || bx == w / 16 - 1 || by == w / 16 - 1;
                let pixel = [
                    noise((bx * 31 + by * 7 + x + y) as u32),
                    noise((bx * 17 + by * 61 + x * 3 + y) as u32),
                    noise((bx * 113 + by * 5 + x + y * 5) as u32),
                    if margin { 0 } else if edge { 128 } else { 255 },
                ];
                let at = ((y * w + x) * 4) as usize;
                image.bgra[at..at + 4].copy_from_slice(&pixel);
            }
        }
        image
    }

    #[test]
    fn a_megapixel_goes_through_every_step_and_says_how_long_it_took() {
        let big = modelled(1024);
        let palette = Palette::of([INK.0, KEY.0, PAPER.0].into_iter(), 255);
        let how = Pixelate { to_palette: true, ..Pixelate::pixel_art(Some((64, 64))) };
        let started = Instant::now();
        let small = pixelate(&big, &how, Some(&palette)).expect("pixelated");
        let taken = started.elapsed();
        println!("pixelate: {taken:?} to take 1024 x 1024 to 64 x 64 with every step on");
        assert_eq!((small.w, small.h), (64, 64));
        assert!(pixels(&small).iter().all(|pixel| pixel[3] == 0 || pixel[3] == 255));
    }
}
