//! The timeline of the animation on show: a row for each of its moments, with what it shows and for how long,
//! and the one on show marked.

use std::sync::Arc;

use ely_core::lists::ListItem;
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, IntoElement, ListAlignment, ListState,
    ParentElement, Render, RenderImage, SharedString, Styled, WeakEntity, Window, div, list, px,
};
use sprite_core::Document;

use super::thumbs::{self, Thumbs};
use crate::app::Editor;

/// The moments of the animation on show in a list, in the order they show. A click on one shows it.
pub struct Timeline {
    doc: Entity<Document>,
    /// The editor, which shows the moment; held weakly, so that the list never keeps it alive.
    editor: WeakEntity<Editor>,
    state: ListState,
    /// The animation on show and which of its moments, as last told.
    shown: Option<(usize, Option<usize>)>,
    /// How many moments were last laid out.
    count: usize,
    thumbs: Thumbs,
}

impl Timeline {
    pub fn new(doc: Entity<Document>, editor: WeakEntity<Editor>, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |_, _, cx| cx.notify()).detach();
        Self {
            doc,
            editor,
            state: ListState::new(0, ListAlignment::Top, px(240.0)),
            shown: None,
            count: 0,
            thumbs: Thumbs::default(),
        }
    }

    /// Which animation is on show and which of its moments, if any. The moment is marked, and another one
    /// brought into view when it comes on show, as the animation plays.
    pub fn show(
        &mut self,
        animation: Option<usize>,
        moment: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let shown = animation.map(|animation| (animation, moment));
        if self.shown == shown {
            return;
        }
        self.shown = shown;
        if let Some((_, Some(moment))) = shown {
            self.state.scroll_to_reveal_item(moment);
        }
        cx.notify();
    }

    /// Where the list is scrolled to.
    pub fn state(&self) -> &ListState {
        &self.state
    }

    /// The frame the moment at `index` of the animation on show shows; `usize::MAX` when there is none, which
    /// no frame is at.
    fn frame_at(&self, index: usize, cx: &App) -> usize {
        self.shown
            .and_then(|(animation, _)| {
                self.doc
                    .read(cx)
                    .animations
                    .get(animation)
                    .and_then(|animation| animation.moments.get(index))
                    .map(|moment| moment.frame)
            })
            .unwrap_or(usize::MAX)
    }

    /// The thumbnail of that frame, `size` device pixels square.
    fn thumbnail(
        &mut self,
        index: usize,
        size: (i32, i32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Arc<RenderImage> {
        let frame = self.frame_at(index, cx);
        self.thumbs.get(self.doc.read(cx), frame, size, window)
    }

    /// One row of the timeline.
    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let frame = {
            let doc = self.doc.read(cx);
            let Some(moment) = self
                .shown
                .and_then(|(animation, _)| doc.animations.get(animation))
                .and_then(|animation| animation.moments.get(index))
            else {
                return div().into_any_element();
            };
            (
                doc.frames
                    .get(moment.frame)
                    .map_or(String::new(), |frame| frame.name.clone()),
                moment.ms,
            )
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
        let editor = self.editor.clone();
        ListItem::new(("moment-row", index), frame.0)
            .selected(self.shown.is_some_and(|(_, moment)| moment == Some(index)))
            .leading(thumb)
            .detail(SharedString::from(format!("{} ms", frame.1)))
            .on_click(move |_: &ClickEvent, _, cx| {
                let _ = editor.update(cx, |editor, cx| editor.show_moment(index, cx));
            })
            .into_any_element()
    }
}

impl Render for Timeline {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // How many moments the animation on show has now: another animation, or another number, lays the
        // list out again from where the moment on show is.
        let count = self.shown.map_or(0, |(animation, _)| {
            self.doc
                .read(cx)
                .animations
                .get(animation)
                .map_or(0, |animation| animation.moments.len())
        });
        if count != self.count {
            let was = self.count;
            self.count = count;
            if was == 0 {
                self.state.reset(count);
            } else {
                self.state.splice(0..was, count);
            }
            if let Some((_, Some(moment))) = self.shown.filter(|_| count > 0) {
                self.state.scroll_to_reveal_item(moment.min(count - 1));
            }
        }
        let this = cx.entity();
        let rows = list(self.state.clone(), move |index, _, cx| {
            this.update(cx, |list, cx| list.row(index, cx))
        })
        .size_full();
        div().size_full().child(rows)
    }
}
