//! Small pictures of a frame's layers for the parts view, cut once and kept while the frame shows the same.

use std::sync::Arc;

use gpui::{RenderImage, Window};
use image::ImageBuffer;
use sprite_core::{Document, export};

use crate::panels::thumbs;

/// The place among the kept of a picture that is not the document's: it has no frame to be out of
/// date against.
const PICTURE: usize = usize::MAX - 1;

/// One thumbnail kept from call to call.
struct Thumb {
    frame: usize,
    layer: usize,
    /// The frame's number when it was made: another one now, and it is out of date.
    version: u64,
    /// Its size in device pixels.
    size: (i32, i32),
    image: Arc<RenderImage>,
}

/// The thumbnails of a frame's layers, kept from one call to the next while the frame is the same;
/// those of several frames are kept apart, as the pictures of the view are.
#[derive(Default)]
pub struct Thumbs {
    kept: Vec<Thumb>,
}

impl Thumbs {
    /// The thumbnail of the layer at `layer` of the frame at `frame` of `doc`, `size` device pixels square; cut
    /// again when the frame changed since, and nothing when there is no such layer. What the layer does not show
    /// is the checkerboard.
    pub fn get(
        &mut self,
        doc: &Document,
        frame: usize,
        layer: usize,
        size: (i32, i32),
        window: &mut Window,
    ) -> Arc<RenderImage> {
        let Some(shown) = doc.frames.get(frame) else {
            return blank();
        };
        let version = shown.version;
        self.kept.retain(|thumb| {
            let stale = thumb.layer != PICTURE
                && doc.frames.get(thumb.frame).is_none_or(|frame| frame.version != thumb.version);
            if stale {
                thumbs::release(&thumb.image, window);
            }
            !stale
        });
        if let Some(thumb) = self
            .kept
            .iter()
            .find(|thumb| thumb.frame == frame && thumb.layer == layer && thumb.size == size)
        {
            return thumb.image.clone();
        }
        let Some(pixels) = shown.layers.get(layer).map(|layer| layer.bgra.as_slice()) else {
            return blank();
        };
        let picture = export::Picture {
            w: shown.w,
            h: shown.h,
            bgra: pixels.to_vec(),
            content: sprite_core::Rect::new(0, 0, shown.w, shown.h),
        };
        let small = export::thumbnail(&picture, size);
        let buffer = ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
            .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.kept.push(Thumb {
            frame,
            layer,
            version,
            size,
            image: image.clone(),
        });
        image
    }

    /// The thumbnail of `picture`, a picture that is not the document's, `size` device pixels square; cut again
    /// only when it is another picture.
    pub fn picture(&mut self, picture: &Arc<sprite_core::SheetImage>, size: (i32, i32), _window: &mut Window) -> Arc<RenderImage> {
        let of = Arc::as_ptr(picture) as usize;
        if let Some(thumb) = self.kept.iter().find(|thumb| thumb.layer == PICTURE && thumb.version == of as u64 && thumb.size == size) {
            return thumb.image.clone();
        }
        let whole = export::Picture {
            w: picture.w,
            h: picture.h,
            bgra: picture.bgra.clone(),
            content: sprite_core::Rect::new(0, 0, picture.w, picture.h),
        };
        let small = export::thumbnail(&whole, size);
        let buffer = ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
            .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.kept.push(Thumb { frame: 0, layer: PICTURE, version: of as u64, size, image: image.clone() });
        image
    }
}

/// A picture of one pixel that shows nothing, for a layer that is not there to have one.
pub fn blank() -> Arc<RenderImage> {
    let pixel = ImageBuffer::from_raw(1, 1, vec![0u8; 4]).expect("one pixel");
    Arc::new(RenderImage::new(vec![image::Frame::new(pixel)]))
}
