//! The tools: what the pointer does on the canvas.

use ely_core::{
    buttons::{Button, ButtonVariant},
    layout::v_stack,
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
    typography::Caption,
};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled};

use crate::{app::Editor, canvas::Tool, i18n, panels::clicked_value};

/// The tools of the editor, `tool` the one in hand.
pub fn view(tool: Tool, cx: &mut Context<Editor>) -> impl IntoElement {
    let subtle = cx.theme().colors.fg_subtle;
    let hint = i18n::text(cx, "tools.hint");
    let tools = [
        (
            Tool::Select,
            i18n::text(cx, "tools.select"),
            IconName::MousePointer2,
        ),
        (
            Tool::New,
            i18n::text(cx, "tools.new_slice"),
            IconName::Frame,
        ),
        (
            Tool::Eyedropper,
            i18n::text(cx, "tools.eyedropper"),
            IconName::Pipette,
        ),
    ];
    let mut column = v_stack().gap_1().p_3();
    for (which, name, icon) in tools {
        column = column.child(choice(which, name, icon, tool, cx));
    }
    column.child(Caption::new(hint).text_color(subtle))
}

/// One tool as a button, marked when it is the one in hand.
fn choice(
    which: Tool,
    name: SharedString,
    icon: IconName,
    tool: Tool,
    cx: &mut Context<Editor>,
) -> AnyElement {
    let take = clicked_value(cx, Editor::set_tool);
    Button::new(which.name(), name)
        .icon(icon)
        .size(ControlSize::Sm)
        .variant(if tool == which {
            ButtonVariant::Secondary
        } else {
            ButtonVariant::Ghost
        })
        .full_width()
        .on_click(move |event, window, cx| take(which, event, window, cx))
        .into_any_element()
}
