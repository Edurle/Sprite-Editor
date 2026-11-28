//! The panel that says how the slices are written out, and writes them.

use ely_core::{
    buttons::Button,
    forms::{Choice, Input, RadioGroup, TextInput},
    layout::{Panel, h_stack, v_stack},
    primitives::IconName,
    theme::ControlSize,
    typography::Ellipsis,
};
use gpui::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*,
};
use sprite_core::FrameSize;

use super::{clicked_in, to_editor};
use crate::{app::Editor, i18n};

/// What the panel shows.
pub struct Shown {
    pub size: FrameSize,
    pub slices: usize,
    /// How many frames the document holds.
    pub frames: usize,
    /// Whether a frame is on show, to be saved on its own.
    pub frame: bool,
    /// Whether an animation is on show, to be written as a GIF and as a strip.
    pub animation: bool,
    /// Whether something is being written, which keeps anything else from being.
    pub busy: bool,
    /// Why the names would not do, when they would not.
    pub problem: Option<SharedString>,
    /// The folder written to last time.
    pub dir: Option<SharedString>,
    /// Whether there is something to write and it can be.
    pub ready: bool,
}

/// The export panel, showing `shown`; `template` is the field the file names are written by.
pub fn view(
    shown: &Shown,
    template: &Entity<TextInput>,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let size = {
        let set = to_editor(cx, Editor::set_trim);
        RadioGroup::new(
            "export-size",
            [
                Choice::new("keep", i18n::text(cx, "export.keep_frame")),
                Choice::new("trim", i18n::text(cx, "export.trim")),
            ],
        )
        .selected(if shown.size == FrameSize::Trim {
            "trim"
        } else {
            "keep"
        })
        .on_change(move |value: &SharedString, window, cx| {
            set(value.as_ref() == "trim", window, cx)
        })
    };
    let names =
        ely_core::forms::FormField::new("export-template", i18n::text(cx, "export.template"))
            .child(
                Input::new(template)
                    .size(ControlSize::Sm)
                    .invalid(shown.problem.is_some()),
            )
            .when_some(shown.problem.clone(), |field, problem| field.error(problem));
    let folder = shown
        .dir
        .clone()
        .unwrap_or_else(|| i18n::text(cx, "export.no_folder"));

    let body = v_stack()
        .gap_2()
        .p_3()
        .child(field("export-size", i18n::text(cx, "export.size"), size))
        .child(names)
        .child(field(
            "export-dir",
            i18n::text(cx, "export.directory"),
            h_stack()
                .gap_2()
                .child(div().flex_1().min_w_0().child(Ellipsis::new(folder)))
                .child(
                    Button::new("export-choose", i18n::text(cx, "export.choose"))
                        .size(ControlSize::Sm)
                        .on_click(clicked_in(cx, Editor::choose_folder)),
                ),
        ))
        .child(
            Button::new(
                "export-run",
                i18n::text_with(cx, "export.button", &[("n", &shown.slices.to_string())]),
            )
            .primary()
            .size(ControlSize::Sm)
            .full_width()
            .disabled(!shown.ready)
            .on_click(clicked_in(cx, Editor::export)),
        )
        // The animation on show goes to the same folder too, as it stands.
        .when(shown.animation, |body| {
            body.child(pair(
                Button::new("export-gif", i18n::text(cx, "anim.gif"))
                    .icon(IconName::Video)
                    .size(ControlSize::Sm)
                    .disabled(shown.busy)
                    .on_click(clicked_in(cx, Editor::save_gif)),
                Button::new("export-strip", i18n::text(cx, "anim.strip"))
                    .icon(IconName::Rows2)
                    .size(ControlSize::Sm)
                    .disabled(shown.busy)
                    .on_click(clicked_in(cx, Editor::save_strip)),
            ))
        })
        // The frames go to the same folder, by their names.
        .when(shown.frame, |body| {
            body.child(
                Button::new("export-frame", i18n::text(cx, "export.save_frame"))
                    .icon(IconName::Save)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(shown.busy)
                    .on_click(clicked_in(cx, Editor::save_frame)),
            )
        })
        .when(shown.frames > 0, |body| {
            body.child(
                Button::new(
                    "export-frames",
                    i18n::text_with(cx, "export.save_frames", &[("n", &shown.frames.to_string())]),
                )
                .icon(IconName::Save)
                .size(ControlSize::Sm)
                .full_width()
                .disabled(shown.busy)
                .on_click(clicked_in(cx, Editor::save_frames)),
            )
        });
    Panel::new(i18n::text(cx, "panel.export"))
        .flex_none()
        .child(body)
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}

/// Two things side by side, each with its share of the width.
fn pair(first: impl IntoElement, second: impl IntoElement) -> gpui::Div {
    h_stack()
        .gap_2()
        .child(div().flex_1().min_w_0().child(first))
        .child(div().flex_1().min_w_0().child(second))
}
