//! Pictures that are not the document's: shown small beside the canvas, or stretched over it in place of a preview.

use std::sync::Arc;

use ely_core::theme::ActiveTheme;
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Corners, InteractiveElement, IntoElement,
    ParentElement, Pixels, RenderImage, SharedString, StatefulInteractiveElement, Styled, Window,
    canvas, checkerboard, div, px,
};
use image::ImageBuffer;
use sprite_core::{Rect, SheetImage, export};

use super::Studio;

/// Small pictures kept at most.
const KEPT: usize = 120;

/// `small` stretched to `size`, each of its pixels a block of whole pixels: for a preview, which is a fraction of
/// the picture it is of.
pub fn stretched(small: &SheetImage, size: (i32, i32)) -> SheetImage {
    let mut out = SheetImage::new(size.0.max(1), size.1.max(1));
    if small.w <= 0 || small.h <= 0 {
        return out;
    }
    let (w, h) = (out.w, out.h);
    for y in 0..h {
        let row = (y * small.h / h).min(small.h - 1);
        for x in 0..w {
            let column = (x * small.w / w).min(small.w - 1);
            let from = ((row * small.w + column) * 4) as usize;
            let to = ((y * w + x) * 4) as usize;
            out.bgra[to..to + 4].copy_from_slice(&small.bgra[from..from + 4]);
        }
    }
    out
}

/// One small picture kept from call to call.
struct Thumb {
    /// The picture it is of, by address.
    of: usize,
    /// Its size in device pixels.
    size: (i32, i32),
    image: Arc<RenderImage>,
    /// The frame of the window that last asked for it.
    used: u64,
}

/// Small pictures of pictures that are not the document's, cut once and kept while they are the same picture and
/// asked at the same size.
#[derive(Default)]
pub struct Thumbs {
    kept: Vec<Thumb>,
    frames: u64,
}

impl Thumbs {
    fn get(
        &mut self,
        picture: &Arc<SheetImage>,
        size: (i32, i32),
        window: &mut Window,
    ) -> Arc<RenderImage> {
        self.frames += 1;
        let frames = self.frames;
        let of = Arc::as_ptr(picture) as usize;
        let same = |thumb: &Thumb| thumb.of == of && thumb.size == size;
        if let Some(thumb) = self.kept.iter_mut().find(|thumb| same(thumb)) {
            thumb.used = frames;
            return thumb.image.clone();
        }
        // It is only read: the picture it is cut from is the whole of it.
        let whole = export::Picture {
            w: picture.w,
            h: picture.h,
            bgra: picture.bgra.clone(),
            content: Rect::new(0, 0, picture.w, picture.h),
        };
        let small = export::thumbnail(&whole, size);
        let buffer =
            ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
                .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.kept.push(Thumb {
            of,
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

/// A picture shown small, `side` points square. It is cut in the layout, where the window's scale is known, and
/// painted a device pixel at a device pixel: gpui would blur it if it had to size it. What shows nothing is the
/// checkerboard. `on_click` may be told of a press on it.
pub fn view(
    picture: Arc<SheetImage>,
    side: f32,
    name: Option<SharedString>,
    on_click: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
    cx: &mut Context<Studio>,
) -> AnyElement {
    let theme = cx.theme();
    let this = cx.entity();
    let shown = picture.clone();
    let small = canvas(
        move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App|
              -> (Arc<RenderImage>, Bounds<Pixels>) {
            let side = (side * window.scale_factor()).round() as i32;
            let image =
                this.update(cx, |studio, _| studio.thumbs.get(&shown, (side, side), window));
            (image, window.pixel_snap_bounds(bounds))
        },
        |_, (image, bounds), window, _| {
            let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .inset_0();
    let box_ = div()
        .flex_none()
        .size(px(side))
        .rounded_sm()
        .border_1()
        .border_color(theme.colors.border)
        .overflow_hidden()
        .bg(checkerboard(theme.colors.sunken, 4.0))
        .child(small);
    // An element that is pressed has a name of its own; one that is not stays as it is.
    let picture: AnyElement = match on_click {
        Some(on_click) => box_.id("gen-thumb").on_click(on_click).into_any_element(),
        None => box_.into_any_element(),
    };
    match name {
        Some(name) => div()
            .id("gen-thumb-tip")
            .tooltip(ely_core::primitives::Tooltip::text(name))
            .child(picture)
            .into_any_element(),
        None => picture,
    }
}

/// Frees an image nobody shows any more, or it stays in gpui's atlas.
fn release(image: &Arc<RenderImage>, window: &mut Window) {
    if let Err(error) = window.drop_image(image.clone()) {
        log::error!("generating: a small picture stayed in the atlas: {error}");
    }
}

#[cfg(test)]
mod tests {
    use sprite_core::{SheetImage, colour::Colour};

    use super::stretched;

    #[test]
    fn a_small_picture_is_stretched_in_whole_blocks() {
        let [red, blue] = [Colour::rgb(255, 0, 0), Colour::rgb(0, 0, 255)];
        let mut small = SheetImage::new(2, 1);
        small.bgra[..4].copy_from_slice(&red.0);
        small.bgra[4..].copy_from_slice(&blue.0);

        let big = stretched(&small, (8, 4));
        assert_eq!((big.w, big.h), (8, 4));
        // Four columns of each pixel; every row alike.
        for y in 0..4 {
            assert_eq!(big.pixel(0, y), Some(red.0));
            assert_eq!(big.pixel(3, y), Some(red.0));
            assert_eq!(big.pixel(4, y), Some(blue.0));
            assert_eq!(big.pixel(7, y), Some(blue.0));
        }
        // A size that does not divide evenly, and a picture of nothing: neither is an error.
        let odd = stretched(&small, (3, 2));
        assert_eq!((odd.w, odd.h), (3, 2));
        let nothing = stretched(&SheetImage::new(0, 0), (4, 4));
        assert_eq!((nothing.w, nothing.h), (4, 4));
        assert!(nothing.bgra.iter().all(|byte| *byte == 0));
    }
}
