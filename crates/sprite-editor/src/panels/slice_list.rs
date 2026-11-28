//! The list of the sheet's slices, each with a small picture of what it holds.

use std::sync::Arc;

use ely_core::{lists::ListItem, theme::ActiveTheme, typography::Caption};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Corners, Entity, IntoElement, ListAlignment,
    ListState, ParentElement, Pixels, Render, RenderImage, SharedString, Styled, Window, canvas,
    checkerboard, div, list, px,
};
use image::ImageBuffer;
use sprite_core::{Background, Document, Rect, export};

use crate::i18n;

/// How long a thumbnail is, in points.
const THUMB: f32 = 36.0;

/// Thumbnails kept at most.
const KEPT: usize = 240;

/// One thumbnail kept from frame to frame.
struct Thumb {
    slice: usize,
    rect: Rect,
    /// Its size in device pixels.
    size: (i32, i32),
    /// How the sheet was read when it was made, since that says what it leaves transparent.
    read: Background,
    image: Arc<RenderImage>,
    /// The frame that last asked for it.
    used: u64,
}

/// The slices of a document in a list.
pub struct SliceList {
    doc: Entity<Document>,
    state: ListState,
    /// How many slices the list was last told of.
    count: usize,
    /// The selection as last seen, to follow it when it is made somewhere else.
    selection: Vec<usize>,
    thumbs: Vec<Thumb>,
    frames: u64,
}

impl SliceList {
    pub fn new(doc: Entity<Document>, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |this, _, cx| this.slices_changed(cx))
            .detach();
        Self {
            doc,
            state: ListState::new(0, ListAlignment::Top, px(240.0)),
            count: 0,
            selection: Vec::new(),
            thumbs: Vec::new(),
            frames: 0,
        }
    }

    /// Where the list is scrolled to.
    pub fn state(&self) -> &ListState {
        &self.state
    }

    /// The slices or the selection changed.
    fn slices_changed(&mut self, cx: &mut Context<Self>) {
        let selection = self.doc.read(cx).selection.clone();
        if selection != self.selection {
            self.selection = selection;
            // A slice selected on the canvas is brought into view.
            if let Some(&first) = self.selection.first() {
                self.state.scroll_to_reveal_item(first);
            }
        }
        cx.notify();
    }

    /// The thumbnail of the slice at `index`, `size` device pixels square, cut again when it is out of date.
    fn thumbnail(
        &mut self,
        index: usize,
        rect: Rect,
        size: (i32, i32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<RenderImage> {
        self.frames += 1;
        let frames = self.frames;
        let (source, read, key) = {
            let doc = self.doc.read(cx);
            // Out of date: the slice moved, is gone, or the sheet is read another way.
            let mut thumbs = std::mem::take(&mut self.thumbs);
            thumbs.retain(|thumb| {
                let stale = thumb.read != doc.background
                    || doc
                        .slices
                        .get(thumb.slice)
                        .is_none_or(|slice| slice.rect != thumb.rect);
                if stale {
                    release(&thumb.image, window);
                }
                !stale
            });
            self.thumbs = thumbs;
            (doc.source.clone(), doc.background, doc.key_box(index))
        };
        if let Some(thumb) = self
            .thumbs
            .iter_mut()
            .find(|thumb| thumb.slice == index && thumb.size == size)
        {
            thumb.used = frames;
            return thumb.image.clone();
        }
        let picture = export::picture(&source, &read, rect, key);
        let small = export::thumbnail(&picture, size);
        let buffer =
            ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
                .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.thumbs.push(Thumb {
            slice: index,
            rect,
            size,
            read,
            image: image.clone(),
            used: frames,
        });
        while self.thumbs.len() > KEPT {
            let oldest = self
                .thumbs
                .iter()
                .enumerate()
                .min_by_key(|(_, thumb)| thumb.used)
                .map(|(at, _)| at)
                .expect("the list is not empty");
            release(&self.thumbs.remove(oldest).image, window);
        }
        image
    }

    /// One row of the list.
    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (rect, name, selected) = {
            let doc = self.doc.read(cx);
            let Some(slice) = doc.slices.get(index) else {
                return div().into_any_element();
            };
            (slice.rect, slice.name.clone(), doc.is_selected(index))
        };
        let this = cx.entity();
        // The picture is cut in the layout, where the window's scale is known, and painted a device pixel at a
        // device pixel: gpui would blur it if it had to size it.
        let picture = canvas(
            move |bounds: Bounds<Pixels>,
                  window: &mut Window,
                  cx: &mut App|
                  -> (Arc<RenderImage>, Bounds<Pixels>) {
                let side = (THUMB * window.scale_factor()).round() as i32;
                let image = this.update(cx, |list, cx| {
                    list.thumbnail(index, rect, (side, side), window, cx)
                });
                (image, window.pixel_snap_bounds(bounds))
            },
            |_, (image, bounds), window, _| {
                let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
            },
        )
        .absolute()
        .inset_0();
        let thumb = div()
            .flex_none()
            .size(px(THUMB))
            .rounded_sm()
            .border_1()
            .border_color(theme.colors.border)
            .overflow_hidden()
            .bg(checkerboard(theme.colors.sunken, 4.0))
            .child(picture);
        let detail: SharedString = match name {
            Some(name) => name.into(),
            None => i18n::text_with(
                cx,
                "slice.size",
                &[("w", &rect.w.to_string()), ("h", &rect.h.to_string())],
            ),
        };
        let doc = self.doc.clone();
        ListItem::new(("slice-row", index), format!("{:04}", index + 1))
            .selected(selected)
            .leading(thumb)
            .detail(detail)
            .on_click(move |event: &ClickEvent, _, cx| {
                // Control toggles a slice and Shift adds it, as on the canvas.
                let extend = event.modifiers().control || event.modifiers().shift;
                doc.update(cx, |doc, cx| {
                    if extend {
                        doc.toggle_selected(index);
                    } else {
                        doc.select([index]);
                    }
                    cx.notify();
                });
            })
            .into_any_element()
    }
}

impl Render for SliceList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.doc.read(cx).slices.len();
        if count != self.count {
            if self.count == 0 {
                // A sheet just came: the list starts at its first slice. Splicing into an empty list would keep
                // it at its end, where an empty list trivially is.
                self.state.reset(count);
            } else {
                self.state.splice(0..self.count, count);
            }
            self.count = count;
        }
        let this = cx.entity();
        let rows = list(self.state.clone(), move |index, _, cx| {
            this.update(cx, |list, cx| list.row(index, cx))
        })
        .size_full();
        let list = div().size_full().child(rows);
        if count == 0 {
            return list.child(
                div()
                    .p_3()
                    .child(Caption::new(i18n::text(cx, "slice.empty"))),
            );
        }
        list
    }
}

/// Frees an image nobody shows any more, or it stays in gpui's atlas.
fn release(image: &Arc<RenderImage>, window: &mut Window) {
    if let Err(error) = window.drop_image(image.clone()) {
        log::error!("slices: a thumbnail stayed in the atlas: {error}");
    }
}
