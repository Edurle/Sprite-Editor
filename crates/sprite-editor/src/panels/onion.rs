//! The onion skin panel: whether the frames around the one on show show through it, how far around, and how
//! much of them.

use ely_core::{
    forms::{NumberInput, Slider, Switch},
    layout::{Panel, h_stack, v_stack},
    theme::{ActiveTheme, ControlSize},
    typography::Caption,
};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};
use sprite_core::Skin;

use super::to_editor;
use crate::{app::Editor, i18n};

/// What the panel shows.
pub struct Shown {
    /// Whether the skin shows at all.
    pub on: bool,
    pub skin: Skin,
}

/// The onion skin panel, showing `shown`.
pub fn view(shown: &Shown, cx: &mut Context<Editor>) -> impl IntoElement {
    let subtle = cx.theme().colors.fg_subtle;
    let percent: SharedString = format!("{}%", shown.skin.opacity).into();
    let body = v_stack()
        .gap_2()
        .p_3()
        .child(
            Switch::new("onion-show", shown.on)
                .label(i18n::text(cx, "onion.show"))
                .on_change(to_editor(cx, Editor::set_skin)),
        )
        .child(
            h_stack()
                .gap_2()
                .child(wrap(number(
                    "onion-before",
                    "onion.before",
                    f64::from(shown.skin.before),
                    Editor::set_skin_before,
                    cx,
                )))
                .child(wrap(number(
                    "onion-after",
                    "onion.after",
                    f64::from(shown.skin.after),
                    Editor::set_skin_after,
                    cx,
                ))),
        )
        .child(
            ely_core::forms::FormField::new(
                (gpui::ElementId::from("onion-opacity"), "field"),
                i18n::text(cx, "onion.opacity"),
            )
            .child(
                h_stack()
                    .gap_2()
                    .child(
                        div().flex_1().min_w_0().child(
                            Slider::new("onion-opacity", f64::from(shown.skin.opacity))
                                .range(0.0, 100.0)
                                .step(1.0)
                                .disabled(!shown.on)
                                .on_change(to_editor(cx, Editor::set_skin_opacity)),
                        ),
                    )
                    .child(Caption::new(percent).text_color(subtle)),
            ),
        );
    Panel::new(i18n::text(cx, "onion.panel"))
        .flex_none()
        .child(body)
}

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

/// How many moments the skin reaches, a number that can be typed.
fn number(
    id: &'static str,
    label: &str,
    value: f64,
    what: fn(&mut Editor, f64, &mut Context<Editor>),
    cx: &mut Context<Editor>,
) -> AnyElement {
    ely_core::forms::FormField::new((gpui::ElementId::from(id), "field"), i18n::text(cx, label))
        .child(
            NumberInput::new(id, value)
                .range(0.0, 5.0)
                .step(1.0)
                .precision(0)
                .size(ControlSize::Sm)
                .on_commit(to_editor(cx, what)),
        )
        .into_any_element()
}
