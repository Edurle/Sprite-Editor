//! What the two columns beside the canvas hold.

use ely_core::layout::{Panel, v_stack};
use gpui::{Context, IntoElement, ParentElement, Styled};

use crate::{app::Editor, i18n};

/// The column left of the canvas: the tools, and the background the sheet is read by.
pub fn left(cx: &mut Context<Editor>) -> impl IntoElement {
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(Panel::new(i18n::text(cx, "panel.tools")))
        .child(Panel::new(i18n::text(cx, "panel.background")))
}

/// The column right of the canvas: the slices, the properties of the selected one, and the export.
pub fn right(cx: &mut Context<Editor>) -> impl IntoElement {
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(Panel::new(i18n::text(cx, "panel.slices")))
        .child(Panel::new(i18n::text(cx, "panel.properties")))
        .child(Panel::new(i18n::text(cx, "panel.export")))
}
