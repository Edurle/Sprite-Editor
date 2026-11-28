//! The panel of the frame on show: its name and size, what can be done to it whole, and the way back to the sheet.

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::{Input, TextInput},
    layout::{Panel, h_stack, v_stack},
    primitives::IconName,
    theme::ControlSize,
    typography::Caption,
};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, Styled, div};

use super::{clicked, clicked_in, clicked_value};
use crate::{app::Editor, i18n};

/// What the panel shows.
pub struct Shown {
    /// The frame's size in pixels.
    pub size: (i32, i32),
    /// Whether the frame can be written just now: none is being written.
    pub can_save: bool,
}

/// The frame panel, showing `shown`; `name` is the field the frame's name is typed into.
pub fn view(name: &Entity<TextInput>, shown: &Shown, cx: &mut Context<Editor>) -> impl IntoElement {
    let (flip_h, flip_v, turn_left, turn_right) = (
        clicked_value(cx, Editor::flip_frame),
        clicked_value(cx, Editor::flip_frame),
        clicked_value(cx, Editor::turn_frame),
        clicked_value(cx, Editor::turn_frame),
    );
    let body = v_stack()
        .gap_2()
        .p_3()
        .child(field(
            "frame-name",
            i18n::text(cx, "frame.name"),
            Input::new(name).size(ControlSize::Sm),
        ))
        .child(Caption::new(i18n::text_with(
            cx,
            "frame.size",
            &[
                ("w", &shown.size.0.to_string()),
                ("h", &shown.size.1.to_string()),
            ],
        )))
        .child(pair(
            Button::new("frame-flip-h", i18n::text(cx, "frame.flip_h"))
                .size(ControlSize::Sm)
                .on_click(move |event, window, cx| flip_h(true, event, window, cx)),
            Button::new("frame-flip-v", i18n::text(cx, "frame.flip_v"))
                .size(ControlSize::Sm)
                .on_click(move |event, window, cx| flip_v(false, event, window, cx)),
        ))
        .child(pair(
            Button::new("frame-turn-left", i18n::text(cx, "frame.turn_left"))
                .icon(IconName::RotateCcw)
                .size(ControlSize::Sm)
                .on_click(move |event, window, cx| turn_left(-1, event, window, cx)),
            Button::new("frame-turn-right", i18n::text(cx, "frame.turn_right"))
                .icon(IconName::RotateCw)
                .size(ControlSize::Sm)
                .on_click(move |event, window, cx| turn_right(1, event, window, cx)),
        ))
        .child(pair(
            Button::new("frame-save", i18n::text(cx, "frame.save"))
                .icon(IconName::Save)
                .size(ControlSize::Sm)
                .disabled(!shown.can_save)
                .on_click(clicked_in(cx, Editor::save_frame)),
            Button::new("frame-delete", i18n::text(cx, "menu.delete"))
                .icon(IconName::Trash2)
                .variant(ButtonVariant::Danger)
                .size(ControlSize::Sm)
                .on_click(clicked(cx, Editor::remove_frame)),
        ))
        .child(
            Button::new("frame-back", i18n::text(cx, "frame.back"))
                .icon(IconName::ArrowLeft)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .full_width()
                .on_click(clicked(cx, Editor::show_sheet)),
        );
    Panel::new(i18n::text(cx, "panel.frame"))
        .flex_none()
        .child(body)
}

/// Two things side by side, each with its share of the width.
fn pair(first: impl IntoElement, second: impl IntoElement) -> gpui::Div {
    h_stack()
        .gap_2()
        .child(div().flex_1().min_w_0().child(first))
        .child(div().flex_1().min_w_0().child(second))
}

/// A field with its label over it.
fn field(id: &'static str, label: gpui::SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}
