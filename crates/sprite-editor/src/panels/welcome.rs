//! What the window shows until a sheet is open.

use std::path::PathBuf;

use ely_core::{
    buttons::{Button, ButtonVariant},
    feedback::EmptyState,
    forms::{Input, TextInput},
    layout::{h_stack, v_stack},
    primitives::IconName,
    theme::{ActiveTheme, ControlSize, TextSize},
    typography::{Caption, MiddleEllipsis},
};
use gpui::{
    Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div, px,
};

use crate::{app::Editor, i18n};

/// How wide the way in is, the button beside the field; the files opened last under it are as wide.
const WAY_IN: f32 = 520.0;

/// The welcome page in three tiers, one under another: the words, then the button that opens a
/// sheet beside the field `path_input` for a path, then the files opened last, each a button
/// that opens it again.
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
        let button = div().debug_selector(move || format!("welcome-recent-{at}")).child(
            Button::new(id, name)
                .icon(IconName::FileImage)
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Sm)
                .on_click(move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut gpui::App| {
                    let _ = editor.update(cx, |editor, cx| editor.open_path(to.clone(), cx));
                }),
        );
        files = files.child(
            // The name as wide as itself, at the left under the caption: stretched to the
            // column, the button would centre it over its folder.
            v_stack()
                .items_start()
                .child(button)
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
    // One thing is given to the state under the words, a column: as two actions the way in and
    // the files opened last would stand beside each other in the state's one row of them.
    let way_in = h_stack()
        .gap_2()
        .child(named(
            "welcome-browse",
            Button::new("welcome-browse", i18n::text(cx, "welcome.browse"))
                .primary()
                .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
        ))
        .child(named("welcome-path", Input::new(path_input)).flex_1().min_w_0());
    let mut under = v_stack().w(px(WAY_IN)).gap_4().child(named("welcome-open", way_in));
    if !recent.is_empty() {
        under = under.child(named(
            "welcome-recent",
            v_stack()
                .gap_1()
                .child(Caption::new(i18n::text(cx, "welcome.recent")))
                .child(files),
        ));
    }
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .p_8()
        .child(
            EmptyState::new("welcome", IconName::FileImage, i18n::text(cx, "welcome.title"))
                .body(i18n::text(cx, "welcome.body"))
                .action(under),
        )
}

/// A thing with its name on it for the checks, which find it in the window.
fn named(name: &'static str, thing: impl IntoElement) -> gpui::Div {
    div().debug_selector(move || name.into()).child(thing)
}
