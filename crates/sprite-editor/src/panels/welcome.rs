//! What the window shows until a sheet is open.

use std::path::PathBuf;

use ely_core::{
    buttons::{Button, ButtonVariant},
    feedback::EmptyState,
    forms::{Input, TextInput},
    layout::v_stack,
    primitives::IconName,
    theme::{ActiveTheme, ControlSize, TextSize},
    typography::{Caption, MiddleEllipsis},
};
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
    prelude::*,
};

use crate::{app::Editor, i18n};

/// The welcome page: how to open a sheet, a button that does it, the field `path_input` for a path, and the
/// files opened last, each a button that opens it again.
pub fn view(
    path_input: &Entity<TextInput>,
    recent: &[PathBuf],
    cx: &mut Context<Editor>,
) -> impl IntoElement {
    let editor = cx.weak_entity();
    // The files opened last, each by its name with its folder in small print after it: two of one name are
    // told apart by where they lie, as the toolbar's list of them says too.
    let (muted, small) = (cx.theme().colors.fg_muted, cx.theme().text_size(TextSize::Sm));
    let mut files = v_stack().gap_1();
    for (at, path) in recent.iter().enumerate() {
        let name: SharedString = path
            .file_name()
            .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
            .into();
        let folder: SharedString = path
            .parent()
            .map_or_else(String::new, |folder| folder.display().to_string())
            .into();
        let id: SharedString = format!("welcome-recent-{}", path.display()).into();
        let to = path.clone();
        let editor = editor.clone();
        files = files.child(
            v_stack()
                .debug_selector(move || format!("welcome-recent-{at}"))
                .child(
                    Button::new(id, name)
                        .icon(IconName::FileImage)
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .on_click(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                            let _ = editor.update(cx, |editor, cx| editor.open_path(to.clone(), cx));
                        }),
                )
                .child(
                    div()
                        .pl(px(30.0))
                        .min_w_0()
                        .text_size(small)
                        .text_color(muted)
                        .child(MiddleEllipsis::new(folder)),
                ),
        );
    }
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
            .action(div().w(px(420.0)).child(Input::new(&path_input)))
            .when(!recent.is_empty(), |state| {
                state.action(
                    v_stack()
                        .mt_4()
                        .w(px(420.0))
                        .child(Caption::new(i18n::text(cx, "welcome.recent")))
                        .child(files),
                )
            }),
        )
}
