//! What the two columns beside the canvas hold.

use ely_core::forms::TextInput;
use ely_core::layout::{Panel, ScrollArea, v_stack};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div};
use sprite_core::Document;

use crate::{
    app::Editor,
    canvas::Tool,
    i18n,
    panels::{background, export_panel, properties, slice_list::SliceList, tools},
};

/// A titled panel whose body can be taller than the panel, and scrolls down. `which` tells one from another.
fn scrolling(which: u64, title: SharedString, body: impl IntoElement) -> AnyElement {
    Panel::new(title)
        .flex_1()
        .min_h_0()
        .child(ScrollArea::new(("scrolling", which)).vertical().child(body))
        .into_any_element()
}

/// The column left of the canvas: the tools, and the background the sheet is read by.
pub fn left(tool: Tool, read: &background::Read, cx: &mut Context<Editor>) -> impl IntoElement {
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(
            Panel::new(i18n::text(cx, "panel.tools"))
                .flex_none()
                .child(tools::view(tool, cx)),
        )
        .child(scrolling(
            0,
            i18n::text(cx, "panel.background"),
            background::body(read, cx),
        ))
}

/// The column right of the canvas: the slices, the properties of the selected one, and the export.
pub fn right(
    list: &Entity<SliceList>,
    name: &Entity<TextInput>,
    doc: &Entity<Document>,
    shown: &export_panel::Shown,
    template: &Entity<TextInput>,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(
            Panel::new(i18n::text_with(
                cx,
                "slice.title",
                &[("n", &doc.read(cx).slices.len().to_string())],
            ))
            .flex_1()
            .min_h_0()
            .child(div().size_full().child(list.clone())),
        )
        .child(properties::view(name, doc, cx))
        .child(export_panel::view(shown, template, cx))
}
