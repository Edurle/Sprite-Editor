//! What the window shows until a sheet is open.

use ely_core::{
    buttons::Button,
    feedback::EmptyState,
    forms::{Input, TextInput},
    primitives::IconName,
};
use gpui::{Context, Entity, IntoElement, ParentElement, Styled, div, px};

use crate::{app::Editor, i18n};

/// The welcome page: how to open a sheet, a button that does it, and the field `path_input` for a path.
pub fn view(path_input: &Entity<TextInput>, cx: &mut Context<Editor>) -> impl IntoElement {

    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .p_8()
        .child(
            EmptyState::new(
                "welcome",
                IconName::FileImage,
                i18n::text(cx, "welcome.title"),
            )
            .body(i18n::text(cx, "welcome.body"))
            .action(
                Button::new("welcome-browse", i18n::text(cx, "welcome.browse"))
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
            )
            .action(div().w(px(420.0)).child(Input::new(&path_input))),
        )
}
