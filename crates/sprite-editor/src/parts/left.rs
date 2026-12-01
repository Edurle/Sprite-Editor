//! The column left of the canvas in the parts view: the model, the move and what it is said with, the way to
//! ask, and what is done with no model.

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::{Checkbox, Choice, Input, NumberInput, RadioGroup, Select},
    layout::{Panel, ScrollArea, h_stack, v_stack},
    typography::Caption,
    theme::{ActiveTheme, ControlSize},
};
use gpui::{
    AnyElement, App, Context, ElementId, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*,
};
use sprite_ai::Stage;

use super::{Move, Parts, Wear, chosen, clicked, to_parts};
use crate::i18n;

/// The column, showing `parts`.
pub fn view(parts: &mut Parts, _window: &mut Window, cx: &mut Context<Parts>) -> AnyElement {
    let theme = cx.theme();
    let (danger, subtle) = (theme.colors.danger, theme.colors.fg_subtle);
    let mut column = v_stack().size_full().gap_3().p_3();
    if let Some(problem) = parts.problem() {
        column = column.child(Caption::new(problem).text_color(danger));
    }
    // What was wrong in the folder's models file is said at the very top, a line each; what was wrong was left
    // out of the catalogue and the rest stands.
    for fault in parts.faults() {
        column = column.child(
            Caption::new(i18n::text_with(cx, "ai.file_fault", &[("fault", fault)])).text_color(subtle),
        );
    }
    // Each boxed as it is made: a view borrows the context until it is an element of its own.
    let model = model(parts, cx).into_any_element();
    let moving = moving(parts, cx).into_any_element();
    let prompt = prompt(parts, cx).into_any_element();
    let ask = asking(parts, cx).into_any_element();
    let pixel = without_model(parts, cx).into_any_element();
    // The way to ask stands under the model, where it never scrolls away; the move and the prompt scroll.
    let scrolling = v_stack().size_full().gap_3().child(moving).child(prompt).child(pixel);
    column
        .child(model)
        .child(ask)
        .child(ScrollArea::new("parts-left-scroll").child(scrolling))
        .into_any_element()
}

/// A thing with its name on it for the checks, which find it in the window and press it.
fn named(name: &'static str, thing: impl IntoElement) -> gpui::Div {
    div().debug_selector(move || name.into()).child(thing)
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}

/// The model asked: of the list of those that keep the place of what they draw, the settings' first and then
/// the services'; a service's with where its key comes from.
fn model(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let busy = parts.asking_now();
    let mut body = v_stack().gap_2().p_3();
    // One that cannot do the move in hand is shown with that said, and is no pick until the move changes; one
    // that cannot be asked now, with what it is waiting for.
    let choices: Vec<Choice> = parts
        .offered_all(cx)
        .into_iter()
        .map(|offered| {
            let choice = Choice::new(offered.id.clone(), offered.name.clone());
            match offered.lacking {
                Some(lacking) => choice.note(lacking).disabled(),
                None if !offered.can => choice.note(i18n::text(cx, "parts.cannot_move")).disabled(),
                None => choice,
            }
        })
        .collect();
    let pick = chosen(cx, |parts, id, cx| parts.choose_model(id, cx));
    body = body.child(named(
        "parts-model",
        Select::new("parts-model", choices)
            .selected(SharedString::from(parts.model_id().to_owned()))
            .size(ControlSize::Sm)
            .disabled(busy)
            .on_change(pick),
    ));
    if let Some(model) = parts.model().filter(|model| !model.is_local()).cloned() {
        // What the probes found of it, for whoever chooses: about how long.
        if model.typical > 0 {
            body = body.child(
                Caption::new(i18n::text_with(cx, "ai.typical", &[("n", &model.typical.to_string())])).text_color(subtle),
            );
        }
        body = body.child(Caption::new(i18n::text(cx, "ai.online_hint")).text_color(subtle));
        // The key: typed where it is not shown, and said at once; where it comes from is said under it.
        if let Some(state) = parts.key_state(cx) {
            let key = parts.key_input().clone();
            body = body
                .child(named(
                    "parts-key",
                    field(
                        "parts-key",
                        i18n::text(cx, "ai.key"),
                        Input::new(&key).size(ControlSize::Sm),
                    ),
                ))
                .child(Caption::new(state).text_color(subtle));
        }
    }
    // What the model is shown of the picture, said once a move asks one.
    if parts.moving().task().is_some() {
        body = body.child(Caption::new(i18n::text(cx, "parts.solid_shown")).text_color(subtle));
    }
    if let Some(missing) = parts.model().and_then(|model| parts.catalog_missing(model)) {
        body = body.child(Caption::new(super::studio::lacking_of(&missing, cx)).text_color(danger_of(cx)));
    }
    Panel::new(i18n::text(cx, "parts.panel_model"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The theme's danger colour, for a line that says what went wrong.
fn danger_of(cx: &App) -> gpui::Hsla {
    cx.theme().colors.danger
}

/// The words of a move's line in the list.
fn move_key(move_: Move) -> &'static str {
    match move_ {
        Move::Keep => "parts.move_keep",
        Move::Body => "parts.move_body",
        Move::Circle => "parts.move_circle",
        Move::Erase => "parts.move_erase",
        Move::Fill => "parts.move_fill",
        Move::Split => "parts.move_split",
        Move::Decompose => "parts.move_decompose",
        Move::Batch => "parts.move_batch",
    }
}

/// What the view says of how a move hands the region to the model.
fn move_hint(moving: Move) -> &'static str {
    match moving {
        Move::Circle => "parts.circle_hint",
        Move::Erase => "parts.erase_hint",
        Move::Fill => "parts.fill_hint",
        _ => "parts.split_hint",
    }
}

/// The move in hand, and what it is said with.
fn moving(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let busy = parts.asking_now();
    let choices = Move::ALL
        .into_iter()
        .map(|move_| Choice::new(move_.key(), i18n::text(cx, move_key(move_))))
        .collect::<Vec<_>>();
    let pick = chosen(cx, |parts, key, cx| parts.set_moving(Move::of(key), cx));
    let moving = parts.moving();
    let mut body = v_stack().gap_2().p_3().child(named(
        "parts-move",
        Select::new("parts-move", choices)
            .selected(moving.key())
            .size(ControlSize::Sm)
            .disabled(busy)
            .on_change(pick),
    ));
    if moving.wants_region() {
        body = body.child(Caption::new(i18n::text(cx, move_hint(moving))).text_color(subtle));
    }
    if moving.wants_layer() {
        body = body.child(Caption::new(i18n::text(cx, "parts.on_layer_in_hand")).text_color(subtle));
    }
    if moving.wants_thing() {
        let thing = parts.thing().clone();
        body = body.child(named(
            "parts-thing",
            field(
                "parts-thing",
                i18n::text(cx, if moving == Move::Erase { "parts.occluder" } else { "parts.thing" }),
                Input::new(&thing).size(ControlSize::Sm),
            ),
        ));
    }
    if matches!(moving, Move::Keep | Move::Body) {
        let remove = parts.remove().clone();
        body = body.child(field(
            "parts-remove",
            i18n::text(cx, "parts.remove"),
            Input::new(&remove).size(ControlSize::Sm),
        ));
    }
    if moving == Move::Erase && parts.is_online() {
        let behind = parts.behind().clone();
        body = body.child(field(
            "parts-behind",
            i18n::text(cx, "parts.behind"),
            Input::new(&behind).size(ControlSize::Sm),
        ));
    }
    if moving == Move::Fill {
        let into = parts.fill_with().clone();
        let toggle = to_parts(cx, |parts, on: bool, cx| parts.set_turned(on, cx));
        body = body
            .child(field(
                "parts-into",
                i18n::text(cx, "parts.into"),
                Input::new(&into).size(ControlSize::Sm),
            ))
            .child(
                Checkbox::new("parts-turned", parts.turned())
                    .label(i18n::text(cx, "parts.turned"))
                    .disabled(busy)
                    .on_change(toggle),
            );
    }
    if moving == Move::Body {
        let wear = to_parts(cx, |parts, briefs: bool, cx| {
            parts.set_wear(if briefs { Wear::Briefs } else { Wear::Bikini }, cx)
        });
        body = body
            .child(
                RadioGroup::new(
                    "parts-wear",
                    [
                        Choice::new("bikini", i18n::text(cx, "parts.wear_bikini")),
                        Choice::new("briefs", i18n::text(cx, "parts.wear_briefs")),
                    ],
                )
                .selected(match parts.wear {
                    Wear::Briefs => "briefs",
                    Wear::Bikini => "bikini",
                })
                .on_change(move |value: &SharedString, window, cx| wear(value == "briefs", window, cx)),
            )
            .child(Caption::new(i18n::text(cx, "parts.wear_fixed")).text_color(subtle));
    }
    if moving == Move::Batch {
        let names = parts.names().clone();
        let said = i18n::text_with(cx, "parts.names_count", &[("n", &parts.askings(cx).to_string())]);
        body = body
            .child(field(
                "parts-names",
                i18n::text(cx, "parts.names"),
                Input::new(&names).size(ControlSize::Sm),
            ))
            .child(Caption::new(said).text_color(subtle));
    }
    Panel::new(i18n::text(cx, "parts.panel_move"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The prompt: made from the move's sentence, and changed by hand if the move lets it.
fn prompt(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let busy = parts.asking_now();
    let prompt = parts.prompt().clone();
    // The body's sentence says the clothing, and is not changed.
    let fixed = parts.moving() == Move::Body;
    let control = Input::new(&prompt).size(ControlSize::Sm);
    let mut body = v_stack().gap_2().p_3().child(named("parts-prompt", control));
    if fixed {
        body = body.child(Caption::new(i18n::text(cx, "parts.wear_fixed")).text_color(subtle));
    } else if parts.prompt_edited() {
        body = body.child(
            Button::new("parts-by-sentence", i18n::text(cx, "parts.by_sentence"))
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .disabled(busy)
                .on_click(clicked(cx, |parts, cx| parts.prompt_from_sentence(cx))),
        );
    }
    Panel::new(i18n::text(cx, "parts.panel_prompt"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The way to ask: the button, how many askings the move takes, and how far the asking is.
fn asking(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let subtle = cx.theme().colors.fg_subtle;
    let busy = parts.asking_now();
    let askings = parts.askings(cx);
    let said_again = parts.said_askings();
    let label = if busy {
        "parts.stop"
    } else if let Some(n) = said_again.filter(|n| *n > 1 && *n == askings) {
        let _ = n;
        "parts.confirm"
    } else if parts.moving() == Move::Split {
        "parts.do_split"
    } else {
        "parts.do"
    };
    let go = clicked(cx, |parts, cx| {
        if parts.asking_now() {
            parts.stop(cx);
        } else {
            parts.go(cx);
        }
    });
    let mut body = v_stack().gap_2().p_3().child(named(
        "parts-go",
        Button::new("parts-go", i18n::text(cx, label))
            .size(ControlSize::Sm)
            .full_width()
            .on_click(go),
    ));
    // What costs money is said to cost it: how many askings the move takes, and that they are gone on with.
    if askings > 1 && !busy {
        let said = match said_again {
            Some(n) if n == askings => i18n::text_with(cx, "parts.confirm_askings", &[("n", &askings.to_string())]),
            _ => i18n::text_with(cx, "parts.askings", &[("n", &askings.to_string())]),
        };
        body = body.child(Caption::new(said).text_color(subtle));
    }
    if let Some((stage, asking, since)) = parts.progress() {
        let elapsed = i18n::text_with(cx, "gen.elapsed", &[("n", &since.elapsed().as_secs().to_string())]);
        let line = match asking {
            Some((at, total)) => format!(
                "{} · {elapsed}",
                i18n::text_with(cx, "parts.asking_n", &[("at", &at.to_string()), ("total", &total.to_string())])
            )
            .into(),
            None => elapsed,
        };
        body = body
            .child(Caption::new(line).text_color(subtle))
            .child(Caption::new(i18n::text(cx, stage_key(stage))).text_color(subtle));
    }
    if let Some(note) = parts.note() {
        body = body.child(Caption::new(note).text_color(subtle));
    }
    for said in parts.notes() {
        body = body.child(Caption::new(said.clone()).text_color(subtle));
    }
    if let Some(dir) = parts.failed() {
        body = body.child(
            Caption::new(i18n::text_with(cx, "gen.failed_dir", &[("path", &dir.display().to_string())]))
                .text_color(subtle),
        );
    }
    body.into_any_element()
}

/// The words of a stage.
fn stage_key(stage: Stage) -> &'static str {
    match stage {
        Stage::Loading => "gen.stage_loading",
        Stage::Working => "gen.stage_sampling",
        Stage::Decoding => "gen.stage_decoding",
        Stage::Downloading => "ai.stage_downloading",
    }
}

/// What is done with no model, to the layer in hand or the stack.
fn without_model(parts: &mut Parts, cx: &mut Context<Parts>) -> AnyElement {
    let busy = parts.asking_now();
    let no_layer = busy || parts.hand().is_none();
    let body = v_stack().gap_2().p_3().child(
        h_stack()
            .flex_wrap()
            .gap_2()
            .child(
                Button::new("parts-recolour", i18n::text(cx, "parts.recolour"))
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_click(clicked(cx, |parts, cx| parts.recolour(cx))),
            )
            .child(
                Button::new("parts-one-bit", i18n::text(cx, "parts.one_bit"))
                    .size(ControlSize::Sm)
                    .disabled(no_layer)
                    .on_click(clicked(cx, |parts, cx| parts.one_bit(cx))),
            )
            .child(
                Button::new("parts-merge", i18n::text(cx, "parts.merge"))
                    .size(ControlSize::Sm)
                    .disabled(no_layer)
                    .on_click(clicked(cx, |parts, cx| parts.merge_down(cx))),
            )
            .child(
                Button::new("parts-delete", i18n::text(cx, "parts.delete_layer"))
                    .size(ControlSize::Sm)
                    .disabled(no_layer)
                    .on_click(clicked(cx, |parts, cx| parts.delete_in_hand(cx))),
            ),
    );
    Panel::new(i18n::text(cx, "parts.panel_pixels"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// A number that can be typed, telling the view as it changes; for the right column's few.
pub(super) fn number(
    id: &'static str,
    label: &str,
    value: f64,
    least: f64,
    most: f64,
    what: fn(&mut Parts, f64, &mut Context<Parts>),
    cx: &mut Context<Parts>,
) -> AnyElement {
    let set = to_parts(cx, what);
    field(
        id,
        i18n::text(cx, label),
        NumberInput::new(id, value)
            .range(least, most)
            .precision(0)
            .size(ControlSize::Sm)
            .on_change(set),
    )
}
