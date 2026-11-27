//! The editor's actions and their keys.

use gpui::{actions, App, KeyBinding};

actions!(
    sprite_editor,
    [Open, ZoomIn, ZoomOut, ZoomActual, ZoomFit]
);

/// The key context of the canvas: its zoom keys work only while it has focus, so typing in a field never zooms.
pub const CONTEXT: &str = "SpriteCanvas";

/// Binds the keys. Open works anywhere in the window; the rest need the canvas.
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(ely_core::secondary!("o"), Open, None),
        KeyBinding::new("=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("-", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("1", ZoomActual, Some(CONTEXT)),
        KeyBinding::new("f", ZoomFit, Some(CONTEXT)),
    ]);
}
