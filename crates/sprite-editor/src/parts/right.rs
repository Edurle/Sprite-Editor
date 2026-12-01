//! The column right of the canvas in the parts view: the pictures the view holds, the stack of
//! parts of the one in hand, the reading of it against the source, the region's tools, and what
//! came of a move.

use std::sync::Arc;

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Checkbox, Choice, Input, RadioGroup, Select},
    layout::{Panel, ScrollArea, h_stack, v_stack},
    typography::{Caption, Ellipsis},
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    AnyElement, App, Context, ElementId, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*,
};
use sprite_core::SheetImage;

use super::{Accept, Parts, RegionTool, chosen, clicked, clicked_value, left, to_parts};
use crate::{i18n, panels::thumbs as small};

/// The column, showing `parts`. With no picture in hand, only the pictures are spoken of: the
/// stack, the reading, the region and what came are of a picture.
pub fn view(parts: &mut Parts, window: &mut Window, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let mut column = v_stack().size_full().gap_3().p_3();
    if parts.cutting_from_answer() {
        let back = clicked(cx, |parts, cx| parts.back_to_source(cx));
        column = column.child(
            h_stack()
                .items_center()
                .gap_2()
                .child(Caption::new(i18n::text(cx, "parts.cutting_from_answer")).text_color(subtle))
                .child(
                    Button::new("parts-back-to-source", i18n::text(cx, "parts.back_to_source"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .on_click(back),
                ),
        );
    }
    let in_hand = parts.has_picture(cx);
    // Each boxed as it is made: a view borrows the context until it is an element of its own.
    let pictures = pictures(parts, window, cx).into_any_element();
    let scrolling = if in_hand {
        let stack = stack(parts, window, cx).into_any_element();
        let reading = reading(parts, cx).into_any_element();
        let region = region(parts, cx).into_any_element();
        let came = came(parts, window, cx).into_any_element();
        v_stack().size_full().gap_3().child(stack).child(reading).child(region).child(came)
    } else {
        v_stack().size_full()
    };
    column
        .child(pictures)
        .child(ScrollArea::new("parts-right-scroll").child(scrolling))
        .into_any_element()
}

/// A thing with its name on it for the checks, which find it in the window and press it.
fn named(name: &'static str, thing: impl IntoElement) -> gpui::Div {
    div().debug_selector(move || name.into()).child(thing)
}

/// The pictures the view holds, each a small picture of itself: the one in hand is marked, and one
/// is taken in hand by a click on it; under them its name, saying so while anything stands
/// otherwise than saved. Under them the ways a picture comes, the way one goes, and the ways they
/// are all kept in a file and one is opened. With none, that is said.
fn pictures(parts: &mut Parts, _window: &mut Window, cx: &mut Context<Parts>) -> AnyElement {
    let theme = cx.theme();
    let (mark, subtle) = (theme.colors.focus, theme.colors.fg_subtle);
    let busy = parts.asking_now();
    let count = parts.pictures_len(cx);
    let in_hand = parts.frame();
    let unsaved = parts.unsaved(cx);
    let mut body = v_stack().gap_2().p_3();
    if count == 0 {
        body = body.child(named(
            "parts-no-pictures",
            Caption::new(i18n::text(cx, "parts.no_pictures")).text_color(subtle),
        ));
    } else {
        let this = cx.entity();
        let doc = parts.document().clone();
        let mut row = h_stack().flex_wrap().gap_2();
        for at in 0..count {
            let (this, doc) = (this.clone(), doc.clone());
            let picture = small::view(
                0,
                move |_, size, window, cx| {
                    this.update(cx, |parts, cx| {
                        let doc = doc.read(cx);
                        parts.thumbs.get(doc, at, 0, size, window)
                    })
                },
                cx,
            );
            let take = clicked_value(cx, |parts, at, cx| parts.take_picture(at, cx));
            row = row.child(
                div()
                    .id(ElementId::from(("parts-picture", at)))
                    .debug_selector(move || format!("parts-picture-{at}"))
                    .rounded_sm()
                    .border_2()
                    .border_color(if at == in_hand { mark } else { gpui::transparent_black() })
                    .child(picture)
                    .on_click(move |event, window, cx| take(at, event, window, cx)),
            );
        }
        let name = parts.picture_name(in_hand, cx).unwrap_or_default();
        body = body.child(row).child(
            Caption::new(i18n::text_with(
                cx,
                if unsaved { "parts.in_hand_unsaved" } else { "parts.in_hand" },
                &[("name", name.as_ref())],
            ))
            .text_color(subtle),
        );
    }
    let add_file = clicked_in(cx, |parts, window, cx| parts.pick_file(window, cx));
    let add_slice = clicked_in(cx, |parts, window, cx| parts.pick_slices(window, cx));
    let add_frame = clicked(cx, |parts, cx| parts.add_frame(cx));
    let remove = clicked(cx, |parts, cx| parts.remove_picture(parts.frame(), cx));
    let save = clicked_in(cx, |parts, window, cx| parts.save(window, cx));
    let open = clicked_in(cx, |parts, window, cx| parts.prompt_open(window, cx));
    body = body
        .child(named(
            "parts-add-file",
            Button::new("parts-add-file-button", i18n::text(cx, "parts.add_file"))
                .icon(IconName::FolderOpen)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy)
                .on_click(add_file),
        ))
        .child(named(
            "parts-add-slice",
            Button::new("parts-add-slice-button", i18n::text(cx, "parts.add_slice"))
                .icon(IconName::LayoutGrid)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy || !parts.can_pick_slices(cx))
                .on_click(add_slice),
        ))
        .child(named(
            "parts-add-frame",
            Button::new("parts-add-frame-button", i18n::text(cx, "parts.add_frame"))
                .icon(IconName::Image)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy || !parts.can_add_frame(cx))
                .on_click(add_frame),
        ))
        .child(named(
            "parts-remove-picture",
            Button::new("parts-remove-picture-button", i18n::text(cx, "parts.remove_picture"))
                .icon(IconName::Trash2)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy || count == 0)
                .on_click(remove),
        ))
        .child(named(
            "parts-save",
            Button::new("parts-save-button", i18n::text(cx, "parts.save"))
                .icon(IconName::Save)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(count == 0)
                .on_click(save),
        ))
        .child(named(
            "parts-open",
            Button::new("parts-open-button", i18n::text(cx, "parts.open"))
                .icon(IconName::FolderOpen)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy)
                .on_click(open),
        ));
    Panel::new(i18n::text(cx, "parts.pictures"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The stack of parts: the topmost first, the source fixed at the bottom; each with a small picture of what it
/// shows, its name, whether it shows, and a way to carry it up or down. The one in hand is marked.
fn stack(parts: &mut Parts, _window: &mut Window, cx: &mut Context<Parts>) -> AnyElement {
    let (accent, subtle) = {
        let theme = cx.theme();
        (theme.colors.accent, theme.colors.fg_subtle)
    };
    let busy = parts.asking_now();
    let count = parts.layers_len(cx);
    let hand = parts.hand();
    let mut body = v_stack().gap_1().p_3();
    for at in (1..count).rev() {
        let name: SharedString = parts
            .layer(cx, at)
            .and_then(|layer| layer.name)
            .map_or_else(|| i18n::text(cx, "parts.unnamed"), |name| name.into());
        let in_hand = hand == Some(at);
        let shows = parts.shows(at);
        let select = clicked_value(cx, |parts, at, cx| parts.take_in_hand(Some(at), cx));
        let show = clicked_value(cx, |parts, at, cx| parts.show_layer(at, !parts.shows(at), cx));
        let up = clicked_value(cx, |parts, _: (), cx| parts.carry(true, cx));
        let down = clicked_value(cx, |parts, _: (), cx| parts.carry(false, cx));
        let this = cx.entity();
        let doc = parts.document().clone();
        let frame = parts.frame();
        // The picture is cut in the layout, where the window's scale is known.
        let picture = small::view(
            at,
            move |at, size, window, cx| {
                this.update(cx, |parts, cx| {
                    let doc = doc.read(cx);
                    parts.thumbs.get(doc, frame, at, size, window)
                })
            },
            cx,
        );
        let row = h_stack()
            .id(ElementId::from(("parts-layer", at)))
            .w_full()
            .items_center()
            .gap_2()
            .p_1()
            .rounded_sm()
            .when(in_hand, |row| row.bg(accent.opacity(0.18)))
            .on_click(move |event, window, cx| select(at, event, window, cx))
            .child(picture)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Ellipsis::new(name.clone()))
                    .when(!shows, |name| name.text_color(subtle)),
            )
            .child(
                IconButton::new(ElementId::from(("parts-eye", at)), if shows { IconName::Eye } else { IconName::EyeOff })
                    .tooltip(i18n::text(cx, "parts.eye"))
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_click(move |event, window, cx| show(at, event, window, cx)),
            )
            .child(
                IconButton::new(ElementId::from(("parts-up", at)), IconName::ArrowUp)
                    .tooltip(i18n::text(cx, "parts.up"))
                    .size(ControlSize::Sm)
                    .disabled(busy || !in_hand || at + 1 >= count)
                    .on_click(move |event, window, cx| up((), event, window, cx)),
            )
            .child(
                IconButton::new(ElementId::from(("parts-down", at)), IconName::ArrowDown)
                    .tooltip(i18n::text(cx, "parts.down"))
                    .size(ControlSize::Sm)
                    .disabled(busy || !in_hand || at <= 1)
                    .on_click(move |event, window, cx| down((), event, window, cx)),
            );
        body = body.child(row);
    }
    // The source, fixed at the bottom of the stack, never taken in hand.
    let this = cx.entity();
    let doc = parts.document().clone();
    let frame = parts.frame();
    let source = small::view(
        0,
        move |at, size, window, cx| {
            this.update(cx, |parts, cx| {
                let doc = doc.read(cx);
                parts.thumbs.get(doc, frame, at, size, window)
            })
        },
        cx,
    );
    body = body.child(
        h_stack()
            .w_full()
            .items_center()
            .gap_2()
            .p_1()
            .child(source)
            .child(Caption::new(i18n::text(cx, "parts.source")).text_color(subtle)),
    );
    // The name of the layer in hand, and the parts written out.
    let name = parts.name_input().clone();
    let export = clicked_in(cx, |parts, window, cx| parts.export(window, cx));
    body = body
        .child(named(
            "parts-name",
            Input::new(&name).size(ControlSize::Sm),
        ))
        .child(
            Button::new("parts-export", i18n::text(cx, "parts.export"))
                .icon(IconName::Download)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(busy || count <= 1)
                .on_click(export),
        );
    if count <= 1 {
        body = body.child(Caption::new(i18n::text(cx, "parts.no_parts")).text_color(subtle));
    }
    Panel::new(i18n::text(cx, "parts.panel_stack"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// A handler for a control whose click needs the window, as one that opens a dialog does.
fn clicked_in<F: Fn(&mut Parts, &mut Window, &mut Context<Parts>) + 'static>(
    cx: &mut Context<Parts>,
    what: F,
) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let parts = cx.weak_entity();
    move |_, window, cx| {
        let _ = parts.update(cx, |parts, cx| what(parts, window, cx));
    }
}

/// What the stack comes to against the source: how far it stands from it, where nothing covers it, and each
/// layer's share; and the switches for the source's shadow and the difference.
fn reading(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let reading = parts.reading();
    let percent = |share: u64| format!("{:.2}", share as f64 / 100.0);
    let whole = i18n::text_with(
        cx,
        "parts.reading",
        &[
            ("percent", &percent(reading.off_per_myriad())),
            ("bare", &reading.uncovered.to_string()),
            ("source", &reading.source.to_string()),
        ],
    );
    let mut body = v_stack().gap_1().p_3().child(Caption::new(whole).text_color(subtle));
    // The layers showing, the topmost first; each is read by its place among them, the lowest first.
    let showing: Vec<usize> = (1..parts.layers_len(cx)).filter(|at| parts.shows(*at)).collect();
    for (place, &at) in showing.iter().enumerate().rev() {
        let name: SharedString = parts
            .layer(cx, at)
            .and_then(|layer| layer.name)
            .map_or_else(|| i18n::text(cx, "parts.unnamed"), |name| name.into());
        let off = reading.over.get(place).copied().unwrap_or(0);
        let line = i18n::text_with(cx, "parts.reading_layer", &[("name", &name), ("n", &off.to_string())]);
        body = body.child(Caption::new(line).text_color(subtle));
    }
    let shadow = to_parts(cx, |parts, on: bool, cx| parts.set_shadow(on, cx));
    let difference = to_parts(cx, |parts, on: bool, cx| parts.set_difference(on, cx));
    body = body
        .child(Checkbox::new("parts-shadow", parts.shadow()).label(i18n::text(cx, "parts.shadow")).on_change(shadow))
        .child(
            Checkbox::new("parts-difference", parts.difference())
                .label(i18n::text(cx, "parts.difference"))
                .on_change(difference),
        );
    Panel::new(i18n::text(cx, "parts.panel_reading"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The words of a tool's line in the list.
fn tool_key(tool: RegionTool) -> &'static str {
    match tool {
        RegionTool::Brush => "parts.tool_brush",
        RegionTool::Eraser => "parts.tool_eraser",
        RegionTool::Box => "parts.tool_box",
        RegionTool::Ellipse => "parts.tool_ellipse",
        RegionTool::Lasso => "parts.tool_lasso",
        RegionTool::Polygon => "parts.tool_polygon",
        RegionTool::Wand => "parts.tool_wand",
    }
}

/// The region: what draws it, whether it adds or takes away, how wide and how far alike, what is done to it
/// whole, and how many pixels are in it.
fn region(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let busy = parts.asking_now();
    let choices = RegionTool::ALL
        .into_iter()
        .map(|tool| Choice::new(tool.key(), i18n::text(cx, tool_key(tool))))
        .collect::<Vec<_>>();
    let pick = chosen(cx, |parts, key, cx| parts.set_tool(RegionTool::of(key), cx));
    let add = to_parts(cx, |parts, add: bool, cx| parts.set_adding(add, cx));
    let invert = clicked(cx, |parts, cx| parts.invert(cx));
    let grow = clicked(cx, |parts, cx| parts.resize(1, cx));
    let shrink = clicked(cx, |parts, cx| parts.resize(-1, cx));
    let feather = clicked(cx, |parts, cx| parts.feather(2, cx));
    let clear = clicked(cx, |parts, cx| parts.clear_region(cx));
    let outline = clicked(cx, |parts, cx| parts.from_outline(cx));
    let empty = parts.region().is_empty();
    let count = parts.region().count();
    let mut body = v_stack().gap_2().p_3().child(
        Select::new("parts-tool", choices)
            .selected(parts.tool().key())
            .size(ControlSize::Sm)
            .disabled(busy)
            .on_change(pick),
    );
    let width = parts.width();
    let tolerance = parts.tolerance;
    body = body
        .child(
            RadioGroup::new(
                "parts-adding",
                [
                    Choice::new("add", i18n::text(cx, "parts.add")),
                    Choice::new("take", i18n::text(cx, "parts.take_away")),
                ],
            )
            .selected(if parts.adding { "add" } else { "take" })
            .on_change(move |value: &SharedString, window, cx| add(value == "add", window, cx)),
        )
        .child(
            h_stack()
                .gap_2()
                .items_end()
                .child(div().flex_1().min_w_0().child(left::number(
                    "parts-width",
                    "parts.width",
                    f64::from(width),
                    1.0,
                    256.0,
                    Parts::set_width,
                    cx,
                )))
                .child(div().flex_1().min_w_0().child(left::number(
                    "parts-tolerance",
                    "parts.tolerance",
                    f64::from(tolerance),
                    0.0,
                    255.0,
                    Parts::set_tolerance,
                    cx,
                ))),
        )
        .child(
            h_stack()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("parts-invert", i18n::text(cx, "parts.invert"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || empty)
                        .on_click(invert),
                )
                .child(
                    Button::new("parts-grow", i18n::text(cx, "parts.grow"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || empty)
                        .on_click(grow),
                )
                .child(
                    Button::new("parts-shrink", i18n::text(cx, "parts.shrink"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || empty)
                        .on_click(shrink),
                )
                .child(
                    Button::new("parts-feather", i18n::text(cx, "parts.feather"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || empty)
                        .on_click(feather),
                )
                .child(
                    Button::new("parts-clear", i18n::text(cx, "parts.clear_region"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || empty)
                        .on_click(clear),
                )
                .child(
                    Button::new("parts-outline", i18n::text(cx, "parts.from_outline"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(busy || parts.hand().is_none())
                        .on_click(outline),
                ),
        )
        .child(Caption::new(i18n::text_with(cx, "parts.region_count", &[("n", &count.to_string())])).text_color(subtle));
    Panel::new(i18n::text(cx, "parts.panel_region"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// What came of a move, waiting to be taken: a small picture of it, and what taking it does.
fn came(parts: &mut Parts, _window: &mut Window, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    if parts.candidates_len() == 0 {
        return div().into_any_element();
    }
    let at = parts.shown().unwrap_or(0);
    let accept = parts.accept().cloned();
    let pieces = parts.pieces().to_vec();
    let take = clicked(cx, |parts, cx| parts.take(cx));
    let drop = clicked(cx, |parts, cx| parts.drop(cx));
    let all = clicked(cx, |parts, cx| parts.take_all(cx));
    let again = clicked(cx, |parts, cx| parts.again(cx));
    let mut body = v_stack().gap_2().p_3().child(
        Caption::new(i18n::text_with(
            cx,
            "parts.candidate",
            &[("at", &(at + 1).to_string()), ("total", &parts.candidates_len().to_string())],
        ))
        .text_color(subtle),
    );
    // Each thing that came has its small picture and its name; the canvas shows them all laid together.
    for (n, piece) in pieces.iter().enumerate() {
        let picture = piece_thumb(piece.image.clone(), cx);
        let name: SharedString = piece.name.clone().map_or_else(|| i18n::text(cx, "parts.unnamed"), |name| name.into());
        body = body.child(
            h_stack()
                .items_center()
                .gap_2()
                .child(picture)
                .child(div().flex_1().min_w_0().child(Ellipsis::new(name)))
                .child(Caption::new(i18n::text_with(cx, "parts.piece_n", &[("n", &(n + 1).to_string())])).text_color(subtle)),
        );
    }
    let take_label = match accept {
        Some(Accept::Working) => "parts.take_working",
        _ => "parts.take",
    };
    let mut row = h_stack().flex_wrap().gap_2().child(
        Button::new("parts-take", i18n::text(cx, take_label))
            .size(ControlSize::Sm)
            .on_click(take),
    );
    if parts.candidates_len() > 1 && matches!(accept, Some(Accept::Layers)) {
        row = row.child(
            Button::new("parts-take-all", i18n::text(cx, "parts.take_all"))
                .size(ControlSize::Sm)
                .variant(ButtonVariant::Ghost)
                .on_click(all),
        );
    }
    row = row
        .child(
            Button::new("parts-drop", i18n::text(cx, "parts.drop"))
                .size(ControlSize::Sm)
                .variant(ButtonVariant::Ghost)
                .on_click(drop),
        )
        .child(
            Button::new("parts-again", i18n::text(cx, "parts.again"))
                .size(ControlSize::Sm)
                .variant(ButtonVariant::Ghost)
                .disabled(parts.asking_now())
                .on_click(again),
        );
    body = body.child(row);
    Panel::new(i18n::text(cx, "parts.panel_came"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// A small picture of a picture that came, `side` points square, cut in the layout.
fn piece_thumb(picture: Arc<SheetImage>, cx: &mut Context<Parts>) -> AnyElement {
    let (border, sunken) = {
        let theme = cx.theme();
        (theme.colors.border, theme.colors.sunken)
    };
    let side = 36.0;
    let this = cx.entity();
    let small = gpui::canvas(
        move |bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window, cx: &mut gpui::App| {
            let side = (side * window.scale_factor()).round() as i32;
            let image = this.update(cx, |parts, _| parts.thumbs.picture(&picture, (side, side), window));
            (image, window.pixel_snap_bounds(bounds))
        },
        |_, (image, bounds), window, _| {
            let _ = window.paint_image(bounds, bounds, gpui::Corners::default(), image, 0, false);
        },
    )
    .absolute()
    .inset_0();
    div()
        .flex_none()
        .size(gpui::px(side))
        .rounded_sm()
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .bg(gpui::checkerboard(sunken, 4.0))
        .child(small)
        .into_any_element()
}
