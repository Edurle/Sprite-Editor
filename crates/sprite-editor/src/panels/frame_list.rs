//! The list of the document's frames, each with a small picture of what it shows, and the one on show marked.

use std::sync::Arc;

use ely_core::{lists::ListItem, typography::Caption};
use gpui::{
    AnyElement, ClickEvent, Context, Entity, IntoElement, ListAlignment, ListState, ParentElement,
    Render, RenderImage, SharedString, Styled, WeakEntity, Window, div, list, px,
};
use sprite_core::Document;

use super::thumbs::{self, Thumbs};
use crate::{app::Editor, i18n};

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
    thumbs: Thumbs,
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
            thumbs: Thumbs::default(),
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

    /// The thumbnail of the frame at `index`, `size` device pixels square.
    fn thumbnail(
        &mut self,
        index: usize,
        size: (i32, i32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<RenderImage> {
        self.thumbs.get(self.doc.read(cx), index, size, window)
    }

    /// One row of the list.
    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let (size, name) = {
            let doc = self.doc.read(cx);
            let Some(frame) = doc.frames.get(index) else {
                return div().into_any_element();
            };
            ((frame.w, frame.h), frame.name.clone())
        };
        let this = cx.entity();
        // The picture is cut in the layout, where the window's scale is known.
        let thumb = thumbs::view(
            index,
            move |index, size, window, cx| {
                this.update(cx, |list, cx| list.thumbnail(index, size, window, cx))
            },
            cx,
        );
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
            return list.child(
                div()
                    .p_3()
                    .child(Caption::new(i18n::text(cx, "frames.empty"))),
            );
        }
        list
    }
}
