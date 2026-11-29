//! The generating view with a window behind it, and a stand-in for `sd-cli` that runs as a real process: opened
//! over a frame, asking, following what is said, stopping, what comes, and what is made of it.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use sprite_core::Rect;
use sprite_editor::{
    app::Editor,
    args::Args,
    canvas::Canvas,
    i18n,
    keys,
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
