//! What the two columns beside the canvas hold.

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::TextInput,
    layout::{Panel, ScrollArea, h_stack, v_stack},
    menus::{Menu, MenuItem, SearchableMenu},
    primitives::{IconName, Tooltip},
    theme::ControlSize,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use sprite_core::Document;

use super::{clicked, clicked_value};
use crate::{
    app::{Editor, List},
    canvas::Tool,
    i18n,
    panels::{
        animation, animation_list::AnimationList, background, batch, brush, export_panel, frame,
        frame_list::FrameList, onion, palette, properties, slice_list::SliceList, timeline::Timeline,
        tools,
    },
};

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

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
    animated: bool,
    tool: Tool,
    brush: &brush::Brush,
    read: &background::Read,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let mut column = v_stack().size_full().gap_3().p_3().child(
        Panel::new(i18n::text(cx, "panel.tools"))
            .flex_none()
            .child(tools::view(frame, animated, tool, cx)),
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
    pub animations: &'a Entity<AnimationList>,
    pub timeline: &'a Entity<Timeline>,
    /// Which of the lists it shows.
    pub list: List,
    pub name: &'a Entity<TextInput>,
    pub frame_name: &'a Entity<TextInput>,
    pub doc: &'a Entity<Document>,
    /// The frame on show, when one is and no animation is.
    pub frame: Option<usize>,
    /// The animation on show, when one is, as its panel shows it, and the onion skin with it.
    pub animation: Option<animation::Shown<'a>>,
    pub skin: Option<onion::Shown>,
    /// What the palette tab shows, when it is the one on show.
    pub palette: &'a palette::Shown,
    /// What the panel of the batch operations shows.
    pub batch: &'a batch::Shown<'a>,
    pub export: &'a export_panel::Shown,
    pub template: &'a Entity<TextInput>,
}

/// The column right of the canvas: the slices, the frames, the animations or the palette, and under them the
/// properties of the slice selected or of the frame on show, and the export.
///
/// With an animation on show, there is the animation's panel and the onion skin's, and no export: the folder
/// and the slices' writing out are the sheet's, and the animation has its own writing in its panel. That
/// leaves the timeline the room the export would have had. With the palette on show, the panel of the batch
/// operations stands under the swatches in the properties' place, and again there is no export: two panels
/// under the list left the swatches no room at all in an 800-pixel window. The export is of the sheet and the
/// frames, and has its panel in their tabs; Ctrl+E writes out from anywhere.
pub fn right(given: Right<'_>, window: &mut Window, cx: &mut Context<Editor>) -> impl IntoElement {
    let (counts, selected, frame_shown) = {
        let doc = given.doc.read(cx);
        (
            (doc.slices.len(), doc.frames.len(), doc.animations.len()),
            doc.selection.len(),
            // With an animation on show, the frame of its moment is not a frame on show of its own.
            given
                .frame
                .filter(|_| given.animation.is_none())
                .and_then(|index| doc.frames.get(index))
                .map(|frame| (frame.w, frame.h)),
        )
    };
    let under: AnyElement = if given.list == List::Palette {
        // The palette's tab: the batch operations, done to the frame on show or to every frame.
        batch::view(given.batch, cx).into_any_element()
    } else {
        match (&given.animation, frame_shown) {
        // An animation on show: its name, the way through it, what can be done to its moment, and how it is
        // written; and under it the onion skin, which is of an animation.
        (Some(shown), _) => {
            // Each boxed as it is made: a view borrows the context until it is an element of its own.
            let over = animation::view(shown, cx).into_any_element();
            let skin = given
                .skin
                .as_ref()
                .map(|skin| onion::view(skin, cx).into_any_element());
            v_stack()
                .gap_3()
                .child(over)
                .children(skin)
                .into_any_element()
        }
        // A frame on show: its name, its size, and what can be done to it whole.
        (None, Some(size)) => frame::view(
            given.frame_name,
            &frame::Shown {
                size,
                can_save: !given.export.busy,
            },
            cx,
        )
        .into_any_element(),
        (None, None) => properties::view(given.name, given.doc, cx).into_any_element(),
        }
    };
    let mut column = v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(listing(
            given.list,
            counts,
            given.palette,
            selected,
            given.animation.is_some(),
            given.doc,
            given.slices,
            given.frames,
            given.animations,
            given.timeline,
            cx,
        ))
        .child(under);
    if given.animation.is_none() && given.list != List::Palette {
        column = column.child(export_panel::view(given.export, given.template, window, cx));
    }
    column
}

/// The titled panel holding the slices, the frames, the animations or the palette, with a way to change between
/// them.
fn listing(
    list: List,
    counts: (usize, usize, usize),
    swatches: &palette::Shown,
    selected: usize,
    animated: bool,
    doc: &Entity<Document>,
    slices: &Entity<SliceList>,
    frames: &Entity<FrameList>,
    animations: &Entity<AnimationList>,
    timeline: &Entity<Timeline>,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let (said, count) = match list {
        List::Slices => ("slice.title", counts.0),
        List::Frames => ("frames.title", counts.1),
        List::Animations => ("anim.title", counts.2),
        List::Palette => (
            "palette.title",
            swatches.palette.as_ref().map_or(0, |palette| palette.len()),
        ),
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
                .child(wrap(
                    Button::new("frames-from-slice", i18n::text(cx, "frames.from_slice"))
                        .icon(IconName::Crop)
                        .size(ControlSize::Sm)
                        .full_width()
                        .disabled(selected != 1)
                        .on_click(clicked(cx, Editor::make_frame)),
                ))
                .child(wrap(
                    Button::new("frames-from-sheet", i18n::text(cx, "frames.from_sheet"))
                        .icon(IconName::Image)
                        .size(ControlSize::Sm)
                        .full_width()
                        .on_click(clicked(cx, Editor::make_frame_of_sheet)),
                )),
        );
        if counts.1 > 0 {
            panel = panel.child(
                div().px_2().pb_2().child(
                    Button::new("frames-to-animation", i18n::text(cx, "anim.of_frames"))
                        .icon(IconName::SkipForward)
                        .size(ControlSize::Sm)
                        .full_width()
                        .on_click(clicked(cx, Editor::make_animation_of_frames)),
                ),
            );
        }
    }
    // The palette's controls stand over its swatches, which are the part that scrolls.
    if list == List::Palette {
        panel = panel.child(palette::controls(swatches, cx));
    }
    let rows: AnyElement = if list == List::Animations {
        if animated {
            // One row: the way back to all of them, and a menu that adds a frame after the moment on show. Every
            // frame of the document is in it, found by its name. It takes no row more than the way back did,
            // since each is a row the timeline goes without.
            let editor = cx.weak_entity();
            let mut frames = Menu::new();
            for (index, frame) in doc.read(cx).frames.iter().enumerate() {
                let editor = editor.clone();
                frames = frames.item(
                    MenuItem::new(frame.name.clone())
                        .icon(IconName::Image)
                        .on_click(move |_, cx| {
                            let _ = editor.update(cx, |editor, cx| {
                                editor.add_frame_to_animation(index, cx)
                            });
                        }),
                );
            }
            panel = panel.child(
                h_stack()
                    .w_full()
                    .items_center()
                    .gap_2()
                    // The menu's button is a little taller than the one beside it; less room above and below
                    // keeps the row the height it had, and the timeline its rows.
                    .px_2()
                    .py_1p5()
                    .child(wrap(
                        Button::new("timeline-back", i18n::text(cx, "timeline.list"))
                            .icon(IconName::ArrowLeft)
                            .variant(ButtonVariant::Ghost)
                            .size(ControlSize::Sm)
                            .full_width()
                            .on_click(clicked(cx, Editor::show_animation_list)),
                    ))
                    .child(
                        SearchableMenu::new("timeline-add", i18n::text(cx, "anim.add"), frames)
                            .placeholder(i18n::text(cx, "anim.add_placeholder")),
                    ),
            );
            timeline.clone().into_any_element()
        } else {
            // Two ways to make an animation: of the selected slices, or of every one.
            panel = panel.child(
                h_stack()
                    .gap_2()
                    .p_2()
                    .child(wrap(
                        Button::new("animations-from-slices", i18n::text(cx, "anim.from_slices"))
                            .icon(IconName::Crop)
                            .size(ControlSize::Sm)
                            .full_width()
                            .disabled(selected == 0)
                            .on_click(clicked(cx, Editor::make_animation_of_selection)),
                    ))
                    .child(wrap(
                        Button::new("animations-from-all", i18n::text(cx, "anim.from_all"))
                            .icon(IconName::Image)
                            .size(ControlSize::Sm)
                            .full_width()
                            .disabled(counts.0 == 0)
                            .on_click(clicked(cx, Editor::make_animation_of_all)),
                    )),
            );
            animations.clone().into_any_element()
        }
    } else if list == List::Frames {
        frames.clone().into_any_element()
    } else if list == List::Palette {
        palette::swatches(swatches, cx)
    } else {
        slices.clone().into_any_element()
    };
    panel
        .child(div().size_full().child(rows))
        .into_any_element()
}

/// Four buttons, the slices, the frames, the animations and the palette; the one on show is marked. Each as
/// wide as its name and no wider, sharing what is left alike: alike from the start, the longer names were cut
/// short in English, where the column is 280 points. Narrower than the four names, they give way together,
/// and each says its whole name while the pointer is over it.
///
/// The button is not told to fill its wrapper: a width in per cent has no width of its own to size the wrapper
/// by, and the wrappers come out alike after all.
fn switcher(list: List, cx: &mut Context<Editor>) -> gpui::Div {
    let (to_slices, to_frames, to_animations, to_palette) = (
        clicked_value(cx, Editor::show_list),
        clicked_value(cx, Editor::show_list),
        clicked_value(cx, Editor::show_list),
        clicked_value(cx, Editor::show_list),
    );
    // Close together and close to the panel's edges: the four names in English fill a 280-point column as it
    // is, and the names are set a little heavier than they measure.
    h_stack()
        .gap_0p5()
        .px_1()
        .child(toggle(
            "list-slices",
            i18n::text(cx, "slice.tab"),
            list == List::Slices,
            move |event: &ClickEvent, window: &mut Window, cx| {
                to_slices(List::Slices, event, window, cx)
            },
        ))
        .child(toggle(
            "list-frames",
            i18n::text(cx, "frames.tab"),
            list == List::Frames,
            move |event: &ClickEvent, window: &mut Window, cx| {
                to_frames(List::Frames, event, window, cx)
            },
        ))
        .child(toggle(
            "list-animations",
            i18n::text(cx, "anim.tab"),
            list == List::Animations,
            move |event: &ClickEvent, window: &mut Window, cx| {
                to_animations(List::Animations, event, window, cx)
            },
        ))
        .child(toggle(
            "list-palette",
            i18n::text(cx, "palette.tab"),
            list == List::Palette,
            move |event: &ClickEvent, window: &mut Window, cx| {
                to_palette(List::Palette, event, window, cx)
            },
        ))
}

/// One side of a choice, marked when it is the one on show, saying its whole name while the pointer is over it.
fn toggle(
    id: &'static str,
    name: SharedString,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let whole = name.clone();
    div()
        .id((ElementId::from(id), "tip"))
        .tooltip(Tooltip::text(whole))
        .debug_selector(move || format!("{id}-tab"))
        .flex_auto()
        .min_w_0()
        .child(
            Button::new(id, name)
                .variant(if on {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Ghost
                })
                .size(ControlSize::Sm)
                .on_click(on_click),
        )
        .into_any_element()
}
