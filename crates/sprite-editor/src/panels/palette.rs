//! The palette tab: how many colours to keep and where to take them from, whether the frames show the palette's
//! colours alone, and the colours themselves, each the brush's colour when pressed.

use ely_core::{
    buttons::Button,
    forms::{ColorPalette, NumberInput, Switch},
    layout::{ScrollArea, h_stack, v_stack},
    theme::{ActiveTheme, ControlSize},
    typography::{Caption, Label},
};
use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, SharedString, Styled, div,
};
use sprite_core::{Palette, Source, palette::MOST};

use super::{clicked_value, to_editor};
use crate::{app::Editor, i18n};

/// What the tab shows of the document and the editor.
pub struct Shown {
    /// The document's palette, once one is extracted.
    pub palette: Option<Palette>,
    /// How many colours a palette is kept to when one is extracted.
    pub limit: u16,
    /// Whether the frames show the palette's colours alone.
    pub indexed: bool,
    /// Whether a palette is being looked for.
    pub extracting: bool,
    /// The colour the tools draw in, which a swatch pressed becomes.
    pub brush: sprite_core::Colour,
}

/// The tab's controls: the limit, the two sources, and the indexed mode.
pub fn controls(shown: &Shown, cx: &mut Context<Editor>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let from_sheet = clicked_value(cx, Editor::extract);
    let from_frames = clicked_value(cx, Editor::extract);
    let found = shown.palette.as_ref().map_or_else(
        || i18n::text(cx, "palette.none_hint"),
        |palette| i18n::text_with(cx, "palette.found", &[("n", &palette.found.to_string())]),
    );
    // A label on the left and its control on the right, as the background panel has them: three things across
    // the column would be cut short.
    let mut body = v_stack()
        .gap_2()
        .p_2()
        .child(
            row(i18n::text(cx, "palette.limit")).child(
                div().flex_1().min_w_0().child(
                    NumberInput::new("palette-limit", f64::from(shown.limit))
                        .range(2.0, MOST as f64)
                        .precision(0)
                        .size(ControlSize::Sm)
                        .on_commit(to_editor(cx, Editor::set_palette_limit)),
                ),
            ),
        )
        .child(
            row(i18n::text(cx, "palette.extract")).child(
                // The room the label leaves, and no less: at their natural width the buttons cut each other short.
                h_stack()
                    .flex_1()
                    .gap_2()
                    .child(wrap(
                        Button::new(
                            "palette-from-sheet",
                            i18n::text(cx, "palette.from_sheet"),
                        )
                        .size(ControlSize::Sm)
                        .full_width()
                        .disabled(shown.extracting)
                        .on_click(move |event, window, cx| {
                            from_sheet(Source::Sheet, event, window, cx)
                        }),
                    ))
                    .child(wrap(
                        Button::new(
                            "palette-from-frames",
                            i18n::text(cx, "palette.from_frames"),
                        )
                        .size(ControlSize::Sm)
                        .full_width()
                        .disabled(shown.extracting)
                        .on_click(move |event, window, cx| {
                            from_frames(Source::Frames, event, window, cx)
                        }),
                    )),
            ),
        )
        .child(Caption::new(found).text_color(subtle));
    // The hint is of the switch under it, and there is no switch without a palette to show the colours of.
    if shown.palette.is_some() {
        body = body
            .child(
                Switch::new("palette-indexed", shown.indexed)
                    .label(i18n::text(cx, "palette.indexed"))
                    .on_change(to_editor(cx, Editor::set_indexed)),
            )
            .child(
                Caption::new(i18n::text(cx, "palette.indexed_hint")).text_color(subtle),
            );
    }
    body.into_any_element()
}

/// The colours as swatches, as many as fit across and scrolling down; a pressed one is the brush's colour.
/// Nothing while there is no palette, or it holds no colour.
pub fn swatches(shown: &Shown, cx: &mut Context<Editor>) -> AnyElement {
    let picked = cx.weak_entity();
    let Some(palette) = shown.palette.as_ref().filter(|palette| !palette.is_empty()) else {
        return div().size_full().into_any_element();
    };
    let named: Vec<(SharedString, Hsla)> = palette
        .colours
        .iter()
        .map(|colour| (colour.hex().into(), crate::app::shown(*colour)))
        .collect();
    ScrollArea::new("palette-swatches")
        .vertical()
        .child(
            div().p_2().child(
                ColorPalette::new("palette-colours", named)
                    .columns(8)
                    .selected(crate::app::shown(shown.brush))
                    .on_change(move |colour, _, cx| {
                        let _ = picked.update(cx, |editor, cx| editor.set_colour(colour, cx));
                    }),
            ),
        )
        .into_any_element()
}

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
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
