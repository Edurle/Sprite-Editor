//! The dialog that picks pictures out of the open sheet's slices for a view waiting for them: the
//! generating view's references, and the parts view's pictures.

use std::sync::Arc;

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::Checkbox,
    layout::{h_stack, v_stack},
    overlays::Dialog,
};
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div,
};
use sprite_core::SheetImage;

use super::thumbs;
use crate::{app::Editor, i18n, parts::thumbs::blank};

/// The view that waits for the pictures picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picker {
    /// The generating view, as pictures to ask of the model from.
    References,
    /// The parts view, as pictures to cut parts from.
    Pictures,
}

/// A slice picked: where it stood among the slices, what it is called, and what it showed when
/// picked.
#[derive(Clone)]
pub struct Picked {
    pub index: usize,
    pub name: SharedString,
    pub picture: Arc<SheetImage>,
}

/// What the dialog holds while it is open: the slices as they stood when it was opened, and which
/// are ticked.
pub struct Pick {
    /// The view that waits.
    pub for_view: Picker,
    slices: Vec<(SharedString, Arc<SheetImage>)>,
    ticked: Vec<bool>,
}

impl Pick {
    /// A dialog for `for_view` over `slices`, nothing ticked.
    pub fn new(for_view: Picker, slices: Vec<(SharedString, Arc<SheetImage>)>) -> Self {
        let ticked = vec![false; slices.len()];
        Self {
            for_view,
            slices,
            ticked,
        }
    }

    /// Ticks the slice at `at` on or off; nothing when there is no such slice.
    pub fn ticked(&mut self, at: usize, on: bool) {
        if let Some(ticked) = self.ticked.get_mut(at) {
            *ticked = on;
        }
    }

    /// Whether the slice at `at` is ticked.
    pub fn is_ticked(&self, at: usize) -> bool {
        self.ticked[at]
    }

    /// Whether anything is ticked.
    pub fn any(&self) -> bool {
        self.ticked.iter().any(|on| *on)
    }

    /// The slices ticked, in their order among the slices.
    pub fn picked(&self) -> Vec<Picked> {
        self.slices
            .iter()
            .zip(&self.ticked)
            .enumerate()
            .filter_map(|(index, ((name, picture), on))| {
                on.then(|| Picked {
                    index,
                    name: name.clone(),
                    picture: picture.clone(),
                })
            })
            .collect()
    }
}

/// The dialog over `pick`: a line a slice, with its picture, a box to tick and its name.
pub fn view(pick: &Pick, cx: &mut Context<Editor>) -> AnyElement {
    let (for_view, any) = (pick.for_view, pick.any());
    let title = i18n::text(
        cx,
        match for_view {
            Picker::References => "pick.title_references",
            Picker::Pictures => "pick.title_pictures",
        },
    );
    let editor = cx.weak_entity();
    let pictures: Vec<Arc<SheetImage>> =
        pick.slices.iter().map(|(_, picture)| picture.clone()).collect();
    let mut lines = v_stack().gap_2();
    for (at, (name, _)) in pick.slices.iter().enumerate() {
        let (editor, name) = (editor.clone(), name.clone());
        lines = lines.child(
            h_stack()
                .gap_3()
                .items_center()
                .child(thumb(&pictures[at], cx))
                .child(
                    div().debug_selector(move || format!("pick-check-{at}")).child(
                        Checkbox::new(("pick-check", at), pick.is_ticked(at))
                            .label(name)
                            .on_change(move |on, _, cx| {
                                let _ = editor.update(cx, |editor, cx| editor.ticked(at, on, cx));
                            }),
                    ),
                ),
        );
    }
    let (cancel, add) = (i18n::text(cx, "pick.cancel"), i18n::text(cx, "pick.add"));
    let (shutting, adding) = (cx.weak_entity(), cx.weak_entity());
    Dialog::new("pick", title, move |_, cx| {
        let _ = shutting.update(cx, |editor, cx| editor.unpicked(cx));
    })
    .detail(i18n::text(cx, "pick.detail"))
    .child(lines)
    .action(move |close| {
        let shut = close.clone();
        answer(
            "pick-cancel",
            Button::new("pick-cancel-button", cancel)
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, window, cx| shut(window, cx)),
        )
    })
    .action(move |close| {
        let (shut, taken) = (close.clone(), adding);
        answer(
            "pick-add",
            Button::new("pick-add-button", add)
                .primary()
                .disabled(!any)
                .on_click(move |_, window, cx| {
                    // What is ticked is read before the dialog goes: its going puts it away.
                    let picked = taken
                        .read_with(cx, |editor, _| {
                            editor.picker().map(|pick| pick.picked()).unwrap_or_default()
                        })
                        .unwrap_or_default();
                    shut(window, cx);
                    let _ = taken.update(cx, |editor, cx| editor.give_picked(for_view, picked, cx));
                }),
        )
    })
    .into_any_element()
}

/// One of the dialog's answers, by its name for the checks, which find it in the window.
fn answer(name: &'static str, button: Button) -> AnyElement {
    div()
        .debug_selector(|| name.into())
        .child(button)
        .into_any_element()
}

/// The picture as a small square, as the lists show one; cut again only when it is another picture.
fn thumb(picture: &Arc<SheetImage>, cx: &mut Context<Editor>) -> AnyElement {
    let editor = cx.weak_entity();
    let picture = picture.clone();
    thumbs::view(
        0,
        move |_, size, window, cx| {
            editor
                .update(cx, |editor, _| editor.pick_thumbs_mut().picture(&picture, size, window))
                .unwrap_or_else(|_| blank())
        },
        cx,
    )
}
