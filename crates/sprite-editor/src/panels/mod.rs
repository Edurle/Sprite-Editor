//! The parts of the window around the canvas.

pub mod animation;
pub mod animation_list;
pub mod background;
pub mod batch;
pub mod brush;
pub mod columns;
pub mod export_panel;
pub mod frame;
pub mod frame_list;
pub mod onion;
pub mod palette;
pub mod pick;
pub mod properties;
pub mod sides;
pub mod slice_list;
pub mod status_bar;
pub mod thumbs;
pub mod timeline;
pub mod toolbar;
pub mod tools;
pub mod welcome;

use gpui::{App, ClickEvent, Context, Window};

use crate::app::Editor;

/// A handler for a control that hands over a value and nothing but the window and the app. It reaches the editor
/// through a weak handle, so a control never keeps the editor alive.
pub fn to_editor<T: Copy + 'static>(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, T, &mut Context<Editor>),
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |value, _, cx| {
        let _ = editor.update(cx, |editor, cx| what(editor, value, cx));
    }
}

/// The same for a control that reports a click.
pub fn clicked(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, &mut Context<Editor>),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |_, _, cx| {
        let _ = editor.update(cx, what);
    }
}

/// The same for a control that reports a click and carries a value.
pub fn clicked_value<T: Copy + 'static>(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, T, &mut Context<Editor>),
) -> impl Fn(T, &ClickEvent, &mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |value, _, _, cx| {
        let _ = editor.update(cx, |editor, cx| what(editor, value, cx));
    }
}

/// The same for a control whose click needs the window, as one that opens a dialog does.
pub fn clicked_in(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, &mut Window, &mut Context<Editor>),
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |_, window, cx| {
        let _ = editor.update(cx, |editor, cx| what(editor, window, cx));
    }
}

/// The same for a menu item, or anything that gives the window and the app, whose click needs the window.
pub fn tapped_in(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, &mut Window, &mut Context<Editor>),
) -> impl Fn(&mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |window, cx| {
        let _ = editor.update(cx, |editor, cx| what(editor, window, cx));
    }
}

/// The same for a control that reports a click and gives the window and the app, as a menu item does.
pub fn tapped(
    cx: &mut Context<Editor>,
    what: fn(&mut Editor, &mut Context<Editor>),
) -> impl Fn(&mut Window, &mut App) + 'static {
    let editor = cx.weak_entity();
    move |_, cx| {
        let _ = editor.update(cx, what);
    }
}
