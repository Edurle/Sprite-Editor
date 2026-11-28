//! The panel of the batch operations: which one and its numbers, the frames it is done to, the frame on show
//! previewed as the operation would leave it, and doing it.

use ely_core::{
    buttons::{Button, SegmentedControl},
    forms::{Checkbox, ColorSwatch, FormField, NumberInput},
    layout::{Panel, h_stack, v_stack},
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
    typography::Caption,
};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div};
use sprite_core::Colour;

use super::{clicked, tapped, to_editor};
use crate::{
    app::{Editor, Operation, Preview, Scope},
    i18n,
};

/// What the panel shows of the editor.
pub struct Shown<'a> {
    pub operation: Operation,
    /// The colour a replace takes from a frame.
    pub from: Colour,
    /// What a replace and an outline put in the frame: the brush's colour.
    pub brush: Colour,
    pub tolerance: u8,
    /// Under how many pixels a blob is a speck.
    pub speck: u32,
    pub corners: bool,
    pub scope: Scope,
    /// How many frames the document holds.
    pub frames: usize,
    /// Whether the frame on show is asked to be shown as the operation would leave it.
    pub previewing: bool,
    /// The preview as it last came back.
    pub preview: Option<&'a Preview>,
    /// Whether a frame is on show for the operation to be done to.
    pub frame: bool,
}

/// The batch panel, showing `shown`. With no frame on show it says what the operations are done to.
pub fn view(shown: &Shown, cx: &mut Context<Editor>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    if !shown.frame {
        return Panel::new(i18n::text(cx, "batch.panel"))
            .flex_none()
            .child(
                v_stack().p_3().child(
                    Caption::new(i18n::text(cx, "batch.needs_frame")).text_color(subtle),
                ),
            )
            .into_any_element();
    }
    let operation = {
        let set = to_editor(cx, Editor::set_operation);
        field(
            "batch-operation",
            i18n::text(cx, "batch.operation"),
            SegmentedControl::new("batch-operation", named(shown.operation))
                .segment("replace", i18n::text(cx, "batch.replace"), None)
                .segment("despeckle", i18n::text(cx, "batch.despeckle"), None)
                .segment("outline", i18n::text(cx, "batch.outline"), None)
                .size(ControlSize::Sm)
                .on_change(move |value: &SharedString, window, cx| {
                    set(operation_of(value.as_ref()), window, cx)
                }),
        )
    };
    let mut body = v_stack().gap_2().p_3().child(operation);
    body = match shown.operation {
        Operation::Replace => body
            .child(
                h_stack()
                    .gap_2()
                    .child(wrap(replaced(shown, cx)))
                    .child(wrap(field(
                        "batch-to",
                        i18n::text(cx, "batch.to"),
                        swatches(shown.brush),
                    ))),
            )
            .child(field(
                "batch-tolerance",
                i18n::text(cx, "batch.tolerance"),
                NumberInput::new("batch-tolerance", f64::from(shown.tolerance))
                    .range(0.0, 255.0)
                    .precision(0)
                    .size(ControlSize::Sm)
                    .on_commit(to_editor(cx, Editor::set_replace_tolerance)),
            )),
        Operation::Despeckle => body.child(field(
            "batch-speck",
            i18n::text(cx, "batch.min"),
            NumberInput::new("batch-speck", f64::from(shown.speck))
                .range(2.0, 1000.0)
                .precision(0)
                .size(ControlSize::Sm)
                .on_commit(to_editor(cx, Editor::set_speck)),
        )),
        Operation::Outline => body
            .child(field(
                "batch-colour",
                i18n::text(cx, "batch.colour"),
                swatches(shown.brush),
            ))
            .child(
                Checkbox::new("batch-corners", shown.corners)
                    .label(i18n::text(cx, "batch.corners"))
                    .on_change(to_editor(cx, Editor::set_corners)),
            ),
    };
    // Every frame is no choice while there is one.
    let every = shown.scope == Scope::All && shown.frames > 1;
    let scope = {
        let set = to_editor(cx, Editor::set_scope);
        let mut control = SegmentedControl::new("batch-scope", if every { "every" } else { "this" })
            .segment("this", i18n::text(cx, "batch.frame"), None)
            .size(ControlSize::Sm);
        if shown.frames > 1 {
            control = control.segment("every", i18n::text(cx, "batch.all"), None);
        }
        field(
            "batch-scope",
            i18n::text(cx, "batch.scope"),
            control.on_change(move |value: &SharedString, window, cx| {
                set(
                    if value.as_ref() == "every" {
                        Scope::All
                    } else {
                        Scope::Frame
                    },
                    window,
                    cx,
                )
            }),
        )
    };
    let (preview, apply) = (
        clicked(cx, Editor::toggle_preview),
        clicked(cx, Editor::apply_batch),
    );
    // What the preview says would change, once it has come back.
    let outcome = match (shown.previewing, shown.preview) {
        (true, None) => Some(i18n::text(cx, "batch.working")),
        (true, Some(preview)) => Some(if preview.set == 0 {
            i18n::text(cx, "batch.nothing")
        } else {
            i18n::text_with(cx, "batch.sets", &[("n", &preview.set.to_string())])
        }),
        _ => None,
    };
    body = body
        .child(scope)
        .child(
            h_stack()
                .gap_2()
                .child(wrap(
                    Button::new(
                        "batch-preview",
                        i18n::text(
                            cx,
                            if shown.previewing {
                                "batch.stop"
                            } else {
                                "batch.preview"
                            },
                        ),
                    )
                    .icon(if shown.previewing {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .size(ControlSize::Sm)
                    .full_width()
                    .on_click(preview),
                ))
                .child(wrap(
                    Button::new("batch-apply", i18n::text(cx, "batch.apply"))
                        .primary()
                        .size(ControlSize::Sm)
                        .full_width()
                        .on_click(apply),
                )),
        )
        .children(outcome.map(|said| Caption::new(said).text_color(subtle)));
    Panel::new(i18n::text(cx, "batch.panel"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The operation a segment of the control stands for.
fn operation_of(value: &str) -> Operation {
    match value {
        "despeckle" => Operation::Despeckle,
        "outline" => Operation::Outline,
        _ => Operation::Replace,
    }
}

/// The segment of the control that stands for the operation.
fn named(operation: Operation) -> &'static str {
    match operation {
        Operation::Replace => "replace",
        Operation::Despeckle => "despeckle",
        Operation::Outline => "outline",
    }
}

/// The brush's colour: its patch and its name.
fn swatches(colour: Colour) -> gpui::Div {
    h_stack()
        .items_center()
        .gap_2()
        .child(
            ColorSwatch::new("batch-brush", crate::app::shown(colour)).size(ControlSize::Sm),
        )
        .child(Caption::new(colour.hex()))
}

/// The colour a replace takes: its patch, which is a button putting the eyedropper in hand to read the colour off
/// the canvas, and its name.
fn replaced(shown: &Shown, cx: &mut Context<Editor>) -> AnyElement {
    let pick = tapped(cx, Editor::pick_replace_from);
    field(
        "batch-from",
        i18n::text(cx, "batch.from"),
        h_stack()
            .items_center()
            .gap_2()
            .child(
                ColorSwatch::new("batch-from", crate::app::shown(shown.from))
                    .size(ControlSize::Sm)
                    .tooltip(i18n::text(cx, "batch.pick"))
                    .on_click(move |window, cx| pick(window, cx)),
            )
            .child(Caption::new(shown.from.hex())),
    )
}

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}
