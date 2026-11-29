//! The column left of the canvas in the generating view: the model, the prompt, the canvas and how it is asked,
//! and the way to ask.

use std::{path::Path, time::Duration};

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Choice, Input, NumberInput, RadioGroup, Select},
    layout::{Panel, ScrollArea, h_stack, v_stack},
    motion::ProgressBar,
    primitives::{IconName, Tooltip},
    theme::{ActiveTheme, ControlSize},
    typography::{Caption, Ellipsis},
};
use gpui::{
    AnyElement, Context, ElementId, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::*,
};
use sprite_gen::Stage;

use super::{
    Canvas, MULTIPLE, PRESETS, Slot, Studio, Tool, chosen, clicked, clicked_in, clicked_value,
    tapped_value, to_studio,
};
use crate::{
    i18n,
    settings::{Edit, Encoder, Kind},
};

/// The column, showing `studio`.
pub fn view(studio: &mut Studio, window: &mut Window, cx: &mut Context<Studio>) -> AnyElement {
    let theme = cx.theme();
    let (danger, subtle) = (theme.colors.danger, theme.colors.fg_subtle);
    let mut column = v_stack().size_full().gap_3().p_3();
    if let Some(problem) = studio.problem.clone() {
        column = column.child(Caption::new(problem).text_color(danger));
    }
    // Without sd-cli there is nothing to ask: where it is can be said, and that is all.
    if let Tool::Missing(why) = studio.tool.clone() {
        let pick = clicked_in(cx, Studio::pick_cli);
        let path: SharedString = studio.generator.cli.as_deref().map_or_else(
            || i18n::text(cx, "gen.no_cli"),
            |path| path.display().to_string().into(),
        );
        return column
            .child(
                Panel::new(i18n::text(cx, "gen.panel_tool"))
                    .flex_none()
                    .child(
                        v_stack()
                            .gap_2()
                            .p_3()
                            .child(Caption::new(i18n::text(cx, "gen.no_tool")).text_color(danger))
                            .child(Caption::new(why).text_color(subtle))
                            .child(Caption::new(path).text_color(subtle))
                            .child(named(
                                "gen-choose-cli",
                                Button::new("gen-choose-cli", i18n::text(cx, "gen.choose_cli"))
                                    .icon(IconName::FolderOpen)
                                    .size(ControlSize::Sm)
                                    .on_click(pick),
                            )),
                    ),
            )
            .into_any_element();
    }
    // Another sd-cli than the one the view was tried against still runs; it is only said.
    if let Tool::Ready { line, other: true } = &studio.tool {
        column = column.child(
            Caption::new(i18n::text_with(cx, "gen.other_commit", &[("line", line)]))
                .text_color(subtle),
        );
    }
    // Each boxed as it is made: a view borrows the context until it is an element of its own.
    let model = model(studio, window, cx).into_any_element();
    let prompt = prompt(studio, cx).into_any_element();
    // The way to ask stands right under the prompt, where it never scrolls away; the parameters are a panel
    // that takes the room left and scrolls.
    let (ask, parameters) = asking(studio, cx);
    let ask = ask.into_any_element();
    let parameters = parameters.into_any_element();
    column
        .child(model)
        .child(prompt)
        .child(ask)
        .child(parameters)
        .into_any_element()
}

/// A thing with its name on it for the checks, which find it in the window and press it.
fn named(name: &'static str, thing: impl IntoElement) -> gpui::Div {
    div().debug_selector(move || name.into()).child(thing)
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
    precision: usize,
    what: fn(&mut Studio, f64, &mut Context<Studio>),
    cx: &mut Context<Studio>,
) -> AnyElement {
    let set = to_studio(cx, what);
    field(
        ElementId::from(id),
        i18n::text(cx, label),
        NumberInput::new(id, value)
            .range(least, most)
            .precision(precision)
            .size(ControlSize::Sm)
            .on_change(set),
    )
}

/// A duration as a line says it: in seconds, to a tenth.
fn seconds(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64())
}

/// The model asked, its files laid out or folded away, and the way to another model.
fn model(studio: &mut Studio, window: &mut Window, cx: &mut Context<Studio>) -> AnyElement {
    let busy = studio.generating();
    let mut body = v_stack().gap_2().p_3();
    // The models there are, and a new one.
    let names: Vec<Choice> = studio
        .generator
        .profiles
        .iter()
        .map(|profile| Choice::new(profile.name.clone(), SharedString::from(profile.name.clone())))
        .collect();
    let pick = chosen(cx, |studio, name, cx| studio.choose_profile(Some(name), cx));
    let add = tapped_value(cx, |studio, (), cx| studio.add_profile(cx));
    let files = clicked(cx, Studio::toggle_files);
    let (name, files_shown) = (SharedString::from(studio.profile.name.clone()), studio.files);
    body = body
        .child(
            h_stack()
                .flex_1()
                .items_center()
                .gap_2()
                .child(wrap(
                    Select::new("gen-profile", names)
                        .selected(name)
                        .size(ControlSize::Sm)
                        .disabled(busy)
                        .on_change(pick),
                ))
                .child(
                    IconButton::new("gen-add-profile", IconName::Plus)
                        .tooltip(i18n::text(cx, "gen.add_profile"))
                        .size(ControlSize::Sm)
                        .disabled(busy)
                        .on_click(move |_, window, cx| add((), window, cx)),
                ),
        )
        .child(
            Button::new(
                "gen-files",
                i18n::text(
                    cx,
                    if files_shown {
                        "gen.files_hide"
                    } else {
                        "gen.files"
                    },
                ),
            )
            .icon(IconName::FileImage)
            .variant(ButtonVariant::Ghost)
            .size(ControlSize::Sm)
            .full_width()
            .on_click(files),
        );
    if files_shown {
        let kind = chosen(cx, |studio, value, cx| {
            studio.set_kind(
                if value == "diffusion" {
                    Kind::Diffusion
                } else {
                    Kind::Checkpoint
                },
                cx,
            )
        });
        let encoders = studio.profile.text.clone();
        let diffusion = studio.profile.diffusion.clone();
        let vae = studio.profile.vae.clone();
        let vision = studio.profile.vision.clone();
        let checkpoint = studio.profile.kind == Kind::Checkpoint;
        let add_encoder = clicked(cx, Studio::add_encoder);
        body = body
            .child(file(
                Slot::Model,
                i18n::text(cx, "gen.model"),
                Some(&diffusion),
                busy,
                window,
                cx,
            ))
            .child(
                h_stack().items_center().gap_2().child(wrap(
                    Select::new(
                        "gen-kind",
                        [
                            Choice::new("checkpoint", i18n::text(cx, "gen.kind_checkpoint")),
                            Choice::new("diffusion", i18n::text(cx, "gen.kind_diffusion")),
                        ],
                    )
                    .selected(if checkpoint {
                        "checkpoint"
                    } else {
                        "diffusion"
                    })
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_change(kind),
                )),
            )
            .child(file(
                Slot::Vae,
                i18n::text(cx, "gen.vae"),
                vae.as_deref(),
                busy,
                window,
                cx,
            ));
        for (at, (encoder, path)) in encoders.iter().enumerate() {
            body = body.child(encoder_row(at, *encoder, path, busy, window, cx));
        }
        body = body
            .child(
                Button::new("gen-add-encoder", i18n::text(cx, "gen.add_encoder"))
                    .icon(IconName::Plus)
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(busy)
                    .on_click(add_encoder),
            )
            .child(file(
                Slot::Vision,
                i18n::text(cx, "gen.vision"),
                vision.as_deref(),
                busy,
                window,
                cx,
            ));
    }
    Panel::new(i18n::text(cx, "gen.panel_model"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// The number of a slot of the model, for its element's name.
fn code(slot: Slot) -> usize {
    match slot {
        Slot::Model => 0,
        Slot::Vae => 1,
        Slot::Encoder(at) => 2 + at,
        Slot::Vision => 1000,
    }
}

/// A row naming one file of the model: its label, its name, and a way to choose it.
fn file(
    slot: Slot,
    label: SharedString,
    path: Option<&Path>,
    busy: bool,
    _window: &mut Window,
    cx: &mut Context<Studio>,
) -> AnyElement {
    let pick = clicked_value(cx, Studio::pick_file_slot);
    let said: SharedString = path.map_or_else(
        || i18n::text(cx, "gen.no_file"),
        |path| {
            path.file_name()
                .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
                .into()
        },
    );
    let whole: Option<SharedString> = path.map(|path| path.display().to_string().into());
    let tip = ElementId::from(("gen-slot", code(slot)));
    h_stack()
        .items_center()
        .gap_2()
        .child(Caption::new(label).flex_none())
        .child(wrap(
            div()
                .id(tip)
                .when_some(whole, |row, whole| row.tooltip(Tooltip::text(whole)))
                .child(Ellipsis::new(said)),
        ))
        .child(
            IconButton::new(ElementId::from(("gen-pick", code(slot))), IconName::FolderOpen)
                .tooltip(i18n::text(cx, "gen.choose_file"))
                .size(ControlSize::Sm)
                .disabled(busy)
                .on_click(move |event, window, cx| pick(slot, event, window, cx)),
        )
        .into_any_element()
}

/// A row for a text encoder: which it is, its file, and a way to take it away.
fn encoder_row(
    at: usize,
    encoder: Encoder,
    path: &Path,
    busy: bool,
    window: &mut Window,
    cx: &mut Context<Studio>,
) -> AnyElement {
    let said = match encoder {
        Encoder::ClipL => "gen.encoder_clip_l",
        Encoder::ClipG => "gen.encoder_clip_g",
        Encoder::T5Xxl => "gen.encoder_t5xxl",
        Encoder::Llm => "gen.encoder_llm",
    };
    let value = match encoder {
        Encoder::ClipL => "clip_l",
        Encoder::ClipG => "clip_g",
        Encoder::T5Xxl => "t5xxl",
        Encoder::Llm => "llm",
    };
    let set = chosen(cx, move |studio, value, cx| {
        let encoder = match value {
            "clip_g" => Encoder::ClipG,
            "t5xxl" => Encoder::T5Xxl,
            "llm" => Encoder::Llm,
            _ => Encoder::ClipL,
        };
        studio.set_encoder((at, encoder), cx)
    });
    let take = tapped_value(cx, |studio, at, cx| studio.remove_encoder(at, cx));
    let file = file(
        Slot::Encoder(at),
        i18n::text(cx, said),
        Some(path),
        busy,
        window,
        cx,
    );
    v_stack()
        .gap_1()
        .child(
            h_stack()
                .flex_1()
                .items_center()
                .gap_2()
                .child(wrap(
                    Select::new(
                        ElementId::from(("gen-encoder", at)),
                        [
                            Choice::new("clip_l", i18n::text(cx, "gen.encoder_clip_l")),
                            Choice::new("clip_g", i18n::text(cx, "gen.encoder_clip_g")),
                            Choice::new("t5xxl", i18n::text(cx, "gen.encoder_t5xxl")),
                            Choice::new("llm", i18n::text(cx, "gen.encoder_llm")),
                        ],
                    )
                    .selected(value)
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_change(set),
                ))
                .child(
                    IconButton::new(ElementId::from(("gen-remove", at)), IconName::X)
                        .tooltip(i18n::text(cx, "gen.remove_encoder"))
                        .size(ControlSize::Sm)
                        .disabled(busy)
                        .on_click(move |_, window, cx| take(at, window, cx)),
                ),
        )
        .child(file)
        .into_any_element()
}

/// The prompt, and the negative prompt once it is asked for.
fn prompt(studio: &mut Studio, cx: &mut Context<Studio>) -> AnyElement {
    let prompt = studio.prompt().clone();
    let negative = studio.negative().clone();
    let open = studio.negative_open();
    let toggle = clicked(cx, Studio::toggle_negative);
    let mut body = v_stack()
        .gap_2()
        .p_3()
        .child(field(
            ElementId::from("gen-prompt"),
            i18n::text(cx, "gen.prompt"),
            Input::new(&prompt).size(ControlSize::Sm),
        ));
    if open {
        body = body.child(field(
            ElementId::from("gen-negative"),
            i18n::text(cx, "gen.negative"),
            Input::new(&negative).size(ControlSize::Sm),
        ));
    }
    body = body.child(
        Button::new(
            "gen-negative-toggle",
            i18n::text(
                cx,
                if open {
                    "gen.negative_hide"
                } else {
                    "gen.negative_show"
                },
            ),
        )
        .icon(if open {
            IconName::ChevronUp
        } else {
            IconName::ChevronDown
        })
        .variant(ButtonVariant::Ghost)
        .size(ControlSize::Sm)
        .full_width()
        .on_click(toggle),
    );
    Panel::new(i18n::text(cx, "gen.panel_prompt"))
        .flex_none()
        .child(body)
        .into_any_element()
}

/// How the picture is asked for, and asking: the way to ask with how far it has come, and the parameters.
fn asking(studio: &mut Studio, cx: &mut Context<Studio>) -> (AnyElement, AnyElement) {
    let busy = studio.generating();
    let subtle = cx.theme().colors.fg_subtle;
    let edit = chosen(cx, |studio, value, cx| {
        studio.set_edit(
            if value == "img2img" {
                Edit::Img2Img
            } else {
                Edit::Reference
            },
            cx,
        )
    });
    let canvas = chosen(cx, |studio, value, cx| {
        studio.set_canvas(
            match value {
                "frame" => Canvas::Frame,
                "preset" => Canvas::Preset(usize::MAX),
                "custom" => Canvas::Custom,
                _ => Canvas::Reference,
            },
            cx,
        )
    });
    let scale = chosen(cx, |studio, value, cx| {
        studio.set_scale(value.parse().unwrap_or(1.0), cx)
    });
    let preset = chosen(cx, |studio, value, cx| {
        studio.set_canvas(Canvas::Preset(value.parse().unwrap_or(0)), cx)
    });
    let strength = to_studio(cx, Studio::set_strength);
    let random = to_studio(cx, Studio::set_random);
    let generate = clicked(cx, Studio::generate);
    let stop = clicked(cx, Studio::stop);

    let canvas_choice = studio.canvas;
    let size = studio.canvas_size();
    let canvas_said = match canvas_choice {
        Canvas::Reference => "reference",
        Canvas::Frame => "frame",
        Canvas::Preset(_) => "preset",
        Canvas::Custom => "custom",
    };
    let img2img = studio.profile.edit == Edit::Img2Img;
    let mut body = v_stack().gap_2().p_3().child(field(
        ElementId::from("gen-edit"),
        i18n::text(cx, "gen.edit"),
        RadioGroup::new(
            "gen-edit",
            [
                Choice::new("reference", i18n::text(cx, "gen.edit_reference")),
                Choice::new("img2img", i18n::text(cx, "gen.edit_img2img")),
            ],
        )
        .selected(if img2img { "img2img" } else { "reference" })
        .on_change(edit),
    ));
    if img2img {
        let value = f64::from(studio.strength());
        body = body.child(field(
            ElementId::from("gen-strength"),
            i18n::text_with(cx, "gen.strength", &[("n", &format!("{value:.2}"))]),
            ely_core::forms::Slider::new("gen-strength", value)
                .range(0.0, 1.0)
                .step(0.05)
                .disabled(busy)
                .on_change(strength),
        ));
    }
    body = body.child(field(
        ElementId::from("gen-canvas"),
        i18n::text(cx, "gen.canvas"),
        Select::new(
            "gen-canvas",
            [
                Choice::new("reference", i18n::text(cx, "gen.canvas_reference")),
                Choice::new("frame", i18n::text(cx, "gen.canvas_frame")),
                Choice::new("preset", i18n::text(cx, "gen.canvas_preset")),
                Choice::new("custom", i18n::text(cx, "gen.canvas_custom")),
            ],
        )
        .selected(canvas_said)
        .size(ControlSize::Sm)
        .disabled(busy)
        .on_change(canvas),
    ));
    body = match canvas_choice {
        // The canvas is the size of the first picture asked of the model from.
        Canvas::Reference => {
            let said = size.map_or_else(
                || i18n::text(cx, "gen.canvas_no_reference"),
                |(w, h)| {
                    i18n::text_with(
                        cx,
                        "gen.canvas_follows",
                        &[("w", &w.to_string()), ("h", &h.to_string())],
                    )
                },
            );
            body.child(Caption::new(said).text_color(subtle))
        }
        // A whole number of times the frame's size, such that both sides are multiples sd-cli wants.
        Canvas::Frame => {
            let (frame_w, frame_h) = (studio.frame_width(), studio.frame_height());
            let scales: Vec<Choice> = studio
                .scales()
                .iter()
                .map(|scale| {
                    let said = i18n::text_with(
                        cx,
                        "gen.canvas_times",
                        &[
                            ("n", &scale.to_string()),
                            ("w", &(frame_w * *scale as i32).to_string()),
                            ("h", &(frame_h * *scale as i32).to_string()),
                        ],
                    );
                    Choice::new(scale.to_string(), said)
                })
                .collect();
            body.child(field(
                ElementId::from("gen-scale"),
                i18n::text(cx, "gen.scale"),
                Select::new("gen-scale", scales)
                    .selected(studio.scale().to_string())
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_change(scale),
            ))
        }
        Canvas::Preset(at) => {
            let presets: Vec<Choice> = PRESETS
                .iter()
                .enumerate()
                .map(|(at, (w, h))| Choice::new(at.to_string(), format!("{w} × {h}")))
                .collect();
            body.child(field(
                ElementId::from("gen-preset"),
                i18n::text(cx, "gen.preset"),
                Select::new("gen-preset", presets)
                    .selected(at.min(PRESETS.len() - 1).to_string())
                    .size(ControlSize::Sm)
                    .disabled(busy)
                    .on_change(preset),
            ))
        }
        // Said by hand, each side a multiple sd-cli wants.
        Canvas::Custom => body.child(
            h_stack()
                .flex_1()
                .gap_2()
                .child(wrap(number(
                    "gen-width",
                    "gen.width",
                    f64::from(studio.size().0),
                    f64::from(MULTIPLE),
                    2048.0,
                    0,
                    Studio::set_width,
                    cx,
                )))
                .child(wrap(number(
                    "gen-height",
                    "gen.height",
                    f64::from(studio.size().1),
                    f64::from(MULTIPLE),
                    2048.0,
                    0,
                    Studio::set_height,
                    cx,
                ))),
        ),
    };
    let random_seed = studio.seed().is_none();
    body = body
        .child(
            h_stack()
                .flex_1()
                .gap_2()
                .child(wrap(number(
                    "gen-steps",
                    "gen.steps",
                    f64::from(studio.steps()),
                    1.0,
                    150.0,
                    0,
                    Studio::set_steps,
                    cx,
                )))
                .child(wrap(number(
                    "gen-cfg",
                    "gen.cfg",
                    f64::from(studio.cfg()),
                    0.0,
                    30.0,
                    1,
                    Studio::set_cfg,
                    cx,
                ))),
        )
        .child(
            h_stack()
                .flex_1()
                .items_end()
                .gap_2()
                .child(wrap(number(
                    "gen-seed",
                    "gen.seed",
                    studio.seed().map_or(0.0, |seed| seed as f64),
                    -9_007_199_254_740_992.0,
                    9_007_199_254_740_992.0,
                    0,
                    Studio::set_seed,
                    cx,
                )))
                .child(
                    ely_core::forms::Checkbox::new("gen-random-seed", random_seed)
                        .label(i18n::text(cx, "gen.random_seed"))
                        .on_change(random),
                ),
        )
        .child(number(
            "gen-count",
            "gen.count",
            f64::from(studio.count()),
            1.0,
            4.0,
            0,
            Studio::set_count,
            cx,
        ))
        // The graphics card is sd-cli's to plan, all of it, unless some is kept from it or the decoding is cut into
        // tiles: both are for when the card runs out.
        .child(number(
            "gen-reserve",
            "gen.reserve",
            f64::from(studio.generator.reserve),
            0.0,
            4.0,
            1,
            Studio::set_reserve,
            cx,
        ))
        .child(
            ely_core::forms::Checkbox::new("gen-tiling", studio.generator.vae_tiling)
                .label(i18n::text(cx, "gen.tiling"))
                .on_change(to_studio(cx, Studio::set_tiling)),
        )
        .child(Caption::new(i18n::text(cx, "gen.tiling_hint")).text_color(subtle));
    // The way to ask, and how far it has come, stand under the parameters and never scroll away.
    let ask = if busy {
        named(
            "gen-stop",
            Button::new("gen-stop", i18n::text(cx, "gen.stop"))
                .icon(IconName::Square)
                .size(ControlSize::Sm)
                .full_width()
                .on_click(stop),
        )
        .into_any_element()
    } else {
        named(
            "gen-generate",
            Button::new("gen-generate", i18n::text(cx, "gen.generate"))
                .icon(IconName::Sparkles)
                .primary()
                .size(ControlSize::Sm)
                .full_width()
                .on_click(generate),
        )
        .into_any_element()
    };
    let mut ask = v_stack().flex_none().gap_2().child(ask);
    if let Some(progress) = progress(studio, cx) {
        ask = ask.child(progress);
    }
    // That the pictures are asked for again, the card having run out, or that they came so.
    if let Some(note) = studio.note() {
        ask = ask.child(Caption::new(note).text_color(subtle));
    }
    if let Some(dir) = studio.failed() {
        ask = ask.child(
            Caption::new(i18n::text_with(
                cx,
                "gen.failed_dir",
                &[("path", &dir.display().to_string())],
            ))
            .text_color(subtle),
        );
    }
    let parameters = Panel::new(i18n::text(cx, "gen.panel_parameters"))
        .flex_1()
        .min_h_0()
        .child(ScrollArea::new("gen-asking-scroll").vertical().child(body))
        .into_any_element();
    (ask.into_any_element(), parameters)
}

/// How far the generation under way has come: the stage, the steps, the time, and a bar.
fn progress(studio: &Studio, cx: &Context<Studio>) -> Option<AnyElement> {
    let progress = studio.progress.as_ref()?;
    let stage = match progress.stage {
        Stage::Loading => "gen.stage_loading",
        Stage::Sampling => "gen.stage_sampling",
        Stage::Decoding => "gen.stage_decoding",
    };
    let mut said = i18n::text(cx, stage).to_string();
    let bar = match progress.step {
        Some((done, total, eta)) => {
            said.push_str(" · ");
            said.push_str(&i18n::text_with(
                cx,
                "gen.step",
                &[("done", &done.to_string()), ("total", &total.to_string())],
            ));
            if let Some(eta) = eta {
                said.push_str(" · ");
                said.push_str(&i18n::text_with(cx, "gen.eta", &[("n", &seconds(eta))]));
            }
            let part = if total == 0 {
                0.0
            } else {
                (f64::from(done) / f64::from(total)).clamp(0.0, 1.0) as f32
            };
            ProgressBar::new("gen-progress", part).into_any_element()
        }
        // No step known yet: the bar sweeps.
        None => ProgressBar::indeterminate("gen-progress").into_any_element(),
    };
    let elapsed = cx
        .background_executor()
        .now()
        .duration_since(progress.since);
    said.push_str(" · ");
    said.push_str(&i18n::text_with(
        cx,
        "gen.elapsed",
        &[("n", &seconds(elapsed))],
    ));
    Some(
        v_stack()
            .gap_2()
            .child(Caption::new(said))
            .child(bar)
            .into_any_element(),
    )
}
