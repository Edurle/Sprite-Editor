//! What the two columns beside the canvas hold.

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::TextInput,
    layout::{Panel, ScrollArea, h_stack, v_stack},
    primitives::IconName,
    theme::ControlSize,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div,
};
use sprite_core::Document;

use super::{clicked, clicked_value};
use crate::{
    app::{Editor, List},
    canvas::Tool,
    i18n,
    panels::{
        background, brush, export_panel, frame, frame_list::FrameList, properties,
        slice_list::SliceList, tools,
    },
};

/// A titled panel whose body can be taller than the panel, and scrolls down. `which` tells one from another.
fn scrolling(which: u64, title: SharedString, body: impl IntoElement) -> AnyElement {
    Panel::new(title)
        .flex_1()
        .min_h_0()
        .child(ScrollArea::new(("scrolling", which)).vertical().child(body))
        .into_any_element()
}

/// The column left of the canvas: the tools, the brush on a frame, and the background the sheet is read by.
pub fn left(
    frame: bool,
    tool: Tool,
    brush: &brush::Brush,
    read: &background::Read,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let mut column = v_stack().size_full().gap_3().p_3().child(
        Panel::new(i18n::text(cx, "panel.tools"))
            .flex_none()
            .child(tools::view(frame, tool, cx)),
    );
    if frame {
        column = column.child(brush::view(brush, cx));
    }
    column.child(scrolling(
        0,
        i18n::text(cx, "panel.background"),
        background::body(read, cx),
    ))
}

/// What the column right of the canvas is given.
pub struct Right<'a> {
    pub slices: &'a Entity<SliceList>,
    pub frames: &'a Entity<FrameList>,
    /// Which of the two lists it shows.
    pub list: List,
    pub name: &'a Entity<TextInput>,
    pub frame_name: &'a Entity<TextInput>,
    pub doc: &'a Entity<Document>,
    /// The frame on show, when one is.
    pub frame: Option<usize>,
    pub export: &'a export_panel::Shown,
    pub template: &'a Entity<TextInput>,
}

/// The column right of the canvas: the slices or the frames, the properties of the slice selected or of the frame
/// on show, and the export.
pub fn right(given: Right<'_>, cx: &mut Context<Editor>) -> impl IntoElement {
    let (counts, selected, shown) = {
        let doc = given.doc.read(cx);
        (
            (doc.slices.len(), doc.frames.len()),
            doc.selection.len(),
            given
                .frame
                .and_then(|index| doc.frames.get(index))
                .map(|frame| (frame.w, frame.h)),
        )
    };
    let under = match shown {
        // A frame on show: its name, its size, and what can be done to it whole.
        Some(size) => frame::view(
            given.frame_name,
            &frame::Shown {
                size,
                can_save: !given.export.busy,
            },
            cx,
        )
        .into_any_element(),
        None => properties::view(given.name, given.doc, cx).into_any_element(),
    };
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(listing(
            given.list,
            counts,
            selected,
            given.slices,
            given.frames,
            cx,
        ))
        .child(under)
        .child(export_panel::view(given.export, given.template, cx))
}

/// The titled panel holding the slices or the frames, with a way to change between them.
fn listing(
    list: List,
    counts: (usize, usize),
    selected: usize,
    slices: &Entity<SliceList>,
    frames: &Entity<FrameList>,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let (said, count) = match list {
        List::Slices => ("slice.title", counts.0),
        List::Frames => ("frames.title", counts.1),
    };
    let mut panel = Panel::new(i18n::text_with(cx, said, &[("n", &count.to_string())]))
        .flex_1()
        .min_h_0()
        .child(switcher(list, cx));
    if list == List::Frames {
        // Two ways to make a frame: of the one selected slice, or of the whole sheet.
        panel = panel.child(
            h_stack()
                .gap_2()
                .p_2()
                .child(
                    div().flex_1().min_w_0().child(
                        Button::new("frames-from-slice", i18n::text(cx, "frames.from_slice"))
                            .icon(IconName::Crop)
                            .size(ControlSize::Sm)
                            .full_width()
                            .disabled(selected != 1)
                            .on_click(clicked(cx, Editor::make_frame)),
                    ),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Button::new("frames-from-sheet", i18n::text(cx, "frames.from_sheet"))
                            .icon(IconName::Image)
                            .size(ControlSize::Sm)
                            .full_width()
                            .on_click(clicked(cx, Editor::make_frame_of_sheet)),
                    ),
                ),
        );
    }
    let rows: AnyElement = if list == List::Slices {
        slices.clone().into_any_element()
    } else {
        frames.clone().into_any_element()
    };
    panel
        .child(div().size_full().child(rows))
        .into_any_element()
}

/// Two buttons, the slices and the frames; the one on show is marked.
fn switcher(list: List, cx: &mut Context<Editor>) -> gpui::Div {
    let (to_slices, to_frames) = (
        clicked_value(cx, Editor::show_list),
        clicked_value(cx, Editor::show_list),
    );
    h_stack()
        .gap_1()
        .p_2()
        .child(toggle(
            "list-slices",
            i18n::text(cx, "slice.tab"),
            list == List::Slices,
            move |event: &ClickEvent, window: &mut Window, cx| to_slices(List::Slices, event, window, cx),
        ))
        .child(toggle(
            "list-frames",
            i18n::text(cx, "frames.tab"),
            list == List::Frames,
            move |event: &ClickEvent, window: &mut Window, cx| to_frames(List::Frames, event, window, cx),
        ))
}

/// One side of a choice, marked when it is the one on show.
fn toggle(
    id: &'static str,
    name: SharedString,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div().flex_1().min_w_0().child(
        Button::new(id, name)
            .variant(if on {
                ButtonVariant::Secondary
            } else {
                ButtonVariant::Ghost
            })
            .size(ControlSize::Sm)
            .full_width()
            .on_click(on_click),
    )
    .into_any_element()
}
