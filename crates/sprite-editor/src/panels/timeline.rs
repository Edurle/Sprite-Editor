//! The timeline of the animation on show: a row for each of its moments, with what it shows and for how long,
//! and the one on show marked. A click on one shows it; a drag of one onto another moves it there.

use std::sync::Arc;

use ely_core::{
    lists::ListItem,
    primitives::{Icon, IconName},
    theme::{ActiveTheme, IconSize},
};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, EntityId, InteractiveElement, IntoElement,
    ListAlignment, ListState, ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement,
    Styled, WeakEntity, Window, div, list, px,
};
use sprite_core::Document;

use super::thumbs::{self, Thumbs};
use crate::app::Editor;

/// What a drag of a row carries: the timeline it began in, and the moment the row shows.
#[derive(Clone)]
struct Dragged {
    owner: EntityId,
    moment: usize,
}

/// A drag of a row draws nothing: the row stays where it is until it is let go.
struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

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
        let dropping = self.editor.clone();
        let (owner, accent) = (cx.entity_id(), cx.theme().colors.accent);
        let row = ListItem::new(("moment-row", index), frame.0)
            .selected(self.shown.is_some_and(|(_, moment)| moment == Some(index)))
            .leading(thumb)
            // A grip: the row can be taken hold of and carried onto another.
            .trailing(
                Icon::new(IconName::GripVertical)
                    .size(IconSize::Sm)
                    .color(cx.theme().colors.fg_subtle),
            )
            .detail(SharedString::from(format!("{} ms", frame.1)))
            .on_click(move |_: &ClickEvent, _, cx| {
                let _ = editor.update(cx, |editor, cx| editor.show_moment(index, cx));
            });
        // The whole row can be dragged. Let go over another row of this timeline, the moment is moved there;
        // over the row it came from, nothing. A drag of anything else over the row does nothing.
        div()
            .id(("moment-drag", index))
            .debug_selector(move || format!("moment-{index}"))
            .on_drag(
                Dragged { owner, moment: index },
                |_, _, _, cx| cx.new(|_| Ghost),
            )
            .drag_over::<Dragged>(move |style, dragged: &Dragged, _, _| {
                if dragged.owner == owner && dragged.moment != index {
                    style.border_t_1().border_color(accent)
                } else {
                    style
                }
            })
            .on_drop(cx.listener(
                move |_, dragged: &Dragged, _, cx| {
                    if dragged.owner == owner && dragged.moment != index {
                        let _ = dropping.update(cx, |editor, cx| {
                            editor.drop_moment(dragged.moment, index, cx)
                        });
                    }
                },
            ))
            .child(row)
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
