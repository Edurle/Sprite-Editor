//! The panel that says how the slices are written out, and writes them.

use std::rc::Rc;

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    forms::{Choice, Input, RadioGroup, TextInput},
    layout::{Panel, h_stack, v_stack},
    menus::{Menu, MenuItem, menu_under},
    primitives::IconName,
    theme::ControlSize,
    typography::Ellipsis,
};
use gpui::{
    AnyElement, App, ClickEvent, Context, ElementId, Entity, IntoElement, ParentElement, SharedString, Styled,
    Window, div, prelude::*,
};
use sprite_core::FrameSize;

use super::{clicked_in, to_editor};
use crate::{app::Editor, i18n};

/// The widths an atlas can be packed to, from the chevron by the button that packs one.
const WIDTHS: [u16; 5] = [256, 512, 1024, 2048, 4096];

/// What the panel shows.
pub struct Shown {
    pub size: FrameSize,
    pub slices: usize,
    /// How many frames the document holds.
    pub frames: usize,
    /// Whether a frame is on show, to be saved on its own.
    pub frame: bool,
    /// Whether something is being written, which keeps anything else from being.
    pub busy: bool,
    /// Why the names would not do, when they would not.
    pub problem: Option<SharedString>,
    /// The folder written to last time.
    pub dir: Option<SharedString>,
    /// Whether there is something to write and it can be.
    pub ready: bool,
    /// How wide an atlas is packed.
    pub atlas: i32,
    /// Whether the frames can be packed just now: there are some, and nothing is being written.
    pub pack: bool,
}

/// The export panel, showing `shown`; `template` is the field the file names are written by.
pub fn view(
    shown: &Shown,
    template: &Entity<TextInput>,
    window: &mut Window,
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
        // The slices written out, and beside them the frames packed into one atlas. Both go to the folder above,
        // and take as little room as one button: a row more here is a row less for the list of slices.
        .child(
            h_stack()
                .flex_1()
                .gap_2()
                .child(wrap(
                    Button::new(
                        "export-run",
                        i18n::text_with(cx, "export.button", &[("n", &shown.slices.to_string())]),
                    )
                    .primary()
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(!shown.ready)
                    .on_click(clicked_in(cx, Editor::export)),
                ))
                .child(packing(shown, window, cx)),
        )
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

/// A thing with its share of the width.
fn wrap(thing: impl IntoElement) -> gpui::Div {
    div().flex_1().min_w_0().child(thing)
}

/// The frames packed into an atlas, as wide as the chevron beside the button lets one choose.
fn packing(shown: &Shown, window: &mut Window, cx: &mut Context<Editor>) -> AnyElement {
    let editor = cx.weak_entity();
    let widths = WIDTHS.into_iter().map(move |width| {
        let editor = editor.clone();
        MenuItem::radio(width.to_string(), i32::from(width) == shown.atlas).on_click(
            move |_, cx| {
                let _ = editor.update(cx, |editor, cx| editor.set_atlas_width(f64::from(width), cx));
            },
        )
    });
    let menu = Menu::new().group(i18n::text(cx, "export.atlas_width"), widths);
    let (tip, pack) = (i18n::text(cx, "export.atlas_width"), clicked_in(cx, Editor::pack));
    let said = i18n::text_with(cx, "export.pack", &[("n", &shown.frames.to_string())]);
    menu_under(
        ElementId::from("export-pack"),
        &menu,
        |click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>| {
            h_stack()
                .gap_1()
                .child(
                    Button::new("export-pack-run", said)
                    .icon(IconName::Package)
                    .size(ControlSize::Sm)
                    .full_width()
                    .disabled(!shown.pack)
                    .on_click(pack),
                )
                .child(
                    IconButton::new("export-pack-width", IconName::ChevronDown)
                        .tooltip(tip)
                        .variant(ButtonVariant::Outline)
                        .size(ControlSize::Sm)
                        .on_click(move |event, window, cx| click(event, window, cx)),
                )
                .into_any_element()
        },
        window,
        cx,
    )
    .into_any_element()
}
