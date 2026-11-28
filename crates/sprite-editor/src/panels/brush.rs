//! The brush panel: the colour the tools draw in, whether the shapes are drawn filled, and how far a pixel may be
//! from the colour the fill starts at.

use ely_core::{
    forms::{Checkbox, ColorPicker, NumberInput},
    layout::{Panel, h_stack, v_stack},
    primitives::Tooltip,
    theme::ControlSize,
};
use gpui::{Context, IntoElement, ParentElement, Styled, div, prelude::*};
use sprite_core::Colour;

use super::to_editor;
use crate::{app::{Editor, shown}, i18n};

/// What the panel shows.
pub struct Brush {
    /// The colour the pencil, the fill and the shapes draw in.
    pub colour: Colour,
    /// Whether the rectangle and the ellipse are drawn filled.
    pub filled: bool,
    /// How far a pixel may be from the colour the fill starts at, each channel from its own, and be filled with it.
    pub tolerance: u8,
}

/// The brush panel, showing `brush`. The colour is picked opaque: a pixel is painted or it is not.
pub fn view(brush: &Brush, cx: &mut Context<Editor>) -> impl IntoElement {
    let tolerance = i18n::text(cx, "brush.tolerance");
    let body = v_stack()
        .gap_3()
        .p_3()
        .child(
            ColorPicker::new("brush-colour", shown(brush.colour))
                .opaque()
                .on_change(to_editor(cx, Editor::set_colour)),
        )
        // The two share a row: the column is full, as the onion skin's panel found. The number is the fill's
        // tolerance, said by its tooltip.
        .child(
            h_stack()
                .gap_2()
                .items_center()
                .child(
                    div().flex_1().min_w_0().child(
                        Checkbox::new("brush-filled", brush.filled)
                            .label(i18n::text(cx, "brush.filled"))
                            .on_change(to_editor(cx, Editor::set_filled)),
                    ),
                )
                .child(
                    div()
                        .id("brush-tolerance")
                        .tooltip(Tooltip::text(tolerance))
                        .w_24()
                        .child(
                            NumberInput::new("brush-tolerance", f64::from(brush.tolerance))
                                .range(0.0, 255.0)
                                .precision(0)
                                .size(ControlSize::Sm)
                                .on_commit(to_editor(cx, Editor::set_fill_tolerance)),
                        ),
                ),
        );
    Panel::new(i18n::text(cx, "panel.brush"))
        .flex_none()
        .child(body)
}
