//! The list of the document's frames, each with a small picture of what it shows, and the one on show marked.

use std::sync::Arc;

use ely_core::{lists::ListItem, theme::ActiveTheme, typography::Caption};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Corners, Entity, IntoElement, ListAlignment,
    ListState, ParentElement, Pixels, Render, RenderImage, SharedString, Styled, WeakEntity,
    Window, canvas, checkerboard, div, list, px,
};
use image::ImageBuffer;
use sprite_core::{Document, export};

use crate::{app::Editor, i18n};

/// How long a thumbnail is, in points.
const THUMB: f32 = 36.0;

/// Thumbnails kept at most.
const KEPT: usize = 240;

/// One thumbnail kept from frame to frame.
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

/// The frames of a document in a list. A click on one shows it in place of the sheet.
pub struct FrameList {
    doc: Entity<Document>,
    /// The editor, which shows the frame; held weakly, so that the list never keeps it alive.
    editor: WeakEntity<Editor>,
    state: ListState,
    /// How many frames the list was last told of.
    count: usize,
    /// The frame on show, as last told, to mark it.
    shown: Option<usize>,
    thumbs: Vec<Thumb>,
    frames: u64,
}

impl FrameList {
    pub fn new(doc: Entity<Document>, editor: WeakEntity<Editor>, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |_, _, cx| cx.notify()).detach();
        Self {
            doc,
            editor,
            state: ListState::new(0, ListAlignment::Top, px(240.0)),
            count: 0,
            shown: None,
            thumbs: Vec::new(),
            frames: 0,
        }
    }

    /// Where the list is scrolled to.
    pub fn state(&self) -> &ListState {
        &self.state
    }

    /// Which frame is on show, if any. It is marked, and brought into view when another one comes on show.
    pub fn show(&mut self, frame: Option<usize>, cx: &mut Context<Self>) {
        if self.shown == frame {
            return;
        }
        self.shown = frame;
        if let Some(frame) = frame {
            self.state.scroll_to_reveal_item(frame);
        }
        cx.notify();
    }

    /// The thumbnail of the frame at `index`, `size` device pixels square, cut again when it is out of date.
    fn thumbnail(
        &mut self,
        index: usize,
        size: (i32, i32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<RenderImage> {
        self.frames += 1;
        let frames = self.frames;
        let (source, version) = {
            let doc = self.doc.read(cx);
            // Out of date: the frame changed what it shows, or is gone.
            let mut thumbs = std::mem::take(&mut self.thumbs);
            thumbs.retain(|thumb| {
                let stale = doc
                    .frames
                    .get(thumb.frame)
                    .is_none_or(|frame| frame.version != thumb.version);
                if stale {
                    release(&thumb.image, window);
                }
                !stale
            });
            self.thumbs = thumbs;
            (
                doc.frame_picture(index),
                doc.frames.get(index).map_or(0, |frame| frame.version),
            )
        };
        if let Some(thumb) = self
            .thumbs
            .iter_mut()
            .find(|thumb| thumb.frame == index && thumb.size == size)
        {
            thumb.used = frames;
            return thumb.image.clone();
        }
        let Some(picture) = source else {
            return Arc::new(RenderImage::new(vec![image::Frame::new(
                ImageBuffer::from_raw(1, 1, vec![0u8; 4]).expect("one pixel"),
            )]));
        };
        let small = export::thumbnail(&picture, size);
        let buffer =
            ImageBuffer::from_raw(small.w.max(0) as u32, small.h.max(0) as u32, small.bgra)
                .expect("the buffer holds the thumbnail");
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        self.thumbs.push(Thumb {
            frame: index,
            version,
            size,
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
        let (size, name) = {
            let doc = self.doc.read(cx);
            let Some(frame) = doc.frames.get(index) else {
                return div().into_any_element();
            };
            ((frame.w, frame.h), frame.name.clone())
        };
        let this = cx.entity();
        // The picture is cut in the layout, where the window's scale is known, and painted a device pixel at a
        // device pixel: gpui would blur it if it had to size it.
        let picture = canvas(
            move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| -> (Arc<RenderImage>, Bounds<Pixels>) {
                let side = (THUMB * window.scale_factor()).round() as i32;
                let image =
                    this.update(cx, |list, cx| list.thumbnail(index, (side, side), window, cx));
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
        let detail: SharedString = i18n::text_with(
            cx,
            "slice.size",
            &[("w", &size.0.to_string()), ("h", &size.1.to_string())],
        );
        let editor = self.editor.clone();
        ListItem::new(("frame-row", index), name)
            .selected(self.shown == Some(index))
            .leading(thumb)
            .detail(detail)
            .on_click(move |_: &ClickEvent, _, cx| {
                let _ = editor.update(cx, |editor, cx| editor.show_frame(index, cx));
            })
            .into_any_element()
    }
}

impl Render for FrameList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.doc.read(cx).frames.len();
        if count != self.count {
            if self.count == 0 {
                // As with the slices: a list that was empty starts at its first row.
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
            return list.child(div().p_3().child(Caption::new(i18n::text(cx, "frames.empty"))));
        }
        list
    }
}

/// Frees an image nobody shows any more, or it stays in gpui's atlas.
fn release(image: &Arc<RenderImage>, window: &mut Window) {
    if let Err(error) = window.drop_image(image.clone()) {
        log::error!("frames: a thumbnail stayed in the atlas: {error}");
    }
}
