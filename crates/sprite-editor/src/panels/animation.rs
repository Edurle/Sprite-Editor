//! The panel of the animation on show: its name, the way through its moments, whether it repeats, and what can
//! be done to the moment on show.

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Input, NumberInput, TextInput},
    layout::{Panel, h_stack, v_stack},
    primitives::{IconName, Tooltip},
    theme::ControlSize,
};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div, prelude::*};

use super::{clicked, clicked_in, clicked_value, to_editor};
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
    /// How far the frame of the moment on show is carried from where it would stand with no offset: right and
    /// down.
    pub offset: (i32, i32),
    pub repeat: bool,
    pub playing: bool,
    /// Whether the animation can be written just now: nothing is being written.
    pub can_save: bool,
}

/// The animation panel, showing `shown`.
///
/// The column it stands in is full to its last pixel, the timeline above taking what is left: every row here is
/// a row the timeline goes without, so there are as few as can be, each as short as it can be.
pub fn view(shown: &Shown, cx: &mut Context<Editor>) -> impl IntoElement {
    let (first, back, play, on, last) = (
        clicked(cx, Editor::first_moment),
        clicked(cx, Editor::previous_moment),
        clicked(cx, Editor::toggle_play),
        clicked(cx, Editor::next_moment),
        clicked(cx, Editor::last_moment),
    );
    let (earlier, later, repeating) = (
        clicked(cx, Editor::earlier_moment),
        clicked(cx, Editor::later_moment),
        clicked_value(cx, Editor::set_repeating),
    );
    let (at, count, repeats) = (shown.at, shown.count, shown.repeat);
    let body = v_stack()
        .gap_1p5()
        .p_3()
        .child(field(
            "animation-name",
            i18n::text(cx, "anim.name"),
            Input::new(shown.name).size(ControlSize::Sm),
        ))
        // The way through it, and at the end whether the first moment follows the last: a toggle, marked
        // while on.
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
                ))
                .child(wrap(
                    IconButton::new("animation-repeat", IconName::Repeat)
                        .tooltip(i18n::text(cx, "anim.repeat"))
                        .variant(if repeats {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .size(ControlSize::Sm)
                        .on_click(move |event, window, cx| repeating(!repeats, event, window, cx)),
                )),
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
        // How far the frame of the moment on show is carried from where it would stand: right and down. Two
        // numbers in one row, with no labels over them: each says what it is while the pointer is over it.
        .child(
            h_stack()
                .w_full()
                .gap_2()
                .child(wrap(offset(
                    "animation-offset-x",
                    "X",
                    "anim.offset_x",
                    shown.offset.0,
                    Editor::set_offset_x,
                    cx,
                )))
                .child(wrap(offset(
                    "animation-offset-y",
                    "Y",
                    "anim.offset_y",
                    shown.offset.1,
                    Editor::set_offset_y,
                    cx,
                ))),
        )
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
    // The title says how long the whole takes, which the panel's rows have no room to say.
    Panel::new(i18n::text_with(
        cx,
        "anim.panel",
        &[("ms", &shown.total_ms.to_string())],
    ))
    .flex_none()
    .child(body)
}

/// One of the two offsets of the frame on show: a number from -255 to 255 with `axis` before it, and what
/// `tip` says while the pointer is over it.
fn offset(
    id: &'static str,
    axis: &'static str,
    tip: &'static str,
    value: i32,
    what: fn(&mut Editor, f64, &mut Context<Editor>),
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    div()
        .id(id)
        .tooltip(Tooltip::text(i18n::text(cx, tip)))
        .child(
            NumberInput::new(id, f64::from(value))
                .range(-255.0, 255.0)
                .step(1.0)
                .precision(0)
                .prefix(axis)
                .size(ControlSize::Sm)
                .on_commit(to_editor(cx, what)),
        )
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
