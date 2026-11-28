//! The list of the document's animations, each with how many moments it has and how long it takes, and the one
//! on show marked.

use ely_core::{lists::ListItem, typography::Caption};
use gpui::{
    AnyElement, ClickEvent, Context, Entity, IntoElement, ListAlignment, ListState, ParentElement,
    Render, SharedString, Styled, WeakEntity, Window, div, list, px,
};
use sprite_core::Document;

use crate::{app::Editor, i18n};

/// The animations of a document in a list. A click on one shows it in place of the sheet.
pub struct AnimationList {
    doc: Entity<Document>,
    /// The editor, which shows the animation; held weakly, so that the list never keeps it alive.
    editor: WeakEntity<Editor>,
    state: ListState,
    /// How many animations the list was last told of.
    count: usize,
    /// The animation on show, as last told, to mark it.
    shown: Option<usize>,
}

impl AnimationList {
    pub fn new(doc: Entity<Document>, editor: WeakEntity<Editor>, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |_, _, cx| cx.notify()).detach();
        Self {
            doc,
            editor,
            state: ListState::new(0, ListAlignment::Top, px(240.0)),
            count: 0,
            shown: None,
        }
    }

    /// Where the list is scrolled to.
    pub fn state(&self) -> &ListState {
        &self.state
    }

    /// Which animation is on show, if any: it is marked, and brought into view when another one comes on show.
    pub fn show(&mut self, animation: Option<usize>, cx: &mut Context<Self>) {
        if self.shown == animation {
            return;
        }
        self.shown = animation;
        if let Some(animation) = animation {
            self.state.scroll_to_reveal_item(animation);
        }
        cx.notify();
    }

    /// One row of the list.
    fn row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let (name, moments, ms) = {
            let doc = self.doc.read(cx);
            let Some(animation) = doc.animations.get(index) else {
                return div().into_any_element();
            };
            (
                animation.name.clone(),
                animation.moments.len(),
                animation.total_ms(),
            )
        };
        let detail: SharedString = i18n::text_with(
            cx,
            "anim.row",
            &[("n", &moments.to_string()), ("ms", &ms.to_string())],
        );
        let editor = self.editor.clone();
        ListItem::new(("animation-row", index), name)
            .selected(self.shown == Some(index))
            .detail(detail)
            .on_click(move |_: &ClickEvent, _, cx| {
                let _ = editor.update(cx, |editor, cx| editor.show_animation(index, cx));
            })
            .into_any_element()
    }
}

impl Render for AnimationList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.doc.read(cx).animations.len();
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
                    .child(Caption::new(i18n::text(cx, "anim.empty"))),
            );
        }
        list
    }
}
