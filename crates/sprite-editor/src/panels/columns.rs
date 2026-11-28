//! The two columns beside the canvas, each of a width the editor keeps and a handle to drag it by.

use ely_core::{layout::resize_handle, theme::ActiveTheme};
use gpui::{
    Axis, Context, DragMoveEvent, EmptyView, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, Pixels, Stateful, StatefulInteractiveElement, Styled, div,
    prelude::*,
};

use crate::app::Editor;

/// Which side of the canvas a column stands on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    /// Its name, as an element's.
    pub const fn name(self) -> &'static str {
        match self {
            Side::Left => "left-column",
            Side::Right => "right-column",
        }
    }

    /// The name of its handle, as an element's.
    const fn handle(self) -> &'static str {
        match self {
            Side::Left => "left-column-handle",
            Side::Right => "right-column-handle",
        }
    }
}

/// What a drag on a column's handle carries.
pub struct ColumnDrag;

/// A press on a column's handle, until its drag is over.
#[derive(Clone, Copy, Debug)]
pub struct ColumnPress {
    /// Where in the window the pointer went down.
    pub at: Pixels,
    /// How wide the column was then.
    pub width: Pixels,
}

/// The column on `side`, `width` points wide, with a handle on its edge towards the canvas.
pub fn column(side: Side, width: Pixels, cx: &mut Context<Editor>) -> Stateful<gpui::Div> {
    let theme = cx.theme();
    div()
        .id(side.name())
        .debug_selector(|| side.name().into())
        .flex_none()
        .h_full()
        .relative()
        .w(width)
        .bg(theme.colors.bg)
        .border_color(theme.colors.border)
        .when(side == Side::Left, |column| column.border_r_1())
        .when(side == Side::Right, |column| column.border_l_1())
        .on_drag_move::<ColumnDrag>(cx.listener(
            move |this, event: &DragMoveEvent<ColumnDrag>, window, cx| {
                this.drag_column(side, event, window, cx)
            },
        ))
        .child(handle(side, cx))
}

/// The strip on the column's inner edge: thin, but wide enough to catch the pointer.
fn handle(side: Side, cx: &mut Context<Editor>) -> impl IntoElement {
    resize_handle(side.handle(), Axis::Horizontal, cx)
        .absolute()
        .top_0()
        .when(side == Side::Left, |handle| handle.right_0())
        .when(side == Side::Right, |handle| handle.left_0())
        // Over whatever the column holds, so a press here drags the column and not a control.
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                this.press_column(side, event, window, cx)
            }),
        )
        .on_drag(ColumnDrag, |_, _, _, cx| cx.new(|_| EmptyView))
}
