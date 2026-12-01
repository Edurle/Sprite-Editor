//! The column right of the canvas in the generating view: the pictures asked of the model from, what came of
//! asking, and what is done to it before it is used.

use ely_core::{
    buttons::{Button, IconButton},
    forms::{Choice, NumberInput, Select},
    layout::{Panel, ScrollArea, h_stack, v_stack},
    primitives::{IconName, Tooltip},
    theme::{ActiveTheme, ControlSize},
    typography::{Caption, Ellipsis},
};
use gpui::{
    AnyElement, Context, ElementId, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*,
};
use sprite_core::pixelate::Resample;

use super::{Studio, pictures, chosen, clicked, clicked_in, clicked_value, to_studio};
use crate::i18n;

/// The column, showing `studio`.
pub fn view(studio: &mut Studio, window: &mut Window, cx: &mut Context<Studio>) -> AnyElement {
    // Each boxed as it is made: a view borrows the context until it is an element of its own.
    let references = references(studio, window, cx).into_any_element();
    let results = results(studio, window, cx);
    let pixelate = pixelate(studio, cx).into_any_element();
    v_stack()
        .size_full()
        .gap_3()
        .p_3()
        .child(references)
        .child(results)
        .child(pixelate)
        .into_any_element()
}

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

/// A field with its label over it.
fn field(id: impl Into<ElementId>, label: SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((id.into(), "field"), label)
        .child(control)
        .into_any_element()
}

/// A number that can be typed, telling the studio as it changes.
#[allow(clippy::too_many_arguments)]
fn number(
    id: &'static str,
    label: &str,
    value: f64,
    least: f64,
    most: f64,
    what: fn(&mut Studio, f64, &mut Context<Studio>),
    cx: &mut Context<Studio>,
) -> AnyElement {
    let set = to_studio(cx, what);
    field(
        ElementId::from(id),
        i18n::text(cx, label),
        NumberInput::new(id, value)
            .range(least, most)
            .precision(0)
            .size(ControlSize::Sm)
            .on_change(set),
    )
}

/// The pictures asked of the model from, in their order, and the ways to add one.
fn references(studio: &mut Studio, _window: &mut Window, cx: &mut Context<Studio>) -> AnyElement {
    let theme = cx.theme();
    let subtle = theme.colors.fg_subtle;
    let busy = studio.generating();
    let add_frame = clicked(cx, Studio::add_frame);
    let add_file = clicked_in(cx, Studio::pick_reference);
    let add_slice = clicked_in(cx, Studio::pick_slices);
    let can_add_frame = studio.can_add_frame();
    let can_add_slice = studio.can_pick_slices(cx);
    let img2img = studio.is_img2img();
    let mut body = v_stack().gap_2().p_3().child(
        h_stack()
            .flex_1()
            .gap_2()
            .child(wrap(
                Button::new("gen-add-frame", i18n::text(cx, "gen.add_frame"))
                    .icon(IconName::Image)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(busy || !can_add_frame)
                    .on_click(add_frame),
            ))
            .child(wrap(
                Button::new("gen-add-file", i18n::text(cx, "gen.add_file"))
                    .icon(IconName::FolderOpen)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(busy)
                    .on_click(add_file),
            ))
            .child(wrap(
                Button::new("gen-add-slice", i18n::text(cx, "gen.add_slice"))
                    .icon(IconName::LayoutGrid)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(busy || !can_add_slice)
                    .on_click(add_slice),
            )),
    );
    // From a base picture only the first is asked of.
    let asked = if img2img { 1 } else { usize::MAX };
    if studio.references_len() == 0 {
        body = body.child(
            Caption::new(i18n::text(
                cx,
                if img2img {
                    "gen.no_base"
                } else {
                    "gen.no_references"
                },
            ))
            .text_color(subtle),
        );
    }
    let mut rows = v_stack().gap_2();
    for at in 0..studio.references_len() {
        let picture = studio.reference(at).expect("the reference asked for");
        let name = studio.reference_name(at, cx);
        let used = at < asked;
        let take = clicked_value(cx, Studio::remove_reference);
        rows = rows.child(
            h_stack()
                .items_center()
                .gap_2()
                // What is not asked of is dimmed, and the reason is said while the pointer is over the row.
                .when(!used, |row| row.opacity(0.5))
                .child(pictures::view(picture, 36.0, None, None, cx))
                .child(wrap(
                    div()
                        .id(ElementId::from(("gen-reference", at)))
                        .when(!used, |row| {
                            row.tooltip(Tooltip::text(i18n::text(cx, "gen.reference_unused")))
                        })
                        .child(Ellipsis::new(name)),
                ))
                .child(
                    IconButton::new(ElementId::from(("gen-reference-remove", at)), IconName::X)
                        .tooltip(i18n::text(cx, "gen.remove_reference"))
                        .size(ControlSize::Sm)
                        .disabled(busy)
                        .on_click(move |event, window, cx| take(at, event, window, cx)),
                ),
        );
    }
    body = body.child(rows);
    Panel::new(i18n::text(
        cx,
        if img2img {
            "gen.panel_base"
        } else {
            "gen.panel_references"
        },
    ))
    .flex_none()
    .child(body)
    .into_any_element()
}

/// What came of asking: a small picture of each, the one on show marked, and what can be done with it.
fn results(studio: &mut Studio, window: &mut Window, cx: &mut Context<Studio>) -> AnyElement {
    let theme = cx.theme();
    let (accent, border, subtle) = (theme.colors.accent, theme.colors.border, theme.colors.fg_subtle);
    let shown = studio.shown();
    let count = studio.results_len();
    let make = clicked(cx, Studio::make_frame);
    let replace = clicked(cx, Studio::replace_frame);
    let save = clicked_in(cx, Studio::save_as);
    let can_replace = studio.can_replace();
    let mut body = v_stack().gap_2().p_3();
    if count == 0 {
        body = body.child(
            Caption::new(i18n::text(cx, "gen.no_results")).text_color(subtle),
        );
    }
    let mut row = h_stack().flex_wrap().gap_2();
    for at in 0..count {
        let picture = studio.result(at).expect("the result asked for");
        let select = clicked_value(cx, Studio::show_made);
        let name = i18n::text_with(cx, "gen.result_n", &[("n", &(at + 1).to_string())]);
        row = row.child(
            div()
                .id(ElementId::from(("gen-result", at)))
                .rounded_sm()
                .border_1()
                .border_color(if shown == Some(at) {
                    accent
                } else {
                    border
                })
                .child(pictures::view(picture, 56.0, Some(name), None, cx))
                .on_click(move |event, window, cx| select(at, event, window, cx)),
        );
    }
    body = body.child(row).child(
        Button::new("gen-make-frame", i18n::text(cx, "gen.make_frame"))
            .icon(IconName::Plus)
            .primary()
            .size(ControlSize::Sm)
            .full_width()
            .disabled(shown.is_none())
            .on_click(make),
    );
    let replace_button = Button::new("gen-replace-frame", i18n::text(cx, "gen.replace_frame"))
        .icon(IconName::RefreshCw)
        .size(ControlSize::Sm)
        .full_width()
        .disabled(!can_replace)
        .on_click(replace);
    body = body.child(if studio.can_show_replace() && !can_replace {
        // It cannot because the picture is not as large as the frame: the reason is said while the pointer is
        // over it.
        div()
            .id("gen-replace-tip")
            .tooltip(Tooltip::text(i18n::text(cx, "gen.other_size")))
            .child(replace_button)
            .into_any_element()
    } else {
        replace_button.into_any_element()
    });
    let _ = window;
    body = body.child(
        Button::new("gen-save-as", i18n::text(cx, "gen.save_as"))
            .icon(IconName::Save)
            .size(ControlSize::Sm)
            .full_width()
            .disabled(shown.is_none())
            .on_click(save),
    );
    if let Some(family) = studio.family() {
        body = body.child(
            Caption::new(i18n::text_with(cx, "gen.family", &[("name", family)])).text_color(subtle),
        );
    }
    // What the run said of what came, in its own words: that the service rewrote the words, or left a picture out.
    for said in studio.notes() {
        body = body.child(Caption::new(said.clone()).text_color(subtle));
    }
    Panel::new(i18n::text(cx, "gen.panel_results"))
        .flex_1()
        .min_h_0()
        .child(ScrollArea::new("gen-results-scroll").vertical().child(body))
        .into_any_element()
}

/// What is done to a result before it is used; nothing until it is switched on.
fn pixelate(studio: &mut Studio, cx: &mut Context<Studio>) -> AnyElement {
    let theme = cx.theme();
    let subtle = theme.colors.fg_subtle;
    let how = studio.pixelate();
    let on = !how.is_off();
    let has_palette = studio.has_palette(cx);
    let switch = to_studio(cx, Studio::switch_pixelate);
    let art = clicked(cx, Studio::pixel_art);
    let shrink = to_studio(cx, Studio::pixel_shrink);
    let resample = chosen(cx, |studio, value, cx| {
        studio.pixel_resample(if value == "nearest" { Resample::Nearest } else { Resample::Area }, cx)
    });
    let alpha = to_studio(cx, Studio::pixel_alpha);
    let defringe = to_studio(cx, Studio::pixel_defringe);
    let colours = to_studio(cx, Studio::pixel_colours);
    let palette = to_studio(cx, Studio::pixel_palette);

    let mut body = v_stack()
        .gap_2()
        .p_3()
        .child(
            h_stack()
                .flex_1()
                .items_center()
                .gap_2()
                .child(wrap(
                    ely_core::forms::Switch::new("gen-pixelate", on)
                        .label(i18n::text(cx, "gen.pixelate"))
                        .on_change(switch),
                ))
                .child(
                    Button::new("gen-pixel-art", i18n::text(cx, "gen.pixel_art"))
                        .icon(IconName::WandSparkles)
                        .size(ControlSize::Sm)
                        .on_click(art),
                ),
        );
    if on {
        body = body
            .child(
                ely_core::forms::Checkbox::new("gen-pixel-shrink", how.size.is_some())
                    .label(i18n::text(cx, "gen.shrink"))
                    .on_change(shrink),
            )
            .when(how.size.is_some(), |body| {
                body.child(
                    h_stack()
                        .flex_1()
                        .gap_2()
                        .child(wrap(number(
                            "gen-pixel-width",
                            "gen.width",
                            how.size.map_or(1.0, |size| f64::from(size.0)),
                            1.0,
                            4096.0,
                            Studio::pixel_width,
                            cx,
                        )))
                        .child(wrap(number(
                            "gen-pixel-height",
                            "gen.height",
                            how.size.map_or(1.0, |size| f64::from(size.1)),
                            1.0,
                            4096.0,
                            Studio::pixel_height,
                            cx,
                        ))),
                )
            })
            .child(field(
                ElementId::from("gen-resample"),
                i18n::text(cx, "gen.resample"),
                Select::new(
                    "gen-resample",
                    [
                        Choice::new("area", i18n::text(cx, "gen.resample_area")),
                        Choice::new("nearest", i18n::text(cx, "gen.resample_nearest")),
                    ],
                )
                .selected(match how.resample {
                    Resample::Area => "area",
                    Resample::Nearest => "nearest",
                })
                .size(ControlSize::Sm)
                .on_change(resample),
            ))
            .child(
                ely_core::forms::Checkbox::new("gen-pixel-alpha", how.alpha.is_some())
                    .label(i18n::text(cx, "gen.alpha"))
                    .on_change(alpha),
            )
            .when(how.alpha.is_some(), |body| {
                body.child(number(
                    "gen-pixel-threshold",
                    "gen.alpha_threshold",
                    f64::from(how.alpha.unwrap_or(128)),
                    1.0,
                    255.0,
                    Studio::pixel_threshold,
                    cx,
                ))
            })
            .child(
                ely_core::forms::Checkbox::new("gen-pixel-defringe", how.defringe)
                    .label(i18n::text(cx, "gen.defringe"))
                    .on_change(defringe),
            )
            .child(
                ely_core::forms::Checkbox::new("gen-pixel-colours", how.colours.is_some())
                    .label(i18n::text(cx, "gen.colours"))
                    .on_change(colours),
            )
            .when(how.colours.is_some(), |body| {
                body.child(number(
                    "gen-pixel-count",
                    "gen.colours_n",
                    f64::from(how.colours.unwrap_or(16)),
                    2.0,
                    255.0,
                    Studio::pixel_count,
                    cx,
                ))
            })
            .child(
                div()
                    .id("gen-pixel-palette-tip")
                    .when(!has_palette, |row| {
                        row.tooltip(Tooltip::text(i18n::text(cx, "gen.no_palette")))
                    })
                    .child(
                        ely_core::forms::Checkbox::new("gen-pixel-palette", how.to_palette)
                            .label(i18n::text(cx, "gen.to_palette"))
                            .disabled(!has_palette)
                            .on_change(palette),
                    ),
            );
    }
    body = body.child(
        Caption::new(i18n::text(
            cx,
            if on {
                "gen.pixelate_hint"
            } else {
                "gen.pixelate_off"
            },
        ))
        .text_color(subtle),
    );
    Panel::new(i18n::text(cx, "gen.panel_pixelate"))
        .flex_none()
        .child(body)
        .into_any_element()
}
