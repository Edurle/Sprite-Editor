//! Parts: the layers a frame was cut into, and what is done to them with no model.
//!
//! The lowest layer of a frame is the picture the parts were cut from, the source; the layers above it are the
//! parts, the lowest furthest back. Here a stack of them is laid over one another as the frame shows them, a
//! region keeps or takes out of a layer, the source's colours are put back where a part is the topmost thing
//! showing, and what the stack comes to is read against the source: how far it stands from it, pixel by pixel,
//! and where nothing covers it. Every function is a plain one of its inputs.

use std::path::{Path, PathBuf};

use anyhow::Context as _;

use crate::{SheetImage, frame::over, mask::{Mask, SOLID, amount}, rect::Rect};

/// Yellow, as a picture of the difference marks what stands far from the source.
pub const OFF: [u8; 4] = [0, 255, 255, 255];
/// Red, as a picture of the difference marks what nothing covers.
pub const BARE: [u8; 4] = [0, 0, 255, 255];

/// The layers, the lowest first, laid over one another as a frame shows them: a transparent picture where none
/// shows. The layers must be of one size; those of another are left out.
pub fn stacked(layers: &[&SheetImage]) -> SheetImage {
    let Some(first) = layers.first() else {
        return SheetImage::new(0, 0);
    };
    let (w, h) = (first.w, first.h);
    let rows: Vec<&[u8]> = layers
        .iter()
        .filter(|layer| (layer.w, layer.h) == (w, h))
        .map(|layer| layer.bgra.as_slice())
        .collect();
    stacked_rows(&rows, w, h)
}

/// The layers whose pixels are `rows`, the lowest first and each `w x h` pixels, laid over one another as
/// [`stacked`] lays layers; nothing at all is a picture of nothing.
pub fn stacked_rows(rows: &[&[u8]], w: i32, h: i32) -> SheetImage {
    let mut out = SheetImage::new(w, h);
    // From the top layer down, each laid over what was gathered of the layers above it, until what shows is
    // opaque and nothing under it can show. One layer alone is itself, pixel for pixel.
    if let [only] = rows {
        out.bgra.copy_from_slice(only);
        return out;
    }
    for (at, shown) in out.bgra.chunks_exact_mut(4).enumerate() {
        let mut pixel = [0u8; 4];
        for row in rows.iter().rev() {
            let top = &row[at * 4..at * 4 + 4];
            if top[3] == 0 {
                continue;
            }
            pixel = over([top[0], top[1], top[2], top[3]], pixel);
            if pixel[3] == 255 {
                break;
            }
        }
        shown.copy_from_slice(&pixel);
    }
    out
}

/// A copy of `picture` showing `share` of 255 as much: every pixel that much less opaque, and nothing else
/// changed. A shadow of it under something else.
pub fn faded(picture: &SheetImage, share: u8) -> SheetImage {
    let mut out = picture.clone();
    for pixel in out.bgra.chunks_exact_mut(4) {
        pixel[3] = ((u16::from(pixel[3]) * u16::from(share)) / 255) as u8;
    }
    out
}

/// A copy of `picture` over white, whole: a pixel that shows nothing is white, and one that shows partly is
/// white with that much of it over. What a model that draws nothing into a clear place is shown.
pub fn over_white(picture: &SheetImage) -> SheetImage {
    let white = [255u8, 255, 255, 255];
    let mut out = picture.clone();
    for pixel in out.bgra.chunks_exact_mut(4) {
        let under: [u8; 4] = pixel.try_into().expect("a pixel");
        pixel.copy_from_slice(&over(white, under));
    }
    out
}

/// A copy of `layer` that shows only inside `region`: a pixel as much as the region says of it is inside. The two
/// must be of one size; of another, the layer as it is.
pub fn keep(layer: &SheetImage, region: &Mask) -> SheetImage {
    let mut out = layer.clone();
    if (region.w, region.h) != (layer.w, layer.h) {
        return out;
    }
    for (pixel, cover) in out.bgra.chunks_exact_mut(4).zip(&region.cover) {
        pixel[3] = ((u16::from(pixel[3]) * u16::from(amount(*cover))) / 255) as u8;
    }
    out
}

/// A copy of `layer` that shows nothing inside `region`: what [`keep`] leaves out of it.
pub fn without(layer: &SheetImage, region: &Mask) -> SheetImage {
    keep(layer, &region.inverted())
}

/// The layers with the source's colours where each of them is the topmost one showing: the shape stays the
/// model's, the colour is the picture's, as a part that moved should be the picture where it stood. A pixel's
/// colour is taken from the source only where the source shows something; elsewhere it stays. The alpha of every
/// layer stays its own.
pub fn recoloured(layers: &[SheetImage], source: &SheetImage) -> Vec<SheetImage> {
    let mut out = layers.to_vec();
    let Some(first) = out.first() else {
        return out;
    };
    let (w, h) = (first.w, first.h);
    if (source.w, source.h) != (w, h) || out.iter().any(|layer| (layer.w, layer.h) != (w, h)) {
        return out;
    }
    for at in 0..(w * h) as usize {
        if source.bgra[at * 4 + 3] == 0 {
            continue;
        }
        for layer in out.iter_mut().rev() {
            if layer.bgra[at * 4 + 3] >= SOLID {
                layer.bgra[at * 4..at * 4 + 3].copy_from_slice(&source.bgra[at * 4..at * 4 + 3]);
                break;
            }
        }
    }
    out
}

/// A copy of `layer` whose pixels under `at` of alpha show nothing: the rest as they were, alpha and all.
pub fn floored(layer: &SheetImage, at: u8) -> SheetImage {
    let mut out = layer.clone();
    for pixel in out.bgra.chunks_exact_mut(4) {
        if pixel[3] < at {
            pixel[3] = 0;
        }
    }
    out
}

/// What a stack of layers comes to against the source it was cut from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// The pixels of the source that show, and so are stood against.
    pub source: usize,
    /// For each layer, the lowest first: the pixels of the source where it is the topmost one showing and what
    /// shows there stands far from the source.
    pub over: Vec<usize>,
    /// The pixels of the source that no layer covers.
    pub uncovered: usize,
}

impl Reading {
    /// The pixels that stand far from the source, covered or not.
    pub fn off(&self) -> usize {
        self.over.iter().sum::<usize>() + self.uncovered
    }

    /// How many of the source's pixels stand far from it, in ten-thousandths: 1234 is 12.34 %.
    pub fn off_per_myriad(&self) -> u64 {
        if self.source == 0 {
            0
        } else {
            self.off() as u64 * 10_000 / self.source as u64
        }
    }
}

/// Reads the stack of `layers`, the lowest first, against `source`: over every pixel where the source shows, the
/// topmost layer with something showing there counts for what shows, and what shows is held to the source, a
/// channel at a time; where they stand `threshold` or more apart on any channel, the pixel is off. The layers
/// must be of the source's size; those of another are left out of the reading.
pub fn read(layers: &[&SheetImage], source: &SheetImage, threshold: u8) -> Reading {
    let mut reading = Reading {
        source: 0,
        over: vec![0; layers.len()],
        uncovered: 0,
    };
    if layers
        .iter()
        .any(|layer| (layer.w, layer.h) != (source.w, source.h))
    {
        return reading;
    }
    for at in 0..(source.w * source.h) as usize {
        let stood = &source.bgra[at * 4..at * 4 + 4];
        if stood[3] < SOLID {
            continue;
        }
        reading.source += 1;
        let mut shown = [0u8; 4];
        let mut topmost = None;
        for (at_layer, layer) in layers.iter().enumerate().rev() {
            let top = &layer.bgra[at * 4..at * 4 + 4];
            if top[3] == 0 {
                continue;
            }
            shown = over([top[0], top[1], top[2], top[3]], shown);
            if topmost.is_none() && top[3] >= SOLID {
                topmost = Some(at_layer);
            }
            if shown[3] == 255 {
                break;
            }
        }
        let Some(topmost) = topmost else {
            reading.uncovered += 1;
            continue;
        };
        if (0..3).any(|channel| shown[channel].abs_diff(stood[channel]) >= threshold) {
            reading.over[topmost] += 1;
        }
    }
    reading
}

/// The source as the stack of `layers` leaves it, marked: where nothing covers it, red; where what covers it
/// stands `threshold` or more from it, yellow; where it stands, the source's own colour; where the source shows
/// nothing, nothing. Read as [`read`] reads.
pub fn difference(layers: &[&SheetImage], source: &SheetImage, threshold: u8) -> SheetImage {
    let mut out = SheetImage::new(source.w, source.h);
    if layers
        .iter()
        .any(|layer| (layer.w, layer.h) != (source.w, source.h))
    {
        return out;
    }
    for at in 0..(source.w * source.h) as usize {
        let stood = &source.bgra[at * 4..at * 4 + 4];
        if stood[3] < SOLID {
            continue;
        }
        let mut shown = [0u8; 4];
        for layer in layers.iter().rev() {
            let top = &layer.bgra[at * 4..at * 4 + 4];
            if top[3] == 0 {
                continue;
            }
            shown = over([top[0], top[1], top[2], top[3]], shown);
            if shown[3] == 255 {
                break;
            }
        }
        let pixel = &mut out.bgra[at * 4..at * 4 + 4];
        if shown[3] < SOLID {
            pixel.copy_from_slice(&BARE);
        } else if (0..3).any(|channel| shown[channel].abs_diff(stood[channel]) >= threshold) {
            pixel.copy_from_slice(&OFF);
        } else {
            pixel.copy_from_slice(stood);
        }
    }
    out
}

/// A copy of `picture` with `colour` laid over it inside `region`, as much of it as the region says of each
/// pixel; outside it nothing changes. The two must be of one size; of another, the picture as it is.
pub fn shaded(picture: &SheetImage, region: &Mask, colour: [u8; 4]) -> SheetImage {
    let mut out = picture.clone();
    if (region.w, region.h) != (picture.w, picture.h) {
        return out;
    }
    for (pixel, cover) in out.bgra.chunks_exact_mut(4).zip(&region.cover) {
        let share = amount(*cover);
        if share == 0 {
            continue;
        }
        let tint = [colour[0], colour[1], colour[2], ((u16::from(colour[3]) * u16::from(share)) / 255) as u8];
        if tint[3] == 0 {
            continue;
        }
        let under: [u8; 4] = pixel.try_into().expect("a pixel");
        pixel.copy_from_slice(&over(under, tint));
    }
    out
}

/// `name` as a file's name has it: every character a file's name on any system takes, and the rest, and what is
/// blank at either end, an underline; a name of nothing is `part`.
pub fn file_safe(name: &str) -> String {
    let safe: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." {
        "part".to_owned()
    } else {
        safe
    }
}

/// What the part at `at`, the lowest first, is written as: its number of two figures, the order it is stacked
/// in, a line, its name, and `.png`.
pub fn export_name(at: usize, name: Option<&str>) -> String {
    format!("{:02}-{}.png", at + 1, file_safe(name.unwrap_or("part")))
}

/// `picture` with every pixel showing whole: what was clear keeps the colour it had under it. For showing a
/// model a picture as it stood on its sheet, before anything in it was made clear. Qwen Image 2.1 Turbo, asked
/// for the hair alone of the picture of the experience record, gave 43,804 pixels shown the picture solid and
/// 107,454 shown it with its background clear: most of the figure, and not the hair.
pub fn solid(picture: &SheetImage) -> SheetImage {
    let mut out = picture.clone();
    for pixel in out.bgra.chunks_exact_mut(4) {
        pixel[3] = 255;
    }
    out
}

/// The box of the picture a `w x h` layer of a frame covers, as every layer does: its whole.
pub fn whole(w: i32, h: i32) -> Rect {
    Rect::new(0, 0, w, h)
}

/// Writes every part of `plan` into `dir`, each as its own picture of `w x h`, and says where each went, in the
/// plan's order: the parts are the layers over the source, and the folder is taken to be there. A part that
/// cannot be written ends the writing there, and the ones before it stand.
pub fn written(dir: &Path, w: i32, h: i32, plan: &[(String, Vec<u8>)]) -> anyhow::Result<Vec<PathBuf>> {
    let mut written = Vec::with_capacity(plan.len());
    for (name, bgra) in plan {
        let path = dir.join(name);
        let png = SheetImage::png_of(w, h, bgra).with_context(|| format!("the part {} cannot be written as a PNG", path.display()))?;
        std::fs::write(&path, &png).with_context(|| format!("could not write {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mask::SOLID;

    /// Blue, green, red, alpha.
    const fn bgra(blue: u8, green: u8, red: u8, alpha: u8) -> [u8; 4] {
        [blue, green, red, alpha]
    }

    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// A `w x h` picture whose pixels are `pixels` in reading order, each as BGRA.
    fn picture(w: i32, h: i32, pixels: &[[u8; 4]]) -> SheetImage {
        let mut image = SheetImage::new(w, h);
        for (pixel, from) in image.bgra.chunks_exact_mut(4).zip(pixels) {
            pixel.copy_from_slice(from);
        }
        image
    }

    /// The picture as rows of one letter a pixel: `.` for nothing showing, `r` for red, `b` for blue, `h` for
    /// half red over nothing, `p` for purple (red over blue), `x` for anything else.
    fn shown(image: &SheetImage) -> Vec<String> {
        (0..image.h)
            .map(|y| {
                (0..image.w)
                    .map(|x| match image.pixel(x, y) {
                        Some([0, 0, 0, 0]) => '.',
                        Some([0, 0, 255, 255]) => 'r',
                        Some([255, 0, 0, 255]) => 'b',
                        Some([0, 0, 255, 128]) => 'h',
                        Some([127, 0, 127, 255]) => 'p',
                        Some([255, 255, 0, 255]) => 'y',
                        _ => 'x',
                    })
                    .collect()
            })
            .collect()
    }

    /// A region from rows of `#` and `.`.
    fn region(rows: &[&str]) -> Mask {
        let mut mask = Mask::new(rows[0].len() as i32, rows.len() as i32);
        for (y, row) in rows.iter().enumerate() {
            for (x, byte) in row.bytes().enumerate() {
                mask.cover[y * mask.w as usize + x] = if byte == b'#' { SOLID } else { 0 };
            }
        }
        mask
    }

    #[test]
    fn layers_are_stacked_as_a_frame_shows_them() {
        let red = picture(3, 1, &[RED, CLEAR, bgra(0, 0, 255, 128)]);
        let blue = picture(3, 1, &[BLUE, BLUE, bgra(255, 0, 0, 128)]);
        let laid = stacked(&[&blue, &red]);
        assert_eq!(shown(&laid), ["rbx"], "red over blue, and the halves blended");
        // Half red over half blue: as much of each as shows, and 191 of 255 opaque.
        assert_eq!(laid.pixel(2, 0), Some(bgra(84, 0, 171, 191)));
        // A layer of another size is left out, and nothing at all is a picture of nothing.
        assert_eq!(shown(&stacked(&[&blue, &picture(2, 1, &[RED, RED]), &red])), ["rbx"]);
        assert_eq!(stacked(&[]).rect(), Rect::default());
        // One layer alone is itself: a transparent pixel keeps the colour it stores.
        let keeps = picture(2, 1, &[bgra(1, 2, 3, 0), bgra(9, 8, 7, 255)]);
        assert_eq!(stacked(&[&keeps]).bgra, keeps.bgra);
    }

    #[test]
    fn a_picture_is_faded_and_laid_over_white() {
        let picture = picture(3, 1, &[bgra(1, 1, 1, 255), bgra(2, 2, 2, 128), bgra(3, 3, 3, 0)]);
        let faint = faded(&picture, 128);
        assert_eq!(
            (0..3).map(|x| faint.pixel(x, 0)).collect::<Vec<_>>(),
            vec![Some(bgra(1, 1, 1, 128)), Some(bgra(2, 2, 2, 64)), Some(bgra(3, 3, 3, 0))],
            "half as opaque, the colours kept"
        );
        let on_white = over_white(&picture);
        assert_eq!(on_white.pixel(0, 0), Some(bgra(1, 1, 1, 255)));
        assert_eq!(on_white.pixel(1, 0), Some(bgra(128, 128, 128, 255)), "half of it over white");
        assert_eq!(on_white.pixel(2, 0), Some(bgra(255, 255, 255, 255)), "nothing over white is white");
        assert_eq!(picture.pixel(1, 0), Some(bgra(2, 2, 2, 128)), "the picture itself as it was");
        // Rows as layers, and one row alone.
        let rows = [picture.bgra.as_slice(), picture.bgra.as_slice()];
        assert_eq!(stacked_rows(&rows, 3, 1).pixel(1, 0), Some(bgra(2, 2, 2, 191)), "half over half");
        assert_eq!(stacked_rows(&rows[..1], 3, 1).bgra, picture.bgra);
        assert_eq!(stacked_rows(&[], 2, 2).rect(), Rect::new(0, 0, 2, 2));
        assert!(stacked_rows(&[], 2, 2).bgra.iter().all(|byte| *byte == 0));
    }

    #[test]
    fn a_region_keeps_what_is_inside_it_and_takes_out_what_is_not() {
        let layer = picture(
            4,
            2,
            &[
                bgra(1, 1, 1, 255),
                bgra(2, 2, 2, 200),
                bgra(3, 3, 3, 100),
                bgra(4, 4, 4, 0),
                bgra(5, 5, 5, 255),
                bgra(6, 6, 6, 255),
                bgra(7, 7, 7, 255),
                bgra(8, 8, 8, 255),
            ],
        );
        let mask = region(&["##.#", ".###"]);
        let kept = keep(&layer, &mask);
        assert_eq!(kept.pixel(0, 0), Some(bgra(1, 1, 1, 255)), "inside: as it was");
        assert_eq!(kept.pixel(1, 0), Some(bgra(2, 2, 2, 200)));
        assert_eq!(kept.pixel(2, 0), Some(bgra(3, 3, 3, 0)), "outside: nothing shows, the colour kept");
        assert_eq!(kept.pixel(3, 0), Some(bgra(4, 4, 4, 0)));
        assert_eq!(kept.pixel(0, 1), Some(bgra(5, 5, 5, 0)));
        // The other way round is the rest, and the two together show what the layer did, pixel for pixel in alpha.
        let out = without(&layer, &mask);
        assert_eq!(out.pixel(0, 0), Some(bgra(1, 1, 1, 0)));
        assert_eq!(out.pixel(2, 0), Some(bgra(3, 3, 3, 100)));
        for at in 0..8 {
            assert_eq!(
                kept.bgra[at * 4 + 3] as u16 + out.bgra[at * 4 + 3] as u16,
                layer.bgra[at * 4 + 3] as u16,
                "pixel {at}: alpha shared out whole"
            );
        }
        // A feathered byte is that share: half inside keeps half.
        let mut soft = Mask::new(1, 1);
        soft.cover[0] = SOLID / 2;
        let one = picture(1, 1, &[bgra(9, 9, 9, 200)]);
        let kept = keep(&one, &soft);
        assert_eq!(kept.pixel(0, 0), Some(bgra(9, 9, 9, 99)), "SOLID being 128, half of it is 64, 127 of 255");
        // A region of another size changes nothing.
        assert_eq!(keep(&one, &Mask::new(2, 1)), one);
        assert_eq!(layer.pixel(1, 0), Some(bgra(2, 2, 2, 200)), "the layer itself is as it was");
    }

    #[test]
    fn the_source_s_colours_go_where_a_layer_is_the_topmost_one_showing() {
        let source = picture(
            3,
            1,
            &[bgra(10, 20, 30, 255), bgra(40, 50, 60, 255), bgra(70, 80, 90, 0)],
        );
        let low = picture(3, 1, &[bgra(1, 1, 1, 255), bgra(2, 2, 2, 255), CLEAR]);
        let high = picture(3, 1, &[CLEAR, bgra(3, 3, 3, 127), bgra(4, 4, 4, 255)]);
        let coloured = recoloured(&[low.clone(), high.clone()], &source);
        // Where the upper one shows nothing, the lower one is the topmost, and takes the colour.
        assert_eq!(coloured[0].pixel(0, 0), Some(bgra(10, 20, 30, 255)), "the lower one shows there alone");
        // Showing under the mark does not make the upper one the topmost: the lower one is, and takes the colour.
        assert_eq!(coloured[0].pixel(1, 0), Some(bgra(40, 50, 60, 255)));
        assert_eq!(coloured[1].pixel(1, 0), Some(bgra(3, 3, 3, 127)), "the faint one is as it was");
        // Where the source shows nothing, nothing is taken.
        assert_eq!(coloured[1].pixel(2, 0), Some(bgra(4, 4, 4, 255)));
        // The alphas are all their own.
        assert_eq!(
            coloured.iter().map(|layer| layer.bgra[3]).collect::<Vec<_>>(),
            vec![255, 0],
            "the first pixel of each: the lower one whole, the upper one nothing"
        );
        // Another size changes nothing.
        assert_eq!(
            recoloured(&[low.clone(), high.clone()], &picture(2, 1, &[RED, RED])),
            vec![low, high]
        );
        assert!(recoloured(&[], &source).is_empty());
    }

    #[test]
    fn alpha_under_a_mark_is_made_nothing_and_the_rest_stays() {
        let layer = picture(
            4,
            1,
            &[bgra(1, 1, 1, 7), bgra(2, 2, 2, 8), bgra(3, 3, 3, 127), bgra(4, 4, 4, 255)],
        );
        let floored = floored(&layer, 8);
        assert_eq!(
            (0..4).map(|x| floored.pixel(x, 0)).collect::<Vec<_>>(),
            vec![
                Some(bgra(1, 1, 1, 0)),
                Some(bgra(2, 2, 2, 8)),
                Some(bgra(3, 3, 3, 127)),
                Some(bgra(4, 4, 4, 255))
            ],
            "under the mark nothing shows, the colour kept; at the mark and over, as it was"
        );
        assert_eq!(layer.pixel(0, 0), Some(bgra(1, 1, 1, 7)));
    }

    /// A source of 4 x 3: a figure of three colours over a transparent ground, as a sprite cut from a sheet.
    fn source() -> SheetImage {
        picture(
            4,
            3,
            &[
                CLEAR, RED, BLUE, CLEAR, //
                RED, bgra(9, 9, 9, 255), BLUE, bgra(7, 7, 7, 128), //
                CLEAR, RED, bgra(0, 255, 0, 255), CLEAR,
            ],
        )
    }

    #[test]
    fn a_stack_is_read_against_its_source_pixel_by_pixel() {
        let source = source();
        // Eight pixels of the source show, the one at alpha 128 among them.
        assert_eq!(
            (0..source.w * source.h).filter(|&at| source.bgra[at as usize * 4 + 3] >= SOLID).count(),
            8
        );
        // Nothing over it: nothing covered, and every pixel off.
        let bare = read(&[], &source, 40);
        assert_eq!(
            bare,
            Reading {
                source: 8,
                over: vec![],
                uncovered: 8
            }
        );
        assert_eq!(bare.off_per_myriad(), 10_000);
        // The source itself over it, in two layers that split it down the middle: every pixel covered, nothing off.
        let low = keep(&source, &region(&["##..", "##..", "##.."]));
        let high = keep(&source, &region(&["..##", "..##", "..##"]));
        let whole = read(&[&low, &high], &source, 40);
        assert_eq!(whole, Reading { source: 8, over: vec![0, 0], uncovered: 0 });
        assert_eq!(whole.off_per_myriad(), 0);
        // The upper layer drawn otherwise where it shows: green for blue at (2, 0) and blue for green at (2, 2),
        // both counting for it; its faint pixel at (3, 1) standing as it did is not off.
        let mut high = high;
        for (x, y) in [(2, 0), (2, 2)] {
            let at = ((y * 4 + x) * 4) as usize;
            high.bgra[at..at + 4].copy_from_slice(&bgra(0, 255, 0, 255));
        }
        high.bgra[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4].copy_from_slice(&bgra(255, 0, 0, 255));
        let split = read(&[&low, &high], &source, 40);
        assert_eq!(split.over, vec![0, 2], "the upper layer's two pixels off");
        assert_eq!(split.uncovered, 0);
        assert_eq!(split.off_per_myriad(), 2_500);
        // A difference under the threshold is not off.
        high.bgra[(0 * 4 + 2) * 4..(0 * 4 + 2) * 4 + 4].copy_from_slice(&bgra(255, 0, 0, 254));
        assert_eq!(read(&[&low, &high], &source, 40).over[1], 1, "one off in alpha is under forty");
        // With the upper layer gone over one of its own pixels, that one is bare: the lower one shows nothing there.
        let gap = without(&high, &region(&["....", "...#", "...."]));
        let read_again = read(&[&low, &gap], &source, 40);
        assert_eq!((read_again.over[1], read_again.uncovered), (1, 1));
        // A layer of another size takes no part, and nothing is read.
        assert_eq!(
            read(&[&low, &SheetImage::new(2, 2)], &source, 40),
            Reading { source: 0, over: vec![0, 0], uncovered: 0 }
        );
        // A pixel of the source that shows but faintly is not stood against.
        let mut faint = source.clone();
        for pixel in faint.bgra.chunks_exact_mut(4) {
            if pixel[3] == 255 {
                pixel[3] = 127;
            }
        }
        assert_eq!(read(&[], &faint, 40).source, 1, "the one pixel at 128 shows");
    }

    #[test]
    fn the_difference_is_marked_yellow_where_off_and_red_where_bare() {
        let source = source();
        let low = keep(&source, &region(&["##..", "##..", "##.."]));
        let high = keep(&source, &region(&["..##", "..##", "..##"]));
        // The whole of it, as the source: its own colours, no mark.
        let whole = difference(&[&low, &high], &source, 40);
        assert_eq!(whole.bgra, source.bgra);
        // The upper layer off in one place, green for blue, and gone in another.
        let mut high = high;
        high.bgra[(0 * 4 + 2) * 4..(0 * 4 + 2) * 4 + 4].copy_from_slice(&bgra(0, 255, 0, 255));
        let gap = without(&high, &region(&["....", "...#", "...."]));
        let marked = difference(&[&low, &gap], &source, 40);
        assert_eq!(marked.pixel(2, 0), Some(OFF), "off: yellow");
        assert_eq!(marked.pixel(3, 1), Some(BARE), "bare: red");
        assert_eq!(marked.pixel(0, 1), Some(RED), "as it stands: the source");
        assert_eq!(marked.pixel(0, 0), Some(CLEAR), "where the source shows nothing, nothing");
        // A difference under the threshold is no mark.
        high.bgra[(0 * 4 + 2) * 4..(0 * 4 + 2) * 4 + 4].copy_from_slice(&bgra(255, 0, 0, 254));
        assert_eq!(difference(&[&low, &high], &source, 40).pixel(2, 0), Some(bgra(255, 0, 0, 255)));
    }

    #[test]
    fn a_region_shades_a_picture_as_much_as_it_says() {
        let picture = picture(3, 1, &[bgra(10, 10, 10, 255), bgra(10, 10, 10, 0), bgra(10, 10, 10, 255)]);
        let mut mask = region(&["#.."]);
        mask.cover[1] = SOLID / 2;
        let tinted = shaded(&picture, &mask, [0, 0, 255, 128]);
        // Whole inside: red at half over what shows; over nothing, red at half showing.
        assert_eq!(tinted.pixel(0, 0), Some(bgra(5, 5, 133, 255)));
        assert_eq!(tinted.pixel(1, 0), Some(bgra(0, 0, 255, 63)), "half the region: half of the tint");
        assert_eq!(tinted.pixel(2, 0), Some(bgra(10, 10, 10, 255)), "outside: as it was");
        assert_eq!(picture.pixel(0, 0), Some(bgra(10, 10, 10, 255)), "the picture itself is as it was");
        assert_eq!(shaded(&picture, &Mask::new(2, 1), RED), picture);
    }

    #[test]
    fn a_part_is_written_under_its_number_its_name_and_png() {
        assert_eq!(export_name(0, Some("法杖")), "01-法杖.png");
        assert_eq!(export_name(14, Some("后发")), "15-后发.png");
        assert_eq!(export_name(2, None), "03-part.png");
        assert_eq!(export_name(2, Some("  ")), "03-part.png");
        // What a file's name takes alone is kept, the rest is an underline, and a dot is a part.
        assert_eq!(file_safe("a/b\\c:d*e?f\"g<h>i|j"), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(file_safe("..\n"), "part");
        assert_eq!(file_safe("左上的纯蓝色正圆形"), "左上的纯蓝色正圆形");
        assert_eq!(file_safe(" skirt trail "), "skirt trail");
        assert_eq!(whole(4, 3), Rect::new(0, 0, 4, 3));
    }

    #[test]
    fn what_was_clear_is_made_solid_in_the_colour_it_keeps_under_it() {
        let layer = picture(3, 2, &[RED, bgra(9, 8, 7, 0), bgra(9, 8, 7, 7), bgra(1, 2, 3, 200), CLEAR, BLUE]);
        let whole = solid(&layer);
        assert_eq!(
            whole.bgra,
            [RED, bgra(9, 8, 7, 255), bgra(9, 8, 7, 255), bgra(1, 2, 3, 255), bgra(0, 0, 0, 255), BLUE]
                .iter()
                .flat_map(|pixel| pixel.iter())
                .copied()
                .collect::<Vec<u8>>(),
            "every pixel whole, the colours as they were, also under what was clear"
        );
        assert_eq!((whole.w, whole.h), (3, 2));
        assert_eq!(layer.pixel(1, 0), Some(bgra(9, 8, 7, 0)), "the picture itself is as it was");
    }

    #[test]
    fn every_part_is_written_as_its_own_picture_and_reads_back_as_its_layer() {
        // A folder of the test's own, gone afterwards; nothing else is written anywhere.
        let dir = std::env::temp_dir().join(format!("sprite-core-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("make a folder");
        let (first, second) = (picture(3, 2, &[RED, CLEAR, BLUE, CLEAR, BLUE, RED]), picture(3, 2, &[CLEAR; 6]));
        let plan = [
            (export_name(0, Some("staff/top")), first.bgra.clone()),
            (export_name(1, None), second.bgra.clone()),
        ];
        let went = written(&dir, 3, 2, &plan).expect("written");
        assert_eq!(
            went.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>(),
            ["01-staff_top.png", "02-part.png"],
            "in the plan's order, the lowest first"
        );
        for (path, layer) in went.iter().zip([&first, &second]) {
            let back = SheetImage::load(path).expect("read back");
            assert_eq!(((back.w, back.h), back.bgra), ((3, 2), layer.bgra.clone()), "{}", path.display());
        }
        // Over a folder that is not there, nothing can be written, and it is said which.
        let error = written(&dir.join("nowhere"), 3, 2, &plan).expect_err("no folder");
        assert!(error.to_string().contains("could not write"), "{error:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
