//! A frame: the pixels a sprite is made of, in layers that show through one another, and what can be done to it
//! as a whole.

use std::path::Path;

use anyhow::{Context as _, Result, bail};

use crate::{SheetImage, export, rect::Rect};

/// One layer of a frame: its pixels, blue, green, red, alpha, a row at a time, and what it is called when it is
/// called anything: a part's name, as the files of its parts are named by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub bgra: Vec<u8>,
    pub name: Option<String>,
}

impl Layer {
    /// The layer of `bgra`, called nothing.
    pub fn of(bgra: Vec<u8>) -> Self {
        Self { bgra, name: None }
    }
}

/// A frame: `w x h` pixels in one or more layers, and the name its picture is written by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub w: i32,
    pub h: i32,
    /// The lowest first. Each shows where the layers above it leave the pixel transparent.
    pub layers: Vec<Layer>,
    pub name: String,
    /// Another number whenever its pixels or its size change, so that a cache can tell its picture by it.
    pub version: u64,
}

impl Frame {
    /// A transparent frame of `w x h`, one layer, called `name`.
    pub fn new(w: i32, h: i32, name: impl Into<String>) -> Result<Self> {
        Self::from_bgra(w, h, vec![0; (w * h * 4) as usize], name)
    }

    /// A frame of one layer over `bgra`, which must hold exactly `w x h` pixels.
    pub fn from_bgra(w: i32, h: i32, bgra: Vec<u8>, name: impl Into<String>) -> Result<Self> {
        let needed = (w * h * 4) as usize;
        if w < 1 || h < 1 {
            bail!("a frame needs a pixel on each side, not {w} x {h}");
        }
        if bgra.len() != needed {
            bail!("a {w} x {h} frame needs {needed} bytes, not {}", bgra.len());
        }
        Ok(Self {
            w,
            h,
            layers: vec![Layer::of(bgra)],
            name: name.into(),
            version: 0,
        })
    }

    /// A frame of `picture`, the size it comes to.
    pub fn from_picture(picture: export::Picture, name: impl Into<String>) -> Result<Self> {
        Self::from_bgra(picture.w, picture.h, picture.bgra, name)
    }

    /// The whole of `image` as a frame, its pixels as they are.
    pub fn from_image(image: &SheetImage, name: impl Into<String>) -> Result<Self> {
        Self::from_bgra(image.w, image.h, image.bgra.clone(), name)
    }

    /// The whole frame as a rectangle.
    pub const fn rect(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    /// The layer the tools draw on: the top one.
    pub fn top(&self) -> Option<&Layer> {
        self.layers.last()
    }

    /// The frame as it shows over `region`, clipped to the frame and transparent outside it: BGRA, a row at a time.
    pub fn composite(&self, region: Rect) -> Vec<u8> {
        let (rw, rh) = (region.w.max(0), region.h.max(0));
        let mut out = vec![0u8; (rw * rh * 4) as usize];
        if region.is_empty() {
            return out;
        }
        // One layer alone is its own composite, pixel for pixel.
        let [only] = self.layers.as_slice() else {
            let size = (self.w, self.h);
            for row in 0..rh {
                for column in 0..rw {
                    let mut shown = [0u8; 4];
                    for layer in &self.layers {
                        if let Some(top) = layer.pixel(size, region.x + column, region.y + row) {
                            shown = over(shown, top);
                        }
                    }
                    let to = ((row * rw + column) * 4) as usize;
                    out[to..to + 4].copy_from_slice(&shown);
                }
            }
            return out;
        };
        for row in 0..rh {
            let y = region.y + row;
            if y < 0 || y >= self.h {
                continue;
            }
            let columns = column_range(region, self.w);
            if columns.0 >= columns.1 {
                continue;
            }
            let from = ((y * self.w + columns.0) * 4) as usize;
            let len = ((columns.1 - columns.0) * 4) as usize;
            let to = ((row * rw + columns.0 - region.x) * 4) as usize;
            out[to..to + len].copy_from_slice(&only.bgra[from..from + len]);
        }
        out
    }

    /// The frame as it shows, whole.
    pub fn picture(&self) -> export::Picture {
        export::Picture {
            w: self.w,
            h: self.h,
            bgra: self.composite(self.rect()),
            content: self.content(),
        }
    }

    /// The smallest box holding every pixel that shows; empty when none does.
    pub fn content(&self) -> Rect {
        let mut found: Option<Rect> = None;
        if let [only] = self.layers.as_slice() {
            for y in 0..self.h {
                let row = &only.bgra[(y * self.w * 4) as usize..((y + 1) * self.w * 4) as usize];
                for (column, pixel) in row.chunks_exact(4).enumerate() {
                    if pixel[3] != 0 {
                        let at = Rect::new(column as i32, y, 1, 1);
                        found = Some(found.map_or(at, |found| found.union(at)));
                    }
                }
            }
            return found.unwrap_or_default();
        }
        for pixel in self.pixels() {
            if pixel.2[3] != 0 {
                let at = Rect::new(pixel.0, pixel.1, 1, 1);
                found = Some(found.map_or(at, |found| found.union(at)));
            }
        }
        found.unwrap_or_default()
    }

    /// Every pixel as it shows, with where it lies.
    fn pixels(&self) -> impl Iterator<Item = (i32, i32, [u8; 4])> + '_ {
        let size = (self.w, self.h);
        (0..self.h).flat_map(move |y| {
            (0..self.w).map(move |x| {
                let mut shown = [0u8; 4];
                for layer in &self.layers {
                    if let Some(top) = layer.pixel(size, x, y) {
                        shown = over(shown, top);
                    }
                }
                (x, y, shown)
            })
        })
    }

    /// The frame turned by `turns` quarter turns clockwise; its name comes along.
    pub fn rotated(&self, turns: i32) -> Self {
        let (w, h) = (self.w, self.h);
        match turns.rem_euclid(4) {
            0 => self.clone(),
            1 => self.turned((h, w), |x, y| (h - 1 - y, x)),
            2 => self.turned((w, h), |x, y| (w - 1 - x, h - 1 - y)),
            _ => self.turned((h, w), |x, y| (y, w - 1 - x)),
        }
    }

    /// The frame with each of its pixels carried to where `place` puts it in a frame of `size`.
    fn turned(&self, size: (i32, i32), place: impl Fn(i32, i32) -> (i32, i32)) -> Self {
        let mut layers = Vec::with_capacity(self.layers.len());
        for layer in &self.layers {
            let mut bgra = vec![0u8; (size.0 * size.1 * 4) as usize];
            for y in 0..self.h {
                for x in 0..self.w {
                    let from = ((y * self.w + x) * 4) as usize;
                    let (tx, ty) = place(x, y);
                    let to = ((ty * size.0 + tx) * 4) as usize;
                    bgra[to..to + 4].copy_from_slice(&layer.bgra[from..from + 4]);
                }
            }
            layers.push(Layer {
                bgra,
                name: layer.name.clone(),
            });
        }
        Self {
            w: size.0,
            h: size.1,
            layers,
            name: self.name.clone(),
            version: self.version,
        }
    }

    /// Writes the frame as it shows to `path` as a PNG.
    pub fn save(&self, path: &Path) -> Result<()> {
        export::write_png(path, &self.picture())
    }

    /// The frame of an image file: one layer, its pixels as they are, named after the file.
    pub fn load(path: &Path) -> Result<Self> {
        let image = SheetImage::load(path)?;
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .context("the file's name is not valid UTF-8")?
            .to_string();
        Self::from_image(&image, name)
    }
}

impl Layer {
    /// The pixel at (`x`, `y`) of a layer of `size`; `None` outside it.
    fn pixel(&self, size: (i32, i32), x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= size.0 || y >= size.1 {
            return None;
        }
        let at = ((y * size.0 + x) * 4) as usize;
        Some([
            self.bgra[at],
            self.bgra[at + 1],
            self.bgra[at + 2],
            self.bgra[at + 3],
        ])
    }
}

/// The pixel that shows where `top` lies over `under`, each counting for as much of it as is opaque.
pub(crate) fn over(under: [u8; 4], top: [u8; 4]) -> [u8; 4] {
    let (under_alpha, top_alpha) = (u32::from(under[3]), u32::from(top[3]));
    let shown = top_alpha + under_alpha * (255 - top_alpha) / 255;
    if shown == 0 {
        // Nothing shows. The colour kept is the top one's, so that a layer on its own comes back as it is.
        return [top[0], top[1], top[2], 0];
    }
    // How much the pixel under counts for, out of 255.
    let under_share = under_alpha * (255 - top_alpha) / 255;
    let mut pixel = [0u8; 4];
    for channel in 0..3 {
        let sum = u32::from(top[channel]) * top_alpha + u32::from(under[channel]) * under_share;
        pixel[channel] = ((sum + shown / 2) / shown) as u8;
    }
    pixel[3] = shown as u8;
    pixel
}

/// The first column of a `w`-pixel-wide row that lies in `region`, and the first past the last.
fn column_range(region: Rect, w: i32) -> (i32, i32) {
    (region.x.max(0), region.right().min(w))
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::{Frame, Layer};
    use crate::{
        SheetImage,
        export,
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    /// A colour from its channels as they are stored.
    const fn bgra(blue: u8, green: u8, red: u8, alpha: u8) -> [u8; 4] {
        [blue, green, red, alpha]
    }

    /// A path for a scratch file; each call gives a new name.
    fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sprite-core-frame-{}-{n}-{name}", std::process::id()))
    }

    /// A `w x h` frame of one layer whose pixel (x, y) is [x, y, x + y, 255].
    fn pattern(w: i32, h: i32) -> Frame {
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(&[x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        Frame::from_bgra(w, h, bgra, "pattern").expect("sizes match")
    }

    #[test]
    fn a_layer_alone_shows_exactly_as_it_stands() {
        // A transparent pixel keeps the colour it stores, and one half transparent is not blended with anything.
        let bgra = [
            1, 2, 3, 255, //
            200, 100, 50, 0, //
            10, 20, 30, 128, //
        ];
        let frame = Frame::from_bgra(3, 1, bgra.to_vec(), "alone").expect("a frame");
        let shown = frame.composite(Rect::new(0, 0, 3, 1));
        assert_eq!(shown, bgra);
        assert_eq!(frame.picture().bgra, bgra, "the picture is the layer");
    }

    #[test]
    fn layers_show_through_by_how_opaque_they_are() {
        let red = bgra(0, 0, 255, 255);
        let frame = Frame {
            w: 3,
            h: 1,
            layers: vec![
                Layer::of(red.repeat(3)),
                Layer::of(
                    [
                        255, 0, 0, 128, //
                        10, 20, 30, 0, //
                        0, 255, 0, 255,
                    ]
                    .to_vec(),
                ),
            ],
            name: "two".into(),
            version: 0,
        };
        // Blue half over red: as much of each, and wholly opaque.
        let shown = frame.composite(frame.rect());
        assert_eq!(shown[0..4], [128, 0, 127, 255]);
        // A transparent top pixel leaves the one under it: the red as it is, whatever colour it stores.
        assert_eq!(shown[4..8], red);
        // An opaque top pixel hides what is under it.
        assert_eq!(shown[8..12], [0, 255, 0, 255]);
        assert_eq!(frame.content(), Rect::new(0, 0, 3, 1));
    }

    #[test]
    fn a_region_past_the_frame_is_transparent_there() {
        let frame = pattern(3, 2);
        let shown = frame.composite(Rect::new(2, 1, 3, 3));
        assert_eq!(shown.len(), 3 * 3 * 4);
        // Only its top-left pixel is on the frame: the one at (2, 1).
        assert_eq!(shown[0..4], [2, 1, 3, 255]);
        assert!(shown[4..].chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        // Altogether off the frame: nothing.
        assert!(frame.composite(Rect::new(3, 2, 2, 2)).chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        assert!(frame.composite(Rect::new(-5, -5, 2, 2)).chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        assert!(frame.composite(Rect::default()).is_empty());
    }

    /// A sheet of 30 x 20 with one frame of key colour at (3, 3), a blob of ink in it: small enough that the
    /// key colour is a twentieth of it even with the ink over part of it.
    fn one_frame() -> SheetImage {
        let mut image = testkit::sheet(30, 20, PAPER);
        testkit::fill(&mut image, Rect::new(3, 3, 10, 8), KEY);
        testkit::fill(&mut image, Rect::new(5, 5, 4, 4), INK);
        image
    }

    /// The frame of the one slice of `one_frame()`, as export shows it.
    fn sliced() -> (Frame, export::Picture) {
        let image = one_frame();
        let background = crate::Background::detect(&image).expect("a background");
        assert!(background.key.is_some(), "the sheet is read with a key colour");
        let at = Rect::new(3, 3, 10, 8);
        let picture = export::picture(&image, &background, at, Some(at.translated(-3, -3)));
        let frame = Frame::from_picture(picture.clone(), "hero_0001").expect("a frame");
        (frame, picture)
    }

    #[test]
    fn a_picture_and_an_image_become_frames_whole() {
        let (frame, picture) = sliced();
        assert_eq!((frame.w, frame.h), (10, 8));
        assert_eq!(frame.name, "hero_0001");
        // The frame's picture is the picture it was made of, and what shows is the blob of ink.
        let shown = frame.picture();
        assert_eq!((shown.w, shown.h), (picture.w, picture.h));
        assert_eq!(shown.bgra, picture.bgra);
        assert_eq!(shown.content, picture.content);
        assert_eq!(shown.content, Rect::new(2, 2, 4, 4));

        let whole = Frame::from_image(&one_frame(), "sheet").expect("a frame");
        assert_eq!((whole.w, whole.h), (30, 20));
        assert_eq!(whole.picture().bgra, one_frame().bgra, "no colour is made transparent");
        assert_eq!(whole.content(), whole.rect(), "the paper shows");
    }

    #[test]
    fn a_frame_needs_a_pixel_on_each_side_and_pixels_enough() {
        assert!(Frame::new(0, 5, "none").is_err());
        assert!(Frame::new(4, 0, "none").is_err());
        assert!(Frame::from_bgra(2, 2, vec![0; 15], "short").is_err());
        assert_eq!(Frame::new(1, 1, "least").expect("a frame").rect(), Rect::new(0, 0, 1, 1));
    }

    #[test]
    fn turning_swaps_the_sides_and_four_turns_come_back() {
        let frame = pattern(3, 2);
        let pixel = |frame: &Frame, x: i32, y: i32| -> [u8; 4] {
            frame.composite(Rect::new(x, y, 1, 1))[..4].try_into().expect("a pixel")
        };

        // A quarter turn clockwise: the top-left pixel goes to the top-right, the bottom-left to the top-left.
        let right = frame.rotated(1);
        assert_eq!((right.w, right.h), (2, 3));
        assert_eq!(pixel(&right, 1, 0), [0, 0, 0, 255]);
        assert_eq!(pixel(&right, 0, 0), [0, 1, 1, 255]);
        assert_eq!(pixel(&right, 1, 2), [2, 0, 2, 255]);

        let left = frame.rotated(-1);
        assert_eq!((left.w, left.h), (2, 3));
        assert_eq!(pixel(&left, 0, 0), [2, 0, 2, 255]);
        assert_eq!(pixel(&left, 1, 2), [0, 1, 1, 255]);

        let half = frame.rotated(2);
        assert_eq!((half.w, half.h), (3, 2));
        assert_eq!(pixel(&half, 2, 1), [0, 0, 0, 255]);

        assert_eq!(frame.rotated(0), frame);
        assert_eq!(frame.rotated(4), frame);
        assert_eq!(frame.rotated(-4), frame);
        assert_eq!(frame.rotated(1).rotated(3), frame, "there and back");
        assert_eq!(frame.rotated(2).rotated(2), frame);
        assert_eq!(frame.rotated(1).rotated(1), frame.rotated(2));
        assert_eq!(frame.rotated(9), frame.rotated(1));
        assert_eq!(frame.rotated(1).name, "pattern");
    }

    #[test]
    fn every_layer_turns_with_its_frame() {
        // A 2 x 2 frame whose pixels, read row by row, are 1, 2, 3, 4 in the lower layer and 5, 6, 7, 8 in the upper.
        let square = |first: u8| -> Vec<u8> {
            (0..4)
                .flat_map(|at| [first + at as u8, 0, 0, 255])
                .collect()
        };
        let frame = Frame {
            w: 2,
            h: 2,
            layers: vec![Layer::of(square(1)), Layer::of(square(5))],
            name: "two".into(),
            version: 0,
        };
        let numbers = |layer: &Layer| -> Vec<u8> {
            layer.bgra.chunks_exact(4).map(|pixel| pixel[0]).collect()
        };

        // Turned clockwise, the lower-left pixel comes to the top-left and the top-left to the top-right.
        let turned = frame.rotated(1);
        assert_eq!(numbers(&turned.layers[0]), [3, 1, 4, 2]);
        assert_eq!(numbers(&turned.layers[1]), [7, 5, 8, 6]);
    }

    #[test]
    fn a_saved_frame_reads_back_as_it_shows() {
        let (frame, _) = sliced();
        // A pixel no layer says anything about: transparent with a colour stored, which must come back.
        let mut with_a_hole = frame.clone();
        with_a_hole.layers[0].bgra[0..4].copy_from_slice(&[90, 80, 70, 0]);
        let dir = scratch("folder");
        std::fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("hero.png");
        with_a_hole.save(&path).expect("written");

        let back = Frame::load(&path).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(back.name, "hero", "named after its file");
        assert_eq!(back.picture().bgra, with_a_hole.picture().bgra);
        assert_eq!(back.picture().content, with_a_hole.picture().content);
    }

    #[test]
    fn a_frame_that_cannot_be_written_or_read_says_so() {
        let frame = Frame::new(2, 2, "small").expect("a frame");
        let nowhere = PathBuf::from("/no/such/folder/frame.png");
        assert!(frame.save(&nowhere).is_err());
        assert!(Frame::load(&scratch("absent.png")).is_err());
    }
}
