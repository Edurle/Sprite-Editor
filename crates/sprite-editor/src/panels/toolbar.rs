//! The bar across the top.

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    primitives::IconName,
    shell::{Toolbar, ToolbarGroup, ToolbarSeparator},
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use crate::{app::Editor, i18n};

/// The toolbar of the editor, whose sheet is on screen when `has_image` and shown at `zoom` percent.
pub fn view(has_image: bool, zoom: SharedString, cx: &mut Context<Editor>) -> impl IntoElement {
    let theme = cx.theme();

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
            ToolbarGroup::new()
                .child(
                    IconButton::new("toolbar-zoom-out", IconName::ZoomOut)
                        .tooltip(i18n::text(cx, "toolbar.zoom_out"))
                        .size(ControlSize::Sm)
                        .disabled(!has_image)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom(false, cx))),
                )
                .child(
                    div()
                        .min_w(px(56.0))
                        .text_center()
                        .text_size(theme.text_size(TextSize::Sm))
                        .child(zoom),
                )
                .child(
                    IconButton::new("toolbar-zoom-in", IconName::ZoomIn)
                        .tooltip(i18n::text(cx, "toolbar.zoom_in"))
                        .size(ControlSize::Sm)
                        .disabled(!has_image)
                        .on_click(cx.listener(|this, _, _, cx| this.zoom(true, cx))),
                )
                .child(
                    Button::new("toolbar-actual", "1:1")
                        .name(i18n::text(cx, "toolbar.actual_size"))
                        .variant(ButtonVariant::Ghost)
                        .size(ControlSize::Sm)
                        .disabled(!has_image)
                        .on_click(cx.listener(|this, _, _, cx| this.actual_size(cx))),
                )
                .child(
                    IconButton::new("toolbar-fit", IconName::Maximize2)
                        .tooltip(i18n::text(cx, "toolbar.fit"))
                        .size(ControlSize::Sm)
                        .disabled(!has_image)
                        .on_click(cx.listener(|this, _, _, cx| this.fit(cx))),
                ),
        )
        .child(div().flex_1())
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
