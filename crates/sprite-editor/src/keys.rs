//! The editor's actions and their keys.

use gpui::{actions, App, KeyBinding};

actions!(
    sprite_editor,
    [
        Open, Export, Undo, Redo, Delete, NudgeUp, NudgeDown, NudgeLeft, NudgeRight, NudgeUpFar,
        NudgeDownFar, NudgeLeftFar, NudgeRightFar, NextSlice, PrevSlice, Deselect, ZoomIn, ZoomOut,
        ZoomActual, ZoomFit, ToolPencil, ToolEraser, ToolFill, ToolLine, ToolRectangle, ToolEllipse,
        ToolMarquee, ToolMove, ToolEyedropper, TogglePlay
    ]
);

/// The key context of the canvas: its keys work only while it has focus, so typing in a field never zooms or nudges.
pub const CONTEXT: &str = "SpriteCanvas";

/// Binds the keys. Open and Export work anywhere in the window; the rest need the canvas.
pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new(ely_core::secondary!("o"), Open, None),
        KeyBinding::new(ely_core::secondary!("e"), Export, None),
    ]);
    bind_canvas(cx);
}

/// Binds the keys that need the canvas to have the keyboard: the zoom, the slices, the tools, undo and redo.
pub fn bind_canvas(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("+", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("-", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("1", ZoomActual, Some(CONTEXT)),
        KeyBinding::new("f", ZoomFit, Some(CONTEXT)),
        KeyBinding::new(ely_core::secondary!("z"), Undo, Some(CONTEXT)),
        KeyBinding::new(ely_core::secondary!("shift-z"), Redo, Some(CONTEXT)),
        KeyBinding::new("delete", Delete, Some(CONTEXT)),
        KeyBinding::new("backspace", Delete, Some(CONTEXT)),
        KeyBinding::new("up", NudgeUp, Some(CONTEXT)),
        KeyBinding::new("down", NudgeDown, Some(CONTEXT)),
        KeyBinding::new("left", NudgeLeft, Some(CONTEXT)),
        KeyBinding::new("right", NudgeRight, Some(CONTEXT)),
        // A binding matches one keystroke, so Shift with an arrow is bound apart: a nudge of ten.
        KeyBinding::new("shift-up", NudgeUpFar, Some(CONTEXT)),
        KeyBinding::new("shift-down", NudgeDownFar, Some(CONTEXT)),
        KeyBinding::new("shift-left", NudgeLeftFar, Some(CONTEXT)),
        KeyBinding::new("shift-right", NudgeRightFar, Some(CONTEXT)),
        KeyBinding::new("tab", NextSlice, Some(CONTEXT)),
        KeyBinding::new("shift-tab", PrevSlice, Some(CONTEXT)),
        KeyBinding::new("escape", Deselect, Some(CONTEXT)),
        // The tools by a letter, as the canvas says with each of them.
        KeyBinding::new("b", ToolPencil, Some(CONTEXT)),
        KeyBinding::new("e", ToolEraser, Some(CONTEXT)),
        KeyBinding::new("g", ToolFill, Some(CONTEXT)),
        KeyBinding::new("l", ToolLine, Some(CONTEXT)),
        KeyBinding::new("r", ToolRectangle, Some(CONTEXT)),
        KeyBinding::new("o", ToolEllipse, Some(CONTEXT)),
        KeyBinding::new("m", ToolMarquee, Some(CONTEXT)),
        KeyBinding::new("v", ToolMove, Some(CONTEXT)),
        KeyBinding::new("i", ToolEyedropper, Some(CONTEXT)),
        // The animation on show: P plays and pauses it.
        KeyBinding::new("p", TogglePlay, Some(CONTEXT)),
    ]);
}
