//! The bar across the top.

use std::{path::PathBuf, rc::Rc};

use ely_core::{
    buttons::{Button, ButtonVariant, IconButton},
    menus::{Menu, MenuItem, menu_under},
    primitives::{IconName, Tooltip},
    shell::{Toolbar, ToolbarGroup, ToolbarSeparator},
    theme::{ActiveTheme, ControlSize, TextSize},
};
use gpui::{
    App, ClickEvent, Context, ElementId, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::Editor,
    i18n,
    panels::{tapped, tapped_in},
};

/// What the toolbar shows, and whether it may act.
pub struct Bar {
    /// Whether a sheet is on screen.
    pub sheet: bool,
    /// Whether its slices are in, so that there is something to export.
    pub sliced: bool,
    /// Whether a project file is open, so that saving goes to where it is.
    pub project: bool,
    /// Whether anything stands otherwise than when the document was last saved.
    pub unsaved: bool,
    /// The files opened last, the most recent first.
    pub recent: Vec<PathBuf>,
    /// Whether a step is there to take back.
    pub undo: bool,
    /// Whether a step is there to bring back.
    pub redo: bool,
    /// Whether the column of tools is open.
    pub left: bool,
    /// Whether the column of slices is open.
    pub right: bool,
    /// Whether the generating view stands in place of the sheet and the columns.
    pub studio: bool,
    /// Whether the parts view stands in place of the sheet and the columns.
    pub parts: bool,
    /// The zoom, in percent.
    pub zoom: SharedString,
}

/// The toolbar of the editor, showing `bar`.
pub fn view(bar: &Bar, window: &mut Window, cx: &mut Context<Editor>) -> impl IntoElement {
    // Each boxed as it is made: a view borrows the context until it is an element of its own.
    let recent = recent(bar, window, cx).into_any_element();
    let project = project(bar, window, cx).into_any_element();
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
        .child(recent)
        .child(ToolbarSeparator)
        .child(project)
        .child(
            // Marked while the generating view is the one on show, as a tool in hand is. It opens
            // with no sheet open too: a picture asked of a model needs none.
            Button::new("toolbar-generate", i18n::text(cx, "toolbar.generate"))
                .icon(IconName::Sparkles)
                .variant(if bar.studio {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Ghost
                })
                .size(ControlSize::Sm)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_studio(window, cx))),
        )
        .child(
            // Marked while the parts view is the one on show, as a tool in hand is. It opens with
            // no sheet open too: a picture to cut parts from can be a file of its own.
            Button::new("toolbar-split", i18n::text(cx, "toolbar.split"))
                .icon(IconName::Layers)
                .variant(if bar.parts {
                    ButtonVariant::Secondary
                } else {
                    ButtonVariant::Ghost
                })
                .size(ControlSize::Sm)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_parts(window, cx))),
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

/// A small button that opens `menu` under it. Marked while `marked`, as a tool in hand is.
fn dropdown(
    id: &'static str,
    icon: IconName,
    tooltip: SharedString,
    marked: bool,
    disabled: bool,
    menu: Menu,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> gpui::Stateful<gpui::Div> {
    let id = ElementId::from(id);
    let (tip, button) = (
        ElementId::from((id.clone(), "tip")),
        ElementId::from((id.clone(), "button")),
    );
    menu_under(
        id,
        &menu,
        |click: Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>| {
            // The chevron says a menu opens; the tip says which.
            div()
                .id(tip)
                .tooltip(Tooltip::text(tooltip))
                .child(
                    Button::new(button, "")
                        .icon(icon)
                        .trailing_icon(IconName::ChevronDown)
                        .variant(if marked {
                            ButtonVariant::Secondary
                        } else {
                            ButtonVariant::Ghost
                        })
                        .size(ControlSize::Sm)
                        .disabled(disabled)
                        .on_click(move |event, window, cx| click(event, window, cx)),
                )
                .into_any_element()
        },
        window,
        cx,
    )
}

/// The files opened last, to open one of them again, and a way to forget them. Nothing to open while there is
/// none.
fn recent(
    bar: &Bar,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> gpui::Stateful<gpui::Div> {
    let editor = cx.weak_entity();
    let mut menu = Menu::new();
    for path in &bar.recent {
        // By its name, with its folder after it: two of one name are told apart.
        let said = crate::settings::labelled(path);
        let to = path.clone();
        let editor = editor.clone();
        menu = menu.item(
            MenuItem::new(said)
                .icon(IconName::FileImage)
                .on_click(move |_, cx| {
                    let _ = editor.update(cx, |editor, cx| editor.open_path(to.clone(), cx));
                }),
        );
    }
    if !bar.recent.is_empty() {
        menu = menu.separator().item(
            MenuItem::new(i18n::text(cx, "toolbar.recent_clear"))
                .on_click(tapped(cx, Editor::forget_recent)),
        );
    }
    dropdown(
        "toolbar-recent",
        IconName::History,
        i18n::text(cx, "toolbar.recent"),
        false,
        bar.recent.is_empty(),
        menu,
        window,
        cx,
    )
}

/// Keeping what is open as a project: where it was kept last time or wherever is chosen, and choosing anew.
/// Marked while anything stands otherwise than when it was last saved.
fn project(
    bar: &Bar,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> gpui::Stateful<gpui::Div> {
    let menu = Menu::new()
        .item(
            MenuItem::new(i18n::text(cx, "toolbar.save"))
                .icon(IconName::Save)
                .keys(ely_core::secondary!("s"))
                .on_click(tapped_in(cx, Editor::save)),
        )
        .item(
            MenuItem::new(i18n::text(cx, "toolbar.save_as"))
                .icon(IconName::Save)
                .keys(ely_core::secondary!("shift-s"))
                .on_click(tapped_in(cx, Editor::save_as)),
        );
    dropdown(
        "toolbar-project",
        IconName::Save,
        i18n::text(cx, "toolbar.project"),
        bar.unsaved,
        !bar.sheet,
        menu,
        window,
        cx,
    )
}
