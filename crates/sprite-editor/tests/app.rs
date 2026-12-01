//! The editor's behaviour with a window behind it: opening sheets, zooming, language.
//! And checks on the copy and the command line that need no window.
//!
//! The test platform's window has two device pixels to a point, so a sheet at its actual
//! size is shown at two device pixels per sheet pixel.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use ely_core::{
    primitives::Severity,
    theme::{ActiveTheme, TextSize},
};
use gpui::{
    Context, point, px, CursorStyle, Decorations, Entity, ExternalPaths, FileDropEvent, Modifiers,
    MouseButton, Pixels, Point, ScrollDelta, ScrollEvent, TestAppContext, Tiling, VisualTestContext, size,
};
use sprite_core::{
    Colour, ExportOptions, FrameSize, Rect, SheetImage, Skin, Viewport, animation::Animation, export, pack,
    project,
};
use sprite_editor::{
    app::{Editor, Going, List, Opened, Operation, PlayReport, ReelForm, Scope},
    args::Args,
    canvas::{Canvas, Tool},
    i18n,
    panels::{columns::Side, thumbs::Thumbs},
    settings::{Column, Settings, labelled},
};
use sprite_core::{palette::Source, reel};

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

/// The paper of `framed()`.
const PAPER: sprite_core::Colour = sprite_core::Colour::rgb(0x66, 0xFF, 0x66);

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

/// A sheet of green paper holding `count` frames of magenta side by side, too many for the list to hold; where
/// it was written.
fn many_frames(name: &str, count: i32) -> PathBuf {
    let paper = image::Rgba([0x66, 0xFF, 0x66, 255]);
    let frame = image::Rgba([0xFF, 0x00, 0xFF, 255]);
    let png = image::RgbaImage::from_fn((2 + 11 * count) as u32, 12, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let in_frame = (0..count).any(|index| {
            let left = 2 + 11 * index;
            (left..left + 10).contains(&x) && (2..10).contains(&y)
        });
        if in_frame { frame } else { paper }
    });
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

/// Presses the button `which` of the question asked before the window closes or another file opens: `cancel`,
/// `discard` or `save`. The question has to be laid out first, to be found.
fn answer(cx: &mut VisualTestContext, which: &str) {
    let button = match which {
        "cancel" => "leave-cancel",
        "discard" => "leave-discard",
        "save" => "leave-save",
        _ => panic!("no answer {which}"),
    };
    draw(cx);
    let at = cx
        .debug_bounds(button)
        .unwrap_or_else(|| panic!("the question's {which} is not in the window"));
    cx.simulate_click(at.center(), Modifiers::default());
    cx.run_until_parked();
}

/// Whether the question of saving first is up, and what waits on its answer.
fn asking(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<Going> {
    editor.read_with(cx, |editor, _| editor.asking().cloned())
}

/// Takes a slice of the sheet away, a step that is not saved.
fn change_a_slice(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.select([0]);
            doc.checkpoint();
            doc.delete_selection();
            cx.notify();
        })
    });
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

/// The points of a pan on the canvas, starting off the sheet: where the button goes down, the move that is far
/// enough to begin the drag, the drag's first move, and the one after it.
///
/// On the sheet itself a press with the select tool takes hold of a slice, and moves it.
fn drag_points(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> [Point<Pixels>; 4] {
    [
        on_canvas(editor, cx, 30.0, 12.0),
        on_canvas(editor, cx, 50.0, 32.0),
        on_canvas(editor, cx, 70.0, 52.0),
        on_canvas(editor, cx, 90.0, 72.0),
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
    // No button is held, so wherever the pointer goes nothing is taken hold of.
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
            let along = on_canvas(&editor, cx, 110.0, 92.0);
            let back = on_canvas(&editor, cx, 20.0, 10.0);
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
    // since the button went down.
    move_along(cx, &[toolbar], Some(MouseButton::Left));
    assert_eq!(
        view(&canvas, cx),
        before
            .panned(
                (f32::from(toolbar.x) - f32::from(over.x)) * by,
                (f32::from(toolbar.y) - f32::from(over.y)) * by,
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

    // The same document written through the core alone gives the same bytes, as the command line does.
    let core = scratch("core");
    std::fs::create_dir_all(&core).expect("make a folder");
    let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
    cx.cx.update(|cx| {
        doc.update(cx, |doc, _| {
            sprite_core::export::run(
                doc,
                &core,
                &sprite_core::ExportOptions::default(),
                sprite_core::export::SheetName {
                    file: "exported.png",
                    stem: "exported",
                },
            )
            .expect("written out")
        })
    });
    assert_eq!(files(&core), files(&dir));
    for name in files(&dir) {
        assert_eq!(
            std::fs::read(dir.join(&name)).expect("bytes"),
            std::fs::read(core.join(&name)).expect("bytes"),
            "{name}"
        );
    }
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(core);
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

/// The window point over the sheet point (`sx`, `sy`), measured in sheet pixels from the sheet's corner.
fn over_sheet(editor: &Entity<Editor>, cx: &mut VisualTestContext, sx: f32, sy: f32) -> Point<Pixels> {
    let (origin, viewport, by) = canvas(editor, cx).read_with(cx, |canvas, _| {
        (canvas.origin_points(), canvas.viewport(), canvas.scale_factor())
    });
    let (x, y) = viewport.to_canvas(sx, sy);
    point(origin.x + px(x / by), origin.y + px(y / by))
}

/// How far the pointer goes in the window, in points, to cross one sheet pixel.
fn sheet_step(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> f32 {
    canvas(editor, cx).read_with(cx, |canvas, _| {
        canvas.viewport().scale / canvas.scale_factor()
    })
}

/// Clicks at the sheet point (`sx`, `sy`) with `modifiers` held, and lets the editor settle.
fn click_sheet(editor: &Entity<Editor>, cx: &mut VisualTestContext, sx: f32, sy: f32, modifiers: Modifiers) {
    let at = over_sheet(editor, cx, sx, sy);
    cx.simulate_click(at, modifiers);
    cx.run_until_parked();
}

/// The selected slices.
fn selection(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<usize> {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).selection.clone())
}

/// How the editor reads the sheet.
fn read_by(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> sprite_core::Background {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).background)
}

/// Drags with the left button from `from` to `to`.
///
/// The pointer first goes well past `to`, since a drag begins only once it has moved some way from where the
/// button went down; where it ends is what counts.
fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    let past = point(to.x + px(24.0), to.y + px(24.0));
    press(cx, MouseButton::Left, from);
    move_along(cx, &[past, to], Some(MouseButton::Left));
    release(cx, MouseButton::Left, to);
}

/// Device pixels in a point of the window.
fn device_per_point(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> f32 {
    canvas(editor, cx).read_with(cx, |canvas, _| canvas.scale_factor())
}

#[gpui::test]
fn a_press_on_a_slice_selects_it_and_a_drag_moves_it(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "moved.png");
    let step = sheet_step(&editor, cx);
    let over = over_sheet(&editor, cx, 8.5, 7.5);
    let to = point(over.x + px(3.0 * step), over.y + px(2.0 * step));

    press(cx, MouseButton::Left, over);
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), [0], "the press selects the slice under it");
    assert_eq!(slices(&editor, cx), FRAMES, "and moves nothing yet");

    // The pointer goes past where it ends, and back: the slice stands where that leaves it.
    let past = point(to.x + px(24.0), to.y + px(24.0));
    move_along(cx, &[past, to], Some(MouseButton::Left));
    assert_eq!(
        slices(&editor, cx)[0],
        FRAMES[0].translated(3, 2),
        "the slice follows the pointer"
    );
    release(cx, MouseButton::Left, to);
    assert_eq!(selection(&editor, cx), [0]);

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES, "the drag is one step");
}

#[gpui::test]
fn a_click_on_a_slice_selects_it_and_moves_nothing(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "clicked.png");
    let over = over_sheet(&editor, cx, 20.5, 5.5);
    cx.simulate_click(over, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), [1]);
    assert_eq!(slices(&editor, cx), FRAMES);
    let (undo, _) = editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        (doc.can_undo(), ())
    });
    assert!(!undo, "a click that moved nothing is no step");
}

#[gpui::test]
fn a_press_on_the_paper_pans_and_the_middle_button_pans_anywhere(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "paper.png");
    let step = sheet_step(&editor, cx);
    let canvas = canvas(&editor, cx);
    let before = view(&canvas, cx);

    // Paper between the frames and the sheet's edge.
    let by = device_per_point(&editor, cx);
    let over = over_sheet(&editor, cx, 20.5, 15.5);
    let to = point(over.x + px(4.0 * step), over.y - px(2.0 * step));
    drag(cx, over, to);
    assert_eq!(view(&canvas, cx), before.panned(4.0 * step * by, -2.0 * step * by).snapped());
    assert!(selection(&editor, cx).is_empty(), "no slice is under the paper");
    assert_eq!(slices(&editor, cx), FRAMES);

    // The middle button pans from a slice too.
    let on_slice = over_sheet(&editor, cx, 8.5, 7.5);
    let to = point(on_slice.x + px(6.0 * step), on_slice.y);
    let before = view(&canvas, cx);
    press(cx, MouseButton::Middle, on_slice);
    move_along(cx, &[to], Some(MouseButton::Middle));
    release(cx, MouseButton::Middle, to);
    assert_eq!(view(&canvas, cx), before.panned(6.0 * step * by, 0.0).snapped());
    assert_eq!(slices(&editor, cx), FRAMES, "the slice stays where it is");
}

#[gpui::test]
fn a_handle_resizes_the_selected_slice(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "resized.png");
    let frame = FRAMES[1];
    click_sheet(&editor, cx, 20.5, 5.5, Modifiers::default());
    assert_eq!(selection(&editor, cx), [1]);

    // The handle at the slice's bottom-right corner, pulled down and right to the sheet pixel inside it.
    let corner = over_sheet(&editor, cx, frame.right() as f32, frame.bottom() as f32);
    let to = over_sheet(&editor, cx, frame.right() as f32 + 2.5, frame.bottom() as f32 + 3.5);
    drag(cx, corner, to);
    assert_eq!(slices(&editor, cx)[1], Rect::new(frame.x, frame.y, frame.w + 3, frame.h + 4));

    // The handle in the middle of its top edge, pulled up: the width stays.
    let top = over_sheet(&editor, cx, frame.x as f32 + 5.0, frame.y as f32);
    let to = point(top.x, top.y - px(2.0 * sheet_step(&editor, cx)));
    let was = slices(&editor, cx)[1];
    drag(cx, top, to);
    assert_eq!(slices(&editor, cx)[1], Rect::new(was.x, was.y - 2, was.w, was.h + 2));

    // A press in the middle of the slice, out of reach of every handle, moves it whole.
    let inside = over_sheet(&editor, cx, frame.right() as f32 - 6.5, frame.bottom() as f32 + 2.5);
    let to = point(inside.x + px(sheet_step(&editor, cx)), inside.y);
    let was = slices(&editor, cx)[1];
    drag(cx, inside, to);
    assert_eq!(slices(&editor, cx)[1], was.translated(1, 0));
}

#[gpui::test]
fn control_and_shift_add_slices_to_the_selection_and_they_move_together(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "added.png");
    let step = sheet_step(&editor, cx);
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    click_sheet(&editor, cx, 33.5, 7.5, Modifiers { shift: true, ..Modifiers::default() });
    assert_eq!(selection(&editor, cx), [0, 2], "Shift adds");

    let over = over_sheet(&editor, cx, 8.5, 7.5);
    let to = point(over.x, over.y + px(2.0 * step));
    drag(cx, over, to);
    assert_eq!(slices(&editor, cx), [FRAMES[0].translated(0, 2), FRAMES[1], FRAMES[2].translated(0, 2)]);

    click_sheet(&editor, cx, 8.5, 9.5, Modifiers { control: true, ..Modifiers::default() });
    assert_eq!(selection(&editor, cx), [2], "Control switches a slice off");
}

#[gpui::test]
fn the_new_slice_tool_draws_a_slice(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "drawn.png");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_tool(sprite_editor::canvas::Tool::New, cx)));
    draw(cx);

    let from = over_sheet(&editor, cx, 20.5, 13.5);
    let to = over_sheet(&editor, cx, 30.5, 18.5);
    drag(cx, from, to);
    cx.run_until_parked();

    assert_eq!(slices(&editor, cx), [FRAMES[0], FRAMES[1], FRAMES[2], Rect::new(20, 13, 11, 6)]);
    assert_eq!(selection(&editor, cx), [3], "the slice drawn is selected");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES);

    // A click that does not drag draws nothing.
    cx.simulate_click(from, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES);
}

#[gpui::test]
fn a_slice_drawn_from_its_far_corner_takes_both_corners(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "drawn-back.png");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_tool(Tool::New, cx)));
    draw(cx);

    // From the bottom-right corner up and to the left: the same slice as the other way round.
    let from = over_sheet(&editor, cx, 30.5, 18.5);
    let to = over_sheet(&editor, cx, 20.5, 13.5);
    drag(cx, from, to);
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), [FRAMES[0], FRAMES[1], FRAMES[2], Rect::new(20, 13, 11, 6)]);

    // And inside a single pixel's row: one pixel wide.
    let from = over_sheet(&editor, cx, 30.5, 15.5);
    let to = over_sheet(&editor, cx, 25.5, 15.5);
    drag(cx, from, to);
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx)[4], Rect::new(25, 15, 6, 1));
}

#[gpui::test]
fn the_eyedropper_reads_the_paper_and_the_key_colour(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "picked.png");
    let ink = sprite_core::Colour::rgb(0x20, 0x40, 0x80);
    let key = sprite_core::Colour::rgb(0xFF, 0x00, 0xFF);
    assert_eq!((read_by(&editor, cx).sheet, read_by(&editor, cx).key), (PAPER, Some(key)));

    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| editor.set_tool(sprite_editor::canvas::Tool::Eyedropper, cx))
    });
    draw(cx);
    // The blob of ink in the first frame is at (5, 5); the frame's corner is key colour.
    let ink_at = over_sheet(&editor, cx, 5.5, 5.5);
    let key_at = over_sheet(&editor, cx, 3.5, 3.5);
    cx.simulate_mouse_move(ink_at, None, Modifiers::default());
    cx.simulate_mouse_down(ink_at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(ink_at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(read_by(&editor, cx).key, Some(ink), "the right button reads the key colour");
    assert!(editor.read_with(cx, |editor, cx| editor.is_settled(cx)), "the sheet was cut again");

    cx.simulate_click(key_at, Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(read_by(&editor, cx).sheet, key, "the left button reads the paper");
    assert!(editor.read_with(cx, |editor, cx| editor.is_settled(cx)));

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(read_by(&editor, cx).sheet, PAPER);
    assert_eq!(read_by(&editor, cx).key, Some(ink));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!((read_by(&editor, cx).sheet, read_by(&editor, cx).key), (PAPER, Some(key)));
    assert_eq!(slices(&editor, cx), FRAMES, "and the slices the first reading led to");
}

#[gpui::test]
fn the_keys_nudge_delete_and_step_through_the_slices(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "keys.png");
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    assert_eq!(selection(&editor, cx), [0], "the canvas has the keyboard");

    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx)[0], FRAMES[0].translated(1, 0));
    cx.simulate_keystrokes("shift-down");
    cx.run_until_parked();
    // Ten, less the three the sheet's bottom edge is short of.
    assert_eq!(slices(&editor, cx)[0], FRAMES[0].translated(1, 9), "Shift makes it ten");

    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), [1], "Tab goes on to the next slice");
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), [0]);

    let nudged = vec![FRAMES[0].translated(1, 9), FRAMES[1], FRAMES[2]];
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), [FRAMES[1], FRAMES[2]]);
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), nudged, "and Ctrl+Z brings it back");
    cx.simulate_keystrokes("secondary-shift-z");
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), [FRAMES[1], FRAMES[2]], "Ctrl+Shift+Z takes the step again");

    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(selection(&editor, cx).is_empty(), "Escape unselects");

    // With nothing selected, Tab moves the focus on out of the canvas instead of selecting.
    let was = slices(&editor, cx);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert!(selection(&editor, cx).is_empty());
    let canvas = canvas(&editor, cx);
    let focused = cx.update(|window, cx| {
        canvas.read_with(cx, |canvas, _| canvas.has_focus(window, cx))
    });
    assert!(!focused, "the keyboard is no longer the canvas's");
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), was, "and its keys do nothing");
}

#[gpui::test]
fn the_space_bar_makes_a_left_drag_pan_even_over_a_slice(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "space.png");
    let canvas = canvas(&editor, cx);
    let before = view(&canvas, cx);
    let over = over_sheet(&editor, cx, 8.5, 7.5);
    let to = point(over.x + px(30.0), over.y + px(30.0));

    let space = gpui::Keystroke::parse("space").expect("a key");
    cx.simulate_event(gpui::KeyDownEvent {
        keystroke: space.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.run_until_parked();
    assert!(canvas.read_with(cx, |canvas, _| canvas.space_held()));
    drag(cx, over, to);
    assert_ne!(view(&canvas, cx), before, "the sheet moved");
    assert_eq!(slices(&editor, cx), FRAMES, "and no slice did");

    // Let go of the space bar, and the same drag takes hold of the slice.
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: space,
    });
    cx.run_until_parked();
    assert!(!canvas.read_with(cx, |canvas, _| canvas.space_held()));
    let was = view(&canvas, cx);
    // The same slice, wherever the pan left it.
    let over = over_sheet(&editor, cx, 8.5, 7.5);
    let to = point(over.x + px(30.0), over.y);
    drag(cx, over, to);
    assert_eq!(view(&canvas, cx), was, "the sheet stays");
    assert_ne!(slices(&editor, cx), FRAMES, "the slice moves");
}

#[gpui::test]
fn the_menu_splits_merges_and_deletes(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "menu.png");
    // A right press on the first frame asks for its menu at that sheet pixel.
    let at = over_sheet(&editor, cx, 7.5, 7.5);
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(selection(&editor, cx), [0], "the slice under the pointer is the one selected");
    assert!(menu_asked(&editor, cx));
    // The menu holds the keyboard until it is closed.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.split_down(cx)));
    cx.run_until_parked();
    let halves = [Rect::new(3, 3, 4, 8), Rect::new(7, 3, 6, 8)];
    assert_eq!(&slices(&editor, cx)[..2], &halves, "cut at the pointer, top from bottom");
    assert_eq!(selection(&editor, cx), [0, 1]);

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.merge_selection(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES, "merged back into one");

    // Control adds a second slice to the selection, and the two become one around them both.
    click_sheet(&editor, cx, 33.5, 7.5, Modifiers { control: true, ..Modifiers::default() });
    assert_eq!(selection(&editor, cx), [0, 2]);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.merge_selection(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), [Rect::new(3, 3, 36, 8), FRAMES[1]]);

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.delete_selected(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), [FRAMES[1]]);
    assert!(selection(&editor, cx).is_empty());
}

/// Whether the pointer asked the editor for a menu.
fn menu_asked(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> bool {
    editor.read_with(cx, |editor, _| editor.menu_asked())
}




#[gpui::test]
fn the_slice_list_starts_at_the_first_slice_and_follows_the_selection(cx: &mut TestAppContext) {
    let path = many_frames("many.png", 20);
    let (editor, cx) = editor(cx, args(&path, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let list = editor.read_with(cx, |editor, _| editor.list().clone());
    let state = list.read_with(cx, |list, _| list.state().clone());
    assert_eq!(state.item_count(), 20);
    // Twenty rows of fifty points in a window that holds fewer: the first row is at the top.
    let (top, first, last) = list.read_with(cx, |list, _| {
        let state = list.state();
        (
            state.viewport_bounds().origin.y,
            state.bounds_for_item(0).map(|b| b.origin.y),
            state.bounds_for_item(19),
        )
    });
    assert_eq!(first, Some(top), "the list opens at its first slice");

    // A slice selected on the canvas, far down the list, comes into view.
    click_sheet(&editor, cx, (2.0 + 11.0 * 17.0 + 3.0) / 1.0 + 6.0, 5.5, Modifiers::default());
    cx.run_until_parked();
    draw(cx);
    let shown = list.read_with(cx, |list, _| {
        let state = list.state();
        (state.viewport_bounds(), state.bounds_for_item(17))
    });
    assert!(shown.1.is_some(), "the eighteenth row is laid out: {shown:?}");
    assert!(shown.1.is_some_and(|row| row.origin.y >= shown.0.origin.y), "{shown:?}");
    assert!(last.is_none(), "the last row is out of view to begin with");
}

#[gpui::test]
fn a_change_of_settings_cuts_the_sheet_again_as_one_step(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "settings.png");
    // The minimum area above a frame's size leaves no frame.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_min_area(81.0, cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert!(slices(&editor, cx).is_empty(), "no frame has 81 pixels");
    assert!(editor.read_with(cx, |editor, cx| editor.doc().read(cx).ignored.len()) == 3);
    assert!(!editor.read_with(cx, |editor, cx| editor.can_export(cx)), "nothing to export");

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_min_area(64.0, cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(slices(&editor, cx), FRAMES);

    // The grid, of four frames across and one down, with cells the frames' size.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_grid_mode(true, cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    let grid = slices(&editor, cx);
    assert_eq!(grid.len(), 8, "four across and two down on a 50 x 20 sheet, the last column cut short: {grid:?}");

    // Cells ten wide instead: five across, and the fifth column reaches the sheet's edge.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_cell_width(10.0, cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(slices(&editor, cx).len(), 10, "five across");
    assert_eq!(slices(&editor, cx)[4], Rect::new(40, 0, 10, 16));

    // Each change is a step: back past the grid, to the regions, then to no frames.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx).len(), 8);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx), FRAMES);
}

#[gpui::test]
fn the_properties_numbers_move_and_resize_the_selected_slice(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "numbers.png");
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_slice_x(10.0, cx);
            editor.set_slice_y(1.0, cx);
            editor.set_slice_width(20.0, cx);
            editor.set_slice_height(30.0, cx);
        })
    });
    cx.run_until_parked();
    // Brought in from the right by the width, and kept on the sheet by the height.
    assert_eq!(slices(&editor, cx)[0], Rect::new(10, 1, 20, 19));
    assert_eq!(selection(&editor, cx), [0]);

    // With two slices selected the numbers have no one slice to change.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.doc().update(cx, |doc, cx| {
        doc.select([0, 1]);
        cx.notify();
    })));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_slice_x(0.0, cx)));
    cx.run_until_parked();
    assert_eq!(slices(&editor, cx)[0], Rect::new(10, 1, 20, 19));
}

#[gpui::test]
fn a_name_typed_in_the_properties_is_the_slice_s_and_its_file_s(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "named.png");
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    let name = editor.read_with(cx, |editor, _| editor.name_input().clone());
    cx.cx.update(|cx| {
        name.update(cx, |name, cx| name.set_text("  victory  ".to_string(), cx));
        editor.update(cx, |editor, cx| editor.name_committed(cx));
    });
    cx.run_until_parked();
    let named = editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        (doc.slices[0].name.clone(), doc.slices[1].name.clone())
    });
    assert_eq!(named, (Some("victory".to_string()), None), "trimmed, and the other slices keep theirs");

    // The field follows the selection, showing each slice's own name or its template.
    click_sheet(&editor, cx, 20.5, 5.5, Modifiers::default());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(name.read_with(cx, |name, _| name.text().to_string()), "");
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(name.read_with(cx, |name, _| name.text().to_string()), "victory");

    let dir = scratch("named-frames");
    std::fs::create_dir_all(&dir).expect("make a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.export_to(dir.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(files(&dir), ["named.json", "named_0002.png", "named_0003.png", "victory.png"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn an_export_waits_for_a_template_it_can_read(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "template.png");
    assert!(editor.read_with(cx, |editor, cx| editor.can_export(cx)));
    let template = editor.read_with(cx, |editor, _| editor.template().clone());
    cx.cx.update(|cx| template.update(cx, |template, cx| template.set_text("{nope}".to_string(), cx)));
    cx.run_until_parked();
    assert!(!editor.read_with(cx, |editor, cx| editor.can_export(cx)), "no token of that name");
    let dir = scratch("nowritten");
    std::fs::create_dir_all(&dir).expect("make a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.export_to(dir.clone(), cx)));
    cx.run_until_parked();
    assert!(files(&dir).is_empty(), "nothing is written with names that cannot be");

    cx.cx.update(|cx| template.update(cx, |template, cx| template.set_text("{stem}_{index}".to_string(), cx)));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_trim(true, cx)));
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, cx| editor.can_export(cx)));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.export_to(dir.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(files(&dir), ["template.json", "template_1.png", "template_2.png", "template_3.png"]);
    // Trimmed to the blob of ink.
    let cut = sprite_core::SheetImage::load(&dir.join("template_1.png")).expect("a PNG");
    assert_eq!((cut.w, cut.h), (4, 4));
    let _ = std::fs::remove_dir_all(dir);
}

// Frames.

/// The ink of `framed()`, and two colours no sheet holds.
const INK: Colour = Colour::rgb(0x20, 0x40, 0x80);
const RED: Colour = Colour::rgb(0xFF, 0x00, 0x00);
const BLUE: Colour = Colour::rgb(0x00, 0x00, 0xFF);
/// Nothing shows: the eraser's pixel.
const CLEAR: [u8; 4] = [0, 0, 0, 0];
/// The frame's key colour as export leaves it in a frame: its colour kept, showing nothing.
const KEY_CLEAR: [u8; 4] = [0xFF, 0x00, 0xFF, 0x00];

/// An editor with `framed()` open and cut, shown at `scale`, with the editor and its window.
fn opened<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let path = framed(name);
    let (editor, cx) = editor(cx, args(&path, Some(scale)));
    cx.run_until_parked();
    draw(cx);
    cx.run_until_parked();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    (editor, cx)
}

/// An editor with a frame made of the first slice on show, each of its pixels `scale` device pixels wide.
fn frame_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let (editor, cx) = opened(cx, name, scale);
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame(cx)));
    cx.run_until_parked();
    draw(cx);
    cx.run_until_parked();
    (editor, cx)
}

/// The pixels of the top layer of the frame at `index`, as they stand.
fn frame_pixels(editor: &Entity<Editor>, cx: &mut VisualTestContext, index: usize) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        editor.doc().read(cx).frames[index]
            .top()
            .expect("a layer")
            .bgra
            .clone()
    })
}

/// The pixel at (`x`, `y`) of the top layer of the frame at `index`, by the width it had when `pixels` was taken.
fn pixel(pixels: &[u8], w: i32, x: i32, y: i32) -> [u8; 4] {
    let at = ((y * w + x) * 4) as usize;
    pixels[at..at + 4].try_into().expect("a pixel")
}

/// The size of the frame at `index`.
fn frame_size(editor: &Entity<Editor>, cx: &mut VisualTestContext, index: usize) -> (i32, i32) {
    editor.read_with(cx, |editor, cx| {
        let frame = &editor.doc().read(cx).frames[index];
        (frame.w, frame.h)
    })
}

/// How many frames the document holds.
fn frames(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames.len())
}

/// The window point over the pixel (`x`, `y`) of whatever the canvas shows.
fn over_pixel(editor: &Entity<Editor>, cx: &mut VisualTestContext, x: i32, y: i32) -> Point<Pixels> {
    over_sheet(editor, cx, x as f32 + 0.5, y as f32 + 0.5)
}

/// Drags with the left button along the pixels `path`, from one to the next. The first move is the one that
/// starts the drag, which the canvas does not hear.
fn drag_pixels(cx: &mut VisualTestContext, path: &[Point<Pixels>]) {
    let (first, rest) = path.split_first().expect("somewhere to start");
    press(cx, MouseButton::Left, *first);
    move_along(cx, rest, Some(MouseButton::Left));
    release(cx, MouseButton::Left, *rest.last().expect("a drag moves"));
}

/// Makes `tool` the one in hand, and lays the canvas out with it.
fn take(editor: &Entity<Editor>, cx: &mut VisualTestContext, tool: Tool) {
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_tool(tool, cx)));
    draw(cx);
}

/// Makes `colour` the one the tools draw in.
fn paint_with(editor: &Entity<Editor>, cx: &mut VisualTestContext, colour: Colour) {
    let [blue, green, red, alpha] = colour.0;
    let share = |channel: u8| f32::from(channel) / 255.0;
    let shown = gpui::Hsla::from(gpui::Rgba {
        r: share(red),
        g: share(green),
        b: share(blue),
        a: share(alpha),
    });
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_colour(shown, cx)));
}

/// Takes a step back, and lays the canvas out.
fn step_back(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    draw(cx);
}

/// A click at the pixel (`x`, `y`).
fn click_pixel(editor: &Entity<Editor>, cx: &mut VisualTestContext, x: i32, y: i32) {
    let at = over_pixel(editor, cx, x, y);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

/// Drags with the left button from the pixel (`x0`, `y0`) to the pixel (`x1`, `y1`), by way of a pixel a step
/// from the start, which starts the drag.
fn drag_pixels_from(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    (x0, y0): (i32, i32),
    (x1, y1): (i32, i32),
) {
    let (step_x, step_y) = ((x1 - x0).signum(), (y1 - y0).signum());
    let path = [
        over_pixel(editor, cx, x0, y0),
        over_pixel(editor, cx, x0 + step_x, y0 + step_y),
        over_pixel(editor, cx, x1, y1),
    ];
    drag_pixels(cx, &path);
    cx.run_until_parked();
}

/// What export shows of the slice at `index` of the editor's sheet.
fn exported(editor: &Entity<Editor>, cx: &mut VisualTestContext, index: usize) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        export::picture(
            &doc.source,
            &doc.background,
            doc.slices[index].rect,
            doc.key_box(index),
        )
        .bgra
    })
}

#[gpui::test]
fn a_slice_becomes_a_frame_that_takes_the_sheet_s_place_on_the_canvas(cx: &mut TestAppContext) {
    let (editor, cx) = opened(cx, "made.png", 16.0);
    let sheet_view = view(&canvas(&editor, cx), cx);
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame(cx)));
    cx.run_until_parked();
    draw(cx);
    cx.run_until_parked();

    // One frame, showing what export shows of the slice, by the name export would give it.
    assert_eq!(frames(&editor, cx), 1);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(0));
    assert_eq!(frame_size(&editor, cx, 0), (10, 8));
    assert_eq!(frame_pixels(&editor, cx, 0), exported(&editor, cx, 0));
    let named = editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames[0].name.clone());
    assert_eq!(named, "made_0001");

    // The canvas shows the frame where the sheet was, at the scale asked for, with the list of frames beside.
    let canvas = canvas(&editor, cx);
    assert_eq!(shown(&canvas, cx).0, Some((10, 8)));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.shows_frame()), Some(0));
    assert_eq!(scale(&canvas, cx), 16.0);
    let list = editor.read_with(cx, |editor, _| editor.frames().clone());
    assert_eq!(list.read_with(cx, |list, _| list.state().item_count()), 1);
    // The pencil is in hand: the select tool has nothing to do on a frame.
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.options().tool), Tool::Pencil);

    // Painting on it leaves the sheet's slices alone: the two have nothing to do with each other.
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 1, 1);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 1, 1), RED.0);
    assert_eq!(slices(&editor, cx), FRAMES);

    // Back to the sheet, where it stood, with the select tool.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_sheet(cx)));
    draw(cx);
    assert_eq!(shown(&canvas, cx).0, Some((50, 20)));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.shows_frame()), None);
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.options().tool), Tool::Select);
    assert_eq!(view(&canvas, cx), sheet_view, "the sheet is where it was left");

    // The stroke and the making of the frame are each a step.
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), exported(&editor, cx, 0));
    step_back(&editor, cx);
    assert_eq!(frames(&editor, cx), 0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    assert_eq!(frames(&editor, cx), 1);
}

#[gpui::test]
fn a_frame_is_shown_again_unchanged_and_a_frame_taken_away_leaves_the_sheet(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "again.png", 8.0);
    let before = view(&canvas(&editor, cx), cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_sheet(cx)));
    draw(cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    draw(cx);
    // Coming back to a frame already on show lately, it is placed as it was left.
    assert_eq!(view(&canvas(&editor, cx), cx), before);

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.remove_frame(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frames(&editor, cx), 0);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), None);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
    step_back(&editor, cx);
    assert_eq!(frames(&editor, cx), 1, "taking it away is a step");
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), None, "but the sheet stays on show");
}

#[gpui::test]
fn the_whole_sheet_becomes_a_frame_as_it_is(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "whole.png");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frame_size(&editor, cx, 0), (50, 20));
    let source = editor.read_with(cx, |editor, cx| editor.doc().read(cx).source.bgra.clone());
    assert_eq!(frame_pixels(&editor, cx, 0), source, "no colour made transparent");
    assert_eq!(
        editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames[0].name.clone()),
        "whole",
        "named after the sheet"
    );
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
}

#[gpui::test]
fn the_pencil_paints_a_stroke_without_a_gap_and_a_click_one_pixel(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "stroke.png", 16.0);
    let before = frame_pixels(&editor, cx, 0);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);

    // A click: one pixel.
    click_pixel(&editor, cx, 2, 1);
    let clicked = frame_pixels(&editor, cx, 0);
    assert_eq!(pixel(&clicked, 10, 2, 1), RED.0);
    for at in (0..clicked.len()).step_by(4) {
        let (x, y) = ((at / 4 % 10) as i32, (at / 40) as i32);
        if (x, y) != (2, 1) {
            assert_eq!(&clicked[at..at + 4], &before[at..at + 4], "({x}, {y})");
        }
    }
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), before, "the click is a step");

    // A drag: from where it went down to each place the pointer comes to, a pixel a step.
    let along = [
        over_pixel(&editor, cx, 0, 0),
        over_pixel(&editor, cx, 2, 0),
        over_pixel(&editor, cx, 4, 0),
        over_pixel(&editor, cx, 4, 2),
        over_pixel(&editor, cx, 7, 2),
    ];
    drag_pixels(cx, &along);
    cx.run_until_parked();
    let stroked = frame_pixels(&editor, cx, 0);
    for (x, y) in [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0), (4, 1), (4, 2), (5, 2), (6, 2), (7, 2)] {
        assert_eq!(pixel(&stroked, 10, x, y), RED.0, "({x}, {y}) is on the stroke");
    }
    for (x, y) in [(1, 1), (5, 0), (0, 7), (9, 7)] {
        assert_eq!(pixel(&stroked, 10, x, y), pixel(&before, 10, x, y), "({x}, {y}) is off it");
    }

    // The stroke is one step, and what the canvas shows is what the frame holds.
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), before);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frame_pixels(&editor, cx, 0), stroked);
}

#[gpui::test]
fn the_eraser_clears_and_the_fill_takes_one_colour_edge_to_edge(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "bucket.png", 16.0);

    // The eraser: a drag leaves nothing where it went, in the colour it had.
    take(&editor, cx, Tool::Eraser);
    drag_pixels_from(&editor, cx, (4, 4), (7, 4));
    let erased = frame_pixels(&editor, cx, 0);
    for x in 4..8 {
        assert_eq!(pixel(&erased, 10, x, 4), CLEAR, "({x}, 4)");
    }
    assert_eq!(pixel(&erased, 10, 4, 5), INK.0, "and nowhere else");
    step_back(&editor, cx);

    // The fill: a click on a pixel takes every pixel of its colour joined to it. The frame's key colour is
    // transparent, and all one region around the blob of ink.
    take(&editor, cx, Tool::Fill);
    paint_with(&editor, cx, BLUE);
    click_pixel(&editor, cx, 0, 0);
    let filled = frame_pixels(&editor, cx, 0);
    assert_eq!(pixel(&filled, 10, 9, 7), BLUE.0, "the far corner, by the same colour");
    assert_eq!(pixel(&filled, 10, 5, 5), INK.0, "the blob is walled in by its colour");
    step_back(&editor, cx);

    // A click on the ink takes the blob, and no further than its edge.
    click_pixel(&editor, cx, 3, 3);
    let filled = frame_pixels(&editor, cx, 0);
    for x in 2..6 {
        assert_eq!(pixel(&filled, 10, x, 3), BLUE.0, "({x}, 3)");
    }
    assert_eq!(pixel(&filled, 10, 6, 3), KEY_CLEAR, "and no further than the blob's edge");
}

#[gpui::test]
fn a_line_a_rectangle_and_an_ellipse_are_drawn_from_press_to_release(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "shapes.png", 16.0);
    let before = frame_pixels(&editor, cx, 0);
    paint_with(&editor, cx, RED);

    take(&editor, cx, Tool::Line);
    drag_pixels_from(&editor, cx, (0, 0), (9, 7));
    let drawn = frame_pixels(&editor, cx, 0);
    for (x, y) in [(0, 0), (1, 1), (2, 2), (3, 2), (4, 3), (5, 4), (6, 5), (7, 5), (8, 6), (9, 7)] {
        assert_eq!(pixel(&drawn, 10, x, y), RED.0, "({x}, {y}) is on the line");
    }
    assert_eq!(pixel(&drawn, 10, 6, 4), pixel(&before, 10, 6, 4), "(6, 4) is beside it");
    assert_eq!(pixel(&drawn, 10, 4, 4), pixel(&before, 10, 4, 4));
    step_back(&editor, cx);

    take(&editor, cx, Tool::Rectangle);
    drag_pixels_from(&editor, cx, (1, 1), (6, 5));
    let drawn = frame_pixels(&editor, cx, 0);
    for (x, y) in [(1, 1), (6, 1), (1, 5), (6, 5), (3, 1), (1, 3), (6, 3), (3, 5)] {
        assert_eq!(pixel(&drawn, 10, x, y), RED.0, "({x}, {y}) is on the sides");
    }
    assert_eq!(pixel(&drawn, 10, 3, 3), pixel(&before, 10, 3, 3), "inside is left");
    step_back(&editor, cx);

    // Filled, once asked.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_filled(true, cx)));
    draw(cx);
    drag_pixels_from(&editor, cx, (1, 1), (6, 5));
    let drawn = frame_pixels(&editor, cx, 0);
    assert_eq!(pixel(&drawn, 10, 3, 3), RED.0, "filled");
    step_back(&editor, cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_filled(false, cx)));
    draw(cx);

    take(&editor, cx, Tool::Ellipse);
    drag_pixels_from(&editor, cx, (0, 0), (8, 4));
    let drawn = frame_pixels(&editor, cx, 0);
    // A 9 x 5 ellipse: its ring as `paint::ellipse` draws it.
    assert_eq!(pixel(&drawn, 10, 4, 0), RED.0, "top");
    assert_eq!(pixel(&drawn, 10, 0, 2), RED.0, "left");
    assert_eq!(pixel(&drawn, 10, 8, 2), RED.0, "right");
    assert_eq!(pixel(&drawn, 10, 4, 4), RED.0, "bottom");
    assert_eq!(pixel(&drawn, 10, 4, 2), pixel(&before, 10, 4, 2), "inside is left");
    assert_eq!(pixel(&drawn, 10, 0, 0), pixel(&before, 10, 0, 0), "the corner is outside");
    step_back(&editor, cx);

    // A click without a drag draws a shape one pixel large.
    click_pixel(&editor, cx, 7, 6);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 7, 6), RED.0);

    // The click is a step too, as each shape was; with them all undone, the frame is as it began.
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), before);
}

#[gpui::test]
fn a_selection_keeps_the_tools_to_it_delete_clears_it_and_the_move_tool_carries_it(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "select.png", 16.0);
    let canvas = canvas(&editor, cx);

    // A drag with the marquee tool draws a selection.
    take(&editor, cx, Tool::Marquee);
    drag_pixels_from(&editor, cx, (2, 2), (5, 5));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(2, 2, 4, 4)));
    // A click takes it away.
    click_pixel(&editor, cx, 8, 7);
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), None);
    drag_pixels_from(&editor, cx, (5, 5), (2, 2));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(2, 2, 4, 4)), "whichever corner it starts from");

    // The pencil keeps to it.
    let before = frame_pixels(&editor, cx, 0);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    drag_pixels_from(&editor, cx, (0, 0), (9, 7));
    let drawn = frame_pixels(&editor, cx, 0);
    for at in (0..drawn.len()).step_by(4) {
        let (x, y) = ((at / 4 % 10) as i32, (at / 40) as i32);
        if (2..6).contains(&x) && (2..6).contains(&y) {
            continue;
        }
        assert_eq!(&drawn[at..at + 4], &before[at..at + 4], "({x}, {y}) is outside the selection");
    }
    step_back(&editor, cx);

    // Delete clears what the selection holds, and nothing else.
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    let cleared = frame_pixels(&editor, cx, 0);
    for x in 2..6 {
        for y in 2..6 {
            assert_eq!(pixel(&cleared, 10, x, y), CLEAR, "({x}, {y})");
        }
    }
    assert_eq!(pixel(&cleared, 10, 1, 2), pixel(&before, 10, 1, 2));
    assert_eq!(pixel(&cleared, 10, 6, 5), pixel(&before, 10, 6, 5));
    step_back(&editor, cx);

    // Something to carry: the frame filled with a colour round the blob.
    take(&editor, cx, Tool::Fill);
    paint_with(&editor, cx, BLUE);
    click_pixel(&editor, cx, 9, 7);
    let filled = frame_pixels(&editor, cx, 0);
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(2, 2, 4, 4)), "still selected");

    // The move tool carries the selection's pixels from where the pointer holds them.
    take(&editor, cx, Tool::Move);
    let from = over_pixel(&editor, cx, 3, 3);
    let past = over_pixel(&editor, cx, 6, 4);
    let to = over_pixel(&editor, cx, 7, 5);
    press(cx, MouseButton::Left, from);
    move_along(cx, &[past, to], Some(MouseButton::Left));
    release(cx, MouseButton::Left, to);
    cx.run_until_parked();
    let moved = frame_pixels(&editor, cx, 0);
    for x in 0..4 {
        for y in 0..4 {
            let was = pixel(&filled, 10, x + 2, y + 2);
            assert_eq!(pixel(&moved, 10, x + 6, y + 4), was, "({x}, {y}) carried three along and two down");
            assert_eq!(pixel(&moved, 10, x + 2, y + 2), CLEAR, "and nothing left where it stood");
        }
    }
    // The canvas shows the pixels where they were carried.
    draw(cx);
    let image = canvas.read_with(cx, |canvas, _| canvas.image().unwrap().clone());
    let carried = pixel(&moved, 10, 7, 5);
    let at = ((5 * image.w + 7) * 4) as usize;
    assert_eq!(&image.bgra[at..at + 4], &carried);

    // One step, with the fill's own step under it.
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), filled);
}

#[gpui::test]
fn the_keys_of_the_frame_are_delete_the_arrows_and_escape(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "keys-frame.png", 16.0);
    let canvas = canvas(&editor, cx);
    take(&editor, cx, Tool::Fill);
    paint_with(&editor, cx, BLUE);
    click_pixel(&editor, cx, 9, 7);
    take(&editor, cx, Tool::Marquee);
    drag_pixels_from(&editor, cx, (0, 0), (3, 3));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(0, 0, 4, 4)));
    let before = frame_pixels(&editor, cx, 0);

    // An arrow moves the selection's pixels a pixel, and the selection with them.
    cx.simulate_keystrokes("right");
    cx.run_until_parked();
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(1, 0, 4, 4)));
    let nudged = frame_pixels(&editor, cx, 0);
    assert_eq!(pixel(&nudged, 10, 1, 0), pixel(&before, 10, 0, 0));
    assert_eq!(pixel(&nudged, 10, 0, 0), CLEAR);
    cx.simulate_keystrokes("shift-down");
    cx.run_until_parked();
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(1, 4, 4, 4)), "ten, less the four the frame's bottom is short of");
    let twice = frame_pixels(&editor, cx, 0);
    assert_eq!(pixel(&twice, 10, 1, 4), pixel(&before, 10, 0, 0));
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), nudged);

    // Escape takes the selection; with none, it leaves the frame.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.marquee()), None);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(0));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), None);
    assert_eq!(shown(&canvas, cx).0, Some((50, 20)));
}

#[gpui::test]
fn flipping_and_turning_change_the_frame_and_its_size_on_the_canvas(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "turned.png", 16.0);
    let canvas = canvas(&editor, cx);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 1, 1);
    let red_at = |cx: &mut VisualTestContext, w: i32, x: i32, y: i32| pixel(&frame_pixels(&editor, cx, 0), w, x, y) == RED.0;

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.flip_frame(true, cx)));
    cx.run_until_parked();
    assert!(red_at(cx, 10, 8, 1), "left from right");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.flip_frame(false, cx)));
    cx.run_until_parked();
    assert!(red_at(cx, 10, 8, 6), "then top from bottom");
    step_back(&editor, cx);
    assert!(red_at(cx, 10, 8, 1), "one step for the second turn");

    // A quarter turn the other way: the sides trade places, on the canvas too.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.turn_frame(-1, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frame_size(&editor, cx, 0), (8, 10));
    assert_eq!(shown(&canvas, cx).0, Some((8, 10)));
    // Counter-clockwise from (8, 1) in a 10 x 8 frame: (y, w - 1 - x) = (1, 1).
    assert!(red_at(cx, 8, 1, 1));
    step_back(&editor, cx);
    assert_eq!(frame_size(&editor, cx, 0), (10, 8));
    draw(cx);
    assert_eq!(shown(&canvas, cx).0, Some((10, 8)));

    // With a selection, only it turns over.
    take(&editor, cx, Tool::Marquee);
    drag_pixels_from(&editor, cx, (6, 0), (9, 3));
    paint_with(&editor, cx, BLUE);
    take(&editor, cx, Tool::Pencil);
    click_pixel(&editor, cx, 7, 1);
    let before = frame_pixels(&editor, cx, 0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.flip_frame(true, cx)));
    cx.run_until_parked();
    let flipped = frame_pixels(&editor, cx, 0);
    // The selection is (6, 0, 4, 4): (7, 1) turns over to (6 + 3 - (7 - 6), 1) = (8, 1).
    assert_eq!(pixel(&flipped, 10, 8, 1), BLUE.0);
    assert_eq!(pixel(&flipped, 10, 1, 1), pixel(&before, 10, 1, 1), "outside it nothing moves");
}

#[gpui::test]
fn a_frame_is_saved_as_it_shows_and_opens_again_the_same(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "roundtrip.png", 16.0);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 1, 1);
    take(&editor, cx, Tool::Eraser);
    click_pixel(&editor, cx, 5, 5);
    let painted = editor.read_with(cx, |editor, cx| editor.doc().read(cx).frame_picture(0).expect("a frame").bgra.clone());

    // Saved by its name, and the file is what the frame shows.
    let dir = scratch("saved-frame");
    std::fs::create_dir_all(&dir).expect("a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_frames_to(dir.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(files(&dir), ["roundtrip_0001.png"]);
    let saved = std::fs::read(dir.join("roundtrip_0001.png")).expect("the PNG");

    // Opened again, as the sheet this time, and made a frame of whole: the same pixels. The frame painted on
    // is not saved, so whether to keep the project of it is asked first: not.
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            let typed = dir.join("roundtrip_0001.png").display().to_string();
            editor.open_typed(typed, cx)
        })
    });
    cx.run_until_parked();
    assert!(matches!(asking(&editor, cx), Some(Going::Open(_))), "asked before it goes");
    answer(cx, "discard");
    cx.run_until_parked();
    draw(cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frame_size(&editor, cx, 0), (10, 8));
    let again = editor.read_with(cx, |editor, cx| editor.doc().read(cx).frame_picture(0).expect("a frame").bgra.clone());
    assert_eq!(again, painted, "open, paint, save, open: the same pixels");
    assert_eq!(frames(&editor, cx), 1, "the old sheet's frames went with the old sheet");

    // Saved again, it is the same file.
    let again_dir = scratch("saved-again");
    std::fs::create_dir_all(&again_dir).expect("a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_frames_to(again_dir.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(files(&again_dir), ["roundtrip_0001.png"]);
    assert_eq!(std::fs::read(again_dir.join("roundtrip_0001.png")).expect("the PNG"), saved);
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(again_dir);
}

#[gpui::test]
fn the_frames_list_follows_the_frame_on_show_and_every_frame_is_saved_by_its_name(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "listed.png", 8.0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    assert_eq!(frames(&editor, cx), 2);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(1), "the one just made is on show");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(0));
    draw(cx);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((10, 8)));

    let dir = scratch("all-frames");
    std::fs::create_dir_all(&dir).expect("a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_frames_to(dir.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(files(&dir), ["listed.png", "listed_0001.png"]);
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    assert_eq!(
        toaster.read_with(cx, |toaster, _| toaster.shown().len()),
        1,
        "it says so"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_tools_are_chosen_by_their_letters_and_the_eyedropper_sets_the_colour(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "letters.png", 8.0);
    let canvas = canvas(&editor, cx);
    let tool = |cx: &mut VisualTestContext| canvas.read_with(cx, |canvas, _| canvas.options().tool);
    for (letter, expected) in [
        ("e", Tool::Eraser),
        ("g", Tool::Fill),
        ("l", Tool::Line),
        ("r", Tool::Rectangle),
        ("o", Tool::Ellipse),
        ("m", Tool::Marquee),
        ("v", Tool::Move),
        ("i", Tool::Eyedropper),
        ("b", Tool::Pencil),
    ] {
        cx.simulate_keystrokes(letter);
        cx.run_until_parked();
        cx.run_until_parked();
        draw(cx);
        assert_eq!(tool(cx), expected, "{letter}");
    }

    // The eyedropper reads the colour under the pointer: the blob of ink.
    take(&editor, cx, Tool::Eyedropper);
    click_pixel(&editor, cx, 5, 5);
    assert_eq!(editor.read_with(cx, |editor, _| editor.colour()), INK);

    // The eyedropper works on the sheet as well, so it stays in hand there; the pencil is put away for the
    // select tool, and the letters of the frame's tools do nothing.
    cx.simulate_keystrokes("b");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(tool(cx), Tool::Pencil);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_sheet(cx)));
    draw(cx);
    assert_eq!(tool(cx), Tool::Select);
    cx.simulate_keystrokes("e");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(tool(cx), Tool::Select);
    // Back on the frame, the pencil comes back.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    draw(cx);
    assert_eq!(tool(cx), Tool::Pencil);
}

#[gpui::test]
fn tab_steps_through_the_frames_and_an_eyedropper_reads_an_opaque_colour(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "stepping.png", 8.0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    assert_eq!(frames(&editor, cx), 2);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(1));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    cx.run_until_parked();
    draw(cx);

    // On to the next frame, round the list, and back.
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(1));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)), "the canvas follows");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(0), "round the list");
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(1));

    // The eyedropper reads a colour to draw with: off a pixel that shows nothing, the colour it keeps, opaque.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    cx.run_until_parked();
    draw(cx);
    take(&editor, cx, Tool::Eyedropper);
    click_pixel(&editor, cx, 0, 0);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.colour()),
        Colour([0xFF, 0x00, 0xFF, 255]),
        "the key colour's own, opaque"
    );
}

#[gpui::test]
fn a_second_sheet_is_placed_as_asked_though_the_window_did_not_resize(cx: &mut TestAppContext) {
    // The first sheet is shown at twice its size, by the command line.
    let (editor, cx) = cut_open(cx, "first.png");
    let first = view(&canvas(&editor, cx), cx);

    // The second, of another size, asks to be fitted. Until M2 the canvas only placed a sheet when its own
    // size changed, so in a window that stayed put the second sheet kept the first one's view.
    let second = sheet("second.png", 400, 200);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            let typed = second.display().to_string();
            editor.open_typed(typed, cx)
        })
    });
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    let canvas = canvas(&editor, cx);
    let (size, by) = canvas.read_with(cx, |canvas, _| (canvas.view_size(), canvas.scale_factor()));
    assert_eq!(
        view(&canvas, cx),
        Viewport::fitted(size.0, size.1, 400.0, 200.0, 24.0, by),
        "fitted, with the canvas's margin of 24 device pixels"
    );
    assert_ne!(view(&canvas, cx), first);
    let _ = std::fs::remove_file(second);
}

#[gpui::test]
fn a_sheet_opened_while_a_frame_is_on_show_leaves_no_frame_on_show(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "replaced.png", 8.0);
    let other = sheet("other.png", 40, 24);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            let typed = other.display().to_string();
            editor.open_typed(typed, cx)
        })
    });
    cx.run_until_parked();
    // The frame is not saved, so it is asked about; answered that it need not be.
    assert!(matches!(asking(&editor, cx), Some(Going::Open(_))));
    answer(cx, "discard");
    cx.run_until_parked();
    // The old sheet's frames went with the old sheet, and none is on show.
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), None);
    draw(cx);
    assert_eq!(frames(&editor, cx), 0);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((40, 24)));
    let _ = std::fs::remove_file(other);
}

/// An editor with `framed()` open at `scale`, a frame of each slice, the third turned on its side, and an
/// animation walking through them on show from its first moment: `walk`, whose stage is 10 x 10, where a
/// 10 x 8 frame stands two rows down and the turned one a column in.
fn walked<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let (editor, cx) = opened(cx, name, scale);
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            for index in 0..3 {
                doc.checkpoint();
                let frame = doc
                    .frame_from_slice(index, format!("walk_000{}", index + 1))
                    .expect("a frame");
                doc.add_frame(frame);
            }
            doc.checkpoint();
            doc.rotate(2, 1);
            doc.checkpoint();
            doc.add_animation(Animation::new("walk", [0, 1, 2, 1], 100).expect("an animation"))
                .expect("an animation");
            cx.notify();
        });
        editor.update(cx, |editor, cx| editor.show_animation(0, cx));
    });
    cx.run_until_parked();
    draw(cx);
    cx.run_until_parked();
    (editor, cx)
}

/// The pixels of the image the canvas shows.
fn shown_pixels(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<u8> {
    canvas(editor, cx).read_with(cx, |canvas, _| {
        canvas.image().expect("an image").bgra.clone()
    })
}

/// What the document says the moment `at` of the animation on show shows, with the skin `skin`.
fn stage_pixels(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    at: usize,
    skin: Option<Skin>,
) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        editor
            .doc()
            .read(cx)
            .stage(0, at, skin)
            .expect("a stage")
            .bgra
    })
}

/// Shows the moment `at` of the animation on show, and lets the canvas show it.
fn at_moment(editor: &Entity<Editor>, cx: &mut VisualTestContext, at: usize) {
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_moment(at, cx)));
    cx.run_until_parked();
    draw(cx);
}

/// Which animation is on show, which of its moments, and so which frame.
fn on_show(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> (Option<usize>, usize, Option<usize>) {
    editor.read_with(cx, |editor, _| (editor.animation(), editor.moment(), editor.frame()))
}

#[gpui::test]
fn an_animation_shows_on_a_stage_with_each_frame_on_its_feet(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "walked.png", 16.0);
    let canvas = canvas(&editor, cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)));
    assert_eq!(
        canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.options().tool)),
        (Some(0), Tool::Pencil)
    );

    // The image is the stage, as large as the largest frame, and it keeps that size; what it shows is
    // what the document says the moment shows.
    assert_eq!(shown(&canvas, cx).0, Some((10, 10)));
    for (at, frame) in [(0, 0), (1, 1), (2, 2), (3, 1)] {
        at_moment(&editor, cx, at);
        assert_eq!(on_show(&editor, cx), (Some(0), at, Some(frame)));
        assert_eq!(shown(&canvas, cx).0, Some((10, 10)));
        assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, at, None));
    }

    // Tab steps through the moments, round the animation, and back.
    at_moment(&editor, cx, 0);
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 1, Some(1)));
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, None),
        "the canvas follows"
    );
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)), "round the animation");
    cx.simulate_keystrokes("shift-tab");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 3, Some(1)));

    // Back to the sheet: no animation is on show, and the sheet is where it was.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_sheet(cx)));
    draw(cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(shown(&canvas, cx).0, Some((50, 20)));
}

#[gpui::test]
fn the_tools_work_in_the_frame_s_own_pixels_wherever_it_stands_on_the_stage(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "placed.png", 16.0);
    // The first frame, 10 x 8, stands at (0, 2) on the 10 x 10 stage: a click at the stage's (5, 3) is
    // the frame's (5, 1).
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 5, 3);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 5, 1), RED.0);

    // Off the frame, over the stage above it, the pointer has nothing to paint on: a drag there pans,
    // and paints nothing.
    let stroked = frame_pixels(&editor, cx, 0);
    let before = view(&canvas(&editor, cx), cx);
    let (from, to) = (over_pixel(&editor, cx, 5, 0), over_pixel(&editor, cx, 9, 0));
    drag(cx, from, to);
    assert_ne!(view(&canvas(&editor, cx), cx), before, "a drag off the frame pans");
    assert_eq!(frame_pixels(&editor, cx, 0), stroked, "and paints nothing");

    // A stroke dragged off the frame keeps to the frame's edge: from the frame's (5, 2) up to the stage
    // above it, where there is no frame, it paints (5, 2) and (5, 1) and stops at the top of the frame.
    let (from, off) = (over_pixel(&editor, cx, 5, 4), over_pixel(&editor, cx, 5, 0));
    drag(cx, from, off);
    let stroked = frame_pixels(&editor, cx, 0);
    for y in [0, 1, 2] {
        assert_eq!(pixel(&stroked, 10, 5, y), RED.0, "(5, {y}) is on the stroke");
    }
    assert_ne!(pixel(&stroked, 10, 5, 3), RED.0);

    // The pointer reads the frame's own pixel, never a skin under it. At the moment after, with the skin
    // on, the turned frame shows half its ink through the second frame at the stage's (6, 4); there the
    // pointer reads the second frame, which shows nothing, and the eyedropper takes the colour it keeps.
    at_moment(&editor, cx, 1);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_skin(true, cx)));
    cx.run_until_parked();
    draw(cx);
    let skin = Skin {
        before: 1,
        after: 1,
        opacity: 50,
    };
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin))
    );
    let at = over_pixel(&editor, cx, 6, 4);
    cx.simulate_mouse_move(at, None, Modifiers::default());
    cx.run_until_parked();
    let hover = canvas(&editor, cx).read_with(cx, |canvas, _| canvas.hover());
    assert_eq!(hover.map(|hover| (hover.x, hover.y, hover.bgra[3])), Some((6, 2, 0)));
    take(&editor, cx, Tool::Eyedropper);
    click_pixel(&editor, cx, 6, 4);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.colour()),
        Colour([0xFF, 0x00, 0xFF, 255]),
        "the frame's own colour, opaque"
    );

    // Off the frame there is nothing to read.
    paint_with(&editor, cx, BLUE);
    click_pixel(&editor, cx, 5, 0);
    assert_eq!(editor.read_with(cx, |editor, _| editor.colour()), BLUE);
}

#[gpui::test]
fn the_onion_skin_shows_on_the_canvas_as_it_is_set(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "skin.png", 16.0);
    at_moment(&editor, cx, 1);
    let skin = |before: u8, after: u8, opacity: u8| Skin {
        before,
        after,
        opacity,
    };
    // Off: the frame alone.
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 1, None));

    // On: the moment before it and the one after, half each, under the frame.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_skin(true, cx)));
    draw(cx);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin(1, 1, 50)))
    );

    // Reaching only forward, then only back, as far as five, which from the second moment is one.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_skin_before(0.0, cx)));
    draw(cx);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin(0, 1, 50)))
    );
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_skin_after(0.0, cx);
            editor.set_skin_before(5.0, cx)
        })
    });
    draw(cx);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin(5, 0, 50)))
    );

    // Whole, with the one after back.
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_skin_opacity(100.0, cx);
            editor.set_skin_after(1.0, cx)
        })
    });
    draw(cx);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin(5, 1, 100)))
    );

    // A stroke on the frame changes what it shows over the skins, and the canvas follows.
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 2, 2);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 1, Some(skin(5, 1, 100)))
    );

    // Another moment: the skins move with it.
    at_moment(&editor, cx, 3);
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 3, Some(skin(5, 1, 100)))
    );

    // Off again: the frame alone.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_skin(false, cx)));
    draw(cx);
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 3, None));
}

#[gpui::test]
fn what_happens_to_the_animation_in_the_document_happens_to_what_is_on_show(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "undone.png", 16.0);
    let canvas = canvas(&editor, cx);
    at_moment(&editor, cx, 2);

    // The second frame goes: its moments go with it, and the moment on show is the last of the two left.
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.remove_frame(1);
            cx.notify();
        })
    });
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 1, Some(1)));
    assert_eq!(shown(&canvas, cx).0, Some((10, 10)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 1, None));

    // Undone, the frame and its moments come back, and the canvas shows what stands at the moment on show.
    step_back(&editor, cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 1, Some(1)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 1, None));

    // The animation goes: the sheet comes back.
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.remove_animation(0);
            cx.notify();
        })
    });
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(shown(&canvas, cx).0, Some((50, 20)));

    // Undone, the animation is back among the document's; the sheet stays on show, as with a frame.
    step_back(&editor, cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(editor.read_with(cx, |editor, cx| editor.doc().read(cx).animations.len()), 1);
}

/// Where the moments of the animation at `index` point, and how long each shows.
fn moments_of(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    index: usize,
) -> Vec<(usize, u32)> {
    editor.read_with(cx, |editor, cx| {
        editor.doc().read(cx).animations[index]
            .moments
            .iter()
            .map(|moment| (moment.frame, moment.ms))
            .collect()
    })
}

/// How many animations the document holds.
fn animations(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).animations.len())
}

/// What the animation at `index` is called.
fn animation_named(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    index: usize,
) -> String {
    editor.read_with(cx, |editor, cx| {
        editor.doc().read(cx).animations[index].name.clone()
    })
}

/// Whether the animation on show repeats, when there is one.
fn repeats(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<bool> {
    editor.read_with(cx, |editor, cx| {
        editor
            .animation()
            .and_then(|index| editor.doc().read(cx).animations.get(index))
            .map(|animation| animation.repeat)
    })
}

/// Moves the editor's way with `what`, and lets the canvas follow.
fn tell(
    editor: &Entity<Editor>,
    cx: &mut VisualTestContext,
    what: impl FnOnce(&mut Editor, &mut Context<Editor>),
) {
    cx.cx.update(|cx| editor.update(cx, what));
    cx.run_until_parked();
    draw(cx);
}

/// Lets `ms` pass for the editor, and lets it do what the time brings.
fn pass(cx: &mut VisualTestContext, ms: u64) {
    cx.executor().advance_clock(std::time::Duration::from_millis(ms));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
}

#[gpui::test]
fn an_animation_is_made_of_the_selected_slices_and_shown_on_its_timeline(cx: &mut TestAppContext) {
    let (editor, cx) = opened(cx, "selected.png", 16.0);
    click_sheet(&editor, cx, 8.5, 7.5, Modifiers::default());
    click_sheet(
        &editor,
        cx,
        33.5,
        7.5,
        Modifiers {
            control: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(selection(&editor, cx), [0, 2]);

    // Two frames, of the two slices, named as export would name them; and an animation of them in
    // their order, each moment for a tenth of a second, on show from its first.
    tell(&editor, cx, |editor, cx| editor.make_animation_of_selection(cx));
    let named: Vec<String> = editor.read_with(cx, |editor, cx| {
        editor
            .doc()
            .read(cx)
            .frames
            .iter()
            .map(|frame| frame.name.clone())
            .collect()
    });
    assert_eq!(named, ["selected_0001", "selected_0003"]);
    assert_eq!(animations(&editor, cx), 1);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((10, 8)), "all one size here");

    // The column right of the canvas shows the timeline of the animation on show.
    let timeline = editor.read_with(cx, |editor, _| editor.timeline().clone());
    assert_eq!(timeline.read_with(cx, |timeline, _| timeline.state().item_count()), 2);

    // Another, of every slice: named apart from the first, as the sheet is with a number after.
    tell(&editor, cx, |editor, cx| editor.make_animation_of_all(cx));
    assert_eq!(animations(&editor, cx), 2);
    assert_eq!(animation_named(&editor, cx, 0), "selected");
    assert_eq!(animation_named(&editor, cx, 1), "selected_2");
    assert_eq!(on_show(&editor, cx), (Some(1), 0, Some(2)));
    assert_eq!(moments_of(&editor, cx, 1), [(2, 100), (3, 100), (4, 100)]);
    let timeline = editor.read_with(cx, |editor, _| editor.timeline().clone());
    assert_eq!(timeline.read_with(cx, |timeline, _| timeline.state().item_count()), 3);

    // Making one is a step: its frames and the animation go together.
    step_back(&editor, cx);
    assert_eq!((animations(&editor, cx), frames(&editor, cx)), (1, 2));
    assert_eq!(on_show(&editor, cx), (None, 0, None), "the sheet stays on show");

    // The way back to all of them leaves the animation on show, and shows the sheet.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_animation(0, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)));
    tell(&editor, cx, |editor, cx| editor.show_animation_list(cx));
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
    // Back among all of them, the list lays them out.
    let list = editor.read_with(cx, |editor, _| editor.animations().clone());
    assert_eq!(list.read_with(cx, |list, _| list.state().item_count()), 1);
}

#[gpui::test]
fn the_timeline_s_edits_are_each_a_step(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "edited.png", 16.0);
    at_moment(&editor, cx, 1);
    let walked_down = [(0, 100), (1, 250), (2, 100), (1, 100)];

    // The moment on show shows for as long as typed, at least ten milliseconds.
    tell(&editor, cx, |editor, cx| editor.set_moment_ms(250.0, cx));
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    step_back(&editor, cx);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100)]);
    // Telling it the time it already shows for is no step: what there is to bring back stays.
    tell(&editor, cx, |editor, cx| editor.set_moment_ms(100.0, cx));
    assert!(editor.read_with(cx, |editor, cx| editor.doc().read(cx).can_redo()));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    tell(&editor, cx, |editor, cx| editor.set_moment_ms(1.0, cx));
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 10), (2, 100), (1, 100)]);
    step_back(&editor, cx);
    assert_eq!(moments_of(&editor, cx, 0), walked_down);

    // Earlier, and back later: the moment on show goes with it.
    tell(&editor, cx, |editor, cx| editor.earlier_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0), [(1, 250), (0, 100), (2, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(1)));
    assert_eq!(
        shown_pixels(&editor, cx),
        stage_pixels(&editor, cx, 0, None),
        "the canvas follows"
    );
    tell(&editor, cx, |editor, cx| editor.later_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    assert_eq!(on_show(&editor, cx), (Some(0), 1, Some(1)));
    // At the ends there is nowhere to go.
    tell(&editor, cx, |editor, cx| editor.last_moment(cx));
    tell(&editor, cx, |editor, cx| editor.later_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    assert_eq!(on_show(&editor, cx).1, 3);
    tell(&editor, cx, |editor, cx| editor.first_moment(cx));
    tell(&editor, cx, |editor, cx| editor.earlier_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    assert_eq!(on_show(&editor, cx).1, 0);

    // A copy after it, the same frame for as long; and taking one out lets the next into its place.
    at_moment(&editor, cx, 1);
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    assert_eq!(
        moments_of(&editor, cx, 0),
        [(0, 100), (1, 250), (1, 250), (2, 100), (1, 100)]
    );
    tell(&editor, cx, |editor, cx| editor.remove_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0), walked_down);
    assert_eq!(on_show(&editor, cx), (Some(0), 1, Some(1)));

    // Whether it repeats.
    assert_eq!(repeats(&editor, cx), Some(true));
    tell(&editor, cx, |editor, cx| editor.set_repeating(false, cx));
    assert_eq!(repeats(&editor, cx), Some(false));
    step_back(&editor, cx);
    assert_eq!(repeats(&editor, cx), Some(true));
}

#[gpui::test]
fn the_animation_plays_by_the_clock_and_goes_round_or_stops_at_its_end(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "played.png", 16.0);
    // The test turns the clock: left to itself the scheduler runs on to whatever timer is next, which with
    // an animation repeating never comes to an end.
    cx.executor().allow_parking();
    // Not repeating, it plays to its last moment and stops there.
    tell(&editor, cx, |editor, cx| editor.set_repeating(false, cx));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.play(cx)));
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.playing()));

    // Nothing moves before the first moment's time is up.
    pass(cx, 99);
    assert_eq!(on_show(&editor, cx).1, 0);
    for at in [1, 2, 3] {
        pass(cx, if at == 1 { 1 } else { 100 });
        assert_eq!(on_show(&editor, cx).1, at, "moment {at}");
        assert!(editor.read_with(cx, |editor, _| editor.playing()));
    }
    pass(cx, 100);
    assert_eq!(on_show(&editor, cx).1, 3, "stopped at the end");
    assert!(!editor.read_with(cx, |editor, _| editor.playing()));
    // Each of the four moments stayed on show for its own time, to the millisecond.
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.play_report()),
        Some(PlayReport {
            moments: 4,
            seconds: 0.4,
            mean_off_ms: 0.0,
            most_off_ms: 0.0,
        })
    );

    // Repeating, it goes round from the last to the first, for as long as it plays.
    tell(&editor, cx, |editor, cx| editor.set_repeating(true, cx));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.play(cx)));
    cx.run_until_parked();
    for at in [0, 1, 2, 3, 0, 1] {
        pass(cx, 100);
        assert_eq!(on_show(&editor, cx).1, at, "moment {at}");
    }

    // P pauses it, and P plays it on from where it stands.
    cx.simulate_keystrokes("p");
    cx.run_until_parked();
    assert!(!editor.read_with(cx, |editor, _| editor.playing()));
    pass(cx, 500);
    assert_eq!(on_show(&editor, cx).1, 1);
    cx.simulate_keystrokes("p");
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.playing()));
    pass(cx, 100);
    assert_eq!(on_show(&editor, cx).1, 2);

    // The skin shows when the animation stands, and not while it plays.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_skin(true, cx)));
    cx.run_until_parked();
    draw(cx);
    assert!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.options().stage.unwrap().skin.is_none()));
    cx.simulate_keystrokes("p");
    cx.run_until_parked();
    draw(cx);
    assert!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.options().stage.unwrap().skin.is_some()));

    // Leaving the animation stops it; and with none on show, P is nothing.
    tell(&editor, cx, |editor, cx| editor.play(cx));
    assert!(editor.read_with(cx, |editor, _| editor.playing()));
    tell(&editor, cx, |editor, cx| editor.show_sheet(cx));
    assert!(!editor.read_with(cx, |editor, _| editor.playing()));
    cx.simulate_keystrokes("p");
    cx.run_until_parked();
    assert!(!editor.read_with(cx, |editor, _| editor.playing()));
}

#[gpui::test]
fn the_animation_on_show_writes_a_gif_and_a_strip_that_read_back_as_it_stands(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "written.png", 16.0);
    let dir = scratch("reel");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_reel_to(ReelForm::Gif, dir.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    let gif = dir.join("walk.gif");
    assert!(gif.is_file(), "written by the animation's name");
    assert_eq!(
        sprite_core::reel::read(&gif).expect("read back"),
        reel::Read {
            size: (10, 10),
            repeat: true,
            ms: vec![100; 4],
        }
    );
    // And it says so.
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    let said = toaster.read_with(cx, |toaster, _| toaster.shown());
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].1, Some(ely_core::primitives::Severity::Success));
    assert_eq!(said[0].0.to_string(), "Wrote walk.gif to ".to_string() + &dir.display().to_string());

    // A strip: the picture, and the file beside it.
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| editor.save_reel_to(ReelForm::Strip, dir.clone(), cx))
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let strip = sprite_core::SheetImage::load(&dir.join("walk.png")).expect("a PNG");
    assert_eq!((strip.w, strip.h), (40, 10));
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("walk.json")).expect("read"))
            .expect("JSON");
    assert_eq!(json["moments"].as_array().map(Vec::len), Some(4));

    // The time the timeline gives a moment is the time the GIF gives its frame.
    tell(&editor, cx, |editor, cx| editor.set_moment_ms(250.0, cx));
    tell(&editor, cx, |editor, cx| editor.set_repeating(false, cx));
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| editor.save_reel_to(ReelForm::Gif, dir.clone(), cx))
    });
    cx.run_until_parked();
    cx.run_until_parked();
    let back = sprite_core::reel::read(&gif).expect("read back");
    assert_eq!(back.ms, [250, 100, 100, 100]);
    assert!(!back.repeat);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn an_animation_is_named_by_its_field_unless_that_is_no_name_for_a_file(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "named.png", 16.0);
    let typed = |cx: &mut TestAppContext, text: &str, commit: fn(&mut Editor, &mut Context<Editor>)| {
        cx.update(|cx| {
            let field = editor.read_with(cx, |editor, _| editor.animation_name().clone());
            field.update(cx, |input, cx| input.set_text(text, cx));
            editor.update(cx, commit);
        });
    };
    typed(cx, "  run  ", |editor, cx| editor.animation_name_committed(cx));
    assert_eq!(animation_named(&editor, cx, 0), "run", "trimmed");
    for bad in ["", "a/b", ".."] {
        typed(cx, bad, |editor, cx| editor.animation_name_committed(cx));
        assert_eq!(animation_named(&editor, cx, 0), "run", "{bad:?} refused");
    }
    step_back(&editor, cx);
    assert_eq!(animation_named(&editor, cx, 0), "walk");
}

#[gpui::test]
fn the_frames_are_made_into_an_animation_and_changing_list_leaves_it(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "ordered.png", 8.0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    assert_eq!(frames(&editor, cx), 2);

    // The frames the document holds, in their order.
    tell(&editor, cx, |editor, cx| editor.make_animation_of_frames(cx));
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)), "the larger frame's size");

    // Only the frames keep a frame on show: going to their list, or to the slices', leaves the animation.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_list(List::Frames, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_animation(0, cx)));
    cx.run_until_parked();
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_list(List::Slices, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    // With no slice selected there is nothing to make one of.
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.select(Vec::new());
            cx.notify();
        })
    });
    tell(&editor, cx, |editor, cx| editor.make_animation_of_selection(cx));
    assert_eq!(animations(&editor, cx), 1);
}

// The palette and the batch operations.

/// The colours of the document's palette.
fn colours(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<Colour> {
    editor.read_with(cx, |editor, cx| {
        editor
            .doc()
            .read(cx)
            .palette
            .as_ref()
            .map(|palette| palette.colours.clone())
            .expect("a palette")
    })
}

/// How many pixels the document holds the palette to.
fn palette_size(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<(usize, bool)> {
    editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        doc.palette
            .as_ref()
            .map(|palette| (palette.len(), doc.indexed))
    })
}

/// Whether the frame on show is previewed as the batch would leave it, and how many pixels it says would change.
fn previewed(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Option<usize> {
    editor.read_with(cx, |editor, _| {
        editor.preview().map(|preview| preview.set)
    })
}

/// The frame on show as the document has it, which the canvas is to show without a preview.
fn frame_shown(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        let index = editor.frame().expect("a frame on show");
        editor.doc().read(cx).frame_picture(index).expect("a frame").bgra
    })
}

/// What the document says the batch would set over the frame on show, kept to the canvas's selection.
fn would_set(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        let batch = editor.batch();
        let clip = editor.canvas().read(cx).marquee();
        let index = editor.frame().expect("a frame on show");
        editor
            .doc()
            .read(cx)
            .previewed(index, &batch, clip)
            .expect("a frame")
            .0
            .bgra
    })
}

/// Asks for the preview, and lets it come back and the canvas show it.
fn preview(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    tell(editor, cx, Editor::toggle_preview);
    assert!(
        editor.read_with(cx, |editor, cx| editor.shows_preview(cx)),
        "the preview came back and is on show"
    );
}

#[gpui::test]
fn a_sheet_opens_with_the_palette_of_its_slices_and_the_palette_tab_shows_them(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "swatches.png", 8.0);
    // What export shows of the slices: the ink, and not the key colour nor the paper.
    assert_eq!(colours(&editor, cx), [INK]);
    assert_eq!(palette_size(&editor, cx), Some((1, false)), "not indexed until asked");

    tell(&editor, cx, |editor, cx| editor.show_list(List::Palette, cx));
    assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), List::Palette);
    assert_eq!(editor.read_with(cx, |editor, _| editor.frame()), Some(0), "the frame stays on show");
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((10, 8)));

    // Painted in, a colour is a colour of the frames from then on.
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 0, 0);
    let painted = frame_pixels(&editor, cx, 0);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_palette_limit(1.0, cx);
            editor.extract(Source::Frames, cx)
        })
    });
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, _| editor.palette_limit()), 2, "two at least");
    assert_eq!(colours(&editor, cx), [INK, RED]);
    assert_eq!(frame_pixels(&editor, cx, 0), painted, "looking changes no pixel");

    // The sheet again: the red is no colour of the sheet's slices.
    tell(&editor, cx, |editor, cx| editor.extract(Source::Sheet, cx));
    assert_eq!(colours(&editor, cx), [INK]);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 0, 0), RED.0, "and the red stays where it was painted");
}

#[gpui::test]
fn turning_on_the_indexed_mode_takes_the_frame_to_the_palette_and_the_brush_paints_its_colours(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = frame_open(cx, "indexed.png", 8.0);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 0, 0);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 0, 0), RED.0);

    // On: the red takes the ink, the palette's one colour; and what is painted in red shows the ink.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_indexed(true, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(palette_size(&editor, cx), Some((1, true)));
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 0, 0), INK.0);
    click_pixel(&editor, cx, 9, 7);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 9, 7), INK.0, "painted in red, shown in the ink");
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx), "the canvas shows the frame as it stands");

    // Off: the same brush paints its own colour again, and the pixels stand.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_indexed(false, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(palette_size(&editor, cx), Some((1, false)));
    click_pixel(&editor, cx, 9, 6);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 9, 6), RED.0);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 0, 0), INK.0, "taken to the palette before, and so it stays");

    // The mode came on as a step: taken back twice, the two clicks are not there and the mode is on again.
    step_back(&editor, cx);
    step_back(&editor, cx);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 9, 6), KEY_CLEAR);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 9, 7), INK.0, "taken back to when the mode was on");
    step_back(&editor, cx);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 9, 7), KEY_CLEAR);
    step_back(&editor, cx);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 0, 0), RED.0, "and to before it came on");
    assert_eq!(palette_size(&editor, cx), Some((1, false)));
}

#[gpui::test]
fn a_batch_operation_is_previewed_over_the_frame_then_done_and_taken_back(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "outlined.png", 8.0);
    let stood = frame_pixels(&editor, cx, 0);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_operation(Operation::Outline, cx);
            editor.set_corners(true, cx);
        })
    });
    paint_with(&editor, cx, RED);
    preview(&editor, cx);

    // Around the blob of ink, four by four: the twenty pixels it touches, edge to edge and at a corner.
    assert_eq!(previewed(&editor, cx), Some(20));
    assert_eq!(shown_pixels(&editor, cx), would_set(&editor, cx), "the canvas shows the preview");
    assert_eq!(frame_pixels(&editor, cx, 0), stood, "and the document stands");

    // The brush's colour is the outline's: another brush, another preview.
    paint_with(&editor, cx, BLUE);
    cx.run_until_parked();
    draw(cx);
    assert_eq!(previewed(&editor, cx), Some(20));
    assert!(shown_pixels(&editor, cx).chunks_exact(4).any(|pixel| pixel == BLUE.0));
    assert!(!shown_pixels(&editor, cx).chunks_exact(4).any(|pixel| pixel == RED.0));

    // While the preview is on show the tools wait for it.
    take(&editor, cx, Tool::Pencil);
    click_pixel(&editor, cx, 0, 7);
    assert_eq!(frame_pixels(&editor, cx, 0), stood, "the pencil changed nothing");
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    assert_eq!(frame_pixels(&editor, cx, 0), stood, "nor did Delete");

    // A selection is what the operation is kept to, and the preview follows it.
    take(&editor, cx, Tool::Marquee);
    drag_pixels_from(&editor, cx, (1, 1), (3, 6));
    assert_eq!(
        canvas(&editor, cx).read_with(cx, |canvas, _| canvas.marquee()),
        Some(Rect::new(1, 1, 3, 6))
    );
    cx.run_until_parked();
    draw(cx);
    // The column left of the blob, and two pixels above and below for each of the two columns beside it.
    assert_eq!(previewed(&editor, cx), Some(10), "fewer pixels inside the selection");
    assert_eq!(shown_pixels(&editor, cx), would_set(&editor, cx));
    // With no selection it is whole again.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.previewing()), false, "Escape takes the preview first");
    assert_eq!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.marquee()), Some(Rect::new(1, 1, 3, 6)), "and the selection stands");
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx), "the canvas shows the frame again");
    // A second Escape takes the selection, as ever.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.marquee()), None);

    // Done: the frame is what the preview showed, and it is a step.
    paint_with(&editor, cx, RED);
    preview(&editor, cx);
    assert_eq!(previewed(&editor, cx), Some(20), "whole again with no selection");
    let preview = shown_pixels(&editor, cx);
    tell(&editor, cx, Editor::apply_batch);
    assert_eq!(editor.read_with(cx, |editor, _| editor.previewing()), false);
    assert_eq!(frame_shown(&editor, cx), preview, "what was previewed is what was done");
    assert_eq!(shown_pixels(&editor, cx), preview);
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 0), stood, "one step back");
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx));
}

#[gpui::test]
fn a_replace_takes_the_colour_the_eyedropper_reads_and_the_tool_comes_back(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "replaced.png", 8.0);
    let brush = editor.read_with(cx, |editor, _| editor.colour());
    take(&editor, cx, Tool::Pencil);
    tell(&editor, cx, Editor::pick_replace_from);
    assert_eq!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.options().tool), Tool::Eyedropper);
    click_pixel(&editor, cx, 2, 2);
    assert_eq!(editor.read_with(cx, |editor, _| editor.replace_from()), INK);
    assert_eq!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.options().tool), Tool::Pencil, "the tool in hand before");
    assert_eq!(editor.read_with(cx, |editor, _| editor.colour()), brush, "the brush's colour is not what was read");

    // Sixteen pixels of ink become the brush's colour, in the preview and when done; over every frame, both.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    draw(cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    cx.run_until_parked();
    draw(cx);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_operation(Operation::Replace, cx);
            editor.set_scope(Scope::All, cx);
        })
    });
    assert_eq!(editor.read_with(cx, |editor, _| editor.scope()), Scope::All);
    preview(&editor, cx);
    assert_eq!(previewed(&editor, cx), Some(16));
    tell(&editor, cx, Editor::apply_batch);
    assert_eq!(frame_pixels(&editor, cx, 0).chunks_exact(4).filter(|pixel| *pixel == brush.0).count(), 16);
    // The frame of the whole sheet has the ink three times over.
    assert_eq!(frame_pixels(&editor, cx, 1).chunks_exact(4).filter(|pixel| *pixel == brush.0).count(), 48);
    step_back(&editor, cx);
    assert_eq!(frame_pixels(&editor, cx, 1).chunks_exact(4).filter(|pixel| *pixel == brush.0).count(), 0, "one step takes both back");
}

#[gpui::test]
fn leaving_the_palette_tab_or_showing_another_frame_takes_the_preview_away(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "leaving.png", 8.0);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_list(List::Palette, cx)));
    cx.run_until_parked();
    draw(cx);
    preview(&editor, cx);

    // Another frame on show: the preview was of the one before.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame_of_sheet(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.previewing()), false);
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx));

    // Another tab: the preview is the palette panel's. Making the frame took the tab to the frames', and the
    // frame made is on show: back to the palette's tab, and the first frame.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_frame(0, cx)));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_list(List::Palette, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), List::Palette);
    preview(&editor, cx);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.show_list(List::Frames, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, _| editor.previewing()), false);
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx));
}

#[gpui::test]
fn a_frame_is_saved_as_an_indexed_png_in_the_indexed_mode(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "written.png", 8.0);
    let dir = scratch("indexed-frame");
    std::fs::create_dir_all(&dir).expect("a folder");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_frames_to(dir.clone(), cx)));
    cx.run_until_parked();
    let plain = std::fs::read(dir.join("written_0001.png")).expect("the PNG");
    assert_eq!(export::read_indexed(&plain).expect("a PNG"), None, "true colours while not indexed");

    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_indexed(true, cx)));
    cx.run_until_parked();
    std::fs::remove_dir_all(&dir).expect("the folder goes");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_frames_to(dir.clone(), cx)));
    cx.run_until_parked();
    let written = std::fs::read(dir.join("written_0001.png")).expect("the PNG");
    let indexed = export::read_indexed(&written)
        .expect("a PNG")
        .expect("indexed: the palette, and black after it for what shows nothing");
    assert_eq!(indexed.entries, [[0x20, 0x40, 0x80], [0, 0, 0]]);
    assert_eq!(indexed.clear, Some(1));
    assert_ne!(written, plain);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_fill_takes_the_colours_near_where_it_starts_within_the_tolerance(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "tolerant.png", 8.0);
    // Along the top row: two greys of one shade, two a little lighter, one lighter still, and one far off.
    let grey = |shade: u8| [shade, shade, shade, 255];
    take(&editor, cx, Tool::Pencil);
    for (x, shade) in [(0, 100), (1, 100), (2, 105), (3, 105), (4, 110), (5, 200)] {
        paint_with(&editor, cx, Colour::rgb(shade, shade, shade));
        click_pixel(&editor, cx, x, 0);
    }
    let at = |cx: &mut VisualTestContext, x: i32| pixel(&frame_pixels(&editor, cx, 0), 10, x, 0);

    // With no tolerance the fill takes the one colour it starts at, and stops at the next.
    take(&editor, cx, Tool::Fill);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 0, 0);
    assert_eq!(
        (at(cx, 0), at(cx, 1), at(cx, 2)),
        (RED.0, RED.0, grey(105))
    );

    // Within ten of where it starts: the greys near it go too, and the one far off stays.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_fill_tolerance(10.0, cx)));
    assert_eq!(editor.read_with(cx, |editor, _| editor.fill_tolerance()), 10);
    click_pixel(&editor, cx, 2, 0);
    assert_eq!(
        (at(cx, 1), at(cx, 2), at(cx, 3), at(cx, 4), at(cx, 5)),
        (RED.0, RED.0, RED.0, RED.0, grey(200))
    );
    cx.run_until_parked();
    draw(cx);
    assert_eq!(shown_pixels(&editor, cx), frame_shown(&editor, cx), "the canvas shows what was filled");
}

/// An editor with `walked()` open, a stroke on the first frame so that it shows something of its own, and the
/// third moment of the animation carried three right and two up.
fn kept_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let (editor, cx) = walked(cx, name, 8.0);
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.line(0, (1, 1), (5, 1), RED, None);
            doc.checkpoint();
            doc.set_moment_offset(0, 2, 3, -2).expect("carried");
            cx.notify();
        });
    });
    cx.run_until_parked();
    draw(cx);
    (editor, cx)
}

/// How `doc` would be kept, with its sheet called as the editor has it and its pictures written as the editor
/// writes them.
fn kept(editor: &Entity<Editor>, cx: &mut VisualTestContext, size: FrameSize) -> project::Plan {
    cx.cx.update(|cx| {
        let (sheet, typed) = editor.read_with(cx, |editor, cx| {
            (
                editor.sheet().clone(),
                editor.template().read(cx).text().to_string(),
            )
        });
        editor.read_with(cx, |editor, cx| {
            project::Plan::of(
                editor.doc().read(cx),
                export::SheetName {
                    file: &sheet.0,
                    stem: &sheet.1,
                },
                &ExportOptions {
                    size,
                    template: typed,
                },
            )
        })
    })
}

/// What the status bar and the toolbar are told: what is open, the recent files, and whether it is saved.
fn standing(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> (Option<Opened>, Vec<PathBuf>, bool) {
    editor.read_with(cx, |editor, cx| {
        (
            editor.opened().cloned(),
            editor.recent().to_vec(),
            editor.doc().read(cx).unsaved(),
        )
    })
}

/// The toasts on show, oldest first: what each says, and how severe.
fn toasts(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<(String, Option<Severity>)> {
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    toaster.read_with(cx, |toaster, _| {
        toaster
            .shown()
            .into_iter()
            .map(|(said, how)| (said.to_string(), how))
            .collect()
    })
}

#[gpui::test]
fn a_project_is_saved_and_opens_again_with_everything_as_it_stood(cx: &mut TestAppContext) {
    let (editor, cx) = kept_open(cx, "kept.png");
    // Pictures cut to what each holds, and a template of the user's own: kept with the rest.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.set_trim(true, cx)));
    let typed = "{stem}_{index:03}";
    cx.cx.update(|cx| {
        editor.read_with(cx, |editor, _| editor.template().clone()).update(cx, |input, cx| {
            input.set_text(typed, cx)
        })
    });
    cx.run_until_parked();
    draw(cx);
    let before = kept(&editor, cx, FrameSize::Trim);
    let path = scratch("kept.sprite");

    // Saved without asking: the file is a project, it is the one open, it is the file opened last, and the
    // document stands as saved.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(path.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    let bytes = std::fs::read(&path).expect("the file");
    assert!(project::is_project(&bytes), "a project by its bytes");
    // The project is the file opened last, after the sheet it was made of.
    let sheet = standing(&editor, cx).1[1].clone();
    assert!(sheet.ends_with("kept.png"), "{sheet:?}");
    assert_eq!(
        standing(&editor, cx),
        (
            Some(Opened::Project(path.clone())),
            vec![path.clone(), sheet.clone()],
            false
        )
    );
    assert_eq!(
        toasts(&editor, cx),
        [(format!("Kept the project in {}", path.display()), Some(Severity::Success))]
    );
    // A change after that, and it is not saved: the status bar says so.
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    assert_eq!(moments_of(&editor, cx, 0).len(), 5, "the change was made");
    assert_eq!(
        standing(&editor, cx),
        (Some(Opened::Project(path.clone())), vec![path.clone(), sheet.clone()], true)
    );
    assert!(editor.read_with(cx, |editor, cx| editor.readout(cx).unsaved));
    // Taken back, it is saved again.
    step_back(&editor, cx);
    assert!(!standing(&editor, cx).2);

    // Opened again, as the toolbar's list or a drop would: the document is the one that was kept, field by field
    // and pixel by pixel, and the window is back where it stood when the project was kept: the animation on
    // show at its first moment, with its stage on the canvas rather than the sheet.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(path.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(
        standing(&editor, cx),
        (
            Some(Opened::Project(path.clone())),
            vec![path.clone(), sheet.clone()],
            false
        )
    );
    assert_eq!(
        editor.read_with(cx, |editor, cx| {
            (
                editor.is_settled(cx),
                editor.frame(),
                editor.animation(),
                editor.doc().read(cx).animations[0].moments[2].offset,
            )
        }),
        (true, Some(0), Some(0), (3, -2))
    );
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)), "showing again what it was kept showing");
    // The stage is as large as every moment of the animation needs, the carried one among them.
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((12, 12)), "the stage, not the sheet");
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 0, None));
    assert_eq!(
        cx.cx.update(|cx| editor.read_with(cx, |editor, cx| editor.template().read(cx).text().to_string())),
        typed
    );
    assert_eq!(kept(&editor, cx, FrameSize::Trim), before, "everything as it stood");
    // The sheet again, whole, by leaving the animation for its list. The animation shows again from its stage,
    // with the third moment where it was carried to. Its frame, the turned one, stands at (1, 0) of a 10 x 10
    // stage; carried to (4, -2), two rows above the stage and two columns past it, and the stage grows both ways.
    tell(&editor, cx, |editor, cx| editor.show_animation_list(cx));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
    tell(&editor, cx, |editor, cx| editor.show_animation(0, cx));
    at_moment(&editor, cx, 2);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((12, 12)), "the stage grew to hold it");
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 2, None));
    let _ = std::fs::remove_file(&path);
}

#[gpui::test]
fn ctrl_s_asks_where_to_keep_a_sheet_once_and_keeps_a_project_where_it_is(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "keys.png");
    let keep = scratch("keys.sprite");
    // The key asks where; the dialog is answered with the path.
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    let chosen = keep.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen.clone()));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(keep.exists(), "saved where the dialog said");
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(keep.clone())));
    // A name with no extension of its own gets the project's.
    assert_eq!(keep.extension().and_then(|e| e.to_str()), Some("sprite"));

    // A change, and Ctrl+S again: nothing is asked, and the file holds the change.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.delete_selected(cx)));
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.select([1]);
            doc.checkpoint();
            doc.delete_selection();
            cx.notify();
        })
    });
    assert!(standing(&editor, cx).2, "not saved after the change");
    let was = std::fs::read(&keep).expect("the file");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(!standing(&editor, cx).2, "saved again, where it is");
    let now = std::fs::read(&keep).expect("the file");
    assert_ne!(was, now, "the file was written again");
    let opened = project::read(&now).expect("a project");
    assert_eq!(opened.document.slices.len(), 2, "the slice deleted is gone from the file");
    // The sheet and its project are two files in the list, the project the nearer.
    assert_eq!(standing(&editor, cx).1.len(), 2);

    // Ctrl+Shift+S asks where, though a project is open: a second file, and that one is open now.
    let again = scratch("again.sprite");
    cx.simulate_keystrokes("ctrl-shift-s");
    cx.run_until_parked();
    let chosen = again.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen.clone()));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(again.exists());
    // The list of files opened last: the new project, the one before it, and the sheet they were made of.
    let sheet = standing(&editor, cx).1[2].clone();
    assert!(sheet.ends_with("keys.png"), "{sheet:?}");
    assert_eq!(
        standing(&editor, cx),
        (
            Some(Opened::Project(again.clone())),
            vec![again.clone(), keep.clone(), sheet],
            false
        )
    );
    let _ = std::fs::remove_file(keep);
    let _ = std::fs::remove_file(again);
}

#[gpui::test]
fn the_files_opened_last_stand_the_newest_first_and_open_again(cx: &mut TestAppContext) {
    let (first, second) = (framed("recent-a.png"), framed("recent-b.png"));
    let (editor, cx) = editor(cx, args(&first, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(standing(&editor, cx).1, vec![first.clone()]);
    // The first again changes nothing; another file comes to the front of it.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(first.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(standing(&editor, cx).1, vec![first.clone()]);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(second.clone(), cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(standing(&editor, cx).1, vec![second.clone(), first.clone()]);
    // A file that is not there says so, and stands in no list.
    let gone = scratch("gone.sprite");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(gone.clone(), cx)));
    cx.run_until_parked();
    assert_eq!(standing(&editor, cx).1, vec![second.clone(), first.clone()], "the list stands");
    let shown = toasts(&editor, cx);
    assert_eq!(
        shown.last().map(|(_, how)| *how),
        Some(Some(Severity::Danger))
    );
    assert_eq!(
        shown.last().map(|(said, _)| said.clone()),
        Some(format!("There is no file at {}", gone.display()))
    );
    // Asked to be forgotten, they are.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.forget_recent(cx)));
    assert!(standing(&editor, cx).1.is_empty());
    let _ = std::fs::remove_dir_all(first.parent().unwrap());
    let _ = std::fs::remove_dir_all(second.parent().unwrap());
}

#[gpui::test]
fn an_offset_carries_the_frame_of_a_moment_and_the_stage_grows_to_hold_it(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "carried.png", 16.0);
    let canvas = canvas(&editor, cx);
    assert_eq!(shown(&canvas, cx).0, Some((10, 10)));
    // The fields carry the frame of the moment on show three right and two up. The first frame stands at
    // (0, 2) of a 10 x 10 stage; carried to (3, 0), three columns of it lie past the stage's right edge, and
    // the stage grows that far.
    tell(&editor, cx, |editor, cx| editor.set_offset_x(3.0, cx));
    tell(&editor, cx, |editor, cx| editor.set_offset_y(-2.0, cx));
    assert_eq!(on_show(&editor, cx), (Some(0), 0, Some(0)));
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (3, -2));
    assert_eq!(shown(&canvas, cx).0, Some((13, 10)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 0, None));
    // The other moments show as they did, each where it stands.
    at_moment(&editor, cx, 1);
    assert_eq!(shown(&canvas, cx).0, Some((13, 10)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 1, None));

    // The tools work in the frame's own pixels wherever it was carried to: the stage's (4, 1) is its (1, 1).
    at_moment(&editor, cx, 0);
    take(&editor, cx, Tool::Pencil);
    paint_with(&editor, cx, RED);
    click_pixel(&editor, cx, 4, 1);
    assert_eq!(pixel(&frame_pixels(&editor, cx, 0), 10, 1, 1), RED.0);

    // Ctrl with an arrow carries the moment on show a pixel that way, and with Shift ten.
    cx.simulate_keystrokes("ctrl-right");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (4, -2));
    cx.simulate_keystrokes("ctrl-shift-up");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (4, -12));
    // Carried four right and twelve up from (0, 2): to (4, -10), ten rows above the stage and four columns
    // past it, and the stage grows both ways.
    assert_eq!(shown(&canvas, cx).0, Some((14, 20)), "grown to the right and above");
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 0, None));
    // Each carrying is a step, and each goes back.
    step_back(&editor, cx);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (4, -2));
    step_back(&editor, cx);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (3, -2));
    assert_eq!(shown(&canvas, cx).0, Some((13, 10)));

    // As far as a frame is carried: no further, and asking for more is no step.
    tell(&editor, cx, |editor, cx| editor.set_offset_x(300.0, cx));
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (255, -2));
    cx.simulate_keystrokes("ctrl-right");
    cx.run_until_parked();
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (255, -2));
    step_back(&editor, cx);
    assert_eq!(editor.read_with(cx, |editor, cx| editor.offset(cx)), (3, -2), "the step before is the one taken back");
    // With no animation on show, the keys carry nothing.
    tell(&editor, cx, |editor, cx| editor.show_sheet(cx));
    cx.simulate_keystrokes("ctrl-left");
    cx.run_until_parked();
    assert_eq!(
        editor.read_with(cx, |editor, cx| editor.doc().read(cx).moment_offset(0, 0)),
        Some((3, -2)),
        "nothing is carried"
    );
    assert_eq!(shown(&canvas, cx).0, Some((50, 20)));
}

#[gpui::test]
fn a_moment_dragged_onto_another_in_the_timeline_moves_there_as_one_step(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "dragged.png", 16.0);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100)]);
    let first = cx.debug_bounds("moment-0").expect("the first row is laid out");
    let third = cx.debug_bounds("moment-2").expect("the third row is laid out");
    assert!(first.origin.y < third.origin.y, "{first:?} above {third:?}");
    // The first row is taken hold of and let go over the third: it takes the third's place, and the two it
    // passed come a place nearer the front. The moment on show went with it.
    let between = point(first.center().x, (first.center().y + third.center().y) / 2.0);
    press(cx, MouseButton::Left, first.center());
    move_along(cx, &[between, third.center()], Some(MouseButton::Left));
    release(cx, MouseButton::Left, third.center());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(moments_of(&editor, cx, 0), [(1, 100), (2, 100), (0, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(0)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 2, None), "the canvas follows");
    // One step, and it goes back. The moment on show keeps its place in the timeline, as ever when the
    // document changes under it: the third, showing the turned frame again.
    step_back(&editor, cx);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(2)));

    // From the last place to the second: the moment on show stays put, and keeps its frame.
    at_moment(&editor, cx, 1);
    let second = cx.debug_bounds("moment-1").expect("the second row");
    let last = cx.debug_bounds("moment-3").expect("the last row");
    press(cx, MouseButton::Left, last.center());
    move_along(
        cx,
        &[point(last.center().x, (last.center().y + second.center().y) / 2.0), second.center()],
        Some(MouseButton::Left),
    );
    release(cx, MouseButton::Left, second.center());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (1, 100), (2, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(1)), "the moment on show is one place later now");
    // Taken back, then let go over the row it came from: nothing moves, and no step is made, so the step
    // taken back is still there to bring again.
    step_back(&editor, cx);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100)]);
    let first = cx.debug_bounds("moment-0").expect("the first row");
    press(cx, MouseButton::Left, first.center());
    move_along(
        cx,
        &[point(first.center().x + px(2.0), first.center().y), first.center()],
        Some(MouseButton::Left),
    );
    release(cx, MouseButton::Left, first.center());
    cx.run_until_parked();
    tell(&editor, cx, |editor, cx| editor.redo(cx));
    assert_eq!(
        moments_of(&editor, cx, 0),
        [(0, 100), (1, 100), (1, 100), (2, 100)],
        "the drag let go over its own row was no step"
    );
}

#[gpui::test]
fn a_frame_is_added_after_the_moment_on_show_for_as_long_and_is_shown(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "added.png", 16.0);
    at_moment(&editor, cx, 1);
    // The third frame after the second moment, for as long as that one shows; it is on show.
    tell(&editor, cx, |editor, cx| editor.add_frame_to_animation(2, cx));
    assert_eq!(
        moments_of(&editor, cx, 0),
        [(0, 100), (1, 100), (2, 100), (2, 100), (1, 100)]
    );
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(2)));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((10, 10)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 2, None));
    // One step: taken back, the animation is as it was, and the third place shows the turned frame again.
    step_back(&editor, cx);
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(2)));
    // At the last moment, the new one comes after it.
    at_moment(&editor, cx, 3);
    tell(&editor, cx, |editor, cx| editor.add_frame_to_animation(0, cx));
    assert_eq!(moments_of(&editor, cx, 0), [(0, 100), (1, 100), (2, 100), (1, 100), (0, 100)]);
    assert_eq!(on_show(&editor, cx), (Some(0), 4, Some(0)));
    // With no animation on show, nothing comes of it.
    tell(&editor, cx, |editor, cx| editor.show_sheet(cx));
    tell(&editor, cx, |editor, cx| editor.add_frame_to_animation(1, cx));
    assert_eq!(moments_of(&editor, cx, 0).len(), 5);
}

#[gpui::test]
fn the_frames_are_packed_into_an_atlas_whose_file_cuts_them_back(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "packed.png", 8.0);
    tell(&editor, cx, |editor, cx| editor.show_sheet(cx));
    let dir = scratch("atlas");
    std::fs::create_dir_all(&dir).expect("a folder");
    // The atlas is named after the sheet, and as wide as asked: 1024 by default, the frames in a row along
    // its top, the tallest first.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.pack_to(dir.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(files(&dir), ["packed atlas.json", "packed atlas.png"]);
    let atlas = SheetImage::load(&dir.join("packed atlas.png")).expect("the atlas");
    assert_eq!((atlas.w, atlas.h), (1024, 10));
    let index = pack::read(&std::fs::read(dir.join("packed atlas.json")).expect("the file")).expect("the index");
    let cut = pack::cut(&atlas, &index).expect("cut back");
    assert_eq!(cut.len(), 3);
    let shown: Vec<export::Picture> = editor.read_with(cx, |editor, cx| {
        editor.doc().read(cx).frames.iter().map(|frame| frame.picture()).collect()
    });
    assert_eq!(cut, shown, "every frame back as it stands");
    assert_eq!(
        toasts(&editor, cx),
        [(format!("Packed 3 frames into an atlas 1024 × 10 in {}", dir.display()), Some(Severity::Success))]
    );
    // As wide as the chevron's smallest choice, and cut to what each frame shows: the ink of each, 4 x 4, in
    // a row along the top.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| {
        editor.set_atlas_width(256.0, cx);
        editor.set_trim(true, cx);
        editor.pack_to(dir.clone(), cx)
    }));
    cx.run_until_parked();
    cx.run_until_parked();
    let atlas = SheetImage::load(&dir.join("packed atlas.png")).expect("the atlas");
    assert_eq!((atlas.w, atlas.h), (256, 4));
    let index = pack::read(&std::fs::read(dir.join("packed atlas.json")).expect("the file")).expect("the index");
    assert_eq!(index.frames.iter().map(|frame| frame.source).collect::<Vec<_>>(), [(10, 8), (10, 8), (8, 10)]);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn a_thumbnail_never_stands_for_a_frame_of_another_sheet_at_the_same_place(cx: &mut TestAppContext) {
    let first = framed("thumbs-a.png");
    let second = framed("thumbs-b.png");
    let (editor, cx) = editor(cx, args(&first, Some(2.0)));
    cx.run_until_parked();
    draw(cx);
    // A frame of the first sheet, painted on so that its picture is its own.
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, _| {
            let index = doc.add_frame(doc.frame_from_slice(0, "one".to_string()).expect("a frame"));
            doc.line(index, (0, 0), (9, 7), RED, None);
        })
    });
    // The document is one entity whose content gives way to each sheet, so what is read of the first is kept.
    let mut thumbs = Thumbs::default();
    let (first_number, of_first) = cx.update(|window, cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        let number = doc.read(cx).frames[0].version;
        let image = thumbs.get(doc.read(cx), 0, (36, 36), window);
        (number, image)
    });
    // The second sheet takes the first's place, and a frame is made at the same place in it: its number is
    // another one's, so the thumbnail is cut again and is not the first sheet's.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(second.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            doc.add_frame(doc.frame_from_slice(0, "one".to_string()).expect("a frame"));
            cx.notify();
        })
    });
    let (second_number, of_second) = cx.update(|window, cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        let number = doc.read(cx).frames[0].version;
        let image = thumbs.get(doc.read(cx), 0, (36, 36), window);
        (number, image)
    });
    assert_ne!(first_number, second_number, "two frames, two numbers");
    assert!(
        !Arc::ptr_eq(&of_first, &of_second),
        "two frames of two sheets, two thumbnails"
    );
    let _ = std::fs::remove_dir_all(first.parent().unwrap());
    let _ = std::fs::remove_dir_all(second.parent().unwrap());
}

#[gpui::test]
fn the_checks_on_a_project_keep_one_open_it_again_and_find_it_showing_what_was_kept(cx: &mut TestAppContext) {
    let (editor, cx) = opened(cx, "checked.png", 8.0);
    let path = scratch("checked.sprite");
    // What the self-check does, in its order: keep a project of the sheet, open it again, and hold what is open
    // against what was kept, once it has come back by itself to what it was kept showing.
    let kept = cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.project_check(16, &path, cx)));
    let kept = kept.expect("kept");
    assert!(path.exists());
    assert_eq!(kept.counts(), (3, 3, 1));
    cx.run_until_parked();
    draw(cx);
    // While the file is being read, what stands open is the sheet still, and it does not count as settled.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(path.clone(), cx)));
    assert!(
        matches!(standing(&editor, cx).0, Some(Opened::Sheet(_))),
        "the sheet is what stands open, settled, until the file has been read"
    );
    assert!(!editor.read_with(cx, |editor, cx| editor.is_settled(cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, cx| editor.is_settled(cx)));
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(path.clone())));
    // Nothing has shown it: the project came back by itself to the animation at its third moment, the skin on.
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(2)));
    let (skin, on) = editor.read_with(cx, |editor, _| (editor.skin(), editor.skin_on()));
    assert!(on);
    assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), List::Animations);
    let opened = cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.project_opened(cx)));
    let opened = opened.expect("showing what was kept");
    assert!(kept.apart(&opened).is_empty(), "{:?}", kept.apart(&opened));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((18, 12)));
    assert_eq!(shown_pixels(&editor, cx), stage_pixels(&editor, cx, 2, Some(skin)));
    // Shown somewhere else, the check says so and holds nothing against the window.
    tell(&editor, cx, |editor, cx| editor.show_moment(0, cx));
    let wrong = cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.project_opened(cx)));
    let wrong = wrong.expect_err("not what was kept showing").to_string();
    assert!(wrong.contains("not the animation at its third moment"), "{wrong}");
    let _ = std::fs::remove_file(&path);
}

/// Keeps what stands open to `path` and opens it again, as the toolbar's list or a drop would.
fn kept_and_opened(editor: &Entity<Editor>, cx: &mut VisualTestContext, path: &Path) {
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(path.to_path_buf(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(!standing(editor, cx).2, "kept");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(path.to_path_buf(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, cx| editor.is_settled(cx)));
    assert_eq!(standing(editor, cx).0, Some(Opened::Project(path.to_path_buf())));
}

#[gpui::test]
fn a_project_opens_again_at_the_frame_the_animation_and_the_tab_it_was_kept_showing(cx: &mut TestAppContext) {
    let (editor, cx) = walked(cx, "again.png", 8.0);
    let path = scratch("again.sprite");
    // The third moment on show, the skin on with numbers of the user's own.
    at_moment(&editor, cx, 2);
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            editor.set_skin(true, cx);
            editor.set_skin_before(3.0, cx);
            editor.set_skin_after(0.0, cx);
            editor.set_skin_opacity(20.0, cx);
        })
    });
    let skin = Skin {
        before: 3,
        after: 0,
        opacity: 20,
    };
    kept_and_opened(&editor, cx, &path);
    assert_eq!(on_show(&editor, cx), (Some(0), 2, Some(2)));
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((10, 10)), "the stage, not the sheet");
    assert_eq!(
        editor.read_with(cx, |editor, _| (editor.skin_on(), editor.skin(), editor.listing())),
        (true, skin, List::Animations)
    );
    // Left somewhere else before the project was kept again, it opens there: the second frame, in the list of
    // the frames; then the first frame, with the palette's tab on show.
    for (frame, list, size) in [(1, List::Frames, (10, 8)), (0, List::Palette, (10, 8))] {
        tell(&editor, cx, |editor, cx| editor.show_frame(frame, cx));
        tell(&editor, cx, |editor, cx| editor.show_list(list, cx));
        kept_and_opened(&editor, cx, &path);
        assert_eq!(on_show(&editor, cx), (None, 0, Some(frame)));
        assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), list);
        assert_eq!(shown(&canvas(&editor, cx), cx).0, Some(size), "the frame, not the sheet");
        // The skin's numbers are kept with the project, though they show with an animation alone.
        assert_eq!(editor.read_with(cx, |editor, _| (editor.skin_on(), editor.skin())), (true, skin));
    }
    // The sheet under the palette's tab, and under the lists of the animations and of the frames: a frame left
    // first, since one on show stays on show in the palette's tab and in the list of the frames.
    for list in [List::Palette, List::Animations, List::Frames] {
        tell(&editor, cx, |editor, cx| {
            editor.show_sheet(cx);
            editor.show_list(list, cx);
        });
        kept_and_opened(&editor, cx, &path);
        assert_eq!(on_show(&editor, cx), (None, 0, None));
        assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), list);
        assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)), "the sheet");
    }
    // A file kept the way M5 kept them, with nothing in it of what was shown, opens with the sheet on show in
    // the list of the slices, wherever the window stood before it.
    tell(&editor, cx, |editor, cx| editor.show_animation(0, cx));
    at_moment(&editor, cx, 1);
    project::write(&kept(&editor, cx, FrameSize::Keep), &path).expect("kept without a view");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(path.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(on_show(&editor, cx), (None, 0, None));
    assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), List::Slices);
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)), "the sheet");
    let _ = std::fs::remove_file(&path);
}

#[gpui::test]
fn a_window_with_something_not_saved_is_asked_before_it_closes_and_each_answer_does_what_it_says(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = kept_open(cx, "closing.png");
    let keep = scratch("closing.sprite");
    // Kept once, so that saving again goes where it was kept.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(keep.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(!standing(&editor, cx).2);
    // Nothing stands otherwise than saved: the window closes, and nothing is asked.
    assert!(cx.simulate_close(), "nothing to ask about");

    // Something is changed. The window stays for an answer, and the question is up with its three answers.
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    assert!(standing(&editor, cx).2);
    assert!(!cx.simulate_close(), "the window stays for the answer");
    assert_eq!(asking(&editor, cx), Some(Going::Close));
    draw(cx);
    for which in ["leave-cancel", "leave-discard", "leave-save"] {
        assert!(cx.debug_bounds(which).is_some(), "{which} is in the window");
    }
    assert_eq!(cx.windows().len(), 1);

    // Cancel: the question goes, and nothing else happens. Escape is cancel.
    answer(cx, "cancel");
    assert_eq!(asking(&editor, cx), None);
    assert_eq!((standing(&editor, cx).2, cx.windows().len()), (true, 1));
    assert!(!cx.simulate_close());
    draw(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(asking(&editor, cx), None, "Escape is cancel");

    // Asked once more, and closed on its close button again meanwhile: the first question stands, and the
    // window stays.
    assert!(!cx.simulate_close());
    assert!(!cx.simulate_close(), "one question at a time");
    assert_eq!(asking(&editor, cx), Some(Going::Close));

    // "Don't save": the window closes, and the file is as it was kept.
    let was = std::fs::read(&keep).expect("the file");
    answer(cx, "discard");
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "closed, nothing saved");
    assert_eq!(std::fs::read(&keep).expect("the file"), was);

    // Another window on the same project, changed: "Save" keeps it where it is, with the change, and then
    // the window closes.
    let (editor, cx) = crate::editor(cx, args(&keep, Some(8.0)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(keep.clone())));
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    assert!(!cx.simulate_close());
    answer(cx, "save");
    // The test platform runs the writing through as soon as it is asked for: closed once written.
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "closed once written");
    let now = std::fs::read(&keep).expect("the file");
    assert_ne!(now, was, "written again");
    assert_eq!(
        project::read(&now).expect("a project").document.animations[0].moments.len(),
        5,
        "the change is in the file"
    );
    let _ = std::fs::remove_file(keep);
}

#[gpui::test]
fn a_sheet_never_kept_is_asked_where_to_save_before_the_window_closes_and_stays_if_nowhere_is_chosen(
    cx: &mut TestAppContext,
) {
    let (editor, cx) = cut_open(cx, "unkept.png");
    let keep = scratch("unkept.sprite");
    change_a_slice(&editor, cx);
    assert!(standing(&editor, cx).2);

    // "Save" of a sheet that never was kept asks where. The window is there still, and nothing is written.
    assert!(!cx.simulate_close());
    answer(cx, "save");
    cx.run_until_parked();
    assert!(cx.did_prompt_for_new_path(), "asked where to keep it");
    assert_eq!(cx.windows().len(), 1);
    assert!(!keep.exists());
    assert_eq!(asking(&editor, cx), None, "the question itself is gone");

    // Nowhere chosen: nothing is kept, the window stays, and nothing waits on a keeping any more. Asked again
    // afterwards, "Don't save" is an answer as any other.
    cx.simulate_new_path_selection(|_| None);
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "the window stays");
    assert!(standing(&editor, cx).2, "nothing saved");
    assert!(editor.read_with(cx, |editor, _| editor.leaving().is_none()));
    assert!(!cx.simulate_close());
    answer(cx, "cancel");
    assert_eq!(asking(&editor, cx), None);

    // Asked once more, and answered where: kept there, and the window closes.
    assert!(!cx.simulate_close());
    answer(cx, "save");
    cx.run_until_parked();
    let chosen = keep.clone();
    cx.simulate_new_path_selection(move |_| Some(chosen.clone()));
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "closed once written");
    assert!(project::is_project(&std::fs::read(&keep).expect("the file")), "kept where chosen");
    let _ = std::fs::remove_file(keep);
}

#[gpui::test]
fn another_file_is_asked_about_before_it_replaces_something_not_saved(cx: &mut TestAppContext) {
    let (editor, cx) = kept_open(cx, "replaced.png");
    let keep = scratch("replaced.sprite");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(keep.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    let other = framed("other.png");
    let was = std::fs::read(&keep).expect("the file");

    // Nothing is changed: the other file opens over the project, and nothing is asked.
    drop_file(&other, cx);
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(asking(&editor, cx), None);
    assert_eq!(standing(&editor, cx).0, Some(Opened::Sheet(other.clone())));

    // The project again, changed, and the other file dropped once more: asked, and the other file stays out.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(keep.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    let stage = shown_pixels(&editor, cx);
    drop_file(&other, cx);
    assert_eq!(asking(&editor, cx), Some(Going::Open(other.clone())));
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(keep.clone())));
    assert_eq!(shown_pixels(&editor, cx), stage, "the project is still on the canvas");
    // A second file dropped while the question is up changes nothing: one question at a time.
    let third = framed("third.png");
    drop_file(&third, cx);
    assert_eq!(asking(&editor, cx), Some(Going::Open(other.clone())));

    // Cancel: the project stays, changed as it was.
    answer(cx, "cancel");
    assert_eq!(asking(&editor, cx), None);
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(keep.clone())));
    assert!(standing(&editor, cx).2);

    // Asked again, and "Save": the project is kept with the change, and then the other file opens.
    drop_file(&other, cx);
    answer(cx, "save");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(standing(&editor, cx).0, Some(Opened::Sheet(other.clone())));
    assert_eq!(frames(&editor, cx), 0, "the project's frames went with the project");
    assert_eq!(shown(&canvas(&editor, cx), cx).0, Some((50, 20)));
    let now = std::fs::read(&keep).expect("the file");
    assert_ne!(now, was, "kept with the change before the other file opened");
    assert_eq!(
        project::read(&now).expect("a project").document.animations[0].moments.len(),
        5
    );
    assert_eq!(asking(&editor, cx), None);

    // The sheet, changed, and the project dropped on it: asked, and answered "Don't save": it opens, and
    // nothing was kept of the sheet.
    change_a_slice(&editor, cx);
    assert!(standing(&editor, cx).2);
    drop_file(&keep, cx);
    assert_eq!(asking(&editor, cx), Some(Going::Open(keep.clone())));
    answer(cx, "discard");
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(standing(&editor, cx).0, Some(Opened::Project(keep.clone())));
    assert!(!standing(&editor, cx).2, "the project as it was kept, and nothing unsaved in it");
    assert_eq!(asking(&editor, cx), None);
    let _ = std::fs::remove_file(keep);
    let _ = std::fs::remove_dir_all(other.parent().unwrap());
    let _ = std::fs::remove_dir_all(third.parent().unwrap());
}

#[gpui::test]
fn while_something_is_being_written_the_question_saves_nothing_and_stays(cx: &mut TestAppContext) {
    let (editor, cx) = kept_open(cx, "writing.png");
    let keep = scratch("writing.sprite");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(keep.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    tell(&editor, cx, |editor, cx| editor.duplicate_moment(cx));
    assert!(!cx.simulate_close());
    // A keeping of the project is under way when "Save" is answered: nothing more is written, nothing waits
    // on a keeping, the question stays, and the window stays.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(keep.clone(), cx)));
    let going = asking(&editor, cx);
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.answered(going, true, window, cx)));
    assert_eq!(asking(&editor, cx), Some(Going::Close), "the question stays");
    assert!(editor.read_with(cx, |editor, _| editor.leaving().is_none()));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "the window stays");
    assert!(!standing(&editor, cx).2, "what was under way was written");
    let _ = std::fs::remove_file(keep);
}

#[gpui::test]
fn the_close_button_of_a_title_bar_the_app_draws_asks_as_the_system_s_close_does(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "drawn.png");
    change_a_slice(&editor, cx);
    bare_window(true, cx);
    let controls = cx.debug_bounds("titlebar-controls").expect("the editor's window buttons");
    cx.simulate_click(
        point(controls.right() - px(8.0), controls.center().y),
        Modifiers::default(),
    );
    cx.run_until_parked();
    assert_eq!(asking(&editor, cx), Some(Going::Close), "the drawn close button asks too");
    assert_eq!(cx.windows().len(), 1);
    answer(cx, "discard");
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "closed once answered");
}

#[gpui::test]
fn the_title_of_the_window_names_the_file_and_marks_what_is_not_saved(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "titled.png");
    let keep = scratch("titled.sprite");
    let kept: String = keep.file_name().expect("a name").to_string_lossy().into_owned();
    let title = |cx: &mut VisualTestContext| {
        draw(cx);
        cx.window_title().expect("the window has a title")
    };
    assert_eq!(title(cx), "titled.png — Sprite Editor");
    // Changed, and not saved: marked.
    change_a_slice(&editor, cx);
    assert_eq!(title(cx), "titled.png* — Sprite Editor");
    // Kept as a project: named by the project, and nothing is marked.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.save_to(keep.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(title(cx), format!("{kept} — Sprite Editor"));
    change_a_slice(&editor, cx);
    assert_eq!(title(cx), format!("{kept}* — Sprite Editor"));
    // Taken back to where it was kept, a step at a time: the mark goes.
    while standing(&editor, cx).2 {
        tell(&editor, cx, |editor, cx| editor.undo(cx));
    }
    assert_eq!(title(cx), format!("{kept} — Sprite Editor"));
    // The other language, and the title is in it too.
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.toggle_language(window, cx)));
    cx.run_until_parked();
    assert_eq!(title(cx), format!("{kept} — 精灵图编辑器"));

    // A desktop that leaves the window to the app: its own title bar says the same.
    bare_window(true, cx);
    let said = cx.debug_bounds("titlebar-title").expect("the drawn title bar has a title");
    assert!(said.size.width > px(0.0), "{said:?}");

    // With nothing open, the app's name alone.
    let (_bare, cx) = crate::editor(cx, Args::default());
    assert_eq!(title(cx), "Sprite Editor");
    let _ = std::fs::remove_file(keep);
}

/// An editor that keeps its settings in `file`, with nothing open.
fn keeping<'a>(cx: &'a mut TestAppContext, start: Args, settings: Settings, file: &Path) -> (Entity<Editor>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        i18n::install(cx, Some(i18n::EN_US));
        sprite_editor::keys::bind(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| Editor::new(start, settings, file.to_path_buf(), window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (editor, cx)
}

#[gpui::test]
fn the_columns_and_the_window_open_as_they_were_left(cx: &mut TestAppContext) {
    let path = sheet("kept-layout.png", 40, 20);
    let file = scratch("layout.json");
    let (editor, cx) = keeping(cx, args(&path, None), Settings::default(), &file);
    cx.run_until_parked();
    draw(cx);
    assert_eq!(Settings::load_from(&file).left, Column::default(), "nothing kept of the columns yet");

    // The window resized, the left column folded and the right dragged wider: in the file once they stop
    // changing.
    cx.simulate_resize(size(px(1100.0), px(700.0)));
    cx.run_until_parked();
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.toggle_column(Side::Left, cx)));
    draw(cx);
    let before = cx.debug_bounds("right-column").expect("the right column").left();
    // As any drag: the move that starts it reaches nothing, the next one is the first the column follows.
    // Eighty points from where it was pressed, two in from the column's edge: the column gains eighty.
    press(cx, MouseButton::Left, point(before + px(2.0), px(400.0)));
    move_along(
        cx,
        &[point(before - px(58.0), px(400.0)), point(before - px(78.0), px(400.0))],
        Some(MouseButton::Left),
    );
    release(cx, MouseButton::Left, point(before - px(78.0), px(400.0)));
    draw(cx);
    assert_eq!(
        cx.debug_bounds("right-column").expect("right-column").size.width,
        px(360.0),
        "dragged wider"
    );
    // The file waits for them to stop changing: not yet, and then once the half second has gone.
    assert_eq!(Settings::load_from(&file).left, Column::default(), "not written while they change");
    pass(cx, 600);
    cx.run_until_parked();
    let kept = Settings::load_from(&file);
    assert_eq!(kept.window, Some((1100.0, 700.0)));
    assert_eq!(kept.left, Column { open: false, width: 280.0 });
    assert_eq!(kept.right, Column { open: true, width: 360.0 });

    // A window opened on these settings: the column folded, the other as wide, without anything done.
    let (again, cx) = keeping(cx, args(&path, None), kept, &file);
    cx.run_until_parked();
    draw(cx);
    assert!(cx.debug_bounds("left-column").is_none(), "the tools stay folded");
    assert_eq!(
        cx.debug_bounds("right-column").expect("the right column").size.width,
        px(360.0)
    );
    assert_eq!(canvas(&again, cx).read_with(cx, |canvas, _| canvas.origin_points().x), px(0.0));

    // Widths past what a column can be dragged to are read at the limit.
    let (_clamped, cx) = keeping(
        cx,
        args(&path, None),
        Settings {
            left: Column {
                open: true,
                width: 40.0,
            },
            right: Column {
                open: true,
                width: 9000.0,
            },
            ..Settings::default()
        },
        &scratch("clamped.json"),
    );
    cx.run_until_parked();
    draw(cx);
    assert_eq!(
        cx.debug_bounds("left-column").expect("the left column").size.width,
        px(200.0)
    );
    assert_eq!(
        cx.debug_bounds("right-column").expect("the right column").size.width,
        px(520.0)
    );
    let _ = std::fs::remove_file(file);
    let _ = std::fs::remove_file(path);
}

/// How wide `text` sets at the size of a small control's name.
fn said_wide(cx: &mut VisualTestContext, text: &str) -> Pixels {
    cx.update(|window, cx| {
        let size = cx.theme().text_size(TextSize::Sm).to_pixels(window.rem_size());
        ely_core::typography::text_width(text, size, window)
    })
}

/// The tabs: their buttons' names as the checks find them, their words, and the lists they stand for.
const TABS: [(&str, &str, List); 4] = [
    ("list-slices-tab", "slice.tab", List::Slices),
    ("list-frames-tab", "frames.tab", List::Frames),
    ("list-animations-tab", "anim.tab", List::Animations),
    ("list-palette-tab", "palette.tab", List::Palette),
];

/// The rows of a four-moment timeline, as the checks find them.
const ROWS: [&str; 4] = ["moment-0", "moment-1", "moment-2", "moment-3"];

/// What a tab needs to say its name whole: the name, the padding of a small button, and a little for its
/// weight.
fn tab_needs(cx: &mut VisualTestContext, key: &str) -> (String, Pixels) {
    let said: String = cx.read(|cx| i18n::text(cx, key).to_string());
    let width = said_wide(cx, &said) + px(19.0);
    (said, width)
}

#[gpui::test]
fn the_tabs_change_the_list_and_each_is_as_wide_as_its_name(cx: &mut TestAppContext) {
    let (editor, cx) = cut_open(cx, "tabs.png");
    for (id, _, list) in TABS {
        draw(cx);
        let tab = cx.debug_bounds(id).unwrap_or_else(|| panic!("{id} is laid out"));
        cx.simulate_click(tab.center(), Modifiers::default());
        cx.run_until_parked();
        assert_eq!(editor.read_with(cx, |editor, _| editor.listing()), list, "{id}");
    }
    // In a column with room for the four names, each is whole, and each is as wide as its own name: the
    // widest-named tab wider than the narrowest-named by what their names differ, and no more. English has
    // the longest names; Chinese follows.
    for language in 0..2 {
        let needs: Vec<Pixels> = TABS.iter().map(|(_, key, _)| tab_needs(cx, key).1).collect();
        // What the row takes beyond the tabs: the column's padding and border, the row's padding, the gaps.
        let room: f32 = needs.iter().map(|need| f32::from(*need)).sum::<f32>() + 39.0 + 60.0;
        let path = sheet(&format!("tabs-{language}.png"), 40, 20);
        let (_wide, cx) = keeping(
            cx,
            args(&path, None),
            Settings {
                right: Column {
                    open: true,
                    width: room.min(520.0),
                },
                ..Settings::default()
            },
            &scratch(&format!("tabs-{language}.json")),
        );
        cx.run_until_parked();
        draw(cx);
        let column = cx.debug_bounds("right-column").expect("the right column");
        let widths: Vec<Pixels> = TABS
            .iter()
            .map(|(id, _, _)| cx.debug_bounds(id).expect("a tab").size.width)
            .collect();
        for (((id, key, _), width), need) in TABS.iter().zip(&widths).zip(&needs) {
            let (said, _) = tab_needs(cx, key);
            assert!(width >= need, "{said:?} needs {need:?} and has {width:?}");
            assert!(cx.debug_bounds(id).expect("a tab").right() <= column.right() - px(12.0));
        }
        // In English, where the names are set in the font of the test itself, the widest-named tab is wider
        // than the narrowest-named by what their names differ by, and no more. The Chinese names are set in
        // whatever the test has for them, and are only held to be whole.
        if language == 0 {
            let (wide, narrow) = (*needs.iter().max().unwrap(), *needs.iter().min().unwrap());
            let (wide_at, narrow_at) = (
                needs.iter().position(|need| *need == wide).unwrap(),
                needs.iter().position(|need| *need == narrow).unwrap(),
            );
            assert!(
                ((widths[wide_at] - widths[narrow_at]) - (wide - narrow)).abs() <= px(1.5),
                "as wide as their names: {:?} against {:?}",
                widths[wide_at],
                widths[narrow_at]
            );
        }
        let _ = std::fs::remove_file(path);
        cx.update(|window, cx| editor.update(cx, |editor, cx| editor.toggle_language(window, cx)));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn in_a_column_narrower_than_their_names_the_tabs_give_way_together(cx: &mut TestAppContext) {
    let path = sheet("narrow.png", 40, 20);
    let (_editor, cx) = keeping(
        cx,
        args(&path, None),
        Settings {
            right: Column {
                open: true,
                width: 200.0,
            },
            ..Settings::default()
        },
        &scratch("narrow.json"),
    );
    cx.run_until_parked();
    draw(cx);
    let column = cx.debug_bounds("right-column").expect("the right column");
    assert_eq!(column.size.width, px(200.0));
    let mut right = column.left();
    for (id, _, _) in TABS {
        let tab = cx.debug_bounds(id).expect("a tab");
        assert!(tab.left() >= right, "{id} does not stand over the one before it");
        assert!(tab.right() <= column.right(), "{id} stays in the column: {tab:?} in {column:?}");
        right = tab.right();
    }
    let _ = std::fs::remove_file(path);
}

/// An editor with a frame of each slice and an animation, every name as long as a file torn from a sheet's
/// own long name, the animation on show.
fn long_named<'a>(cx: &'a mut TestAppContext, name: &str) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let (editor, cx) = opened(cx, name, 8.0);
    let long = "Neo Geo _ NGCD - The King of Fighters 2000 - Fighters - Blue Mary_";
    cx.cx.update(|cx| {
        let doc = editor.read_with(cx, |editor, _| editor.doc().clone());
        doc.update(cx, |doc, cx| {
            for index in 0..3 {
                doc.checkpoint();
                let frame = doc.frame_from_slice(index, format!("{long}{index:04}")).expect("a frame");
                doc.add_frame(frame);
            }
            doc.checkpoint();
            doc.add_animation(Animation::new(format!("{long}walk"), [0, 1, 2, 1], 100).expect("an animation"))
                .expect("an animation");
            cx.notify();
        });
        editor.update(cx, |editor, cx| editor.show_animation(0, cx));
    });
    cx.run_until_parked();
    draw(cx);
    (editor, cx)
}

/// Whether the column right of the canvas keeps its width and its margin with names as long as they come.
fn check_long_names(client: bool, cx: &mut TestAppContext) {
    let (_editor, cx) = long_named(cx, &format!("long-{client}.png"));
    if client {
        bare_window(true, cx);
    }
    draw(cx);
    let viewport = cx.update(|window, _| window.viewport_size());
    let inset = cx.update(|window, _| window.client_inset().unwrap_or(px(0.0)));
    let column = cx.debug_bounds("right-column").expect("the right column");
    assert_eq!(column.size.width, px(280.0), "as wide as it opens, whatever the names");
    // Within the line a desktop that leaves the window bare draws round it.
    assert!(
        (column.right() - (viewport.width - inset)).abs() <= px(1.0),
        "its margin kept at the window's edge: {} of {}",
        column.right(),
        viewport.width - inset
    );
    for (at, name) in ROWS.iter().enumerate() {
        let row = cx.debug_bounds(name).expect("a row of the timeline");
        assert!(
            row.left() >= column.left() + px(12.0) && row.right() <= column.right() - px(12.0),
            "the row {at} lies within the column's padding: {row:?} in {column:?}"
        );
    }
}

#[gpui::test]
fn a_long_frame_name_neither_widens_the_column_nor_costs_it_its_margin(cx: &mut TestAppContext) {
    check_long_names(false, cx);
}

#[gpui::test]
fn a_long_frame_name_neither_widens_the_column_on_a_window_the_desktop_leaves_bare(cx: &mut TestAppContext) {
    check_long_names(true, cx);
}

#[gpui::test]
fn the_welcome_page_lists_the_files_opened_last_and_opens_the_one_asked_for(cx: &mut TestAppContext) {
    // Two files of one name in different folders: told apart by the folder said under the name.
    let (one, two) = (scratch("one"), scratch("two"));
    std::fs::create_dir_all(&one).expect("a folder");
    std::fs::create_dir_all(&two).expect("another");
    let first = one.join("same.png");
    let second = two.join("same.png");
    let drawn = framed("same.png");
    std::fs::copy(&drawn, &first).expect("a sheet");
    std::fs::copy(&first, &second).expect("the sheet again");
    let (editor, cx) = keeping(
        cx,
        Args::default(),
        Settings {
            recent: vec![first.clone(), second.clone()],
            ..Settings::default()
        },
        &scratch("welcome.json"),
    );
    draw(cx);
    assert!(cx.debug_bounds("welcome-recent-0").is_some() && cx.debug_bounds("welcome-recent-1").is_some());
    assert_eq!(labelled(&first), format!("same.png — {}", one.display()));
    assert_ne!(labelled(&first), labelled(&second), "two of one name, called apart");
    // The second one opens, and is the one in the second folder.
    let at = cx.debug_bounds("welcome-recent-1").expect("the second").center();
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(standing(&editor, cx).0, Some(Opened::Sheet(second)));
    let _ = std::fs::remove_dir_all(one);
    let _ = std::fs::remove_dir_all(two);
    let _ = std::fs::remove_dir_all(drawn.parent().unwrap());
}

#[gpui::test]
fn the_welcome_page_stands_in_three_tiers_one_under_another(cx: &mut TestAppContext) {
    let (_editor, cx) = keeping(
        cx,
        Args::default(),
        Settings {
            // Three files opened last, that the bottom tier be there to measure.
            recent: (0..3).map(|n| scratch(&format!("lately-{n}.png"))).collect(),
            ..Settings::default()
        },
        &scratch("welcome-tiers.json"),
    );
    draw(cx);
    let laid_out = |cx: &mut VisualTestContext, what: &'static str| {
        cx.debug_bounds(what).unwrap_or_else(|| panic!("{what} is laid out"))
    };
    let open = laid_out(cx, "welcome-open");
    let browse = laid_out(cx, "welcome-browse");
    let path = laid_out(cx, "welcome-path");
    let lately = laid_out(cx, "welcome-recent");
    // The middle tier: the button and the field on one line, the button before the field.
    assert!(
        f32::from(browse.right()) <= f32::from(path.left()),
        "{browse:?} before {path:?}"
    );
    assert!(
        (f32::from(browse.center().y) - f32::from(path.center().y)).abs() <= 1.0,
        "{browse:?} beside {path:?}"
    );
    // The bottom tier stands under the middle one and as wide as it, not beside it as another
    // action of the state would be. The files opened last are all within it, the first above
    // the second.
    assert!(lately.top() >= open.bottom(), "{lately:?} under {open:?}");
    assert!(
        (f32::from(lately.left()) - f32::from(open.left())).abs() <= 1.0
            && (f32::from(lately.right()) - f32::from(open.right())).abs() <= 1.0,
        "{lately:?} as wide as {open:?}"
    );
    let (one, two) = (laid_out(cx, "welcome-recent-0"), laid_out(cx, "welcome-recent-1"));
    assert!(
        lately.top() <= one.top()
            && one.bottom() <= two.top()
            && two.bottom() <= lately.bottom()
            && lately.left() <= one.left()
            && one.right() <= lately.right(),
        "{one:?} and {two:?} within {lately:?}"
    );
    // Each name at the left under the caption and as wide as itself: a button stretched to the
    // column would centre a short name over its folder.
    assert!(
        (f32::from(one.left()) - f32::from(lately.left())).abs() <= 1.0
            && f32::from(one.right()) < f32::from(lately.right()),
        "{one:?} at the left of {lately:?}, no wider than its name"
    );
    // The way in fits the window at its least width, 640 as `main` says of it.
    cx.simulate_resize(size(px(640.0), px(420.0)));
    cx.run_until_parked();
    draw(cx);
    let (open, lately) = (laid_out(cx, "welcome-open"), laid_out(cx, "welcome-recent"));
    assert!(
        f32::from(open.left()) >= 0.0 && f32::from(lately.right()) <= 640.0,
        "{open:?} and {lately:?} within the window"
    );
}

#[gpui::test]
fn the_generating_view_opens_in_the_place_of_the_parts_view(cx: &mut TestAppContext) {
    // The parts view open, with the canvas holding the keyboard as it does then; it needs no picture of the
    // document's.
    let (editor, cx) = frame_open(cx, "views.png", 8.0);
    let canvas = canvas(&editor, cx);
    cx.update(|window, cx| {
        editor.update(cx, |editor, cx| editor.open_parts(window, cx).expect("the parts view opens"))
    });
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.parts_open()));
    // Ctrl+G opens the generating view, and the parts view goes first: one view at a time, and
    // the canvas is laid aside for one. The parts view is only hidden: kept, with what is its own, until
    // the window goes.
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()), "the parts view is closed");
    assert!(editor.read_with(cx, |editor, _| editor.parts().is_some()), "and kept, not gone");
    assert!(editor.read_with(cx, |editor, _| editor.studio_open()), "the generating view is open");
    let options = canvas.read_with(cx, |canvas, _| canvas.options());
    assert!(options.locked && !options.drawn, "the canvas is the generating view's to look at");
    assert_eq!(frames(&editor, cx), 1, "the frame under the parts view is the document's still");
    // Ctrl+G closes it, and neither view stands: the frame is where it was.
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert!(!editor.read_with(cx, |editor, _| editor.studio_open()));
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()));
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.shows_frame()), Some(0));
    assert!(!canvas.read_with(cx, |canvas, _| canvas.options().locked));
}
