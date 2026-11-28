//! The editor's behaviour with a window behind it: opening sheets, zooming, language.
//! And checks on the copy and the command line that need no window.
//!
//! The test platform's window has two device pixels to a point, so a sheet at its actual
//! size is shown at two device pixels per sheet pixel.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use ely_core::theme::ActiveTheme;
use gpui::{
    point, px, CursorStyle, Decorations, Entity, ExternalPaths, FileDropEvent, Modifiers,
    MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, Tiling,
    VisualTestContext,
};
use sprite_core::{Rect, Viewport};
use sprite_editor::{
    app::Editor,
    args::Args,
    canvas::Canvas,
    i18n,
    panels::columns::Side,
};

/// A path for a scratch file; each call gives a new name.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sprite-editor-{}-{n}-{name}",
        std::process::id()
    ))
}

/// Writes a `w x h` PNG of greys, none of them black, white or magenta.
fn sheet(name: &str, w: u32, h: u32) -> PathBuf {
    let path = scratch(name);
    image::ImageBuffer::from_fn(w, h, |x, y| {
        let v = (40 + (x * 7 + y * 3) % 180) as u8;
        image::Rgb([v, v, v])
    })
    .save(&path)
    .expect("write a PNG");
    path
}

/// The frames of `framed()`: three beside each other along the top.
const FRAMES: [Rect; 3] = [
    Rect::new(3, 3, 10, 8),
    Rect::new(16, 3, 10, 8),
    Rect::new(29, 3, 10, 8),
];

/// A sheet of green paper holding three frames of magenta, a blue blob in each; where it was written.
fn framed(name: &str) -> PathBuf {
    let (paper, frame, ink) = (
        image::Rgba([0x66, 0xFF, 0x66, 255]),
        image::Rgba([0xFF, 0x00, 0xFF, 255]),
        image::Rgba([0x20, 0x40, 0x80, 255]),
    );
    let png = image::RgbaImage::from_fn(50, 20, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let in_frame = FRAMES.iter().find(|frame| frame.contains(x, y));
        match in_frame {
            Some(frame)
                if (frame.x + 2..frame.x + 6).contains(&x)
                    && (frame.y + 2..frame.y + 6).contains(&y) =>
            {
                ink
            }
            Some(_) => frame,
            None => paper,
        }
    });
    // In a folder of its own, so that the sheet's name is the file's whole name.
    let dir = scratch(&name.replace(".png", ""));
    std::fs::create_dir_all(&dir).expect("make a folder");
    let path = dir.join(name);
    png.save(&path).expect("write a PNG");
    path
}

/// An editor with `framed()` open and cut, with the editor and its window.
fn cut_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let path = framed(name);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    cx.run_until_parked();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    (editor, cx)
}

/// The slices of the editor's sheet, as rectangles.
fn slices(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<Rect> {
    editor.read_with(cx, |editor, cx| {
        editor
            .doc()
            .read(cx)
            .slices
            .iter()
            .map(|slice| slice.rect)
            .collect()
    })
}

/// The files in `dir`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Arguments that open `path`, at `scale` when it is given.
fn args(path: &Path, scale: Option<f32>) -> Args {
    let mut words = vec![path.to_string_lossy().into_owned()];
    if let Some(scale) = scale {
        words.push("--scale".to_string());
        words.push(scale.to_string());
    }
    Args::from(words).expect("valid arguments")
}

/// An editor whose settings stay in memory, in a window, with both languages installed.
fn editor<'a>(
    cx: &'a mut TestAppContext,
    start: Args,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        i18n::install(cx, Some(i18n::EN_US));
        sprite_editor::keys::bind(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| Editor::in_memory(start, window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (editor, cx)
}

/// Draws a frame, so the canvas measures itself and lays its tiles.
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.run_until_parked();
}

/// Lays the editor out on a desktop that leaves its window to the app when `client`, as GNOME
/// does, and decorates it itself otherwise.
fn bare_window(client: bool, cx: &mut VisualTestContext) {
    let decorations = if client {
        Decorations::Client {
            tiling: Tiling::default(),
        }
    } else {
        Decorations::Server
    };
    let window = cx.windows().pop().expect("the editor's window");
    cx.simulate_window_decorations_change(window, decorations);
    draw(cx);
}

/// The canvas of `editor`.
fn canvas(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Canvas> {
    editor.read_with(cx, |editor, _| editor.canvas().clone())
}

/// The canvas's sheet size and the zoom the user sees, in percent.
fn shown(canvas: &Entity<Canvas>, cx: &mut VisualTestContext) -> (Option<(i32, i32)>, i32) {
    canvas.read_with(cx, |canvas, _| {
        (
            canvas.image().map(|image| (image.w, image.h)),
            canvas.percent(),
        )
    })
}

/// The canvas's scale, in device pixels per sheet pixel.
fn scale(canvas: &Entity<Canvas>, cx: &mut VisualTestContext) -> f32 {
    canvas.read_with(cx, |canvas, _| canvas.viewport().scale)
}

/// The canvas's viewport: where the sheet sits, and its scale.
fn view(canvas: &Entity<Canvas>, cx: &mut VisualTestContext) -> Viewport {
    canvas.read_with(cx, |canvas, _| canvas.viewport())
}

/// Whether a drag is panning the sheet.
fn panning(canvas: &Entity<Canvas>, cx: &mut VisualTestContext) -> bool {
    canvas.read_with(cx, |canvas, _| canvas.is_panning())
}

/// The cursor of a drag under way: open or closed hand.
fn drag_cursor(cx: &mut VisualTestContext) -> Option<CursorStyle> {
    cx.update(|_, cx| cx.active_drag_cursor_style())
}

/// A point `x` points in from the canvas's left edge and `y` points down from its top.
fn on_canvas(editor: &Entity<Editor>, cx: &mut VisualTestContext, x: f32, y: f32) -> Point<Pixels> {
    let origin = canvas(editor, cx).read_with(cx, |canvas, _| canvas.origin_points());
    point(origin.x + px(x), origin.y + px(y))
}

/// Moves the pointer to `at` and presses `button` there.
fn press(cx: &mut VisualTestContext, button: MouseButton, at: Point<Pixels>) {
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, button, Modifiers::default());
    cx.run_until_parked();
}

/// Moves the pointer along `path` with `button` held, or with no button held when it is `None`.
fn move_along(
    cx: &mut VisualTestContext,
    path: &[Point<Pixels>],
    button: Option<MouseButton>,
) {
    for at in path {
        cx.simulate_mouse_move(*at, button, Modifiers::default());
    }
    cx.run_until_parked();
}

/// Lets `button` go at `at`.
fn release(cx: &mut VisualTestContext, button: MouseButton, at: Point<Pixels>) {
    cx.simulate_mouse_up(at, button, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn opening_a_path_shows_the_sheet_at_its_actual_size(cx: &mut TestAppContext) {
    let path = sheet("fitted.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, None));
    cx.run_until_parked();
    draw(cx);

    // The window is far larger than the sheet: one sheet pixel per point, never enlarged.
    assert_eq!(shown(&canvas(&editor, cx), cx), (Some((400, 200)), 100));
    assert!(editor.read_with(cx, |editor, cx| editor.is_settled(cx)));
    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn a_large_sheet_is_fitted_to_the_window(cx: &mut TestAppContext) {
    let path = sheet("large.png", 2400, 1600);
    let (editor, cx) = editor(cx, args(&path, None));
    cx.run_until_parked();
    draw(cx);

    let (size, percent) = shown(&canvas(&editor, cx), cx);
    assert_eq!(size, Some((2400, 1600)));
    assert!(percent < 100 && percent > 5, "{percent}%");
    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn a_missing_file_leaves_the_welcome_page_and_shows_a_toast(cx: &mut TestAppContext) {
    let (editor, cx) = editor(cx, args(&scratch("absent.png"), None));
    cx.run_until_parked();

    assert_eq!(shown(&canvas(&editor, cx), cx).0, None);
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    let shown = toaster.read_with(cx, |toaster, _| toaster.shown());
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].1,
        Some(ely_core::primitives::Severity::Danger)
    );
}

#[gpui::test]
fn the_zoom_keys_step_the_scale(cx: &mut TestAppContext) {
    let path = sheet("zoom.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);
    assert_eq!(scale(&canvas, cx), 2.0);

    // The sheet arrived, so the canvas has the keyboard.
    cx.simulate_keystrokes("=");
    cx.run_until_parked();
    assert_eq!(scale(&canvas, cx), 3.0, "= zooms in a step");

    cx.simulate_keystrokes("-");
    cx.run_until_parked();
    assert_eq!(scale(&canvas, cx), 2.0, "- zooms out a step");

    cx.simulate_keystrokes("+");
    cx.run_until_parked();
    assert_eq!(scale(&canvas, cx), 3.0, "+ zooms in a step");

    cx.simulate_keystrokes("1");
    cx.run_until_parked();
    let actual = canvas.read_with(cx, |canvas, _| canvas.scale_factor());
    assert_eq!(scale(&canvas, cx), actual, "1 shows the actual size");
    assert_eq!(shown(&canvas, cx).1, 100);

    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn the_wheel_zooms_about_the_pointer(cx: &mut TestAppContext) {
    let path = sheet("wheel.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);

    // A point inside the canvas, well below its top edge.
    let at = on_canvas(&editor, cx, 100.0, 160.0);
    cx.simulate_event(ScrollEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.0), px(-120.0))),
        ..Default::default()
    });
    cx.run_until_parked();

    // 120 points of scrolling up is two steps in.
    assert_eq!(scale(&canvas, cx), 4.0);

    let _ = std::fs::remove_file(path);
}

/// The points of a drag on the canvas: where the button goes down, the move that is far
/// enough to begin the drag, the drag's first move, and the one after it, which pans.
fn drag_points(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> [Point<Pixels>; 4] {
    [
        on_canvas(editor, cx, 200.0, 200.0),
        on_canvas(editor, cx, 220.0, 220.0),
        on_canvas(editor, cx, 240.0, 240.0),
        on_canvas(editor, cx, 260.0, 260.0),
    ]
}

#[gpui::test]
fn moving_over_the_canvas_with_nothing_held_leaves_the_sheet_alone(cx: &mut TestAppContext) {
    let path = sheet("hover.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);
    let before = view(&canvas, cx);

    // The pointer wanders over the sheet, onto the toolbar and back, as it does once a sheet opens.
    let over = on_canvas(&editor, cx, 200.0, 200.0);
    let along = on_canvas(&editor, cx, 240.0, 240.0);
    let further = on_canvas(&editor, cx, 260.0, 260.0);
    let toolbar = point(px(300.0), px(8.0));
    let back = on_canvas(&editor, cx, 180.0, 180.0);
    move_along(cx, &[over, along, further, toolbar, back], None);

    assert_eq!(
        view(&canvas, cx),
        before,
        "the sheet follows the pointer with no button held"
    );
    assert!(
        !panning(&canvas, cx),
        "the hand is closed with no button held"
    );

    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn letting_go_outside_the_canvas_ends_the_pan(cx: &mut TestAppContext) {
    let path = sheet("dragged.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);
    let [over, begun, along, further] = drag_points(&editor, cx);

    // Off the canvas: the toolbar above it, the status bar below it, and beyond the window's top edge.
    let height = f32::from(cx.update(|window, _| window.viewport_size()).height);
    let off = [
        (point(px(200.0), px(4.0)), "the toolbar"),
        (point(px(200.0), px(height - 4.0)), "the status bar"),
        (point(px(200.0), px(-40.0)), "beyond the window"),
    ];

    for button in [MouseButton::Left, MouseButton::Middle] {
        for (release_at, place) in off {
            let before = view(&canvas, cx);
            press(cx, button, over);
            move_along(cx, &[begun, along, further], Some(button));
            assert!(panning(&canvas, cx), "{button:?} is dragging");
            let dragged = view(&canvas, cx);
            assert_ne!(dragged, before, "{button:?} pans");

            release(cx, button, release_at);

            // Back over the sheet with no button held: it stays where it was left.
            let along = on_canvas(&editor, cx, 280.0, 280.0);
            let back = on_canvas(&editor, cx, 180.0, 180.0);
            move_along(cx, &[over, along, back], None);
            assert_eq!(
                view(&canvas, cx),
                dragged,
                "the sheet follows the pointer after {button:?} was let go over {place}"
            );
            assert!(
                !panning(&canvas, cx),
                "the hand stays closed after {button:?} was let go over {place}"
            );
        }
    }

    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn a_left_drag_carries_on_wherever_the_pointer_goes(cx: &mut TestAppContext) {
    let path = sheet("carry.png", 400, 200);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);
    let by = canvas.read_with(cx, |canvas, _| canvas.scale_factor());
    let [over, begun, along, further] = drag_points(&editor, cx);
    let toolbar = point(px(300.0), px(8.0));

    let before = view(&canvas, cx);
    press(cx, MouseButton::Left, over);
    move_along(cx, &[begun, along, further], Some(MouseButton::Left));
    assert_eq!(
        drag_cursor(cx),
        Some(CursorStyle::ClosedHand),
        "the hand closes for the drag"
    );

    // Onto the toolbar, still held: the sheet keeps up with the pointer, by the whole way
    // since the drag's first move.
    move_along(cx, &[toolbar], Some(MouseButton::Left));
    assert_eq!(
        view(&canvas, cx),
        before
            .panned(
                (f32::from(toolbar.x) - f32::from(along.x)) * by,
                (f32::from(toolbar.y) - f32::from(along.y)) * by,
            )
            .snapped()
    );

    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn switching_language_changes_the_copy_and_is_remembered(cx: &mut TestAppContext) {
    let (editor, cx) = editor(cx, Args::default());
    let word = |cx: &mut VisualTestContext| {
        cx.read(|cx| i18n::text(cx, "toolbar.open")).to_string()
    };
    assert_eq!(word(cx), "Open…");

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.toggle_language(window, cx))
    });
    cx.run_until_parked();

    assert_eq!(word(cx), "打开…");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.settings().locale.clone()),
        Some("zh-CN".to_string())
    );

    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.toggle_language(window, cx))
    });
    cx.run_until_parked();
    assert_eq!(word(cx), "Open…");
}

#[gpui::test]
fn a_typed_path_opens_the_sheet(cx: &mut TestAppContext) {
    let path = sheet("typed.png", 64, 32);
    let (editor, cx) = editor(cx, Args::default());
    let typed = path.display().to_string();
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_typed(typed, cx)));
    cx.run_until_parked();

    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((64, 32)));
    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn an_unknown_typed_path_is_refused(cx: &mut TestAppContext) {
    let (editor, cx) = editor(cx, Args::default());
    let typed = scratch("nowhere.png").display().to_string();
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_typed(typed, cx)));
    cx.run_until_parked();

    assert_eq!(shown(&canvas(&editor, cx), cx).0, None);
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    assert_eq!(toaster.read_with(cx, |toaster, _| toaster.shown().len()), 1);
}

#[gpui::test]
fn opening_a_sheet_saves_the_settings_to_the_file_it_was_given(cx: &mut TestAppContext) {
    let path = sheet("saved.png", 40, 20);
    let file = scratch("settings.json");
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        i18n::install(cx, Some(i18n::EN_US));
        sprite_editor::keys::bind(cx);
    });
    let (_editor, cx) = cx.add_window_view(|window, cx| {
        Editor::new(
            args(&path, None),
            sprite_editor::settings::Settings::default(),
            file.clone(),
            window,
            cx,
        )
    });
    cx.run_until_parked();

    // The sheet's folder is where the next dialog starts.
    let saved = sprite_editor::settings::Settings::load_from(&file);
    assert_eq!(saved.last_dir, path.parent().map(Path::to_path_buf));
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(file);
}

#[gpui::test]
fn a_window_the_desktop_leaves_bare_gets_a_title_bar_and_its_close_button_closes(
    cx: &mut TestAppContext,
) {
    let (_editor, cx) = editor(cx, Args::default());
    assert!(
        cx.debug_bounds("titlebar-controls").is_none(),
        "a desktop that draws its own title bar gets no second one"
    );

    bare_window(true, cx);
    let controls = cx.debug_bounds("titlebar-controls").expect("the editor's window buttons");
    let (inset, bar) = cx.update(|window, cx| {
        (
            window.client_inset().expect("a margin to resize by"),
            cx.theme().titlebar_height().to_pixels(window.rem_size()),
        )
    });
    assert!(
        controls.top() >= inset && controls.bottom() <= inset + bar,
        "the buttons sit in the bar at the top: {controls:?}, the bar {inset:?} to {}",
        inset + bar
    );

    // Close is the last of the buttons.
    cx.simulate_click(
        point(controls.right() - px(8.0), controls.center().y),
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "the close button closes the window");
}

/// What the window sees when a file is dragged in from the file manager and let go.
fn drop_file(path: &Path, cx: &mut VisualTestContext) {
    let at = point(px(200.0), px(300.0));
    let paths = ExternalPaths([path.to_path_buf()].into_iter().collect());
    cx.simulate_event(FileDropEvent::Entered { position: at, paths });
    cx.simulate_event(FileDropEvent::Submit { position: at });
    cx.run_until_parked();
}

/// Whether a dropped file opens, on a window the app decorates when `client`.
fn check_a_dropped_file(client: bool, cx: &mut TestAppContext) {
    let path = sheet("dropped.png", 48, 24);
    let (editor, cx) = editor(cx, Args::default());
    bare_window(client, cx);

    drop_file(&path, cx);

    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((48, 24)));
    let _ = std::fs::remove_file(path);
}

#[gpui::test]
fn a_dropped_file_opens(cx: &mut TestAppContext) {
    check_a_dropped_file(false, cx);
}

#[gpui::test]
fn a_dropped_file_opens_on_a_window_the_desktop_leaves_bare(cx: &mut TestAppContext) {
    check_a_dropped_file(true, cx);
}

/// Every Rust source under `dir`, without its comment lines, in path order.
fn sources(dir: &Path, out: &mut Vec<(PathBuf, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(&path).expect("read a source file");
            let kept: Vec<&str> = text
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect();
            out.push((path, kept.join("\n")));
        }
    }
}

/// The `{names}` a message asks for, in order.
fn arguments(message: &str) -> Vec<&str> {
    message
        .split('{')
        .skip(1)
        .filter_map(|rest| rest.split_once('}').map(|(name, _)| name))
        .collect()
}

#[test]
fn both_catalogues_hold_the_same_keys_and_arguments() {
    assert_eq!(i18n::en_us::TABLE.len(), i18n::zh_cn::TABLE.len());
    assert!(!i18n::en_us::TABLE.is_empty());
    for ((key_en, en), (key_zh, zh)) in i18n::en_us::TABLE.iter().zip(i18n::zh_cn::TABLE) {
        assert_eq!(key_en, key_zh, "the keys are in the same order");
        assert!(!en.is_empty() && !zh.is_empty(), "{key_en}");
        assert_eq!(arguments(en), arguments(zh), "{key_en}");
    }
}

#[test]
fn every_key_the_sources_use_is_in_both_catalogues() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut used = Vec::new();
    for (path, text) in &files {
        for literal in text.split('"').skip(1).step_by(2) {
            if i18n::is_key(literal) {
                used.push((literal.to_string(), path));
            }
        }
    }
    assert!(used.len() > 10, "the scan found {} keys", used.len());
    for (key, path) in used {
        for table in [i18n::en_us::TABLE, i18n::zh_cn::TABLE] {
            assert!(
                table.iter().any(|(k, _)| *k == key),
                "{key} is used in {} but missing from a catalogue",
                path.display()
            );
        }
    }
}

#[test]
fn every_catalogue_key_is_used_in_the_sources() {
    let mut files = Vec::new();
    sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let code: Vec<&(PathBuf, String)> = files
        .iter()
        .filter(|(path, _)| {
            !path.ends_with("i18n/en_us.rs") && !path.ends_with("i18n/zh_cn.rs")
        })
        .collect();
    for (key, _) in i18n::en_us::TABLE {
        let quoted = format!("\"{key}\"");
        assert!(
            code.iter().any(|(_, text)| text.contains(&quoted)),
            "{key} is in the catalogues but no source uses it"
        );
    }
}

#[test]
fn a_key_is_a_prefix_and_a_lowercase_name() {
    assert!(i18n::is_key("toolbar.open"));
    assert!(i18n::is_key("toolbar.zoom_in"));
    assert!(!i18n::is_key("toolbar."));
    assert!(!i18n::is_key("app.title.png"));
    assert!(!i18n::is_key("status.Zoom"));
    assert!(!i18n::is_key("canvas.tiles"));
}

#[test]
fn a_system_locale_picks_a_language() {
    assert_eq!(i18n::locale_of("zh_CN.UTF-8"), i18n::ZH_CN);
    assert_eq!(i18n::locale_of("zh_TW"), i18n::ZH_CN);
    assert_eq!(i18n::locale_of("en_US.UTF-8"), i18n::EN_US);
    assert_eq!(i18n::locale_of("C"), i18n::EN_US);
    assert_eq!(i18n::locale_of(""), i18n::EN_US);
}

#[test]
fn switching_goes_to_the_other_language() {
    assert_eq!(i18n::other(i18n::ZH_CN), i18n::EN_US);
    assert_eq!(i18n::other(i18n::EN_US), i18n::ZH_CN);
}

#[test]
fn a_sheet_on_the_command_line_and_its_scale_are_read() {
    let args = Args::from(["a.png".to_string(), "--scale".to_string(), "4".to_string()])
        .expect("valid arguments");
    assert_eq!(args.path.as_deref(), Some(Path::new("a.png")));
    assert_eq!(args.scale, Some(4.0));
    assert!(
        Args::from(["--verify".to_string()]).is_err(),
        "--verify needs --shot"
    );
}

#[gpui::test]
fn opening_a_sheet_cuts_it_into_its_frames(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "framed.png");

    assert_eq!(slices(&editor, cx), FRAMES, "cut on opening, in reading order");
    let (ignored, selected, settled) = editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        (doc.ignored.clone(), doc.selection.clone(), editor.is_settled(cx))
    });
    assert!(ignored.is_empty());
    assert!(selected.is_empty(), "nothing is selected to begin with");
    assert!(settled, "a screenshot waits for the slices as well as the sheet");
}

#[gpui::test]
fn the_columns_fold_away_and_the_canvas_takes_their_room(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "columns.png");
    let canvas = canvas(&editor, cx);
    let (with_both, wide) = canvas.read_with(cx, |canvas, _| {
        (canvas.origin_points(), canvas.view_points())
    });
    assert_eq!(f32::from(with_both.x), 280.0, "the tools stand left of the canvas");

    cx.update(|_, cx| {
        editor.update(cx, |editor, cx| {
            editor.toggle_column(Side::Left, cx);
            editor.toggle_column(Side::Right, cx);
        })
    });
    draw(cx);
    let (bare, roomy) = canvas.read_with(cx, |canvas, _| (canvas.origin_points(), canvas.view_points()));
    assert_eq!(f32::from(bare.x), 0.0);
    assert_eq!(f32::from(bare.y), f32::from(with_both.y));
    assert!(
        roomy.0 > wide.0 && (roomy.0 - wide.0 - 560.0).abs() < 1.0,
        "the canvas gains both columns' width: {wide:?} then {roomy:?}"
    );
}

#[gpui::test]
fn exporting_writes_the_frames_and_says_so(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "exported.png");
    let dir = scratch("frames");
    std::fs::create_dir_all(&dir).expect("make a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.export_to(dir.clone(), cx)));
    cx.run_until_parked();

    assert_eq!(
        files(&dir),
        ["exported.json", "exported_0001.png", "exported_0002.png", "exported_0003.png"]
    );
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    let shown = toaster.read_with(cx, |toaster, _| toaster.shown());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].1, Some(ely_core::primitives::Severity::Success));
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn undo_and_redo_take_the_slices_back_and_forth(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "steps.png");
    let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
    cx.cx.update(|cx| {
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.select([0]);
            doc.move_selection(4, 0);
            cx.notify();
        })
    });
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx)[0], FRAMES[0].translated(4, 0));

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES, "undone");

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx)[0], FRAMES[0].translated(4, 0), "brought back");
}

#[gpui::test]
fn the_canvas_shows_the_frames_as_export_writes_them_when_asked(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "preview.png");
    let options = |cx: &mut VisualTestContext| canvas(&editor, cx).read_with(cx, |canvas, _| canvas.options());
    assert_eq!(options(cx).preview, false, "the sheet is shown as it is to begin with");
    assert!(options(cx).overlay, "the slices are drawn over it");

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_preview(true, cx)));
    draw(cx);
    assert!(options(cx).preview);

    // A slice moves under the preview: the tiles it left and came to are cut again.
    let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
    cx.cx.update(|cx| doc.update(cx, |doc, cx| {
        doc.select([1]);
        doc.move_selection(3, 0);
        cx.notify();
    }));
    draw(cx);
    assert_eq!(slices(&editor, cx)[1], FRAMES[1].translated(3, 0));

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_preview(false, cx)));
    draw(cx);
    assert!(!options(cx).preview);
}
