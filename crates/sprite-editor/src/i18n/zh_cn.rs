//! 简体中文。键与顺序和 `en_us.rs` 一致。

/// 按键查的文案。
pub const TABLE: &[(&str, &str)] = &[
    ("app.title", "精灵图编辑器"),
    ("toolbar.open", "打开…"),
    ("toolbar.zoom_in", "放大"),
    ("toolbar.zoom_out", "缩小"),
    ("toolbar.actual_size", "实际大小"),
    ("toolbar.fit", "适合窗口"),
    // 按钮上写的是点了之后切换到的语言。
    ("toolbar.language", "English"),
    ("status.no_image", "未打开图集"),
    ("status.image_size", "{w} × {h} px"),
    ("status.cursor", "x {x}，y {y}"),
    ("status.zoom", "{percent}%"),
    ("welcome.title", "打开一张图集"),
    ("welcome.body", "把 PNG 拖进窗口，或者选一个文件。滚轮缩放，拖动平移。"),
    ("welcome.path_placeholder", "也可以输入文件路径后回车"),
    ("welcome.browse", "选择文件…"),
    ("error.open_failed", "打不开图集：{message}"),
    ("error.not_found", "找不到这个文件：{path}"),
    ("error.dialog_failed", "文件对话框没有打开：{message}。可以直接输入路径。"),
];
