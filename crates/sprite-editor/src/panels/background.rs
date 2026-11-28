//! The panel that says how the sheet is read and cut, and lets it be changed.

use ely_core::{
    buttons::{Button, IconButton},
    forms::{Checkbox, Choice, ColorSwatch, FormField, NumberInput, RadioGroup},
    layout::v_stack,
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
    typography::{Caption, Label},
};
use gpui::{AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString, Styled, div, rgb};
use sprite_core::{Colour, SliceMode, SliceParams};

use super::{clicked, tapped, to_editor};
use crate::{app::Editor, i18n};

/// What the panel shows of the document.
pub struct Read {
    pub sheet: Colour,
    pub key: Option<Colour>,
    pub tolerance: u8,
    pub params: SliceParams,
    pub preview: bool,
    pub show_ignored: bool,
    /// How many regions the slicer left out as too small to be a frame.
    pub left_out: usize,
}

/// What the background panel holds, showing `read`.
pub fn body(read: &Read, cx: &mut Context<Editor>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let hint = i18n::text(cx, "background.pick_hint");

    let sheet = colour_row(
        i18n::text(cx, "background.sheet"),
        read.sheet,
        hint.clone(),
        cx,
    );
    let key = match read.key {
        Some(key) => colour_row(i18n::text(cx, "background.key"), key, hint, cx).child(
            IconButton::new("background-clear-key", IconName::X)
                .tooltip(i18n::text(cx, "background.clear_key"))
                .size(ControlSize::Sm)
                .on_click(clicked(cx, Editor::clear_key)),
        ),
        None => row(i18n::text(cx, "background.key"))
            .child(Caption::new(i18n::text(cx, "background.no_key"))),
    };
    let mode = {
        let set = to_editor(cx, Editor::set_grid_mode);
        field(
            "background-mode",
            i18n::text(cx, "background.mode"),
            RadioGroup::new(
                "background-mode",
                [
                    Choice::new("regions", i18n::text(cx, "background.regions")),
                    Choice::new("grid", i18n::text(cx, "background.grid")),
                ],
            )
            .selected(
                matches!(read.params.mode, SliceMode::Grid { .. })
                    .then_some("grid")
                    .unwrap_or("regions"),
            )
            .on_change(move |value: &SharedString, window, cx| {
                set(value.as_ref() == "grid", window, cx)
            }),
        )
    };

    let mut body = v_stack()
        .gap_2()
        .p_3()
        .child(sheet)
        .child(key)
        .child(number(
            "background-tolerance",
            "background.tolerance",
            f64::from(read.tolerance),
            0.0,
            255.0,
            Editor::set_tolerance,
            cx,
        ))
        .child(mode);
    if let SliceMode::Grid {
        cols,
        rows,
        cell,
        gap,
        origin,
    } = read.params.mode
    {
        let fields: [(
            &'static str,
            &str,
            i32,
            i32,
            fn(&mut Editor, f64, &mut Context<Editor>),
        ); 8] = [
            (
                "background-cols",
                "background.cols",
                cols,
                1,
                Editor::set_cols,
            ),
            (
                "background-rows",
                "background.rows",
                rows,
                1,
                Editor::set_rows,
            ),
            (
                "background-cell-width",
                "background.cell_width",
                cell.0,
                1,
                Editor::set_cell_width,
            ),
            (
                "background-cell-height",
                "background.cell_height",
                cell.1,
                1,
                Editor::set_cell_height,
            ),
            (
                "background-gap-x",
                "background.gap_x",
                gap.0,
                0,
                Editor::set_gap_x,
            ),
            (
                "background-gap-y",
                "background.gap_y",
                gap.1,
                0,
                Editor::set_gap_y,
            ),
            (
                "background-origin-x",
                "background.origin_x",
                origin.0,
                -32768,
                Editor::set_origin_x,
            ),
            (
                "background-origin-y",
                "background.origin_y",
                origin.1,
                -32768,
                Editor::set_origin_y,
            ),
        ];
        for (id, label, value, least, what) in fields {
            body = body.child(number(
                id,
                label,
                f64::from(value),
                f64::from(least),
                32768.0,
                what,
                cx,
            ));
        }
    }
    body = body
        .child(number(
            "background-min-area",
            "background.min_area",
            f64::from(read.params.min_area),
            0.0,
            1_000_000.0,
            Editor::set_min_area,
            cx,
        ))
        .child(
            Checkbox::new("background-preview", read.preview)
                .label(i18n::text(cx, "background.preview_alpha"))
                .on_change(to_editor(cx, Editor::set_preview)),
        )
        .child(
            Checkbox::new("background-show-ignored", read.show_ignored)
                .label(i18n::text(cx, "background.show_ignored"))
                .on_change(to_editor(cx, Editor::set_show_ignored)),
        )
        .child(
            Button::new("background-reslice", i18n::text(cx, "background.reslice"))
                .icon(IconName::Crop)
                .size(ControlSize::Sm)
                .full_width()
                .on_click(clicked(cx, Editor::cut_again_by_hand)),
        );
    if read.left_out > 0 {
        body = body.child(
            Caption::new(i18n::text_with(
                cx,
                "background.left_out",
                &[("n", &read.left_out.to_string())],
            ))
            .text_color(subtle),
        );
    }
    body.into_any_element()
}

/// A number that can be typed, telling the editor as it changes.
#[allow(clippy::too_many_arguments)]
fn number(
    id: &'static str,
    label: &str,
    value: f64,
    least: f64,
    most: f64,
    what: fn(&mut Editor, f64, &mut Context<Editor>),
    cx: &mut Context<Editor>,
) -> AnyElement {
    field(
        id,
        i18n::text(cx, label),
        NumberInput::new(id, value)
            .range(least, most)
            .precision(0)
            .size(ControlSize::Sm)
            .on_change(to_editor(cx, what)),
    )
}

/// A row with a label on the left and room for something on the right.
fn row(label: SharedString) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .child(Label::new(label))
}

/// A row naming a colour, with a patch of it that puts the eyedropper in hand when pressed.
fn colour_row(
    label: SharedString,
    colour: Colour,
    hint: SharedString,
    cx: &mut Context<Editor>,
) -> gpui::Div {
    let [blue, green, red, _] = colour.0;
    let patch = (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
    row(label).child(
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                ColorSwatch::new(("background-swatch", patch), Hsla::from(rgb(patch)))
                    .size(ControlSize::Sm)
                    .tooltip(hint)
                    .on_click(tapped(cx, Editor::pick_colours)),
            )
            .child(Caption::new(colour.hex())),
    )
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}
