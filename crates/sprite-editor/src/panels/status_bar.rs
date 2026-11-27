//! The bar across the bottom: the sheet, the pixel under the cursor, the zoom.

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
    if let Some((w, h)) = readout.size {
        bar = bar.left(
            StatusBarItem::new("status-size").label(i18n::text_with(
                cx,
                "status.image_size",
                &[("w", &w.to_string()), ("h", &h.to_string())],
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
    bar.right(
        StatusBarItem::new("status-zoom").label(i18n::text_with(
            cx,
            "status.zoom",
            &[("percent", &readout.percent.to_string())],
        )),
    )
}
