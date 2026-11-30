//! A region of a canvas: the pixels something is to be done to.
//!
//! A [`Mask`] is as large as the picture it is over and holds a byte a pixel: [`SOLID`] inside the region and 0
//! outside, and less than [`SOLID`] at an edge softened by [`Mask::feathered`]. It is a [`Surface`](paint::Surface),
//! so the pencil's lines and the shapes draw on it as on a picture; [`alike`] is the magic wand and [`polygon`]
//! the lasso. Whatever fills it in is no business of its own. What is done with it is: taken from a layer's
//! outline, written as the picture `sd-cli` takes for a mask, painted into the picture a model is shown, kept to
//! once the picture comes back, or laid over a layer to keep or to take out of it.

use anyhow::{Result, bail};
use opencv::{
    core::{Mat, Vector},
    imgcodecs,
    prelude::VectorToVec,
};

use crate::{
    SheetImage,
    colour::{Colour, Matcher},
    paint,
    rect::Rect,
};

/// What a pixel inside the region holds; a byte at or above it counts as inside.
pub const SOLID: u8 = 128;

/// How much of a pixel a byte of the region says is inside, of 255: [`SOLID`] is the whole of it, and less is
/// that share of it, as a feathered edge has.
pub const fn amount(cover: u8) -> u8 {
    let full = (cover as u16 * 255) / SOLID as u16;
    if full > 255 { 255 } else { full as u8 }
}

/// The byte of the region that says this much of the pixel, of 255, is inside.
const fn cover_of(amount: u8) -> u8 {
    (amount as u16 * SOLID as u16 / 255) as u8
}

/// A region over a `w x h` picture: one byte a pixel, rows from top to bottom, [`SOLID`] inside and 0 outside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mask {
    pub w: i32,
    pub h: i32,
    pub cover: Vec<u8>,
}

impl paint::Surface for Mask {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    /// The pixel as a surface shows it: nothing but how much of it is inside, as the alpha.
    fn get(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        (self.rect().contains(x, y)).then(|| [0, 0, 0, self.cover[(y * self.w + x) as usize]])
    }

    /// Makes the pixel as much inside as the colour's alpha says of it; a colour that shows whole is [`SOLID`].
    fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]) {
        if self.rect().contains(x, y) {
            self.cover[(y * self.w + x) as usize] = cover_of(bgra[3]);
        }
    }
}

/// The pixels of `image` joined to (`x`, `y`) edge to edge, each within `tolerance` of the colour there, every
/// channel from its own: what the magic wand takes.
pub fn alike(image: &SheetImage, at: (i32, i32), tolerance: u8) -> Mask {
    let mut mask = Mask::new(image.w, image.h);
    let bounds = image.rect();
    let Some(seed) = image.pixel(at.0, at.1) else {
        return mask;
    };
    let within = Matcher::new(Colour(seed), tolerance);
    // A pixel not taken yet, on the picture and of the seed's colour within the tolerance.
    let alike = |image: &SheetImage, mask: &Mask, x: i32, y: i32| {
        bounds.contains(x, y)
            && mask.cover[(y * mask.w + x) as usize] == 0
            && image
                .pixel(x, y)
                .is_some_and(|pixel| within.matches(pixel))
    };
    // A pixel still to take: back to the left end of its run, then along it, marking where the runs above and
    // below begin, as the fill does; what is taken is no longer alike, its byte being set.
    let mut stack = vec![at];
    while let Some((x, y)) = stack.pop() {
        if !alike(image, &mask, x, y) {
            continue;
        }
        let mut left = x;
        while left > bounds.x && alike(image, &mask, left - 1, y) {
            left -= 1;
        }
        let mut x = left;
        while x < bounds.right() && alike(image, &mask, x, y) {
            mask.cover[(y * mask.w + x) as usize] = SOLID;
            if y > bounds.y && alike(image, &mask, x, y - 1) {
                stack.push((x, y - 1));
            }
            if y + 1 < bounds.bottom() && alike(image, &mask, x, y + 1) {
                stack.push((x, y + 1));
            }
            x += 1;
        }
    }
    mask
}

/// Fills into `mask` the polygon whose corners are `points` in order, the last joined to the first: the lines
/// between them and everything they enclose, by the centres of the pixels. What the lines and the inside cover
/// as a box; empty when there is nothing to enclose.
pub fn polygon(mask: &mut Mask, points: &[(i32, i32)]) -> Rect {
    let (w, h) = (mask.w.max(0), mask.h.max(0));
    let mut changed = Rect::default();
    if w == 0 || h == 0 || points.len() < 2 {
        return changed;
    }
    let whole = [0u8, 0, 0, 255];
    // The lines: one pixel a step, as the pencil draws them.
    for pair in points.windows(2) {
        changed = changed.union(paint::line(mask, pair[0], pair[1], whole, None));
    }
    if points.len() >= 3 {
        changed = changed.union(paint::line(mask, points[points.len() - 1], points[0], whole, None));
        // The inside, a row at a time: where the edges cross the line through the middle of the row, taken in
        // pairs from the left.
        let edges = points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .map(|(a, b)| (f64::from(a.1), f64::from(b.1), f64::from(a.0), f64::from(b.0)))
            .collect::<Vec<_>>();
        for y in 0..h {
            let (low, high) = (f64::from(y), f64::from(y + 1));
            let line = (low + high) / 2.0;
            let mut crossings: Vec<f64> = edges
                .iter()
                .filter(|&&(y0, y1, _, _)| line >= y0.min(y1) && line < y0.max(y1))
                .map(|&(y0, y1, x0, x1)| x0 + (x1 - x0) * (line - y0) / (y1 - y0))
                .collect();
            crossings.sort_by(f64::total_cmp);
            for pair in crossings.chunks_exact(2) {
                // From the pixel the first crossing lies in to the one the second lies in: a pixel an edge passes
                // through is inside, so that the line drawn along the edge and the fill meet with no gap.
                let (first, last) = (pair[0].floor() as i32, pair[1].floor() as i32);
                for x in first.max(0)..=last.min(w - 1) {
                    let at = (y * w + x) as usize;
                    if mask.cover[at] < SOLID {
                        mask.cover[at] = SOLID;
                        changed = changed.union(Rect::new(x, y, 1, 1));
                    }
                }
            }
        }
    }
    changed
}

impl Mask {
    /// A region with nothing in it, over a `w x h` picture.
    pub fn new(w: i32, h: i32) -> Self {
        let (w, h) = (w.max(0), h.max(0));
        Self {
            w,
            h,
            cover: vec![0; (w * h) as usize],
        }
    }

    /// The outline of `image`: every pixel that shows, and nothing else.
    pub fn of_alpha(image: &SheetImage) -> Self {
        let mut mask = Self::new(image.w, image.h);
        for (byte, pixel) in mask.cover.iter_mut().zip(image.bgra.chunks_exact(4)) {
            if pixel[3] >= SOLID {
                *byte = SOLID;
            }
        }
        mask
    }

    /// The region a picture of one colour a pixel shows, as [`Mask::png`](Self::png) writes one: every pixel
    /// that is light is inside, and every pixel that is dark is not.
    pub fn of_light(image: &SheetImage) -> Self {
        let mut mask = Self::new(image.w, image.h);
        for (byte, pixel) in mask.cover.iter_mut().zip(image.bgra.chunks_exact(4)) {
            if pixel[2] >= SOLID {
                *byte = SOLID;
            }
        }
        mask
    }

    /// Whether the pixel at (`x`, `y`) is inside; outside the picture, never.
    pub fn inside(&self, x: i32, y: i32) -> bool {
        self.rect().contains(x, y) && self.cover[(y * self.w + x) as usize] >= SOLID
    }

    /// The whole picture the region is over.
    pub const fn rect(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    /// How many pixels are inside.
    pub fn count(&self) -> usize {
        self.cover.iter().filter(|&byte| *byte >= SOLID).count()
    }

    /// Whether no pixel is inside.
    pub fn is_empty(&self) -> bool {
        self.cover.iter().all(|&byte| byte < SOLID)
    }

    /// The smallest rectangle holding every pixel inside; `None` when there is none.
    pub fn bounds(&self) -> Option<Rect> {
        let (mut x0, mut y0, mut x1, mut y1) = (self.w, self.h, 0, 0);
        for (at, &byte) in self.cover.iter().enumerate() {
            if byte >= SOLID {
                let (x, y) = (at as i32 % self.w, at as i32 / self.w);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        (x1 > x0).then_some(Rect::from_corners(x0, y0, x1, y1))
    }

    /// A copy of `image` with every pixel inside the region exactly `colour`. One of the ways a region reaches a
    /// model that takes no mask: it is painted into the picture the model is shown.
    pub fn filled(&self, image: &SheetImage, colour: [u8; 4]) -> Result<SheetImage> {
        self.sized(image)?;
        let mut out = image.clone();
        for (byte, pixel) in self.cover.iter().zip(out.bgra.chunks_exact_mut(4)) {
            if *byte >= SOLID {
                pixel.copy_from_slice(&colour);
            }
        }
        Ok(out)
    }

    /// A copy of `image` with a ring `width` pixels wide about the edge of the region in `colour`: the part of the
    /// ring outside the region as wide again as the part inside, or one pixel wider when `width` is odd. What
    /// lies beyond the ring is as it was, on either side.
    pub fn outlined(&self, image: &SheetImage, colour: [u8; 4], width: i32) -> Result<SheetImage> {
        self.sized(image)?;
        let (w, h) = (self.w.max(0) as usize, self.h.max(0) as usize);
        let mut out = image.clone();
        if width <= 0 || w == 0 || h == 0 {
            return Ok(out);
        }
        let inside: Vec<bool> = self.cover.iter().map(|&byte| byte >= SOLID).collect();
        let outside: Vec<bool> = inside.iter().map(|&inside| !inside).collect();
        let to_inside = distances(&inside, w, h);
        let to_outside = distances(&outside, w, h);
        // The ring's width, outside and inside the edge.
        let (outer, inner) = ((width + 1) / 2, width / 2);
        for (at, pixel) in out.bgra.chunks_exact_mut(4).enumerate() {
            let on = if inside[at] {
                to_outside[at] <= f64::from(inner)
            } else {
                to_inside[at] <= f64::from(outer)
            };
            if on {
                pixel.copy_from_slice(&colour);
            }
        }
        Ok(out)
    }

    /// `result` inside the region and `base` outside it: what the model made of the region, back in the picture
    /// it was shown. Nothing outside the region is the model's.
    pub fn kept(&self, result: &SheetImage, base: &SheetImage) -> Result<SheetImage> {
        self.sized(result)?;
        if (base.w, base.h) != (self.w, self.h) {
            bail!(
                "the region is {} x {} and the base picture {} x {}",
                self.w,
                self.h,
                base.w,
                base.h
            );
        }
        let mut out = result.clone();
        for (at, pixel) in out.bgra.chunks_exact_mut(4).enumerate() {
            if self.cover[at] < SOLID {
                pixel.copy_from_slice(&base.bgra[at * 4..at * 4 + 4]);
            }
        }
        Ok(out)
    }

    /// The region taken in by `by` pixels: every pixel inside whose square of that reach about it lies whole
    /// inside, along the rows and then down the columns. The edge of what was painted into a picture is not
    /// trusted to be the thing itself, and this is what is left once it is left out.
    pub fn eroded(&self, by: i32) -> Mask {
        if by <= 0 {
            let mut same = Mask::new(self.w, self.h);
            same.cover = self.cover.clone();
            return same;
        }
        let (w, h) = (self.w, self.h);
        let mut out = Mask::new(w, h);
        if w <= 0 || h <= 0 {
            return out;
        }
        let by = by.min(w.max(h));
        // Along the rows: a pixel stays inside while all within `by` of it in its row are.
        out.cover = self.cover.clone();
        for y in 0..h {
            for x in 0..w {
                let whole = (x - by..=x + by).all(|column| self.inside(column, y));
                out.cover[(y * w + x) as usize] = if whole { SOLID } else { 0 };
            }
        }
        // Down the columns, of what the rows left; read from a copy, so that what one line loses does not take
        // the lines under it with it.
        let rows = out.cover.clone();
        let inside = |x: i32, y: i32| rows.get((y * w + x) as usize).is_some_and(|&byte| byte >= SOLID);
        for y in 0..h {
            for x in 0..w {
                let whole = (y - by..=y + by).all(|row| inside(x, row));
                out.cover[(y * w + x) as usize] = if whole { SOLID } else { 0 };
            }
        }
        out
    }

    /// The same region on a `w x h` picture, its top left corner at (`x`, `y`); what falls outside is cut off.
    pub fn placed(&self, w: i32, h: i32, (x, y): (i32, i32)) -> Mask {
        let mut out = Mask::new(w, h);
        let from = self.rect().clip_to(Rect::new(-x, -y, w, h));
        for row in from.y..from.bottom() {
            for column in from.x..from.right() {
                let to = ((row + y) * w + column + x) as usize;
                out.cover[to] = self.cover[(row * self.w + column) as usize];
            }
        }
        out
    }

    /// The region apart from this one: what was outside it, and nothing of it.
    pub fn inverted(&self) -> Mask {
        let mut out = self.clone();
        for byte in &mut out.cover {
            *byte = SOLID.saturating_sub(*byte);
        }
        out
    }

    /// The region grown by `by` pixels every way: every pixel with one of the region within `by` of it in its
    /// row or in its column, along the rows and then down the columns. The edge of the picture is no edge of the
    /// region: nothing grows past it, and nothing near it is held back.
    pub fn dilated(&self, by: i32) -> Mask {
        if by <= 0 {
            return self.clone();
        }
        let (w, h) = (self.w.max(0), self.h.max(0));
        let mut out = Mask::new(self.w, self.h);
        if w == 0 || h == 0 {
            return out;
        }
        let by = by.min(w.max(h));
        // Along the rows, of the region: the most within `by` of the pixel in its row.
        let mut rows = vec![0u8; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                rows[(y * w + x) as usize] = (x - by..=x + by)
                    .filter(|column| (0..w).contains(column))
                    .map(|column| self.cover[(y * w + column) as usize])
                    .max()
                    .unwrap_or(0);
            }
        }
        // Down the columns, of what the rows left.
        for y in 0..h {
            for x in 0..w {
                out.cover[(y * w + x) as usize] = (y - by..=y + by)
                    .filter(|row| (0..h).contains(row))
                    .map(|row| rows[(row * w + x) as usize])
                    .max()
                    .unwrap_or(0);
            }
        }
        out
    }

    /// The region with its edge softened over `by` pixels: each pixel as much inside as the pixels about it are,
    /// on average over a square `by` wide each way and the pixel itself. Beyond the picture there is nothing
    /// inside, so an edge of the picture fades as any other; what the region holds is shared out whole, to a
    /// rounding.
    pub fn feathered(&self, by: i32) -> Mask {
        if by <= 0 {
            return self.clone();
        }
        let (w, h) = (self.w.max(0), self.h.max(0));
        let mut out = Mask::new(self.w, self.h);
        if w == 0 || h == 0 {
            return out;
        }
        let by = by.min(w.max(h));
        let square = u64::try_from((2 * by + 1) * (2 * by + 1)).unwrap_or(u64::MAX);
        // Each pixel the sum of its row within `by`, kept whole; then the sum of that down the columns, divided
        // by the square's pixels. Whole sums on the way, so that nothing is lost to rounding but once.
        let mut rows = vec![0u16; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                rows[(y * w + x) as usize] = (x - by..=x + by)
                    .filter(|column| (0..w).contains(column))
                    .map(|column| u16::from(self.cover[(y * w + column) as usize]))
                    .sum();
            }
        }
        for y in 0..h {
            for x in 0..w {
                let sum: u64 = (y - by..=y + by)
                    .filter(|row| (0..h).contains(row))
                    .map(|row| u64::from(rows[(row * w + x) as usize]))
                    .sum();
                out.cover[(y * w + x) as usize] = ((sum + square / 2) / square) as u8;
            }
        }
        out
    }

    /// Takes `other` in: a pixel is inside where either says it is, and as much as the larger says.
    pub fn union_with(&mut self, other: &Mask) {
        if (other.w, other.h) != (self.w, self.h) {
            return;
        }
        for (mine, theirs) in self.cover.iter_mut().zip(&other.cover) {
            *mine = (*mine).max(*theirs);
        }
    }

    /// Takes `other` out: a pixel is outside where either says so, and as much inside as the smaller says.
    pub fn except_with(&mut self, other: &Mask) {
        if (other.w, other.h) != (self.w, self.h) {
            return;
        }
        let outside = other.inverted();
        for (mine, theirs) in self.cover.iter_mut().zip(&outside.cover) {
            *mine = (*mine).min(*theirs);
        }
    }

    /// The region at `w x h`: each byte the one at the centre of what it covers, so that a region grows in whole
    /// pixels and shrinks to a pixel that stands for what it covers.
    pub fn resized(&self, w: i32, h: i32) -> Mask {
        let mut out = Mask::new(w, h);
        if self.w <= 0 || self.h <= 0 {
            return out;
        }
        let centre = |at: i32, count: i32, length: i32| {
            ((2 * i64::from(at) + 1) * i64::from(length) / i64::from(2 * count)) as usize
        };
        let columns: Vec<usize> = (0..w).map(|x| centre(x, w, self.w)).collect();
        let wide = w.max(0) as usize;
        for (y, row) in (0..h).map(|y| centre(y, h, self.h) * self.w as usize).enumerate() {
            for (x, &column) in columns.iter().enumerate() {
                out.cover[y * wide + x] = self.cover[row + column];
            }
        }
        out
    }

    /// The region as `sd-cli` takes a mask: a picture of one channel, white inside and black outside.
    pub fn png(&self) -> Result<Vec<u8>> {
        let bytes: Vec<u8> = self
            .cover
            .iter()
            .map(|&byte| if byte >= SOLID { 0xFF } else { 0 })
            .collect();
        let grey = Mat::new_rows_cols_with_bytes::<u8>(self.h.max(0), self.w.max(0), &bytes)
            .map_err(|error| anyhow::anyhow!("the region is not a whole picture: {error}"))?;
        let mut buf = Vector::new();
        let written = imgcodecs::imencode(".png", &grey, &mut buf, &Vector::new())
            .map_err(|error| anyhow::anyhow!("could not encode the region as a PNG: {error}"))?;
        if !written {
            bail!("could not encode the region as a PNG");
        }
        Ok(buf.to_vec())
    }

    /// Whether the region lies over a picture of its own size.
    fn sized(&self, image: &SheetImage) -> Result<()> {
        if (image.w, image.h) != (self.w, self.h) {
            bail!(
                "the region is {} x {} and the picture {} x {}",
                self.w,
                self.h,
                image.w,
                image.h
            );
        }
        Ok(())
    }
}

/// Where no pixel of the kind asked for is in sight, in squared pixels: further than any picture here is wide.
const FAR: f64 = 1e12;

/// For every pixel of a `w x h` grid, in reading order, its distance to the nearest pixel that is `true` in
/// `inside`; [`FAR`] squared where there is none.
fn distances(inside: &[bool], w: usize, h: usize) -> Vec<f64> {
    // Squared distances to work from: nothing where the pixel is one of them, far where it is not.
    let mut f: Vec<f64> = inside.iter().map(|&here| if here { 0.0 } else { FAR }).collect();
    // Each column, then each row: the nearest of a line is found in one pass, and what holds for lines holds
    // for the whole grid once both are done.
    for x in 0..w {
        let column: Vec<f64> = (0..h).map(|y| f[y * w + x]).collect();
        for (y, found) in along(&column).into_iter().enumerate() {
            f[y * w + x] = found;
        }
    }
    for y in 0..h {
        let row = along(&f[y * w..y * w + w]);
        f[y * w..y * w + w].copy_from_slice(&row);
    }
    f.into_iter().map(|squared| squared.sqrt()).collect()
}

/// For every place of a line, its squared distance to the nearest place whose cost is nothing, the cost of each
/// place being what it says plus the square of its distance: the lower envelope of parabolas in one pass.
fn along(f: &[f64]) -> Vec<f64> {
    let n = f.len();
    if n == 0 {
        return Vec::new();
    }
    let mut d = vec![0.0; n];
    let mut places = vec![0usize; n];
    let mut ends = vec![0.0; n + 1];
    // How many parabolas are on the envelope, and where the last of them ends.
    let mut k = 0usize;
    ends[0] = f64::NEG_INFINITY;
    ends[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let p = places[k];
            // Where the parabola of `q` falls below the one of `p`.
            let cross = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2 * (q - p)) as f64;
            if cross <= ends[k] {
                // It does before the one of `p` begins: that one is not on the envelope.
                k -= 1;
            } else {
                k += 1;
                places[k] = q;
                ends[k] = cross;
                ends[k + 1] = f64::INFINITY;
                break;
            }
        }
    }
    let mut k = 0usize;
    for q in 0..n {
        while ends[k + 1] < q as f64 {
            k += 1;
        }
        // The parabola counted from may begin after `q`, when its cost is the lower.
        let p = places[k];
        d[q] = (q as f64 - p as f64).powi(2) + f[p];
    }
    d
}

#[cfg(test)]
mod tests {
    use super::{Mask, SOLID, alike, amount, polygon};
    use crate::{
        Colour, SheetImage,
        paint::{self, Surface},
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    /// Blue, green, red, alpha: a pure red that shows whole.
    const RED: [u8; 4] = [0, 0, 255, 255];
    /// Nothing showing.
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// A `w x h` region from rows of `#` (inside) and `.` (outside).
    fn drawn(rows: &[&str]) -> Mask {
        let mut mask = Mask::new(rows[0].len() as i32, rows.len() as i32);
        for (y, row) in rows.iter().enumerate() {
            assert_eq!(row.len(), rows[0].len(), "the rows are as wide");
            for (x, byte) in row.bytes().enumerate() {
                mask.cover[y * mask.w as usize + x] = if byte == b'#' { SOLID } else { 0 };
            }
        }
        mask
    }

    /// A region as rows of `#` and `.` again.
    fn shown(mask: &Mask) -> Vec<String> {
        (0..mask.h as usize)
            .map(|y| {
                (0..mask.w as usize)
                    .map(|x| {
                        if mask.cover[y * mask.w as usize + x] >= SOLID {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect()
            })
            .collect()
    }

    /// A `w x h` picture of paper, and a layer over it with ink in the rectangle `x0..x1`, `y0..y1` and nothing
    /// elsewhere.
    fn layered(w: i32, h: i32, x0: i32, y0: i32, x1: i32, y1: i32) -> (SheetImage, SheetImage) {
        let base = testkit::sheet(w, h, PAPER);
        let mut layer = SheetImage::new(w, h);
        testkit::fill(&mut layer, Rect::from_corners(x0, y0, x1, y1), INK);
        (base, layer)
    }

    #[test]
    fn a_region_is_taken_from_what_a_layer_shows() {
        let (_, layer) = layered(6, 4, 1, 1, 4, 3);
        let mask = Mask::of_alpha(&layer);
        assert_eq!(mask.rect(), Rect::new(0, 0, 6, 4));
        assert_eq!(mask.count(), 6, "the layer shows a 3 x 2 block");
        assert_eq!(mask.bounds(), Some(Rect::new(1, 1, 3, 2)));
        assert!(mask.inside(1, 1) && mask.inside(3, 2));
        assert!(!mask.inside(0, 1) && !mask.inside(4, 1) && !mask.inside(2, 3));
        assert!(
            !mask.inside(-1, 1) && !mask.inside(1, 10),
            "outside the picture is outside"
        );
        // What shows next to nothing, and what shows half, is outside; 128 of 255 is inside, and whole is.
        let mut faint = SheetImage::new(3, 1);
        for (x, alpha) in [7u8, 127, 128].into_iter().enumerate() {
            faint.bgra[x * 4 + 3] = alpha;
        }
        assert_eq!(shown(&Mask::of_alpha(&faint)), ["..#"]);
        faint.bgra[3] = 255;
        assert_eq!(shown(&Mask::of_alpha(&faint)), ["#.#"]);
        // A layer that shows nothing gives the empty region, and an empty one is said to be.
        assert!(Mask::of_alpha(&SheetImage::new(6, 4)).is_empty());
        assert!(!mask.is_empty());
    }

    #[test]
    fn filling_paints_the_region_one_colour_and_no_pixel_more() {
        let (base, layer) = layered(6, 4, 1, 1, 4, 3);
        let mask = Mask::of_alpha(&layer);
        let filled = mask.filled(&base, RED).expect("the sizes agree");
        assert_eq!(filled.pixel(1, 1), Some(RED));
        assert_eq!(filled.pixel(3, 2), Some(RED));
        assert_eq!(filled.pixel(0, 0), Some(PAPER.0));
        assert_eq!(filled.pixel(4, 1), Some(PAPER.0));
        assert_eq!(filled.pixel(1, 3), Some(PAPER.0));
        // Every pixel is one or the other, and the base is as it was.
        assert_eq!(filled.bgra.len(), base.bgra.len());
        for (at, pixel) in filled.bgra.chunks_exact(4).enumerate() {
            let inside = mask.cover[at] >= SOLID;
            assert_eq!(pixel, if inside { &RED } else { &base.bgra[at * 4..at * 4 + 4] });
        }
        assert_eq!(base.pixel(1, 1), Some(PAPER.0), "the base itself is not painted");
        // A picture of another size is refused, and said of.
        let error = mask.filled(&SheetImage::new(5, 4), RED).expect_err("another size");
        assert!(
            error.to_string().contains("6 x 4") && error.to_string().contains("5 x 4"),
            "{error}"
        );
    }

    /// The picture as rows of `#` where `colour` is and `.` elsewhere.
    fn painted(image: &SheetImage, colour: [u8; 4]) -> Vec<String> {
        (0..image.h)
            .map(|y| {
                (0..image.w)
                    .map(|x| if image.pixel(x, y) == Some(colour) { '#' } else { '.' })
                    .collect()
            })
            .collect()
    }

    /// The ring `width` wide about the region in `rows`, worked out from what a ring is: every pixel outside the
    /// region no further than that from its nearest pixel inside, and every pixel inside no further from its
    /// nearest pixel outside. The long way about, for holding the short way against.
    fn ring_of(rows: &[&str], width: i32) -> Vec<String> {
        let (w, h) = (rows[0].len() as i32, rows.len() as i32);
        let inside = |x: i32, y: i32| rows[y as usize].as_bytes()[x as usize] == b'#';
        let nearest = |x: i32, y: i32, of: bool| {
            let mut best = i64::MAX;
            for yy in 0..h {
                for xx in 0..w {
                    if inside(xx, yy) == of {
                        best = best.min(i64::from(xx - x).pow(2) + i64::from(yy - y).pow(2));
                    }
                }
            }
            (best as f64).sqrt()
        };
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| {
                        let far = if inside(x, y) {
                            nearest(x, y, false) <= f64::from(width / 2)
                        } else {
                            nearest(x, y, true) <= f64::from((width + 1) / 2)
                        };
                        if far { '#' } else { '.' }
                    })
                    .collect()
            })
            .collect()
    }

    /// Whether every pixel of `image` is `colour` or the paper's colour.
    fn only(image: &SheetImage, colour: [u8; 4]) -> bool {
        image
            .bgra
            .chunks_exact(4)
            .all(|pixel| pixel == colour || pixel == PAPER.0)
    }

    #[test]
    fn outlining_draws_a_ring_as_wide_as_asked_half_on_either_side() {
        // A block of 2 x 2 in a 7 x 7 picture, three rows above it and two below; a ring 4 wide takes every pixel
        // within 2 of the block outside it by the straight line, and the whole block inside it.
        let (base, layer) = layered(7, 7, 3, 3, 5, 5);
        let mask = Mask::of_alpha(&layer);
        let ring = mask.outlined(&base, RED, 4).expect("the sizes agree");
        assert_eq!(
            painted(&ring, RED),
            [
                ".......", //
                "...##..", // two above: straight up of the block alone
                "..####.", // one above: one to the side too, the square root of 5 being under 2
                ".######", // beside it: two to the side
                ".######", "..####.", "...##..",
            ]
        );
        assert!(only(&ring, RED), "nothing but the ring's colour and the paper");
        assert_eq!(base.pixel(3, 3), Some(PAPER.0), "the picture given is as it was");
        // A size that is not the picture's is refused.
        assert!(mask.outlined(&SheetImage::new(7, 6), RED, 4).is_err());
    }

    #[test]
    fn the_ring_is_what_the_nearest_pixel_says_whatever_the_shape_and_the_width() {
        // A block with a hole, a diagonal line, an L and a region that is the whole picture but its corners.
        let shapes: [&[&str]; 4] = [
            &["....", ".##.", ".##.", "...."],
            &["#...", ".#..", "..#.", "...#"],
            &["###.", "#...", "#...", "...."],
            &["####", "#..#", "#..#", "####"],
        ];
        for shape in shapes {
            for width in [1, 2, 3, 4, 5, 8, 13] {
                let mask = drawn(shape);
                let ring = mask
                    .outlined(&testkit::sheet(4, 4, PAPER), RED, width)
                    .expect("the sizes agree");
                assert_eq!(painted(&ring, RED), ring_of(shape, width), "{shape:?} wide {width}");
            }
        }
    }

    #[test]
    fn an_odd_ring_is_one_wider_outside_and_a_ring_of_no_width_is_nothing() {
        // A block of 4 x 4 in an 8 x 8 picture, a ring 3 wide: 2 outside, 1 inside, and its middle 2 x 2 as it was.
        let (base, layer) = layered(8, 8, 2, 2, 6, 6);
        let mask = Mask::of_alpha(&layer);
        let ring = mask.outlined(&base, RED, 3).expect("the sizes agree");
        assert_eq!(
            painted(&ring, RED),
            [
                "..####..", // two outside
                ".######.", "########", "###..###", // one inside, and the middle of the block as it was
                "###..###", "########", ".######.", "..####..",
            ]
        );
        // Nothing is asked for, nothing is drawn: the picture is another, equal to the first.
        let none = mask.outlined(&base, KEY.0, 0).expect("the sizes agree");
        assert_eq!(none, base);
        assert_eq!(
            mask.outlined(&base, KEY.0, -3).expect("the sizes agree"),
            base,
            "nor is a negative one"
        );
        // A ring as wide as the picture is the picture.
        let all = mask.outlined(&base, RED, 40).expect("the sizes agree");
        assert_eq!(painted(&all, RED), vec!["########"; 8]);
    }

    #[test]
    fn the_ring_of_a_region_touching_the_edge_runs_along_the_edge_and_not_past_it() {
        // A band across the whole width: it has no edge at the left or the right, so the ring turns no corner
        // there, and nothing is drawn beyond the picture.
        let base = testkit::sheet(8, 5, PAPER);
        let mask = drawn(&["........", "........", "########", "........", "........"]);
        let ring = mask.outlined(&base, RED, 2).expect("the sizes agree");
        assert_eq!(
            painted(&ring, RED),
            [
                "........", //
                "########", // one above: outside
                "########", // the band
                "########", // one below: outside
                "........",
            ]
        );
        // A region that is the whole picture has no edge at all.
        let paper = testkit::sheet(2, 2, PAPER);
        assert_eq!(drawn(&["##", "##"]).outlined(&paper, RED, 3).expect("sizes"), paper);
        // Nor one with nothing in it.
        assert_eq!(Mask::new(2, 2).outlined(&paper, RED, 3).expect("sizes"), paper);
    }

    #[test]
    fn the_ring_of_one_pixel_is_round_by_straight_line_distance() {
        // One pixel's ring 6 wide: every pixel within 3 of it by the straight line. (3, 0) and (1, 1) are on it,
        // 9 and 8 the squares of their distance; (0, 0) is not, its square being 18.
        let base = testkit::sheet(7, 7, PAPER);
        let mut mask = Mask::new(7, 7);
        mask.cover[3 * 7 + 3] = SOLID;
        let ring = mask.outlined(&base, RED, 6).expect("the sizes agree");
        assert_eq!(
            painted(&ring, RED),
            [
                "...#...", //
                ".#####.", ".#####.", "#######", ".#####.", ".#####.", "...#...",
            ]
        );
    }

    #[test]
    fn keeping_takes_the_result_inside_the_region_and_the_base_outside_it() {
        let (base, layer) = layered(6, 4, 1, 1, 4, 3);
        let mask = Mask::of_alpha(&layer);
        let result = testkit::sheet(6, 4, KEY);
        let kept = mask.kept(&result, &base).expect("the sizes agree");
        assert_eq!(kept.pixel(1, 1), Some(KEY.0), "inside: the result");
        assert_eq!(kept.pixel(0, 0), Some(PAPER.0), "outside: the base");
        assert_eq!(kept.pixel(4, 2), Some(PAPER.0));
        // Outside the region every byte is the base's.
        for at in 0..base.bgra.len() / 4 {
            if mask.cover[at] < SOLID {
                assert_eq!(&kept.bgra[at * 4..at * 4 + 4], &base.bgra[at * 4..at * 4 + 4]);
            }
        }
        assert_eq!(base.pixel(1, 1), Some(PAPER.0), "neither is touched");
        assert_eq!(result.pixel(0, 0), Some(KEY.0));
        // The result and the base are each held to the region's size.
        assert!(mask.kept(&SheetImage::new(6, 3), &base).is_err());
        assert!(mask.kept(&result, &SheetImage::new(6, 5)).is_err());
        // A byte under the mark is outside: nothing is the model's.
        let mut faint = Mask::new(6, 4);
        faint.cover.fill(127);
        assert_eq!(
            faint.kept(&result, &base).expect("sizes"),
            base,
            "nothing is the model's where nothing is inside"
        );
    }

    #[test]
    fn a_region_is_taken_in_by_so_many_pixels() {
        // A block of 6 x 6 in a 10 x 10 picture: taken in by two leaves the middle 2 x 2, and by three nothing.
        let (base, layer) = layered(10, 10, 2, 2, 8, 8);
        let mask = Mask::of_alpha(&layer);
        let inset = mask.eroded(2);
        assert_eq!(inset.bounds(), Some(Rect::new(4, 4, 2, 2)));
        assert_eq!(mask.eroded(3).count(), 0);
        assert_eq!(mask.eroded(0), mask, "by nothing is the region itself");
        assert!(mask.eroded(-1) == mask, "by less than nothing too");
        assert_eq!(Mask::new(0, 4).eroded(1), Mask::new(0, 4));
        // A ring two wide: taken in by one leaves nothing, from the outside edge and the hole's alike, a pixel
        // at the hole's corner having a pixel of the hole beside it.
        let ring = drawn(&[
            "######", //
            "##..##", "#....#", "#....#", "##..##", "######",
        ]);
        assert_eq!(ring.eroded(1).count(), 0);
        // A frame three wide with a hole of one pixel: taken in by one leaves its middle, away from the hole as
        // from the edges.
        let frame = drawn(&[
            "#########", //
            "#########",
            "####.####",
            "####.####",
            "####.####",
            "#########",
            "#########",
        ]);
        assert_eq!(
            shown(&frame.eroded(1)),
            [
                ".........", //
                ".##...##.",
                ".##...##.",
                ".##...##.",
                ".##...##.",
                ".##...##.",
                ".........",
            ],
            "the hole's reach is three wide, as the edges' is"
        );
        // The middle block of `layered` is the paper in the base: the erosion does not touch either picture.
        assert_eq!(base.pixel(5, 5), Some(PAPER.0));
    }

    #[test]
    fn a_region_is_placed_on_another_picture_and_what_falls_outside_is_cut_off() {
        let mask = drawn(&["##.", ".##"]);
        assert_eq!(shown(&mask.placed(5, 4, (1, 1))), [".....", ".##..", "..##.", "....."]);
        // Over the edge: at a negative place, and one that runs off the far side.
        assert_eq!(
            shown(&mask.placed(4, 3, (-1, 0))),
            ["#...", "##..", "...."],
            "the column at x = 0 is cut off"
        );
        assert_eq!(shown(&mask.placed(4, 2, (3, 0))), ["...#", "...."]);
        assert_eq!(shown(&mask.placed(4, 2, (0, 1))), ["....", "##.."]);
        assert_eq!(Mask::new(3, 3).placed(2, 2, (0, 0)).count(), 0);
    }

    #[test]
    fn a_region_grows_in_whole_pixels_and_shrinks_to_the_pixel_at_the_centre() {
        // Grown four times: each pixel a block.
        let mask = drawn(&["#.", ".#"]);
        assert_eq!(
            shown(&mask.resized(8, 8)),
            vec![
                "####....", "####....", "####....", "####....", "....####", "....####", "....####", "....####"
            ]
        );
        // Shrunk: 8 x 8 to 2 x 2 takes the pixel at the centre of each 4 x 4 block.
        let small = mask.resized(8, 8).resized(2, 2);
        assert_eq!(small, mask, "back to what it was, byte for byte");
        // What neither grows nor shrinks by a whole number: the centre of what each covers.
        let bars = drawn(&["######......"]);
        assert_eq!(shown(&bars.resized(4, 1)), ["##.."]);
        assert_eq!(shown(&bars.resized(2, 1)), ["#."], "the centres are at 3 and 9");
        // A region of no size stays empty, at any size.
        assert_eq!(Mask::new(0, 3).resized(4, 2), Mask::new(4, 2));
    }

    #[test]
    fn the_region_is_written_as_a_picture_of_one_channel_white_inside() {
        let mask = drawn(&["#..", ".#.", "..#"]);
        let png = mask.png().expect("a PNG");
        let read = SheetImage::from_png(&png).expect("read back");
        assert_eq!((read.w, read.h), (3, 3));
        // One channel as written comes back opaque grey: white inside, black outside.
        assert_eq!(read.pixel(0, 0), Some([255, 255, 255, 255]));
        assert_eq!(read.pixel(1, 0), Some([0, 0, 0, 255]));
        assert_eq!(read.pixel(1, 1), Some([255, 255, 255, 255]));
        assert_eq!(read.pixel(2, 2), Some([255, 255, 255, 255]));
        assert_eq!(read.pixel(0, 1), Some([0, 0, 0, 255]));
        // And what was written reads back as the region it was.
        assert_eq!(Mask::of_light(&read), mask);
        // The bytes of a picture with nothing in it are a PNG too.
        assert!(
            Mask::new(2, 2)
                .png()
                .is_ok_and(|png| png.starts_with(&[0x89, b'P', b'N', b'G']))
        );
    }

    #[test]
    fn a_region_is_a_surface_the_pencil_and_the_shapes_draw_on() {
        // A line, a rectangle and an ellipse drawn on an empty region, as on a picture: a colour that shows whole
        // is solid inside, and the eraser's colour is outside.
        let mut mask = Mask::new(8, 6);
        paint::line(&mut mask, (0, 0), (7, 0), RED, None);
        paint::rectangle(&mut mask, Rect::new(1, 1, 3, 2), RED, false, None);
        paint::ellipse(&mut mask, Rect::new(5, 2, 3, 3), RED, true, None);
        assert_eq!(
            shown(&mask),
            [
                "########", //
                ".###....", //
                ".###.###", //
                ".....###", //
                ".....###", //
                "........",
            ],
            "a rectangle two rows high is both its edges, the ellipse filled, beside a line"
        );
        assert_eq!(mask.get(0, 0), Some([0, 0, 0, SOLID]), "a pixel as the surface shows it: its cover as the alpha");
        assert_eq!(mask.get(8, 0), None, "off the region");
        // The eraser takes out, and a colour half showing is half inside.
        paint::line(&mut mask, (0, 0), (7, 0), paint::CLEAR, None);
        assert_eq!(mask.cover[0], 0);
        assert_eq!(mask.cover[7], 0);
        mask.set(3, 4, [0, 0, 0, 255]);
        mask.set(4, 4, [9, 9, 9, 128]);
        mask.set(5, 4, [0, 0, 0, 1]);
        assert_eq!((mask.cover[4 * 8 + 3], mask.cover[4 * 8 + 4], mask.cover[4 * 8 + 5]), (SOLID, SOLID / 2, 0), "whole, half, and one of 255 is nothing");
        assert_eq!((amount(SOLID), amount(SOLID / 2), amount(0)), (255, 127, 0));
        mask.set(-1, 4, RED);
        mask.set(3, 6, RED);
        assert_eq!((mask.cover[4 * 8 + 3], mask.cover.len()), (SOLID, 48), "off the region nothing changes");
        // A fill on a region fills the cover: the empty half of a region is one colour to the fill.
        let mut half = drawn(&["####", "####", "....", "...."]);
        paint::fill(&mut half, (1, 2), KEY.0, None);
        assert_eq!(shown(&half), vec!["####", "####", "####", "####"]);
    }

    #[test]
    fn the_magic_wand_takes_the_pixels_alike_joined_to_the_one_pointed_at() {
        // A red block and a blue one on paper, the red one touching the blue one; a faint fringe of red at 7.
        let mut image = testkit::sheet(8, 5, PAPER);
        testkit::fill(&mut image, Rect::new(1, 1, 3, 3), Colour(RED));
        testkit::fill(&mut image, Rect::new(4, 1, 2, 2), Colour([255, 0, 0, 255]));
        image.bgra[(4 * 8 + 6) * 4 + 3] = 7;
        let red = alike(&image, (2, 2), 0);
        assert_eq!(shown(&red), vec!["........", ".###....", ".###....", ".###....", "........"], "exactly the red block, the blue beside it not");
        let blue = alike(&image, (4, 1), 0);
        assert_eq!(blue.bounds(), Some(Rect::new(4, 1, 2, 2)));
        let paper = alike(&image, (0, 0), 0);
        assert_eq!(paper.count(), 26, "the paper round them, joined; the faint pixel at (6, 4) is not paper, its alpha being 7");
        // Within a tolerance every channel is held: red and blue are 255 apart in two channels, so one under
        // takes the red block alone from the paper too, 255 apart in green; 255 takes all.
        assert_eq!(alike(&image, (2, 2), 254).count(), 9);
        assert_eq!(alike(&image, (2, 2), 255).count(), 40);
        // Off the picture: nothing.
        assert_eq!(alike(&image, (9, 0), 0).count(), 0);
        // On a transparent picture, the wand takes the hole: the clear pixels joined together.
        let mut layer = SheetImage::new(6, 4);
        testkit::fill(&mut layer, Rect::new(0, 0, 6, 4), INK);
        testkit::fill(&mut layer, Rect::new(2, 1, 2, 2), Colour(CLEAR));
        assert_eq!(shown(&alike(&layer, (2, 1), 0)), vec!["......", "..##..", "..##..", "......"]);
    }

    #[test]
    fn a_polygon_is_its_lines_and_what_they_enclose_by_the_centres_of_the_pixels() {
        // A square from (1, 1) to (4, 4): its lines and the two pixels within.
        let mut mask = Mask::new(7, 6);
        let changed = polygon(&mut mask, &[(1, 1), (4, 1), (4, 4), (1, 4)]);
        assert_eq!(
            shown(&mask),
            [
                ".......", //
                ".####..", //
                ".####..", //
                ".####..", //
                ".####..", //
                ".......",
            ]
        );
        assert_eq!(changed, Rect::new(1, 1, 4, 4));
        // A triangle: the line from the top to the bottom right slopes, and the inside is what the rows cross.
        let mut mask = Mask::new(7, 6);
        polygon(&mut mask, &[(0, 0), (6, 0), (0, 5)]);
        let triangle = shown(&mask);
        eprintln!("triangle: {triangle:?}");
        assert_eq!(triangle[0], "#######", "the top edge whole");
        for (row, line) in triangle.iter().enumerate() {
            let inside = line.chars().filter(|&c| c == '#').count();
            assert!(
                line.chars().take(inside).all(|c| c == '#'),
                "row {row}: {line:?}, what is inside is one run from the left edge, the fill and the line meeting"
            );
            assert!(inside >= 7 - row - 1, "row {row}: {line:?}, the triangle narrows by about a pixel a row");
        }
        assert_eq!(triangle[5], "#......", "the bottom corner alone");
        for (x, y) in [(0, 0), (1, 1), (2, 1), (1, 2), (1, 3), (0, 4), (6, 0)] {
            assert!(mask.inside(x, y), "({x}, {y}) is in the triangle or on its line");
        }
        for (x, y) in [(5, 5), (4, 4), (5, 3), (6, 2)] {
            assert!(!mask.inside(x, y), "({x}, {y}) is well outside");
        }
        // Two points are a line and nothing more; one is nothing.
        let mut mask = Mask::new(4, 2);
        assert_eq!(polygon(&mut mask, &[(0, 0), (3, 1)]), Rect::new(0, 0, 4, 2));
        assert_eq!(shown(&mask), ["##..", "..##"]);
        let mut mask = Mask::new(4, 2);
        assert_eq!(polygon(&mut mask, &[(1, 1)]), Rect::default());
        assert_eq!(polygon(&mut mask, &[]), Rect::default());
        assert_eq!(polygon(&mut Mask::new(0, 2), &[(0, 0), (1, 1), (1, 0)]), Rect::default());
        // A polygon laid over what is there takes more in and leaves the rest.
        let mut mask = drawn(&["....", ".##.", "....", "...."]);
        polygon(&mut mask, &[(2, 2), (3, 2), (3, 3)]);
        assert_eq!(shown(&mask), vec!["....", ".##.", "..##", "...#"]);
    }

    #[test]
    fn a_region_is_inverted_grown_and_softened() {
        let block = drawn(&["....", ".##.", ".##.", "...."]);
        assert_eq!(shown(&block.inverted()), vec!["####", "#..#", "#..#", "####"]);
        assert_eq!(block.inverted().inverted(), block);
        // Grown by one: every pixel with the block within one of it, along the rows and down the columns. The
        // 4 x 4 region is all grown over, and the edge of the picture holds nothing back.
        assert_eq!(shown(&block.dilated(1)), vec!["####", "####", "####", "####"]);
        let wide = drawn(&["......", "......", "..##..", "..##..", "......", "......"]);
        assert_eq!(
            shown(&wide.dilated(1)),
            vec!["......", ".####.", ".####.", ".####.", ".####.", "......"]
        );
        let edge = drawn(&["#...", "#...", "....", "...."]);
        assert_eq!(shown(&edge.dilated(1)), vec!["##..", "##..", "##..", "...."], "grown to the edge and not past it");
        assert_eq!(wide.dilated(0), wide);
        assert_eq!(wide.dilated(-1), wide);
        assert_eq!(Mask::new(0, 3).dilated(2), Mask::new(0, 3));
        let big = drawn(&["......", ".####.", ".####.", ".####.", ".####.", "......"]);
        assert_eq!(big.eroded(1).dilated(2).count(), 36, "taken in one, grown two: all of it");
        // Softened by one: each pixel the share of its 3 x 3 square that was the block, out of nine.
        let soft = wide.feathered(1);
        let rows = |rows: [[u8; 6]; 6]| rows.iter().flat_map(|row| row.iter().copied()).collect::<Vec<u8>>();
        assert_eq!(
            soft.cover,
            rows([
                [0, 0, 0, 0, 0, 0], //
                [0, 14, 28, 28, 14, 0],
                [0, 28, 57, 57, 28, 0],
                [0, 28, 57, 57, 28, 0],
                [0, 14, 28, 28, 14, 0],
                [0, 0, 0, 0, 0, 0],
            ]),
            "a pixel beside the block a ninth or two of it, a pixel of the block four ninths"
        );
        assert_eq!(soft.count(), 0, "nothing is whole inside, a block this small being mostly edge");
        // What was inside is shared out whole, to a rounding.
        let before: u64 = wide.cover.iter().map(|&b| u64::from(b)).sum();
        let after: u64 = soft.cover.iter().map(|&b| u64::from(b)).sum();
        assert!(before.abs_diff(after) <= 8, "{before} against {after}");
        // A block with room about it keeps its middle whole.
        let kept = big.feathered(1);
        assert_eq!(shown(&kept), vec!["......", "......", "..##..", "..##..", "......", "......"]);
        assert_eq!(wide.feathered(0), wide);
        assert_eq!(Mask::new(0, 3).feathered(2), Mask::new(0, 3));
    }

    #[test]
    fn one_region_takes_another_in_and_takes_it_out() {
        let mut mask = drawn(&["##..", "##.."]);
        mask.union_with(&drawn(&[".##.", ".##."]));
        assert_eq!(shown(&mask), vec!["###.", "###."]);
        mask.except_with(&drawn(&["..#.", "...."]));
        assert_eq!(shown(&mask), vec!["##..", "###."]);
        // A region of another size changes nothing.
        mask.union_with(&Mask::new(1, 1));
        mask.except_with(&Mask::new(9, 9));
        assert_eq!(shown(&mask), vec!["##..", "###."]);
        // What is partly inside is taken in as the larger and out as the smaller.
        let mut soft = Mask::new(2, 1);
        soft.cover[0] = SOLID / 2;
        let mut solid = drawn(&["#."]);
        solid.union_with(&soft);
        assert_eq!(solid.cover[0], SOLID);
        let mut faint = soft.clone();
        faint.except_with(&drawn(&["#."]));
        assert_eq!(faint.cover[0], 0);
    }
}
