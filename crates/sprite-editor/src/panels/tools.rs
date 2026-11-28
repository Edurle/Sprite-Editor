//! The tools: what the pointer does on the canvas.

use ely_core::{
    buttons::{Button, ButtonVariant},
    layout::v_stack,
    primitives::IconName,
    theme::{ActiveTheme, ControlSize},
    typography::Caption,
};
use gpui::{AnyElement, ClickEvent, Context, IntoElement, ParentElement, SharedString, Styled, Window};

use crate::{app::Editor, canvas::Tool, i18n, panels::clicked_value};

/// The tools of the editor, `tool` the one in hand. On a frame they draw; on the sheet they see to the slices.
/// With an animation on show the hint names its keys too.
pub fn view(frame: bool, animated: bool, tool: Tool, cx: &mut Context<Editor>) -> impl IntoElement {
    let subtle = cx.theme().colors.fg_subtle;
    let tools: Vec<(Tool, &str, IconName)> = if frame {
        vec![
            (Tool::Pencil, "tools.pencil", IconName::Pencil),
            (Tool::Eraser, "tools.eraser", IconName::Eraser),
            (Tool::Fill, "tools.fill", IconName::Brush),
            (Tool::Line, "tools.line", IconName::Slash),
            (Tool::Rectangle, "tools.rectangle", IconName::Square),
            (Tool::Ellipse, "tools.ellipse", IconName::Circle),
            (Tool::Marquee, "tools.marquee", IconName::Crop),
            (Tool::Move, "tools.move", IconName::Move),
            (Tool::Eyedropper, "tools.eyedropper", IconName::Pipette),
        ]
    } else {
        vec![
            (Tool::Select, "tools.select", IconName::MousePointer2),
            (Tool::New, "tools.new_slice", IconName::Frame),
            (Tool::Eyedropper, "tools.eyedropper", IconName::Pipette),
        ]
    };
    let mut column = v_stack().gap_1().p_3();
    for (which, said, icon) in tools {
        // The letter that puts the tool in hand stands after its name.
        let name: SharedString = match which.key() {
            Some(letter) => {
                let letter = letter.to_uppercase();
                format!("{}   {letter}", i18n::text(cx, said)).into()
            }
            None => i18n::text(cx, said),
        };
        column = column.child(choice(which, name, icon, tool, cx));
    }
    let hint = if animated {
        i18n::text(cx, "tools.reel_keys")
    } else if frame {
        i18n::text(cx, "tools.keys")
    } else {
        i18n::text(cx, "tools.hint")
    };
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
        .on_click(move |event: &ClickEvent, window: &mut Window, cx| take(which, event, window, cx))
        .into_any_element()
}
