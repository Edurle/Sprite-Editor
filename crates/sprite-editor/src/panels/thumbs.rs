//! Small pictures of the document's frames for the lists that show them, cut once and kept while they are up to
//! date.

use std::sync::Arc;

use ely_core::theme::ActiveTheme;
use gpui::{
    AnyElement, App, Bounds, Corners, IntoElement, ParentElement, Pixels, RenderImage, Styled,
    Window, canvas, checkerboard, div, px,
};
use image::ImageBuffer;
use sprite_core::{Document, export};

/// How long a thumbnail is, in points.
pub const THUMB: f32 = 36.0;

/// Thumbnails kept at most.
const KEPT: usize = 240;

/// One thumbnail kept from call to call.
struct Thumb {
    frame: usize,
    /// The frame's number when it was made: another one now, and it is out of date.
    version: u64,
    /// Its size in device pixels.
    size: (i32, i32),
    image: Arc<RenderImage>,
    /// The frame of the window that last asked for it.
    used: u64,
}

/// The thumbnails of a document's frames, kept from one call to the next.
#[derive(Default)]
pub struct Thumbs {
    kept: Vec<Thumb>,
    frames: u64,
}

impl Thumbs {
    /// The thumbnail of the frame at `index` of `doc`, `size` device pixels square, cut again when it is out of
    /// date: when the frame shows something else, or is gone.
    pub fn get(
        &mut self,
        doc: &Document,
        index: usize,
        size: (i32, i32),
        window: &mut Window,
    ) -> Arc<RenderImage> {
        self.frames += 1;
        let frames = self.frames;
        self.kept.retain(|thumb| {
            let stale = doc
                .frames
                .get(thumb.frame)
                .is_none_or(|frame| frame.version != thumb.version);
            if stale {
                release(&thumb.image, window);
            }
            !stale
        });
        if let Some(thumb) = self
            .kept
            .iter_mut()
            .find(|thumb| thumb.frame == index && thumb.size == size)
        {
            thumb.used = frames;
            return thumb.image.clone();
        }
        let Some(picture) = doc.frame_picture(index) else {
            return blank();
        };
        let small = export::thumbnail(&picture, size);
        let buffer =
            ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
                .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        let version = doc.frames[index].version;
        self.kept.push(Thumb {
            frame: index,
            version,
            size,
            image: image.clone(),
            used: frames,
        });
        while self.kept.len() > KEPT {
            let oldest = self
                .kept
                .iter()
                .enumerate()
                .min_by_key(|(_, thumb)| thumb.used)
                .map(|(at, _)| at)
                .expect("the list is not empty");
            release(&self.kept.remove(oldest).image, window);
        }
        image
    }
}

/// A thumbnail of the frame at `index`, as the lists show one. `cut` makes it in the layout, where the window's
/// scale is known, and it is painted a device pixel at a device pixel: gpui would blur it if it had to size it.
/// What the frame does not show is the checkerboard.
pub fn view(
    index: usize,
    cut: impl Fn(usize, (i32, i32), &mut Window, &mut App) -> Arc<RenderImage> + 'static,
    cx: &mut App,
) -> AnyElement {
    let theme = cx.theme();
    let picture = canvas(
        move |bounds: Bounds<Pixels>,
              window: &mut Window,
              cx: &mut App|
              -> (Arc<RenderImage>, Bounds<Pixels>) {
            let side = (THUMB * window.scale_factor()).round() as i32;
            let image = cut(index, (side, side), window, cx);
            (image, window.pixel_snap_bounds(bounds))
        },
        |_, (image, bounds), window, _| {
            let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .inset_0();
    div()
        .flex_none()
        .size(px(THUMB))
        .rounded_sm()
        .border_1()
        .border_color(theme.colors.border)
        .overflow_hidden()
        .bg(checkerboard(theme.colors.sunken, 4.0))
        .child(picture)
        .into_any_element()
}

/// A picture of one pixel that shows nothing, for a frame that is not there to have one.
fn blank() -> Arc<RenderImage> {
    let pixel = ImageBuffer::from_raw(1, 1, vec![0u8; 4]).expect("one pixel");
    Arc::new(RenderImage::new(vec![image::Frame::new(pixel)]))
}

/// Frees an image nobody shows any more, or it stays in gpui's atlas.
pub(crate) fn release(image: &Arc<RenderImage>, window: &mut Window) {
    if let Err(error) = window.drop_image(image.clone()) {
        log::error!("thumbnails: one stayed in the atlas: {error}");
    }
}
