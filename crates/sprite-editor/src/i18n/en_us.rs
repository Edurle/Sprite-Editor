//! English. Keys and their order match `zh_cn.rs`.

/// The messages, by key.
pub const TABLE: &[(&str, &str)] = &[
    ("app.title", "Sprite Editor"),
    ("toolbar.open", "Open…"),
    ("toolbar.zoom_in", "Zoom in"),
    ("toolbar.zoom_out", "Zoom out"),
    ("toolbar.actual_size", "Actual size"),
    ("toolbar.fit", "Fit to window"),
    // The button names the language it switches to.
    ("toolbar.language", "简体中文"),
    ("status.no_image", "No sheet open"),
    ("status.image_size", "{w} × {h} px"),
    ("status.cursor", "x {x}, y {y}"),
    ("status.zoom", "{percent}%"),
    ("welcome.title", "Open a sprite sheet"),
    (
        "welcome.body",
        "Drop a PNG on this window, or choose a file. The wheel zooms; a drag pans.",
    ),
    ("welcome.path_placeholder", "Or type a file path and press Enter"),
    ("welcome.browse", "Choose file…"),
    ("error.open_failed", "Could not open the sheet: {message}"),
    ("error.not_found", "There is no file at {path}"),
    (
        "error.dialog_failed",
        "The file dialog did not open: {message}. Type a path instead.",
    ),
];
