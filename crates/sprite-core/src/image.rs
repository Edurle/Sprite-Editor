//! A loaded sheet: BGRA bytes, rows from top to bottom.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use opencv::{
    core::{Mat, Vector, Vec4b},
    imgcodecs,
    imgproc,
    prelude::{MatTraitConst, MatTraitConstManual, VectorToVec},
};

use crate::rect::Rect;

/// One image: BGRA, 4 bytes per pixel, rows from top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetImage {
    pub w: i32,
    pub h: i32,
    pub bgra: Vec<u8>,
}

impl SheetImage {
    /// A fully transparent image of `w x h`.
    pub fn new(w: i32, h: i32) -> Self {
        Self {
            w,
            h,
            bgra: vec![0; (w * h * 4) as usize],
        }
    }

    /// An image over `bgra`, which must hold exactly `w x h` pixels.
    pub fn from_bgra(w: i32, h: i32, bgra: Vec<u8>) -> Result<Self> {
        let needed = (w * h * 4) as usize;
        if w < 0 || h < 0 || bgra.len() != needed {
            bail!("a {w} x {h} image needs {needed} bytes, not {}", bgra.len());
        }
        Ok(Self { w, h, bgra })
    }

    /// Reads an image with OpenCV. Anything with fewer than four channels gets an opaque alpha.
    pub fn load(path: &Path) -> Result<Self> {
        let name = path.to_str().context("the path is not valid UTF-8")?;
        let mat = imgcodecs::imread(name, imgcodecs::IMREAD_UNCHANGED)?;
        if mat.empty() {
            bail!("OpenCV could not decode the file");
        }
        let image = Self::of_mat(&mat)?;
        log::info!(
            "image: read {} x {} from {}",
            image.w,
            image.h,
            path.display()
        );
        Ok(image)
    }

    /// The image as the bytes of a PNG: every byte of every pixel, the colours under the transparent ones among
    /// them.
    pub fn png(&self) -> Result<Vec<u8>> {
        Self::png_of(self.w, self.h, &self.bgra)
    }

    /// `bgra`, the pixels of a `w x h` image, as the bytes of a PNG; see [`Self::png`].
    pub fn png_of(w: i32, h: i32, bgra: &[u8]) -> Result<Vec<u8>> {
        let view = Mat::new_rows_cols_with_bytes::<Vec4b>(h, w, bgra)
            .context("the pixels do not match the image's size")?;
        let mut buf = Vector::new();
        let written = imgcodecs::imencode(".png", &view, &mut buf, &Vector::new())
            .context("could not encode the image as a PNG")?;
        if !written {
            bail!("could not encode the image as a PNG");
        }
        Ok(buf.to_vec())
    }

    /// The image a PNG's `bytes` hold, read as [`Self::load`] reads one: anything with fewer than four channels
    /// gets an opaque alpha.
    pub fn from_png(bytes: &[u8]) -> Result<Self> {
        let mat = imgcodecs::imdecode(&Mat::from_slice(bytes)?, imgcodecs::IMREAD_UNCHANGED)?;
        if mat.empty() {
            bail!("OpenCV could not decode the PNG");
        }
        Self::of_mat(&mat)
    }

    /// The image of a Mat OpenCV read: blue, green, red and alpha, an opaque alpha where there was none.
    fn of_mat(mat: &Mat) -> Result<Self> {
        let mut bgra = Mat::default();
        match mat.channels() {
            4 => bgra = mat.clone(),
            3 => imgproc::cvt_color(mat, &mut bgra, imgproc::COLOR_BGR2BGRA, 0)?,
            1 => imgproc::cvt_color(mat, &mut bgra, imgproc::COLOR_GRAY2BGRA, 0)?,
            other => bail!("{other} channels are not supported"),
        }
        let size = bgra.size()?;
        let (w, h) = (size.width, size.height);
        Self::from_bgra(w, h, bgra.data_bytes()?.to_vec())
    }

    /// The whole image as a rectangle.
    pub const fn rect(&self) -> Rect {
        Rect::new(0, 0, self.w, self.h)
    }

    /// The BGRA pixel at (`x`, `y`), or `None` outside the image.
    pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if !self.rect().contains(x, y) {
            return None;
        }
        let i = ((y * self.w + x) * 4) as usize;
        Some([self.bgra[i], self.bgra[i + 1], self.bgra[i + 2], self.bgra[i + 3]])
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::atomic::AtomicU32};

    use opencv::{core::Vector, imgcodecs, prelude::MatTraitConst};

    use super::SheetImage;

    /// A path for a scratch file; each call gives a new name.
    fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sprite-core-{}-{n}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn a_three_channel_png_gets_an_opaque_alpha() {
        let path = scratch("grey.png");
        let flat = opencv::core::Mat::from_slice_2d(&[&[10u8, 200, 30, 1, 2, 3]]).expect("one row");
        let bgr = flat.reshape(3, 1).expect("two BGR pixels in one row");
        imgcodecs::imwrite(path.to_str().expect("utf-8"), &bgr, &Vector::new()).expect("write");
        let image = SheetImage::load(&path).expect("read");
        let _ = std::fs::remove_file(&path);

        assert_eq!((image.w, image.h), (2, 1));
        // The bytes come back as they were written: blue, green, red.
        assert_eq!(image.pixel(0, 0), Some([10, 200, 30, 255]));
        assert_eq!(image.pixel(1, 0), Some([1, 2, 3, 255]));
        assert_eq!(image.pixel(2, 0), None);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(SheetImage::load(&scratch("absent.png")).is_err());
    }
}
