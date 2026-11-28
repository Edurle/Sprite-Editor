//! Telling a sheet's paper and key colours, and the masks cut from them.

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use opencv::{core::Mat, prelude::*};

use crate::{
    SheetImage,
    colour::{Colour, Matcher},
};

/// A colour that covers at least this share of the sheet is a candidate for the key colour.
const KEY_SHARE: u64 = 20;

/// The two colours a sheet is read by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Background {
    /// The paper: what lies between the frames and around them.
    pub sheet: Colour,
    /// The colour inside the frames, which export makes transparent. `None` when the frames have no colour of their own.
    pub key: Option<Colour>,
    /// How far each channel of a pixel may be from either colour and still count as it.
    pub tolerance: u8,
}

impl Background {
    /// The background of `image` as first read: the paper is the most common colour on its edge, the key colour the most common other colour, if it covers at least a twentieth of the sheet.
    pub fn detect(image: &SheetImage) -> Result<Self> {
        let (w, h) = (image.w, image.h);
        if w <= 0 || h <= 0 {
            bail!("the sheet is empty");
        }
        let mut everywhere = HashMap::new();
        count(
            image.bgra.chunks_exact(4).map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]]),
            &mut everywhere,
        );
        // The top and bottom rows whole, and the first and last pixel of every row between.
        let mut edge = HashMap::new();
        let on_edge = (0..h).flat_map(|y| {
            let row = y * w;
            (0..w)
                .filter(move |x| y == 0 || y == h - 1 || *x == 0 || *x == w - 1)
                .map(move |x| row + x)
        });
        count(
            on_edge.map(|at| {
                let i = at as usize * 4;
                [image.bgra[i], image.bgra[i + 1], image.bgra[i + 2], image.bgra[i + 3]]
            }),
            &mut edge,
        );
        let (sheet, _) = most(&edge, None).context("a sheet of no pixels has no paper")?;
        let sheet = Colour::unpack(sheet);
        let total = u64::try_from(w)? * u64::try_from(h)?;
        let key = most(&everywhere, Some(sheet.packed()))
            .filter(|(_, count)| u64::from(*count) * KEY_SHARE >= total)
            .map(|(colour, _)| Colour::unpack(colour));
        log::debug!(
            "background: paper {} key {}",
            sheet.hex(),
            key.map_or("none".into(), |key| key.hex())
        );
        Ok(Self {
            sheet,
            key,
            tolerance: 0,
        })
    }

    /// Whether the pixel is paper.
    pub fn is_paper(&self, bgra: [u8; 4]) -> bool {
        Matcher::new(self.sheet, self.tolerance).matches(bgra)
    }

    /// Whether the pixel is key colour.
    pub fn is_key(&self, bgra: [u8; 4]) -> bool {
        self.key
            .is_some_and(|key| Matcher::new(key, self.tolerance).matches(bgra))
    }
}

/// Which pixels are paper and which are key colour: 255 where they are, 0 where they are not.
pub struct Masks {
    pub sheet: Mat,
    /// All zero when there is no key colour.
    pub key: Mat,
}

impl Masks {
    /// Cuts both masks for `image` from the colours and the tolerance of `background`.
    pub fn build(image: &SheetImage, background: &Background) -> Result<Self> {
        let view =
            Mat::new_rows_cols_with_bytes::<opencv::core::Vec4b>(image.h, image.w, &image.bgra)?;
        let sheet = mask(&view, Matcher::new(background.sheet, background.tolerance))?;
        let key = match background.key {
            Some(colour) => mask(&view, Matcher::new(colour, background.tolerance))?,
            None => Mat::zeros(image.h, image.w, opencv::core::CV_8U)?.to_mat()?,
        };
        Ok(Self { sheet, key })
    }

    /// The paper mask as rows of bytes, 0 or 255.
    pub fn sheet_bytes(&self) -> Result<&[u8]> {
        Ok(self.sheet.data_bytes()?)
    }

    /// The key colour mask as rows of bytes, 0 or 255.
    pub fn key_bytes(&self) -> Result<&[u8]> {
        Ok(self.key.data_bytes()?)
    }
}

/// Counts the pixels into `counts`, by colour.
fn count(pixels: impl Iterator<Item = [u8; 4]>, counts: &mut HashMap<u32, u32>) {
    for pixel in pixels {
        *counts.entry(u32::from_be_bytes(pixel)).or_default() += 1;
    }
}

/// The most frequent colour with its count, and of two as frequent the lower, so a tie comes out the same way twice.
fn most(counts: &HashMap<u32, u32>, skip: Option<u32>) -> Option<(u32, u32)> {
    counts
        .iter()
        .filter(|(colour, _)| Some(**colour) != skip)
        .map(|(colour, count)| (*colour, *count))
        .max_by(|(a, na), (b, nb)| na.cmp(nb).then(b.cmp(a)))
}

/// 255 where a pixel of `image` matches `matcher`, 0 elsewhere.
fn mask(image: &impl opencv::core::ToInputArray, matcher: Matcher) -> Result<Mat> {
    let (low, high) = matcher.bounds();
    let scalar = |channels: [u8; 4]| {
        opencv::core::Scalar::new(
            channels[0].into(),
            channels[1].into(),
            channels[2].into(),
            channels[3].into(),
        )
    };
    let mut mask = Mat::default();
    opencv::core::in_range(image, &scalar(low), &scalar(high), &mut mask)?;
    Ok(mask)
}

#[cfg(test)]
mod tests {
    use super::{Background, Masks};
    use crate::{
        SheetImage,
        colour::Colour,
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    /// The paper mask and the key mask of `image`, as plain bytes.
    fn masks_of(image: &SheetImage, background: &Background) -> (Vec<u8>, Vec<u8>) {
        let masks = Masks::build(image, background).expect("masks");
        (
            masks.sheet_bytes().expect("bytes").to_vec(),
            masks.key_bytes().expect("bytes").to_vec(),
        )
    }

    /// The paper at the sheet pixel (`x`, `y`): 255 where it is paper.
    fn paper_at(paper: &[u8], w: i32, x: i32, y: i32) -> u8 {
        paper[(y * w + x) as usize]
    }

    #[test]
    fn the_paper_is_the_colour_of_the_edge_and_the_key_the_next_most_common() {
        // Three frames of key colour on paper, each holding a blob of ink.
        let mut image = testkit::sheet(30, 22, PAPER);
        for (x, y) in [(2, 2), (16, 2), (2, 12)] {
            testkit::fill(&mut image, Rect::new(x, y, 12, 8), KEY);
            testkit::fill(&mut image, Rect::new(x + 3, y + 2, 6, 4), INK);
        }

        let found = Background::detect(&image).expect("a background");
        assert_eq!(found.sheet, PAPER);
        assert_eq!(found.key, Some(KEY));

        let (paper, key) = masks_of(
            &image,
            &Background {
                tolerance: 0,
                ..found
            },
        );
        assert_eq!(paper_at(&paper, 30, 0, 0), 255, "the corner is paper");
        assert_eq!(
            paper_at(&paper, 30, 15, 5),
            255,
            "the column between two frames"
        );
        assert_eq!(
            paper_at(&paper, 30, 16, 2),
            0,
            "inside a frame is not paper"
        );
        assert_eq!(paper_at(&key, 30, 5, 4), 0, "the blob is not key colour");
        assert_eq!(paper_at(&key, 30, 2, 2), 255, "around the blob it is");
        assert_eq!(
            paper.iter().filter(|&&b| b == 255).count(),
            30 * 22 - 3 * 12 * 8
        );
    }

    #[test]
    fn a_sheet_whose_frames_have_no_colour_of_their_own_gets_no_key() {
        // Three blobs of 16 pixels, each in a colour of its own: 4% of the 400, under a twentieth.
        let mut image = testkit::sheet(40, 10, PAPER);
        testkit::fill(&mut image, Rect::new(2, 2, 4, 4), INK);
        testkit::fill(
            &mut image,
            Rect::new(14, 2, 4, 4),
            Colour::rgb(0xC0, 0x30, 0x10),
        );
        testkit::fill(
            &mut image,
            Rect::new(26, 2, 4, 4),
            Colour::rgb(0x10, 0xE0, 0x90),
        );

        let found = Background::detect(&image).expect("a background");
        assert_eq!((found.sheet, found.key), (PAPER, None));
        let (_, key) = masks_of(&image, &found);
        assert!(key.iter().all(|&b| b == 0), "nothing is key colour");
    }

    #[test]
    fn only_a_colour_over_a_twentieth_of_the_sheet_is_the_key() {
        let mut image = testkit::sheet(20, 20, PAPER);
        testkit::fill(&mut image, Rect::new(2, 2, 2, 2), INK);
        assert_eq!(
            Background::detect(&image).expect("a background").key,
            None,
            "4 pixels of 400"
        );

        testkit::fill(&mut image, Rect::new(8, 2, 4, 5), INK);
        assert_eq!(
            Background::detect(&image).expect("a background").key,
            Some(INK),
            "24 pixels of 400"
        );

        let mut exact = testkit::sheet(20, 20, PAPER);
        testkit::fill(&mut exact, Rect::new(2, 2, 4, 5), INK);
        assert_eq!(
            Background::detect(&exact).expect("a background").key,
            Some(INK),
            "20 pixels of 400 is exactly a twentieth"
        );
    }

    #[test]
    fn a_tie_is_set_the_same_way_every_time() {
        // Every pixel of a two-pixel-high sheet is on its edge; two colours are as common there.
        let mut image = testkit::sheet(4, 2, PAPER);
        testkit::fill(&mut image, Rect::new(0, 0, 2, 2), INK);
        testkit::fill(&mut image, Rect::new(2, 0, 2, 2), KEY);

        let found = Background::detect(&image).expect("a background");
        // The lower colour is read first, blue before green before red: ink's blue is 0x80, key's 0xFF.
        assert_eq!(found.sheet, INK, "of two as common, the lower is the paper");
        assert_eq!(found.key, Some(KEY));
    }

    #[test]
    fn transparent_paper_is_told_from_an_opaque_outline() {
        let clear = Colour([0, 0, 0, 0]);
        let mut image = SheetImage::new(12, 10);
        testkit::fill(&mut image, Rect::new(2, 2, 8, 6), Colour::rgb(0, 0, 0));
        testkit::fill(&mut image, Rect::new(4, 4, 4, 2), INK);

        let found = Background::detect(&image).expect("a background");
        assert_eq!(found.sheet, clear, "the edge is transparent");
        assert!(
            !found.is_paper([0, 0, 0, 255]),
            "an opaque black is not transparent paper"
        );
        let (paper, _) = masks_of(&image, &found);
        assert_eq!(paper_at(&paper, 12, 2, 2), 0, "the outline is not paper");
        assert_eq!(paper_at(&paper, 12, 0, 0), 255);
    }

    #[test]
    fn a_tolerance_widens_the_paper() {
        let near = Colour::rgb(0x64, 0xFE, 0x67);
        let mut image = testkit::sheet(10, 10, near);
        testkit::fill(&mut image, Rect::new(3, 3, 4, 4), INK);

        let exact = Background::detect(&image).expect("a background");
        assert_eq!(exact.sheet, near);
        let (paper, _) = masks_of(&image, &exact);
        assert_eq!(paper.iter().filter(|&&b| b == 0).count(), 16);

        // Two steps of red off, one of green and one of blue: within a tolerance of three.
        let loose = Background {
            sheet: PAPER,
            key: exact.key,
            tolerance: 3,
        };
        assert!(loose.is_paper(near.0));
        let (paper, _) = masks_of(&image, &loose);
        assert_eq!(
            paper.iter().filter(|&&b| b == 0).count(),
            16,
            "the near colour counts as paper"
        );
    }
}
