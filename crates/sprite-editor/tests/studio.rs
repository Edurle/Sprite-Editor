//! The generating view with a window behind it, and a stand-in for `sd-cli` that runs as a real process: opened
//! over a frame, asking, following what is said, stopping, what comes, and what is made of it.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, SharedString, TestAppContext, VisualTestContext,
    point, px,
};
use serde_json::json;
use sprite_ai::fake::{Reply, server::Server};
use sprite_core::Rect;
use sprite_editor::{
    app::Editor,
    args::Args,
    canvas::Canvas,
    i18n,
    keys,
    settings::Settings,
    studio::{Canvas as Asked, Slot, Studio, Tool},
};

/// A path for a scratch file; each call gives a new name.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sprite-editor-studio-{}-{n}-{name}",
        std::process::id()
    ))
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
    let dir = scratch(&name.replace(".png", ""));
    std::fs::create_dir_all(&dir).expect("make a folder");
    let path = dir.join(name);
    png.save(&path).expect("write a PNG");
    path
}

/// Arguments that open `path`, at `scale`.
fn args(path: &Path, scale: f32) -> Args {
    let words = vec![path.to_string_lossy().into_owned(), "--scale".into(), scale.to_string()];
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
        keys::bind(cx);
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

/// The canvas of `editor`.
fn canvas(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Canvas> {
    editor.read_with(cx, |editor, _| editor.canvas().clone())
}

/// The window point over the sheet point (`sx`, `sy`).
fn over_sheet(editor: &Entity<Editor>, cx: &mut VisualTestContext, sx: f32, sy: f32) -> Point<Pixels> {
    let (origin, viewport, by) = canvas(editor, cx).read_with(cx, |canvas, _| {
        (canvas.origin_points(), canvas.viewport(), canvas.scale_factor())
    });
    let (x, y) = viewport.to_canvas(sx, sy);
    point(origin.x + px(x / by), origin.y + px(y / by))
}

/// Clicks at the sheet point (`sx`, `sy`), and lets the editor settle.
fn click_sheet(editor: &Entity<Editor>, cx: &mut VisualTestContext, sx: f32, sy: f32) {
    let at = over_sheet(editor, cx, sx, sy);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

/// An editor with a frame made of the first slice on show, each of its pixels `scale` device pixels wide.
fn frame_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let path = framed(name);
    let (editor, cx) = editor(cx, args(&path, scale));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    click_sheet(&editor, cx, 8.5, 7.5);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame(cx)));
    cx.run_until_parked();
    draw(cx);
    (editor, cx)
}

/// How many frames the document holds.
fn frames(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames.len())
}

/// The slices of the sheet, as rectangles.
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

/// The pixels of the top layer of the frame at `index`.
fn frame_pixels(editor: &Entity<Editor>, cx: &mut VisualTestContext, index: usize) -> Vec<u8> {
    editor.read_with(cx, |editor, cx| {
        editor.doc().read(cx).frames[index]
            .top()
            .expect("a layer")
            .bgra
            .clone()
    })
}

/// The stand-in for `sd-cli`, called by a name that says how it is to behave: `ok`, `fail`, `hang` or `other`.
fn fake(mode: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("where the test runs");
    let built = exe
        .parent()
        .and_then(Path::parent)
        .expect("the build's folder")
        .join("sd-cli-fake");
    assert!(
        built.is_file(),
        "sd-cli-fake is not built; cargo test --workspace builds it"
    );
    // A link of its own each time: the tests run at once, and one must not take another's away.
    let called = scratch(&format!("{mode}-sd-cli"));
    std::fs::create_dir_all(called.parent().unwrap()).expect("make a folder");
    std::os::unix::fs::symlink(&built, &called).expect("a link to the stand-in");
    called
}

/// Opens the generating view over `editor`; the view.
fn open(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Studio> {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_studio(window, cx)));
    cx.run_until_parked();
    editor.read_with(cx, |editor, _| editor.studio().expect("the view is open").clone())
}

/// The generating view of `editor`.
fn view(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Studio> {
    editor.read_with(cx, |editor, _| editor.studio().expect("the view was opened").clone())
}

/// An editor with a frame on show and the generating view opened over it, asking the stand-in `cli` for a
/// picture 32 x 32 of a blue slime, in one step, from the seed 7.
fn asking<'a>(
    cx: &'a mut TestAppContext,
    cli: &Path,
) -> (Entity<Editor>, Entity<Studio>, &'a mut VisualTestContext) {
    let (editor, cx) = frame_open(cx, "studio.png", 8.0);
    let view = open(&editor, cx);
    view.update(cx, |view, cx| {
        view.set_cli(cli.to_path_buf(), cx);
        view.set_file((Slot::Model, PathBuf::from("/models/stand-in.safetensors")), cx);
        view.set_canvas(Asked::Custom, cx);
        view.set_width(32.0, cx);
        view.set_height(32.0, cx);
        view.set_steps(1.0, cx);
        view.set_seed(7.0, cx);
    });
    let prompt = view.read_with(cx, |view, _| view.prompt().clone());
    prompt.update(cx, |input, cx| input.set_text("a blue slime", cx));
    cx.run_until_parked();
    (editor, view, cx)
}

/// Asks for the picture, and lets it come.
fn generate(view: &Entity<Studio>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| view.generate(cx));
    followed(view, cx);
}

/// Lets what the stand-in says arrive and be followed, until the generation has ended. The view looks every few
/// hundredths of a second, and the clock of the tests does not turn by itself: it is turned here.
fn followed(view: &Entity<Studio>, cx: &mut VisualTestContext) {
    for _ in 0..400 {
        cx.run_until_parked();
        if !view.read_with(cx, |view, _| view.generating()) {
            cx.run_until_parked();
            return;
        }
        cx.executor().advance_clock(std::time::Duration::from_millis(50));
    }
    panic!("the generation did not end");
}

/// What the canvas shows over the document, in pixels: its size, or whether it shows the frame alone.
fn shown(canvas: &Entity<Canvas>, cx: &mut VisualTestContext) -> (Option<(i32, i32)>, Option<usize>) {
    canvas.read_with(cx, |canvas, _| {
        (
            canvas.image().map(|image| (image.w, image.h)),
            canvas.shows_frame(),
        )
    })
}

/// The colour the stand-in paints a seed: blue, green, red, opaque.
fn painted(seed: i64) -> [u8; 4] {
    [((seed >> 8) & 0xff) as u8, 0, (seed & 0xff) as u8, 255]
}

#[gpui::test]
fn the_generating_view_opens_over_the_frame_and_closes_back_to_where_it_stood(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "studio.png", 8.0);
    let canvas = canvas(&editor, cx);
    let stood = canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport()));
    open(&editor, cx);
    assert!(editor.read_with(cx, |editor, _| editor.studio_open()), "open");
    // The canvas only looks: nothing of the document is drawn over the picture, and nothing can be changed.
    let options = canvas.read_with(cx, |canvas, _| canvas.options());
    assert!(options.locked && !options.overlay);
    assert_eq!((options.frame, options.stage), (None, None));
    // Ctrl+G closes it.
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert!(!editor.read_with(cx, |editor, _| editor.studio_open()), "closed");
    assert!(!canvas.read_with(cx, |canvas, _| canvas.options().locked));
    // The frame that was on show is again, as large as it was and where it stood.
    draw(cx);
    assert_eq!(
        canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport())),
        stood
    );
    // And Ctrl+G opens it again, over the frame still.
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.studio_open()));
    // With what the view held over the canvas, when it held anything.
    let view = view(&editor, cx);
    let held = view.read_with(cx, |view, _| view.over().cloned());
    assert!(held.is_none(), "nothing was asked for yet");
    let cli = fake("ok");
    view.update(cx, |view, cx| {
        view.set_cli(cli, cx);
        view.set_file((Slot::Model, PathBuf::from("/models/stand-in.safetensors")), cx);
        view.set_canvas(Asked::Custom, cx);
        view.set_width(32.0, cx);
        view.set_height(32.0, cx);
        view.set_steps(1.0, cx);
    });
    let prompt = view.read_with(cx, |view, _| view.prompt().clone());
    prompt.update(cx, |input, cx| input.set_text("a blue slime", cx));
    generate(&view, cx);
    assert_eq!(shown(&canvas, cx).0, Some((32, 32)));
    // Out and in again: the picture is over the canvas again, and out, the frame is where it stood.
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(
        canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport())),
        stood
    );
    cx.simulate_keystrokes("ctrl-g");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(shown(&canvas, cx).0, Some((32, 32)));
}

#[gpui::test]
fn without_sd_cli_the_view_says_so_and_leaves_nothing_to_ask_with(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "none.png", 8.0);
    let view = open(&editor, cx);
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.tool().clone()),
        Tool::Missing(cx.read(|cx| i18n::text(cx, "gen.no_cli")).to_string())
    );
    generate(&view, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.problem()),
        Some(cx.read(|cx| i18n::text(cx, "gen.no_cli")))
    );
    assert!(!view.read_with(cx, |view, _| view.generating()));
    // Only the way to say where it is is laid out; there is no button to ask with. The window shows the
    // view, not the welcome page, though nothing is over the canvas yet.
    draw(cx);
    assert!(cx.debug_bounds("left-column").is_some(), "the view's column");
    assert!(cx.debug_bounds("gen-choose-cli").is_some(), "the way to say where");
    assert!(cx.debug_bounds("gen-generate").is_none(), "nothing to ask with");
    // Said where it is, the view is asked with from then on.
    let cli = fake("ok");
    view.update(cx, |view, cx| view.set_cli(cli, cx));
    cx.run_until_parked();
    assert!(matches!(
        view.read_with(cx, |view, _| view.tool().clone()),
        Tool::Ready { other: false, .. }
    ));
    draw(cx);
    assert!(cx.debug_bounds("gen-generate").is_some());
}

#[gpui::test]
fn a_generation_runs_sd_cli_and_shows_what_came(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    let canvas = canvas(&editor, cx);
    generate(&view, cx);
    let (results, reached, problem) =
        view.read_with(cx, |view, _| (view.results_len(), view.reached(), view.problem()));
    assert_eq!(results, 1, "a picture came");
    assert_eq!(reached, Some((1, 1)), "the one step was read");
    assert_eq!(problem, None);
    // It is on the canvas over the frame, as large as was asked, painted as the seed says.
    assert_eq!(shown(&canvas, cx), (Some((32, 32)), None));
    let picture = view.read_with(cx, |view, _| view.result(0).expect("the result"));
    assert_eq!((picture.w, picture.h), (32, 32));
    assert_eq!(picture.pixel(0, 0), Some(painted(7)));
    assert_eq!(picture.pixel(31, 31), Some(painted(7)));
    // With four steps, all four are read.
    view.update(cx, |view, cx| view.set_steps(4.0, cx));
    generate(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| view.reached()), Some((4, 4)));
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 2);
    // A second picture at once: both come, both are kept.
    view.update(cx, |view, cx| view.set_count(2.0, cx));
    generate(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 4);
}

#[gpui::test]
fn stopping_ends_the_generation_and_nothing_is_shown(cx: &mut TestAppContext) {
    let cli = fake("hang");
    let (_editor, view, cx) = asking(cx, &cli);
    view.update(cx, |view, cx| {
        view.generate(cx);
        view.stop(cx);
    });
    followed(&view, cx);
    assert!(!view.read_with(cx, |view, _| view.generating()));
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 0);
    assert_eq!(
        view.read_with(cx, |view, _| view.problem()),
        Some(cx.read(|cx| i18n::text(cx, "gen.stopped")))
    );
    assert_eq!(view.read_with(cx, |view, _| view.reached()), None);
}

#[gpui::test]
fn a_failure_is_said_and_kept_and_the_next_generation_goes(cx: &mut TestAppContext) {
    let cli = fake("fail");
    let (editor, view, cx) = asking(cx, &cli);
    let canvas = canvas(&editor, cx);
    generate(&view, cx);
    let problem = view.read_with(cx, |view, _| view.problem()).expect("why it did not come");
    assert!(problem.contains("generate failed"), "{problem}");
    // A failure of another kind is not asked again.
    assert!(!view.read_with(cx, |view, _| view.asked_again()));
    assert_eq!(view.read_with(cx, |view, _| view.note()), None);
    // What sd-cli wrote is kept, to look into.
    let dir = view.read_with(cx, |view, _| view.failed().cloned()).expect("the folder");
    assert!(dir.join("sd-cli.log").is_file(), "the log is kept");
    assert_eq!(shown(&canvas, cx), (None, None), "nothing is shown over the canvas");
    // The editor stands as it was: nothing is being generated, the frame is still the document's.
    assert_eq!(frames(&editor, cx), 1);
    // With a stand-in that runs, the next generation comes.
    let cli = fake("ok");
    view.update(cx, |view, cx| view.set_cli(cli, cx));
    cx.run_until_parked();
    generate(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 1);
    assert_eq!(view.read_with(cx, |view, _| view.problem()), None);
    // Asked again, what the failure left for looking into goes with what it said of it.
    assert!(view.read_with(cx, |view, _| view.failed().is_none()));
    assert!(!dir.exists(), "{} is still there", dir.display());
}

#[gpui::test]
fn a_result_becomes_a_frame_and_the_view_closes(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    let canvas = canvas(&editor, cx);
    generate(&view, cx);
    let before = frames(&editor, cx);
    let shown_before = shown(&canvas, cx);
    assert_eq!(shown_before.0, Some((32, 32)));
    view.update(cx, |view, cx| view.make_frame(cx));
    cx.run_until_parked();
    draw(cx);
    // A frame of the picture, as large as it came: pixelate is off, nothing is done to it.
    assert_eq!(frames(&editor, cx), before + 1);
    let (name, size, pixels) = editor.read_with(cx, |editor, cx| {
        let frame = editor.doc().read(cx).frames.last().expect("the new frame").clone();
        (frame.name.clone(), (frame.w, frame.h), frame.top().expect("a layer").bgra.clone())
    });
    assert_eq!(size, (32, 32));
    assert!(name.ends_with("_gen001"), "{name}");
    assert_eq!(&pixels[..4], &painted(7));
    // The view is closed, and the new frame is on show on the canvas, as large as the picture.
    assert!(!editor.read_with(cx, |editor, _| editor.studio_open()));
    assert_eq!(shown(&canvas, cx), (Some((32, 32)), Some(before)));
    // One step: undone, the frame is gone and the sheet is on show; made again, it is back.
    canvas.update(cx, |canvas, _| canvas.ask_for_focus());
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frames(&editor, cx), before);
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.shows_frame()), None);
    cx.simulate_keystrokes("ctrl-shift-z");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(frames(&editor, cx), before + 1);
}

#[gpui::test]
fn a_result_replaces_the_frame_when_it_is_as_large_and_is_refused_otherwise(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    // Asked 32 x 32 with a frame of 10 x 8 on show: it cannot go in the frame.
    assert!(!view.read_with(cx, |view, _| view.can_replace()));
    generate(&view, cx);
    let before = frame_pixels(&editor, cx, 0);
    view.update(cx, |view, cx| view.replace_frame(cx));
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.problem()),
        Some(cx.read(|cx| i18n::text(cx, "gen.other_size")))
    );
    assert_eq!(frame_pixels(&editor, cx, 0), before, "the frame is as it was");
    // The canvas following the frame: the picture comes as large as the frame, and goes in its place.
    view.update(cx, |view, cx| {
        view.add_frame(cx);
        view.set_canvas(Asked::Reference, cx);
    });
    assert_eq!(view.read_with(cx, |view, _| view.canvas_size()), Some((10, 8)));
    generate(&view, cx);
    assert!(view.read_with(cx, |view, _| view.can_replace()));
    view.update(cx, |view, cx| view.replace_frame(cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.problem()), None);
    let after = frame_pixels(&editor, cx, 0);
    assert_eq!(after.len(), before.len());
    assert!(after.chunks_exact(4).all(|pixel| pixel == painted(7)));
    // One step back, the frame's pixels are those it had.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(frame_pixels(&editor, cx, 0), before);
}

#[gpui::test]
fn pixelate_is_off_until_switched_on_and_the_preset_turns_every_step_on(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (_editor, view, cx) = asking(cx, &cli);
    generate(&view, cx);
    // Off: the result is as it came.
    let how = view.read_with(cx, |view, _| view.pixelate());
    assert!(how.is_off());
    assert_eq!(view.read_with(cx, |view, _| view.shown()), Some(0));
    view.update(cx, |view, cx| view.switch_pixelate(true, cx));
    cx.run_until_parked();
    let how = view.read_with(cx, |view, _| view.pixelate());
    assert!(!how.is_off());
    assert_eq!((how.alpha, how.defringe, how.colours, how.to_palette), (Some(128), true, Some(16), false));
    assert_eq!(how.size, None, "nothing to shrink to yet");
    // The preset: the frame's size, since one is on show.
    view.update(cx, |view, cx| view.pixel_art(cx));
    assert_eq!(view.read_with(cx, |view, _| view.pixelate().size), Some((10, 8)));
    let shrunk = view.read_with(cx, |view, _| view.result(0).expect("the result"));
    assert_eq!((shrunk.w, shrunk.h), (10, 8));
    assert_eq!(shrunk.pixel(0, 0), Some(painted(7)));
    // Switched off, the result is as it came again.
    view.update(cx, |view, cx| view.switch_pixelate(false, cx));
    assert!(view.read_with(cx, |view, _| view.pixelate().is_off()));
    let whole = view.read_with(cx, |view, _| view.result(0).expect("the result"));
    assert_eq!((whole.w, whole.h), (32, 32));
}

#[gpui::test]
fn leaving_the_view_while_generating_takes_the_result_when_it_comes_without_touching_the_sheet(
    cx: &mut TestAppContext,
) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    let canvas = canvas(&editor, cx);
    view.update(cx, |view, cx| view.generate(cx));
    // Out of the view at once, before anything came.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.close_studio(cx)));
    followed(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 1, "it came all the same");
    assert!(!editor.read_with(cx, |editor, _| editor.studio_open()));
    // The canvas shows the frame that was on show, not the picture.
    assert_eq!(shown(&canvas, cx).1, Some(0));
    // Back in the view, the picture is over the canvas again.
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_studio(window, cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(shown(&canvas, cx).0, Some((32, 32)));
}

#[gpui::test]
fn another_sd_cli_than_the_one_tried_against_is_only_said(cx: &mut TestAppContext) {
    let cli = fake("other");
    let (_editor, view, cx) = asking(cx, &cli);
    assert_eq!(
        view.read_with(cx, |view, _| view.tool().clone()),
        Tool::Ready {
            line: "stable-diffusion.cpp version master-1127-79dc7ca-3-gdeadbee, commit deadbee".into(),
            other: true,
        }
    );
    draw(cx);
    // It is asked with all the same.
    assert!(cx.debug_bounds("gen-generate").is_some());
}

#[gpui::test]
fn the_canvas_in_the_generating_view_takes_no_keys_and_a_press_pans(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    let canvas = canvas(&editor, cx);
    generate(&view, cx);
    draw(cx);
    let before = slices(&editor, cx);
    let tool = canvas.read_with(cx, |canvas, _| canvas.options().tool);
    // The canvas takes the keyboard, and the keys of the sheet do nothing.
    canvas.update(cx, |canvas, _| canvas.ask_for_focus());
    cx.run_until_parked();
    cx.simulate_keystrokes("b");
    cx.simulate_keystrokes("delete");
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(canvas.read_with(cx, |canvas, _| canvas.options().tool), tool);
    assert_eq!(slices(&editor, cx), before);
    assert_eq!(frames(&editor, cx), 1);
    // A left drag pans the picture and moves no slice.
    let from = over_sheet(&editor, cx, 16.0, 16.0);
    let to = point(from.x + px(40.0), from.y + px(24.0));
    cx.simulate_mouse_move(from, None, Modifiers::default());
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::default());
    let past = point(to.x + px(24.0), to.y + px(24.0));
    cx.simulate_mouse_move(past, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    draw(cx);
    assert_eq!(slices(&editor, cx), before, "no slice moved");
    assert_eq!(frames(&editor, cx), 1);
}

#[gpui::test]
fn the_scales_the_canvas_can_follow_the_frame_in_are_multiples_sd_cli_wants(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (_editor, view, cx) = asking(cx, &cli);
    // The frame is 10 x 8: the least whole multiple with both sides multiples of 32 is 16 (160 x 128), and 32
    // is the next.
    assert_eq!(view.read_with(cx, |view, _| view.scales()), vec![16, 32]);
}

#[gpui::test]
fn the_card_running_out_makes_the_view_ask_again_with_the_decoding_in_tiles(cx: &mut TestAppContext) {
    // A card so nearly full that the decoding fits only in tiles: the stand-in gives up without them.
    let cli = fake("tight");
    let (editor, view, cx) = asking(cx, &cli);
    generate(&view, cx);
    // Asked as the view stands, which came to nothing, then again in tiles: the pictures came the second time.
    assert!(view.read_with(cx, |view, _| view.asked_again()));
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 1);
    assert_eq!(view.read_with(cx, |view, _| view.problem()), None);
    // It is said how they came; nothing is kept of either asking.
    assert_eq!(
        view.read_with(cx, |view, _| view.note()),
        Some(cx.read(|cx| i18n::text(cx, "gen.came_tiled")))
    );
    assert!(view.read_with(cx, |view, _| view.failed().is_none()));
    // The setting is not touched: the view still does not ask for tiles, and asks twice again the next time.
    assert!(!view.read_with(cx, |view, _| view.tiling()));
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.settings().generator.vae_tiling),
        false
    );
    // The second asking decodes in tiles, of which the stand-in draws a bar each as the real one does: the one
    // step asked for is still the one step read.
    assert_eq!(view.read_with(cx, |view, _| view.reached()), Some((1, 1)));
    generate(&view, cx);
    assert!(view.read_with(cx, |view, _| view.asked_again()));
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 2);
    assert_eq!(frames(&editor, cx), 1);
}

#[gpui::test]
fn the_card_running_out_even_in_tiles_is_said_to_be_that_with_what_to_do(cx: &mut TestAppContext) {
    // The stand-in gives up at the decoding whatever it is asked.
    let cli = fake("abort");
    let (editor, view, cx) = asking(cx, &cli);
    generate(&view, cx);
    let problem = view.read_with(cx, |view, _| view.problem()).expect("why it did not come");
    // Asked again once, in tiles, and it was not enough: what is said is that the card is out even so, and what
    // sd-cli said, that it gave up while decoding.
    assert!(view.read_with(cx, |view, _| view.asked_again()));
    assert_eq!(
        problem,
        cx.read(|cx| i18n::text_with(
            cx,
            "gen.card_full_tiled",
            &[("message", "sd-cli gave up while decoding: CUDA error: out of memory")]
        ))
        .to_string()
    );
    assert!(sprite_gen::ran_out(&problem), "{problem}");
    // What the second asking wrote is kept, to look into; the document stands as it was.
    let dir = view.read_with(cx, |view, _| view.failed().cloned()).expect("the folder");
    assert!(dir.join("sd-cli.log").is_file(), "the log is kept");
    assert_eq!(view.read_with(cx, |view, _| view.note()), None);
    assert_eq!(frames(&editor, cx), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[gpui::test]
fn the_card_running_out_with_the_decoding_already_in_tiles_is_not_asked_again(cx: &mut TestAppContext) {
    let cli = fake("abort");
    let (editor, view, cx) = asking(cx, &cli);
    view.update(cx, |view, cx| view.set_tiling(true, cx));
    cx.run_until_parked();
    generate(&view, cx);
    let problem = view.read_with(cx, |view, _| view.problem()).expect("why it did not come");
    // Asking again would be asking for the same thing.
    assert!(!view.read_with(cx, |view, _| view.asked_again()));
    assert!(sprite_gen::ran_out(&problem), "{problem}");
    assert!(problem.contains("decoding"), "{problem}");
    assert_eq!(frames(&editor, cx), 1);
    if let Some(dir) = view.read_with(cx, |view, _| view.failed().cloned()) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[gpui::test]
fn what_is_kept_of_the_graphics_card_and_tiled_decoding_are_kept_in_the_settings(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    // Nothing is kept and nothing is tiled until asked.
    assert_eq!(view.read_with(cx, |view, _| (view.reserve(), view.tiling())), (0.0, false));
    view.update(cx, |view, cx| {
        view.set_reserve(1.5, cx);
        view.set_tiling(true, cx);
    });
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| (view.reserve(), view.tiling())), (1.5, true));
    let kept = editor.read_with(cx, |editor, _| {
        (
            editor.settings().generator.reserve,
            editor.settings().generator.vae_tiling,
        )
    });
    assert_eq!(kept, (1.5, true), "the editor's settings have them");
    // At most four are left, and nothing below none.
    view.update(cx, |view, cx| view.set_reserve(9.0, cx));
    assert_eq!(view.read_with(cx, |view, _| view.reserve()), 4.0);
    view.update(cx, |view, cx| view.set_reserve(-1.0, cx));
    assert_eq!(view.read_with(cx, |view, _| view.reserve()), 0.0);
}

#[gpui::test]
fn slices_picked_in_the_dialog_become_references_as_they_stand(cx: &mut TestAppContext) {
    let path = framed("picked.png");
    let (editor, cx) = editor(cx, args(&path, 8.0));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    assert!(slices(&editor, cx).len() >= 3, "the sheet was cut into its frames");
    let view = open(&editor, cx);
    // The dialog opens over the view: nothing ticked, and what is ticked cannot go in yet.
    cx.update(|window, cx| view.update(cx, |view, cx| view.pick_slices(window, cx)));
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.picker().is_some()));
    let add = cx.debug_bounds("pick-add").expect("the dialog's add").center();
    cx.simulate_click(add, Modifiers::default());
    cx.run_until_parked();
    assert!(
        editor.read_with(cx, |editor, _| editor.picker().is_some()),
        "nothing ticked, nothing to add"
    );
    // The first and the third are ticked and go in: two references, each its slice's picture.
    for name in ["pick-check-0", "pick-check-2"] {
        let line = cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is laid out")).center();
        cx.simulate_click(line, Modifiers::default());
        cx.run_until_parked();
    }
    let add = cx.debug_bounds("pick-add").expect("the dialog's add").center();
    cx.simulate_click(add, Modifiers::default());
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.picker().is_none()), "the dialog is gone");
    assert_eq!(view.read_with(cx, |view, _| view.references_len()), 2);
    let shown: Vec<Vec<u8>> = editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        [0usize, 2].iter().map(|&at| doc.slice_picture(at).expect("a slice").bgra).collect()
    });
    for (at, bgra) in shown.iter().enumerate() {
        let picture = view.read_with(cx, |view, _| view.reference(at).expect("a reference"));
        assert_eq!(picture.bgra, *bgra, "reference {at} is its slice's picture");
    }
    assert_eq!(
        view.read_with(cx, |view, cx| (view.reference_name(0, cx), view.reference_name(1, cx))),
        (SharedString::from("Slice 1"), SharedString::from("Slice 3")),
        "a slice is called by its place"
    );
    // The document is none the more for it: no frame was made on the way.
    assert_eq!(frames(&editor, cx), 0);
    // Cancelled, the dialog goes and nothing is added.
    cx.update(|window, cx| view.update(cx, |view, cx| view.pick_slices(window, cx)));
    cx.run_until_parked();
    draw(cx);
    let line = cx.debug_bounds("pick-check-1").expect("the second").center();
    cx.simulate_click(line, Modifiers::default());
    cx.run_until_parked();
    let cancel = cx.debug_bounds("pick-cancel").expect("the dialog's cancel").center();
    cx.simulate_click(cancel, Modifiers::default());
    cx.run_until_parked();
    assert!(editor.read_with(cx, |editor, _| editor.picker().is_none()));
    assert_eq!(view.read_with(cx, |view, _| view.references_len()), 2, "nothing came of it");
}


// The models online, answered by a server of this machine: nothing leaves it, and the keys are made up.

/// The models file that has every service answer from `server`.
fn answered_from(server: &Server) -> String {
    format!(
        r#"{{"providers": {{"bailian": {{"base_url": "{0}", "timeout": 30}}, "volcengine": {{"base_url": "{0}", "timeout": 30}}, "minimax": {{"base_url": "{0}", "timeout": 30}}}}}}"#,
        server.url
    )
}

/// An editor with a frame on show and the generating view opened over it, with nothing said: no `sd-cli`, no key.
fn bare<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (Entity<Editor>, Entity<Studio>, &'a mut VisualTestContext) {
    let (editor, cx) = frame_open(cx, name, 8.0);
    let view = open(&editor, cx);
    (editor, view, cx)
}

/// A line of the view's copy.
fn said(cx: &VisualTestContext, key: &str) -> String {
    cx.read(|cx| i18n::text(cx, key)).to_string()
}

/// A line of the view's copy with its blanks filled.
fn said_with(cx: &VisualTestContext, key: &str, args: &[(&str, &str)]) -> String {
    cx.read(|cx| i18n::text_with(cx, key, args)).to_string()
}

/// Why the model `id` cannot be asked now, as the list says it.
fn lacking(view: &Entity<Studio>, cx: &mut VisualTestContext, id: &str) -> Option<String> {
    view.read_with(cx, |view, cx| {
        view.offered(cx).into_iter().find(|offered| offered.id == id).and_then(|offered| offered.lacking)
    })
    .map(|lacking| lacking.to_string())
}

/// Writes the prompt, picks the first preset for the canvas, and says a key for the service.
fn ready_to_ask(view: &Entity<Studio>, cx: &mut VisualTestContext) {
    view.update(cx, |view, cx| {
        view.set_canvas(Asked::Preset(0), cx);
        view.set_key("sk-said-in-the-view", cx);
    });
    let prompt = view.read_with(cx, |view, _| view.prompt().clone());
    prompt.update(cx, |input, cx| input.set_text("a blue slime", cx));
    cx.run_until_parked();
}

#[gpui::test]
fn the_list_holds_the_models_of_the_settings_and_of_the_services_and_says_what_each_waits_for(
    cx: &mut TestAppContext,
) {
    let (_editor, view, cx) = bare(cx, "list.png");
    let offered = view.read_with(cx, |view, cx| {
        view.offered(cx)
            .into_iter()
            .map(|offered| {
                (
                    offered.id.clone(),
                    offered.name.to_string(),
                    offered.lacking.as_ref().map(ToString::to_string),
                )
            })
            .collect::<Vec<_>>()
    });
    // The settings' model comes first, then the seven the program is built with; each with what answers for it.
    let ids: Vec<&str> = offered.iter().map(|(id, ..)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "Model 1",
            "qwen-2.1-turbo",
            "qwen-2.1-pro",
            "qwen-3.0-pro",
            "seedream-5.5",
            "seedream-5.0-pro",
            "seedream-5.0-flash",
            "minimax-h3",
        ]
    );
    assert_eq!(offered[0].1, "Model 1 (local)");
    assert_eq!(offered[0].2.as_deref(), Some("no sd-cli"), "the tool is not said");
    assert_eq!(offered[1], ("qwen-2.1-turbo".to_owned(), "Qwen Image 2.1 Turbo (Bailian)".to_owned(), Some("no BAILIAN_API_KEY".to_owned())));
    assert_eq!(offered[4].2.as_deref(), Some("no ARK_API_KEY"));
    assert_eq!(offered[4].1, "Seedream 5.5 (Volcano Ark)");
    assert_eq!(offered[7].1, "MiniMax H3-Image (MiniMax)");
    assert_eq!(offered[7].2.as_deref(), Some("no MINIMAX_API_KEY"));
    // A service's model is picked though it waits: asking it says what it waits for, and sends nothing.
    view.update(cx, |view, cx| view.choose_model("seedream-5.5", cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.is_online()));
    assert_eq!(
        view.read_with(cx, |view, cx| view.key_state(cx)),
        Some(said_with(cx, "ai.lacks_key", &[("name", "ARK_API_KEY")]).into())
    );
    generate(&view, cx);
    assert_eq!(
        view.read_with(cx, |view, _| view.problem()),
        Some(said_with(cx, "ai.lacks_key", &[("name", "ARK_API_KEY")]).into())
    );
    assert!(!view.read_with(cx, |view, _| view.generating()));
    // Without sd-cli a service is still asked from here: there is a way to ask, and no way left to say where
    // sd-cli is.
    draw(cx);
    assert!(cx.debug_bounds("gen-generate").is_some(), "a service can be asked");
    assert!(cx.debug_bounds("gen-choose-cli").is_none());
    assert!(cx.debug_bounds("gen-key").is_some(), "somewhere to say the key");
    // Back to the model of this machine, and it is sd-cli that is waited for again.
    view.update(cx, |view, cx| view.choose_model("Model 1", cx));
    cx.run_until_parked();
    assert!(!view.read_with(cx, |view, _| view.is_online()));
    assert!(view.read_with(cx, |view, cx| view.key_state(cx)).is_none());
}

#[gpui::test]
fn a_key_said_in_the_view_makes_the_service_askable_and_its_refusals_are_said_in_the_view_s_words(
    cx: &mut TestAppContext,
) {
    let server = Server::start(Default::default());
    server
        .script()
        .with("/tos/", vec![Reply::flat(1024, 1024, [30, 20, 10, 255])])
        .with(
            "/images/generations",
            vec![
                Reply::refused(401, "AuthenticationError", "The API key is invalid"),
                Reply::refused(404, "ModelNotOpen", "The model `doubao-seedream-5-5-261028` has not been activated"),
                Reply::ok(json!({ "data": [{ "url": format!("{}/tos/one.png", server.url) }] })),
            ],
        );
    let (editor, view, cx) = bare(cx, "key.png");
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| view.choose_model("seedream-5.5", cx));
    ready_to_ask(&view, cx);
    // The key is kept by the editor, and not left on show; the service is askable.
    assert_eq!(lacking(&view, cx, "seedream-5.5"), None);
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.source().keys.get("volcengine").cloned()),
        Some("sk-said-in-the-view".to_owned())
    );
    assert_eq!(
        view.read_with(cx, |view, cx| view.key_input().read(cx).text().to_string()),
        "",
        "cleared as soon as it is taken"
    );
    assert_eq!(
        view.read_with(cx, |view, cx| view.key_state(cx)),
        Some(said_with(cx, "ai.key_from_view", &[("provider", "Volcano Ark")]).into())
    );
    // The key is not taken: said so, with what the service said and its mark of the request.
    generate(&view, cx);
    let problem = view.read_with(cx, |view, _| view.problem()).expect("refused");
    let problem = problem.to_string();
    assert!(problem.starts_with(&said(cx, "ai.kind_auth")), "{problem}");
    assert!(problem.contains("AuthenticationError") && problem.contains("request id"), "{problem}");
    assert_eq!(
        server.asked()[0].header("authorization"),
        Some("Bearer sk-said-in-the-view"),
        "the key goes in the header"
    );
    // Not switched on: said so, with what to do.
    generate(&view, cx);
    let problem = view.read_with(cx, |view, _| view.problem()).expect("refused").to_string();
    assert!(problem.starts_with(&said(cx, "ai.kind_not_activated")), "{problem}");
    assert!(problem.contains("ModelNotOpen"), "{problem}");
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 0);
    // And then a picture comes: shown over the canvas, as large as the canvas, and made a frame.
    generate(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| (view.results_len(), view.problem())), (1, None));
    let canvas = canvas(&editor, cx);
    assert_eq!(shown(&canvas, cx).0, Some((1024, 1024)));
    let picture = view.read_with(cx, |view, _| view.result(0).expect("the result"));
    assert_eq!(picture.pixel(0, 0), Some([30, 20, 10, 255]));
    // Asked with the key alone, and fetched without it.
    let fetched = server.asked().into_iter().find(|asked| asked.path.ends_with("/tos/one.png")).expect("fetched");
    assert!(fetched.header("authorization").is_none());
    // Nothing said again clears it, and the service waits as before.
    view.update(cx, |view, cx| view.set_key("", cx));
    cx.run_until_parked();
    assert_eq!(lacking(&view, cx, "seedream-5.5").as_deref(), Some("no ARK_API_KEY"));
    assert!(editor.read_with(cx, |editor, _| editor.source().keys.is_empty()));
}

#[gpui::test]
fn stopping_an_online_run_only_stops_the_waiting_and_says_so(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/images/generations",
        vec![Reply::Hold(
            std::time::Duration::from_secs(3),
            Box::new(Reply::ok(json!({ "data": [] }))),
        )],
    );
    let (editor, view, cx) = bare(cx, "stop-online.png");
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    let _ = &server;
    cx.run_until_parked();
    view.update(cx, |view, cx| view.choose_model("seedream-5.5", cx));
    ready_to_ask(&view, cx);
    view.update(cx, |view, cx| view.generate(cx));
    // Stopped at once: the request has not gone out, and nothing is sent. (That a run stopped while the service
    // holds its answer comes back within a tick is the model layer's to show, and its tests do.)
    view.update(cx, |view, cx| view.stop(cx));
    followed(&view, cx);
    assert!(!view.read_with(cx, |view, _| view.generating()));
    assert_eq!(view.read_with(cx, |view, _| view.results_len()), 0);
    // Said as stopping an online run is said: the waiting stopped, and had the request gone out, the picture
    // would be paid for.
    assert_eq!(
        view.read_with(cx, |view, _| view.problem()),
        Some(said(cx, "ai.stopped_online").into())
    );
    assert!(server.asked().is_empty(), "stopped before anything was sent");
}

#[gpui::test]
fn the_parameters_are_the_model_s_own(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/images/generations",
        vec![Reply::ok(json!({ "data": [{ "url": format!("{}/tos/one.png", server.url) }] }))],
    );
    server.script().with("/tos/", vec![Reply::flat(1024, 1024, [30, 20, 10, 255])]);
    server.script().with(
        "/services/aigc",
        vec![Reply::ok(json!({ "output": { "choices": [{ "message": { "content": [
            { "image": format!("{}/tos/one.png", server.url) }
        ] } }] } }))],
    );
    let cli = fake("ok");
    let (editor, view, cx) = asking(cx, &cli);
    // `sd-cli`: how a picture is changed, the steps and the guidance, the card, a seed and four at once.
    let of_sd_cli = view.read_with(cx, |view, _| view.parameters());
    assert!(of_sd_cli.of_this_machine && of_sd_cli.seed);
    assert_eq!((of_sd_cli.most_at_once, of_sd_cli.own.len()), (4, 0));
    draw(cx);
    assert!(cx.debug_bounds("gen-edit").is_some(), "how a picture is changed");
    assert!(cx.debug_bounds("gen-key").is_none(), "no key for this machine");
    // Bailian: no steps and no guidance; a seed, six at once, and the one switch.
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.choose_model("qwen-2.1-turbo", cx);
        view.set_key("sk-b", cx);
    });
    cx.run_until_parked();
    let bailian = view.read_with(cx, |view, _| view.parameters());
    assert!(!bailian.of_this_machine && bailian.seed);
    assert_eq!(bailian.most_at_once, 6);
    assert_eq!(bailian.own.iter().map(|param| param.name.as_str()).collect::<Vec<_>>(), ["prompt_extend"]);
    draw(cx);
    assert!(cx.debug_bounds("gen-edit").is_none(), "a service is shown pictures, and that is all");
    assert!(cx.debug_bounds("gen-param-prompt_extend").is_some(), "the switch it takes");
    assert!(cx.debug_bounds("gen-key").is_some());
    // The switch, off unless said: what goes out carries it.
    assert_eq!(
        view.read_with(cx, |view, _| view.value("prompt_extend")),
        Some(json!(false))
    );
    view.update(cx, |view, cx| view.set_value("prompt_extend", json!(true), cx));
    ready_to_ask(&view, cx);
    generate(&view, cx);
    assert_eq!(view.read_with(cx, |view, _| view.problem()), None);
    assert_eq!(server.bodies_at("/services/aigc")[0]["parameters"]["prompt_extend"], json!(true));
    assert_eq!(server.bodies_at("/services/aigc")[0]["parameters"]["seed"], json!(7));
    // The Ark: no seed and one at a time, and nothing of its own.
    view.update(cx, |view, cx| {
        view.choose_model("seedream-5.5", cx);
        view.set_key("sk-v", cx);
        view.set_count(9.0, cx);
    });
    cx.run_until_parked();
    let ark = view.read_with(cx, |view, _| view.parameters());
    assert!(!ark.seed && ark.most_at_once == 1 && ark.own.is_empty());
    assert_eq!(view.read_with(cx, |view, _| view.count()), 1, "one at a time, whatever was asked");
    draw(cx);
    assert!(cx.debug_bounds("gen-param-prompt_extend").is_none());
    // MiniMax: no seed either, and ten at a time; never more than the model makes.
    view.update(cx, |view, cx| {
        view.choose_model("minimax-h3", cx);
        view.set_count(50.0, cx);
    });
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.count()), 10);
    view.update(cx, |view, cx| view.choose_model("Model 1", cx));
    cx.run_until_parked();
    assert_eq!(view.read_with(cx, |view, _| view.count()), 4, "back to sd-cli: four at most");
}

#[gpui::test]
fn a_models_file_that_cannot_be_read_is_said_at_the_top_and_the_built_in_ones_stand(cx: &mut TestAppContext) {
    let (editor, view, cx) = bare(cx, "fault.png");
    assert!(view.read_with(cx, |view, _| view.faults().is_empty()));
    editor.update(cx, |editor, cx| editor.set_models_text(Some("{\n  \"models\": [\n    {\"id\": \"x\",,\n  ]\n}".to_owned()), cx));
    cx.run_until_parked();
    let faults = view.read_with(cx, |view, _| view.faults().to_vec());
    assert_eq!(faults.len(), 1, "{faults:?}");
    assert!(faults[0].starts_with("models.json: ") && faults[0].contains("line 3"), "{}", faults[0]);
    assert_eq!(view.read_with(cx, |view, cx| view.offered(cx)).len(), 8, "the built-in ones stand");
    // A file that cannot be read is said of itself, and is no failure of the last generation.
    assert_eq!(view.read_with(cx, |view, _| view.problem()), None);
    // A model switched off by the file is off the list.
    editor.update(cx, |editor, cx| {
        editor.set_models_text(Some(r#"{"models": [{"id": "seedream-5.0-flash", "enabled": false}]}"#.to_owned()), cx)
    });
    cx.run_until_parked();
    let ids: Vec<String> = view.read_with(cx, |view, cx| view.offered(cx).into_iter().map(|offered| offered.id).collect());
    assert!(!ids.contains(&"seedream-5.0-flash".to_owned()), "{ids:?}");
    assert_eq!(ids.len(), 7);
    assert!(view.read_with(cx, |view, _| view.faults().is_empty()));
}

#[gpui::test]
fn a_key_said_is_kept_in_the_configuration_folder_for_its_owner_alone(cx: &mut TestAppContext) {
    let folder = scratch("config");
    std::fs::create_dir_all(&folder).expect("a folder of its own");
    let path = framed("kept.png");
    cx.update(|cx| {
        ely_core::init_for_tests(cx);
        i18n::install(cx, Some(i18n::EN_US));
        keys::bind(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        Editor::new(args(&path, 8.0), Settings::default(), folder.join("settings.json"), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    draw(cx);
    click_sheet(&editor, cx, 8.5, 7.5);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame(cx)));
    cx.run_until_parked();
    let view = open(&editor, cx);
    let server = Server::start(Default::default());
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.choose_model("qwen-2.1-turbo", cx);
        view.set_key("sk-kept", cx);
    });
    cx.run_until_parked();
    // Kept at once, under the service's name, and with no one else let in.
    let keys = folder.join("keys.json");
    let kept: std::collections::BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(&keys).expect("kept")).expect("JSON");
    assert_eq!(kept.get("bailian").map(String::as_str), Some("sk-kept"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(std::fs::metadata(&keys).expect("the file").permissions().mode() & 0o777, 0o600);
    }
    // The settings are not where the key goes.
    let settings = std::fs::read_to_string(folder.join("settings.json")).unwrap_or_default();
    assert!(!settings.contains("sk-kept"));
    // An editor opened over the same folder finds it.
    let found = sprite_editor::settings::Source::load_from(&folder);
    assert_eq!(found.keys.get("bailian").map(String::as_str), Some("sk-kept"));
    let _ = std::fs::remove_dir_all(&folder);
}

#[gpui::test]
fn a_profile_said_in_the_view_is_the_model_asked_of_with_its_files_and_its_steps(cx: &mut TestAppContext) {
    use sprite_editor::settings::{Encoder, Kind, Profile};

    let cli = fake("ok");
    let (editor, cx) = frame_open(cx, "studio.png", 8.0);
    let view = open(&editor, cx);
    let profile = Profile {
        name: "Qwen 2.1 Turbo".to_owned(),
        diffusion: PathBuf::from("/models/qwen-image.gguf"),
        kind: Kind::Diffusion,
        vae: Some(PathBuf::from("/models/vae.safetensors")),
        text: vec![(Encoder::Llm, PathBuf::from("/models/llm.gguf"))],
        vision: Some(PathBuf::from("/models/mmproj.gguf")),
        steps: 3,
        ..Profile::default()
    };
    // As the check with a real model sets the view up, with the stand-in in the place of sd-cli.
    let size = view
        .update(cx, |view, cx| view.check_setup(cli.clone(), Some(profile.clone()), cx))
        .expect("asked");
    followed(&view, cx);
    assert_eq!(size, (1024, 1024));
    // The profile said is the model asked of, from then on: the catalogue has its files where sd-cli is said to
    // be, and the steps read were the profile's own.
    let (id, asked) = view.read_with(cx, |view, _| {
        (
            view.model_id().to_owned(),
            view.catalog().local("Qwen 2.1 Turbo").cloned(),
        )
    });
    assert_eq!(id, "Qwen 2.1 Turbo", "the model asked of");
    let asked = asked.expect("the profile is among the catalogue's models of this machine");
    assert_eq!(
        (asked.cli, asked.models.diffusion.clone(), asked.models.vae.clone()),
        (Some(cli), profile.diffusion.clone(), profile.vae.clone())
    );
    assert_eq!(asked.models.text, vec![(sprite_gen::Encoder::Llm, PathBuf::from("/models/llm.gguf"))]);
    assert_eq!(asked.models.vision, profile.vision.clone());
    assert_eq!(
        view.read_with(cx, |view, _| (view.results_len(), view.reached(), view.problem())),
        (1, Some((3, 3)), None),
        "a picture came, in the profile's three steps"
    );
}
