//! The panel of the animation on show: its name, the way through its moments, whether it repeats, and what can
//! be done to the moment on show.

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Input, NumberInput, Switch, TextInput},
    layout::{Panel, h_stack, v_stack},
    primitives::IconName,
    theme::ControlSize,
    typography::Caption,
};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div};

use super::{clicked, clicked_in, to_editor};
use crate::{app::Editor, i18n};

/// What the panel shows.
pub struct Shown<'a> {
    /// The field the animation's name is typed into.
    pub name: &'a Entity<TextInput>,
    /// Which moment is on show, and how many there are.
    pub at: usize,
    pub count: usize,
    /// How long the whole animation takes, and the moment on show.
    pub total_ms: u32,
    pub ms: u32,
    pub repeat: bool,
    pub playing: bool,
    /// Whether the animation can be written just now: nothing is being written.
    pub can_save: bool,
}

/// The animation panel, showing `shown`.
pub fn view(shown: &Shown, cx: &mut Context<Editor>) -> impl IntoElement {
    let (first, back, play, on, last) = (
        clicked(cx, Editor::first_moment),
        clicked(cx, Editor::previous_moment),
        clicked(cx, Editor::toggle_play),
        clicked(cx, Editor::next_moment),
        clicked(cx, Editor::last_moment),
    );
    let (earlier, later) = (
        clicked(cx, Editor::earlier_moment),
        clicked(cx, Editor::later_moment),
    );
    let at = shown.at;
    let count = shown.count;
    let body = v_stack()
        .gap_2()
        .p_3()
        .child(field(
            "animation-name",
            i18n::text(cx, "anim.name"),
            Input::new(shown.name).size(ControlSize::Sm),
        ))
        .child(
            h_stack()
                .gap_1()
                .child(wrap(
                    IconButton::new("animation-first", IconName::SkipBack)
                        .tooltip(i18n::text(cx, "anim.first"))
                        .size(ControlSize::Sm)
                        .on_click(first),
                ))
                .child(wrap(
                    IconButton::new("animation-back", IconName::ChevronLeft)
                        .tooltip(i18n::text(cx, "anim.prev"))
                        .size(ControlSize::Sm)
                        .on_click(back),
                ))
                .child(wrap(
                    IconButton::new(
                        "animation-play",
                        if shown.playing {
                            IconName::Pause
                        } else {
                            IconName::Play
                        },
                    )
                    .tooltip(i18n::text(
                        cx,
                        if shown.playing {
                            "anim.pause"
                        } else {
                            "anim.play"
                        },
                    ))
                    .size(ControlSize::Sm)
                    .on_click(play),
                ))
                .child(wrap(
                    IconButton::new("animation-on", IconName::ChevronRight)
                        .tooltip(i18n::text(cx, "anim.next"))
                        .size(ControlSize::Sm)
                        .on_click(on),
                ))
                .child(wrap(
                    IconButton::new("animation-last", IconName::SkipForward)
                        .tooltip(i18n::text(cx, "anim.last"))
                        .size(ControlSize::Sm)
                        .on_click(last),
                )),
        )
        .child(
            h_stack()
                .justify_between()
                .items_center()
                .child(
                    h_stack()
                        .gap_3()
                        .child(Caption::new(i18n::text_with(
                            cx,
                            "anim.position",
                            &[("at", &(at + 1).to_string()), ("n", &count.to_string())],
                        )))
                        .child(Caption::new(i18n::text_with(
                            cx,
                            "anim.length",
                            &[("ms", &shown.total_ms.to_string())],
                        ))),
                )
                .child(
                    Switch::new("animation-repeat", shown.repeat)
                        .label(i18n::text(cx, "anim.repeat"))
                        .on_change(to_editor(cx, Editor::set_repeating)),
                ),
        )
        .child(field(
            "animation-ms",
            i18n::text(cx, "anim.ms"),
            NumberInput::new("animation-ms", f64::from(shown.ms))
                .range(10.0, 60_000.0)
                .step(10.0)
                .precision(0)
                .suffix("ms")
                .size(ControlSize::Sm)
                .on_commit(to_editor(cx, Editor::set_moment_ms)),
        ))
        .child(pair(
            Button::new("animation-earlier", i18n::text(cx, "anim.earlier"))
                .icon(IconName::ArrowLeft)
                .size(ControlSize::Sm)
                .disabled(at == 0)
                .on_click(earlier),
            Button::new("animation-later", i18n::text(cx, "anim.later"))
                .icon(IconName::ArrowRight)
                .size(ControlSize::Sm)
                .disabled(at + 1 >= count)
                .on_click(later),
        ))
        .child(pair(
            Button::new("animation-copy", i18n::text(cx, "anim.duplicate"))
                .icon(IconName::Copy)
                .size(ControlSize::Sm)
                .on_click(clicked(cx, Editor::duplicate_moment)),
            Button::new("animation-remove", i18n::text(cx, "anim.remove"))
                .icon(IconName::Trash2)
                .variant(ButtonVariant::Danger)
                .size(ControlSize::Sm)
                .disabled(count < 2)
                .on_click(clicked(cx, Editor::remove_moment)),
        ))
        // The animation as it stands, written to the folder the slices go to: as a GIF, or as a strip.
        .child(pair(
            Button::new("animation-gif", i18n::text(cx, "anim.gif"))
                .icon(IconName::Video)
                .size(ControlSize::Sm)
                .disabled(!shown.can_save)
                .on_click(clicked_in(cx, Editor::save_gif)),
            Button::new("animation-strip", i18n::text(cx, "anim.strip"))
                .icon(IconName::Rows2)
                .size(ControlSize::Sm)
                .disabled(!shown.can_save)
                .on_click(clicked_in(cx, Editor::save_strip)),
        ));
    Panel::new(i18n::text(cx, "anim.panel"))
        .flex_none()
        .child(body)
}

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

/// Two things side by side, each with its share of the width.
fn pair(first: impl IntoElement, second: impl IntoElement) -> gpui::Div {
    h_stack().gap_2().child(wrap(first)).child(wrap(second))
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}
