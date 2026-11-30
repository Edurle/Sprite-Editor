//! Sprite-sheet logic with no UI dependency: images, slicing and tiles.
//!
//! Everything here is a plain function of its inputs, so it runs on a background
//! thread and tests without a window. Pixels are BGRA, the byte order OpenCV
//! reads and gpui draws.

pub mod animation;
pub mod background;
pub mod batch;
pub mod colour;
pub mod crc;
pub mod document;
pub mod export;
pub mod frame;
pub mod image;
pub mod mask;
pub mod palette;
pub mod pack;
pub mod paint;
pub mod parts;
pub mod pixelate;
pub mod project;
pub mod reel;
pub mod rect;
pub mod slicer;
pub mod tiles;
pub mod viewport;

pub use animation::{Animation, Moment, Skin, Stage};
pub use background::Background;
pub use batch::Batch;
pub use colour::Colour;
pub use document::Document;
pub use export::{DEFAULT_TEMPLATE, ExportOptions, FrameSize};
pub use frame::Frame;
pub use image::SheetImage;
pub use mask::Mask;
pub use palette::{Palette, Source};
pub use pixelate::{Pixelate, Resample, pixelate};
pub use rect::Rect;
pub use reel::Reel;
pub use slicer::{Slice, SliceMode, SliceParams, SliceRun};
pub use viewport::Viewport;

#[cfg(test)]
mod samples;

#[cfg(test)]
pub(crate) mod testkit {
    //! Sheets built to a known shape, for the tests.

    use crate::{SheetImage, colour::Colour, rect::Rect};

    /// Paper the colour of Brodan's sheet.
    pub const PAPER: Colour = Colour::rgb(0x66, 0xFF, 0x66);
    /// A frame colour, the colour of both samples.
    pub const KEY: Colour = Colour::rgb(0xFF, 0x00, 0xFF);
    /// A colour no sheet is read by.
    pub const INK: Colour = Colour::rgb(0x20, 0x40, 0x80);

    /// A sheet `w x h` of `paper`.
    pub fn sheet(w: i32, h: i32, paper: Colour) -> SheetImage {
        let mut image = SheetImage::new(w, h);
        fill(&mut image, Rect::new(0, 0, w, h), paper);
        image
    }

    /// Paints the part of `rect` that lies on the image with `colour`.
    pub fn fill(image: &mut SheetImage, rect: Rect, colour: Colour) {
        let rect = rect.clip_to(image.rect());
        for y in rect.y..rect.bottom() {
            let row = (y * image.w) as usize;
            for x in rect.x..rect.right() {
                let i = (row + x as usize) * 4;
                image.bgra[i..i + 4].copy_from_slice(&colour.0);
            }
        }
    }

    /// A `w x h` field of pixels, all `colour` to begin with, for the tests to draw on.
    pub struct Bitmap {
        w: i32,
        h: i32,
        bgra: Vec<u8>,
    }

    impl Bitmap {
        pub fn new(w: i32, h: i32, colour: [u8; 4]) -> Self {
            Self {
                w,
                h,
                bgra: colour.iter().copied().cycle().take((w * h * 4) as usize).collect(),
            }
        }

        /// The pixel at (`x`, `y`); `None` outside.
        pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
            if !Rect::new(0, 0, self.w, self.h).contains(x, y) {
                return None;
            }
            let at = ((y * self.w + x) * 4) as usize;
            Some([self.bgra[at], self.bgra[at + 1], self.bgra[at + 2], self.bgra[at + 3]])
        }

        /// How many pixels are `colour`.
        pub fn count(&self, colour: [u8; 4]) -> usize {
            self.bgra.chunks_exact(4).filter(|pixel| *pixel == colour).count()
        }
    }

    impl crate::paint::Surface for Bitmap {
        fn size(&self) -> (i32, i32) {
            (self.w, self.h)
        }

        fn get(&self, x: i32, y: i32) -> Option<[u8; 4]> {
            self.pixel(x, y)
        }

        fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]) {
            if let Some(at) = self.pixel(x, y).map(|_| ((y * self.w + x) * 4) as usize) {
                self.bgra[at..at + 4].copy_from_slice(&bgra);
            }
        }
    }
}
