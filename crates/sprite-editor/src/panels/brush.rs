//! The brush panel: the colour the tools draw in, and whether the shapes are drawn filled.

use ely_core::{forms::{Checkbox, ColorPicker}, layout::Panel, layout::v_stack};
use gpui::{Context, IntoElement, ParentElement, Styled};
use sprite_core::Colour;

use super::to_editor;
use crate::{app::{Editor, shown}, i18n};

/// What the panel shows.
pub struct Brush {
    /// The colour the pencil, the fill and the shapes draw in.
    pub colour: Colour,
    /// Whether the rectangle and the ellipse are drawn filled.
    pub filled: bool,
}

/// The brush panel, showing `brush`. The colour is picked opaque: a pixel is painted or it is not.
pub fn view(brush: &Brush, cx: &mut Context<Editor>) -> impl IntoElement {
    let body = v_stack()
        .gap_3()
        .p_3()
        .child(
            ColorPicker::new("brush-colour", shown(brush.colour))
                .opaque()
                .on_change(to_editor(cx, Editor::set_colour)),
        )
        .child(
            Checkbox::new("brush-filled", brush.filled)
                .label(i18n::text(cx, "brush.filled"))
                .on_change(to_editor(cx, Editor::set_filled)),
        );
    Panel::new(i18n::text(cx, "panel.brush"))
        .flex_none()
        .child(body)
}
