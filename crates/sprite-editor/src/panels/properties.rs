//! The properties of the selected slice, and what can be done to the selection.

use ely_core::{
    buttons::{Button, ButtonVariant},
    forms::{Input, NumberInput, TextInput},
    layout::{Panel, h_stack, v_stack},
    menus::{DropdownMenu, Menu, MenuItem},
    primitives::IconName,
    theme::ControlSize,
    typography::Caption,
};
use gpui::{AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div};
use sprite_core::Document;

use super::{clicked, tapped, to_editor};
use crate::{app::Editor, i18n};

/// The properties panel for the selection in `doc`. `name` is the field a slice's name is typed into.
pub fn view(
    name: &Entity<TextInput>,
    doc: &Entity<Document>,
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let selection = doc.read(cx).selection.clone();
    let delete_label = i18n::text(cx, "menu.delete");
    let remove = |cx: &mut Context<Editor>| {
        Button::new("props-delete", delete_label.clone())
            .variant(ButtonVariant::Danger)
            .size(ControlSize::Sm)
            .on_click(clicked(cx, Editor::delete_selected))
    };
    let body: AnyElement = match selection.as_slice() {
        [] => v_stack()
            .p_3()
            .child(Caption::new(i18n::text(cx, "props.none")))
            .into_any_element(),
        [only] => {
            let rect = doc.read(cx).slices[*only].rect;
            let (sheet_w, sheet_h) = {
                let doc = doc.read(cx);
                (doc.source.w, doc.source.h)
            };
            v_stack()
                .gap_2()
                .p_3()
                .child(field(
                    "props-name",
                    i18n::text(cx, "props.name"),
                    Input::new(name).size(ControlSize::Sm),
                ))
                .child({
                    let left = number(
                        "props-x",
                        "props.x",
                        rect.x,
                        0,
                        sheet_w - 1,
                        Editor::set_slice_x,
                        cx,
                    );
                    let right = number(
                        "props-y",
                        "props.y",
                        rect.y,
                        0,
                        sheet_h - 1,
                        Editor::set_slice_y,
                        cx,
                    );
                    pair(left, right)
                })
                .child({
                    let left = number(
                        "props-w",
                        "props.w",
                        rect.w,
                        1,
                        sheet_w,
                        Editor::set_slice_width,
                        cx,
                    );
                    let right = number(
                        "props-h",
                        "props.h",
                        rect.h,
                        1,
                        sheet_h,
                        Editor::set_slice_height,
                        cx,
                    );
                    pair(left, right)
                })
                // A slice with pixels of its own to draw on: a frame made of it.
                .child(h_stack().gap_2().child(remove(cx)).child(
                    div().flex_1().min_w_0().child(
                        Button::new("props-make-frame", i18n::text(cx, "props.make_frame"))
                            .icon(IconName::Plus)
                            .size(ControlSize::Sm)
                            .full_width()
                            .on_click(clicked(cx, Editor::make_frame)),
                    ),
                ))
                .child(DropdownMenu::new(
                    "props-more",
                    i18n::text(cx, "props.more"),
                    more_menu(false, cx),
                ))
                .into_any_element()
        }
        many => {
            let around = doc.read(cx).selection_bounds();
            let mut body = v_stack().gap_2().p_3().child(Caption::new(i18n::text_with(
                cx,
                "props.several",
                &[("n", &many.len().to_string())],
            )));
            if let Some(around) = around {
                body = body.child(Caption::new(format!(
                    "x {}  y {}  {} × {}",
                    around.x, around.y, around.w, around.h
                )));
            }
            body = body.child(h_stack().gap_2().children((many.len() >= 2).then(|| {
                Button::new("props-merge", i18n::text(cx, "menu.merge"))
                    .size(ControlSize::Sm)
                    .on_click(clicked(cx, Editor::merge_selection))
            })));
            body.child(remove(cx)).into_any_element()
        }
    };
    Panel::new(i18n::text(cx, "panel.properties"))
        .flex_none()
        .child(body)
}

/// The menu of what else can be done to the selected slice.
fn more_menu(mergeable: bool, cx: &mut Context<Editor>) -> Menu {
    Menu::new()
        .item(
            MenuItem::new(i18n::text(cx, "menu.split_vertical"))
                .on_click(tapped(cx, Editor::split_selected_down)),
        )
        .item(
            MenuItem::new(i18n::text(cx, "menu.split_horizontal"))
                .on_click(tapped(cx, Editor::split_selected_across)),
        )
        .separator()
        .item(
            MenuItem::new(i18n::text(cx, "menu.merge"))
                .disabled(!mergeable)
                .on_click(tapped(cx, Editor::merge_selection)),
        )
        .item(
            MenuItem::new(i18n::text(cx, "menu.split_by_sprite"))
                .on_click(tapped(cx, Editor::split_by_sprite)),
        )
}

/// Two things side by side, each with its share of the width.
fn pair(first: impl IntoElement, second: impl IntoElement) -> gpui::Div {
    h_stack()
        .gap_2()
        .child(div().flex_1().min_w_0().child(first))
        .child(div().flex_1().min_w_0().child(second))
}

/// A number that can be typed, which tells the editor when it is committed rather than as it is typed.
fn number(
    id: &'static str,
    label: &str,
    value: i32,
    least: i32,
    most: i32,
    what: fn(&mut Editor, f64, &mut Context<Editor>),
    cx: &mut Context<Editor>,
) -> AnyElement {
    field(
        id,
        i18n::text(cx, label),
        NumberInput::new(id, f64::from(value))
            .range(f64::from(least), f64::from(most))
            .precision(0)
            .size(ControlSize::Sm)
            .on_commit(to_editor(cx, what)),
    )
}

/// A field with its label over it.
fn field(id: &'static str, label: SharedString, control: impl IntoElement) -> AnyElement {
    ely_core::forms::FormField::new((gpui::ElementId::from(id), "field"), label)
        .child(control)
        .into_any_element()
}
