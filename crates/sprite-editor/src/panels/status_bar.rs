//! The bar across the bottom: the sheet, whether it is saved, the pixel under the cursor, the indexed mode, the
//! zoom, the slices.

use ely_core::{
    primitives::IconName,
    shell::{StatusBar, StatusBarItem},
    theme::ActiveTheme,
};
use gpui::{Context, IntoElement, Styled, div, rgb};

use crate::{
    app::{Editor, Readout},
    i18n,
};

/// The status bar of the editor, showing `readout`.
pub fn view(readout: &Readout, cx: &mut Context<Editor>) -> impl IntoElement {
    let theme = cx.theme();

    let mut bar = StatusBar::new();
    let file = readout
        .file
        .clone()
        .unwrap_or_else(|| i18n::text(cx, "status.no_image"));
    bar = bar.left(StatusBarItem::new("status-file").icon(IconName::Image).label(file));
    // Until it is saved, that anything stands otherwise than when it was.
    if readout.unsaved {
        bar = bar.left(
            StatusBarItem::new("status-unsaved")
                .icon(IconName::Circle)
                .label(i18n::text(cx, "status.unsaved")),
        );
    }
    if let Some((w, h)) = readout.size {
        bar = bar.left(
            StatusBarItem::new("status-size").label(i18n::text_with(
                cx,
                "status.image_size",
                &[("w", &w.to_string()), ("h", &h.to_string())],
            )),
        );
    }
    // An animation on show says which of its moments is on show.
    if let Some((at, n)) = readout.moment {
        bar = bar.left(
            StatusBarItem::new("status-moment").label(i18n::text_with(
                cx,
                "status.moment",
                &[("at", &(at + 1).to_string()), ("n", &n.to_string())],
            )),
        );
    }
    // The indexed mode says how many colours the frames are kept to.
    if let Some(colours) = readout.indexed {
        bar = bar.left(
            StatusBarItem::new("status-indexed").label(i18n::text_with(
                cx,
                "status.indexed",
                &[("n", &colours.to_string())],
            )),
        );
    }
    // A picture being generated says how far it is, with the view open or closed.
    if let Some((done, total)) = readout.generating {
        bar = bar.left(
            StatusBarItem::new("status-generating")
                .icon(IconName::Sparkles)
                .label(i18n::text_with(
                    cx,
                    "status.generating",
                    &[("done", &done.to_string()), ("total", &total.to_string())],
                )),
        );
    }
    if let Some(cursor) = readout.cursor {
        let [blue, green, red, _] = cursor.bgra;
        let swatch = div()
            .size_3()
            .rounded_sm()
            .border_1()
            .border_color(theme.colors.border)
            .bg(rgb((u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue)));
        let place = i18n::text_with(
            cx,
            "status.cursor",
            &[("x", &cursor.x.to_string()), ("y", &cursor.y.to_string())],
        );
        bar = bar.left(
            StatusBarItem::new("status-cursor")
                .leading(swatch)
                .label(format!("{place}  #{red:02X}{green:02X}{blue:02X}")),
        );
    }
    let mut right = vec![StatusBarItem::new("status-zoom").label(i18n::text_with(
        cx,
        "status.zoom",
        &[("percent", &readout.percent.to_string())],
    ))];
    if let Some(slices) = readout.slices {
        right.insert(
            0,
            StatusBarItem::new("status-slices").label(i18n::text_with(
                cx,
                "status.slices",
                &[("n", &slices.to_string())],
            )),
        );
        if readout.selected > 0 {
            right.insert(
                1,
                StatusBarItem::new("status-selected").label(i18n::text_with(
                    cx,
                    "status.selected",
                    &[("n", &readout.selected.to_string())],
                )),
            );
        }
    }
    for item in right {
        bar = bar.right(item);
    }
    bar
}
