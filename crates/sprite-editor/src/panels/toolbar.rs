//! The bar across the top.

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    primitives::IconName,
    shell::{Toolbar, ToolbarGroup, ToolbarSeparator},
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use crate::{app::Editor, i18n};

/// What the toolbar shows, and whether it may act.
pub struct Bar {
    /// Whether a sheet is on screen.
    pub sheet: bool,
    /// Whether its slices are in, so that there is something to export.
    pub sliced: bool,
    /// Whether a step is there to take back.
    pub undo: bool,
    /// Whether a step is there to bring back.
    pub redo: bool,
    /// Whether the column of tools is open.
    pub left: bool,
    /// Whether the column of slices is open.
    pub right: bool,
    /// The zoom, in percent.
    pub zoom: SharedString,
}

/// The toolbar of the editor, showing `bar`.
pub fn view(bar: &Bar, cx: &mut Context<Editor>) -> impl IntoElement {
    let theme = cx.theme();
    let (sheet, sliced) = (bar.sheet, bar.sliced);

    Toolbar::new()
        .w_full()
        .px_2()
        .border_b_1()
        .border_color(theme.colors.border)
        .child(
            Button::new("toolbar-open", i18n::text(cx, "toolbar.open"))
                .icon(IconName::FolderOpen)
                .size(ControlSize::Sm)
                .on_click(cx.listener(|this, _, window, cx| this.prompt_open(window, cx))),
        )
        .child(ToolbarSeparator)
        .child(
            Button::new("toolbar-export", i18n::text(cx, "toolbar.export"))
                .icon(IconName::Download)
                .size(ControlSize::Sm)
                .disabled(!sliced)
                .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
        )
        .child(
            IconButton::new("toolbar-undo", IconName::Undo2)
                .tooltip(i18n::text(cx, "toolbar.undo"))
                .size(ControlSize::Sm)
                .disabled(!bar.undo)
                .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
        )
        .child(
            IconButton::new("toolbar-redo", IconName::Redo2)
                .tooltip(i18n::text(cx, "toolbar.redo"))
                .size(ControlSize::Sm)
                .disabled(!bar.redo)
                .on_click(cx.listener(|this, _, _, cx| this.redo(cx))),
        )
        .child(ToolbarSeparator)
        .child(
            ToolbarGroup::new()
                .child(
                    IconButton::new("toolbar-zoom-out", IconName::ZoomOut)
                        .tooltip(i18n::text(cx, "toolbar.zoom_out"))
                        .size(ControlSize::Sm)
                        .disabled(!sheet)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom(false, cx))),
                )
                .child(
                    div()
                        .min_w(px(56.0))
                        .text_center()
                        .text_size(theme.text_size(TextSize::Sm))
                        .child(bar.zoom.clone()),
                )
                .child(
                    IconButton::new("toolbar-zoom-in", IconName::ZoomIn)
                        .tooltip(i18n::text(cx, "toolbar.zoom_in"))
                        .size(ControlSize::Sm)
                        .disabled(!sheet)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom(true, cx))),
                )
                .child(
                    Button::new("toolbar-actual", "1:1")
                        .name(i18n::text(cx, "toolbar.actual_size"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(!sheet)
                        .on_click(cx.listener(|this, _, _, cx| this.actual_size(cx))),
                )
                .child(
                    IconButton::new("toolbar-fit", IconName::Maximize2)
                        .tooltip(i18n::text(cx, "toolbar.fit"))
                        .size(ControlSize::Sm)
                        .disabled(!sheet)
                        .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                ),
        )
        .child(div().flex_1())
        .child(
            IconButton::new("toolbar-left", IconName::PanelLeft)
                .tooltip(i18n::text(cx, "toolbar.left_panel"))
                .size(ControlSize::Sm)
                .disabled(!sheet)
                .variant(if bar.left {
                    ButtonVariant::Subtle
                } else {
                    ButtonVariant::Ghost
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_column(crate::panels::columns::Side::Left, cx))),
        )
        .child(
            IconButton::new("toolbar-right", IconName::PanelRight)
                .tooltip(i18n::text(cx, "toolbar.right_panel"))
                .size(ControlSize::Sm)
                .disabled(!sheet)
                .variant(if bar.right {
                    ButtonVariant::Subtle
                } else {
                    ButtonVariant::Ghost
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_column(crate::panels::columns::Side::Right, cx))),
        )
        .child(
            // The button names the language it switches to.
            Button::new("toolbar-language", i18n::text(cx, "toolbar.language"))
                .variant(ButtonVariant::Ghost)
                .icon(IconName::Languages)
                .size(ControlSize::Sm)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.toggle_language(window, cx)
                })),
        )
}
