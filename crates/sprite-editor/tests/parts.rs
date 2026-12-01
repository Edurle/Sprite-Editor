//! The parts view with a window behind it, and a stand-in for `sd-cli` that runs as a real process, and a
//! stand-in for the services on this machine: opened over a picture of its own in a document of its own, the
//! region drawn from the pointer, the stack changed one step at a time, and every move asked and taken; the
//! pictures kept in a project file and opened back from one, in the view or in the editor; and the
//! editor's document none the more for any of it but when it opens one.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicU32, Ordering},
};

use ely_core::primitives::Severity;
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use serde_json::json;
use sprite_ai::fake::{Reply, server::Server};
use sprite_core::{Mask, Rect, SheetImage, project};
use sprite_editor::{
    app::{Editor, Opened},
    args::Args,
    canvas::Canvas,
    i18n,
    keys,
    panels::pick::Picked,
    parts::{Accept, Move, Parts, RegionTool, Wear},
};

/// A path for a scratch file; each call gives a new name.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("sprite-editor-parts-{}-{n}-{name}", std::process::id()))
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

/// A sheet of green paper holding one frame of magenta, `w x h`, with a blue ink block a third of the way in;
/// where it was written.
fn one_frame(name: &str, w: i32, h: i32) -> PathBuf {
    let (paper, frame, ink) = (
        image::Rgba([0x66, 0xFF, 0x66, 255]),
        image::Rgba([0xFF, 0x00, 0xFF, 255]),
        image::Rgba([0x20, 0x40, 0x80, 255]),
    );
    let (x0, y0) = (3, 3);
    let png = image::RgbaImage::from_fn((w + 6) as u32, (h + 6) as u32, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let in_frame = (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y);
        let in_ink = (x0 + w / 3..x0 + w / 3 + 4).contains(&x) && (y0 + h / 3..y0 + h / 3 + 4).contains(&y);
        if in_ink {
            ink
        } else if in_frame {
            frame
        } else {
            paper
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
    let words = vec![path.to_string_lossy().into_owned(), "--scale".to_string(), scale.to_string()];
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

/// The window point over the picture point (`sx`, `sy`) of what the canvas shows.
fn over(editor: &Entity<Editor>, cx: &mut VisualTestContext, sx: f32, sy: f32) -> Point<Pixels> {
    let (origin, viewport, by) = canvas(editor, cx).read_with(cx, |canvas, _| {
        (canvas.origin_points(), canvas.viewport(), canvas.scale_factor())
    });
    let (x, y) = viewport.to_canvas(sx, sy);
    point(origin.x + px(x / by), origin.y + px(y / by))
}

/// An editor with the sheet of [`framed`] open, `scale` device pixels to a pixel of it, the parts view opened
/// over nothing, and the first slice's picture given to the view and in hand, as the dialog gives one: held
/// on the canvas as it is when first held, fitted. The editor's document has no frame: the picture is a frame
/// of the view's own document.
fn slices_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let path = framed(name);
    let (editor, cx) = editor(cx, args(&path, scale));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let parts = open(&editor, cx);
    first_slice(&editor, &parts, cx);
    (editor, cx)
}

/// An editor with the sheet of [`one_frame`] open, its one frame `w x h`, the parts view opened over nothing,
/// and the slice's picture in hand, as [`slices_open`] has the first slice's.
fn sized_open<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
    w: i32,
    h: i32,
    scale: f32,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let path = one_frame(name, w, h);
    let (editor, cx) = editor(cx, args(&path, scale));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let parts = open(&editor, cx);
    first_slice(&editor, &parts, cx);
    (editor, cx)
}

/// Gives the view the first slice of `editor`'s sheet as a picture, as the dialog gives one, and lets the canvas
/// take it.
fn first_slice(editor: &Entity<Editor>, parts: &Entity<Parts>, cx: &mut VisualTestContext) {
    let (w, h, bgra) = editor.read_with(cx, |editor, cx| {
        let shown = editor.doc().read(cx).slice_picture(0).expect("the sheet was cut into slices");
        (shown.w, shown.h, shown.bgra)
    });
    let picture = SheetImage::from_bgra(w, h, bgra).expect("the slice's picture");
    parts.update(cx, |parts, cx| {
        parts.add_slices(vec![Picked { index: 0, name: "Slice 1".into(), picture: Arc::new(picture) }], cx)
    });
    cx.run_until_parked();
    draw(cx);
}

/// What the view says for a key of its words.
fn said(cx: &VisualTestContext, key: &str) -> String {
    cx.read(|cx| i18n::text(cx, key)).to_string()
}

/// What the view says for a key of its words, each place filled.
fn said_with(cx: &VisualTestContext, key: &str, args: &[(&str, &str)]) -> String {
    cx.read(|cx| i18n::text_with(cx, key, args)).to_string()
}

/// How many frames the editor's document holds.
fn frames(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames.len())
}

/// What the picture at `at` of the parts view is called.
fn name(parts: &Entity<Parts>, at: usize, cx: &mut VisualTestContext) -> Option<String> {
    parts.read_with(cx, |parts, cx| parts.picture_name(at, cx).map(|name| name.to_string()))
}

/// The pictures the parts view holds, and the place of the one in hand: a place past the last is no picture.
fn held(parts: &Entity<Parts>, cx: &mut VisualTestContext) -> (usize, usize) {
    parts.read_with(cx, |parts, cx| (parts.pictures_len(cx), parts.frame()))
}

/// The layers of the picture in hand in the parts view, each as what it is called and its pixels.
fn layers(parts: &Entity<Parts>, cx: &mut VisualTestContext) -> Vec<(Option<String>, Vec<u8>)> {
    parts.read_with(cx, |parts, cx| {
        let doc = parts.document().read(cx);
        doc.layers(parts.frame())
            .iter()
            .map(|layer| (layer.name.clone(), layer.bgra.clone()))
            .collect()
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
    let called = scratch(&format!("{mode}-sd-cli"));
    std::fs::create_dir_all(called.parent().unwrap()).expect("make a folder");
    std::os::unix::fs::symlink(&built, &called).expect("a link to the stand-in");
    called
}

/// Opens the parts view of `editor`, with nothing in hand; the view.
fn open(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Parts> {
    cx.update(|window, cx| editor.update(cx, |editor, cx| editor.open_parts(window, cx).expect("opened")));
    cx.run_until_parked();
    draw(cx);
    editor.read_with(cx, |editor, _| editor.parts().expect("the view is open").clone())
}

/// The parts view of `editor`.
fn view(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Entity<Parts> {
    editor.read_with(cx, |editor, _| editor.parts().expect("the view was opened").clone())
}

/// Drags with the left button from one picture point to another, and lets the view settle.
fn drag(editor: &Entity<Editor>, cx: &mut VisualTestContext, from: (f32, f32), to: (f32, f32), button: MouseButton) {
    let from = over(editor, cx, from.0, from.1);
    let to = over(editor, cx, to.0, to.1);
    cx.simulate_mouse_move(from, None, Modifiers::default());
    cx.simulate_mouse_down(from, button, Modifiers::default());
    let middle = point((from.x + to.x) / 2.0, (from.y + to.y) / 2.0);
    cx.simulate_mouse_move(middle, Some(button), Modifiers::default());
    cx.simulate_mouse_move(to, Some(button), Modifiers::default());
    cx.simulate_mouse_up(to, button, Modifiers::default());
    cx.run_until_parked();
}

/// Lets what the model layer says arrive and be followed, until the asking has ended. The view looks every few
/// hundredths of a second, and the clock of the tests does not turn by itself: it is turned here.
fn followed(view: &Entity<Parts>, cx: &mut VisualTestContext) {
    for _ in 0..400 {
        cx.run_until_parked();
        if !view.read_with(cx, |view, _| view.asking_now()) {
            cx.run_until_parked();
            return;
        }
        cx.executor().advance_clock(std::time::Duration::from_millis(50));
    }
    panic!("the asking did not end");
}

/// Says the thing, does the move in hand, and lets what comes arrive.
fn ask(view: &Entity<Parts>, cx: &mut VisualTestContext, thing: &str) {
    let thing_input = view.read_with(cx, |view, _| view.thing().clone());
    thing_input.update(cx, |input, cx| input.set_text(thing.to_owned(), cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| view.go(cx));
    followed(view, cx);
}

/// A models file that has the three services answered by the stand-in on this machine.
fn answered_from(server: &Server) -> String {
    format!(
        r#"{{"providers": {{"bailian": {{"base_url": "{0}", "timeout": 30}}, "volcengine": {{"base_url": "{0}", "timeout": 30}}, "minimax": {{"base_url": "{0}", "timeout": 30}}}}}}"#,
        server.url
    )
}

/// The pixel of a picture, blue, green, red, alpha.
fn pixel(image: &SheetImage, x: i32, y: i32) -> [u8; 4] {
    image.pixel(x, y).expect("on the picture")
}

/// A region as rows of `#` where it is and `.` elsewhere.
fn rows(mask: &Mask) -> Vec<String> {
    (0..mask.h)
        .map(|y| (0..mask.w).map(|x| if mask.inside(x, y) { '#' } else { '.' }).collect())
        .collect()
}

/// A layer of 10 x 8 over the picture in hand of the parts view, of `bgra` and called `name`: one step of the
/// view's document, as the taking of what came is.
fn a_layer(parts: &Entity<Parts>, bgra: Vec<u8>, name: &str, cx: &mut VisualTestContext) {
    parts.update(cx, |parts, cx| {
        let doc = parts.document().clone();
        let frame = parts.frame();
        doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.add_layer(frame, usize::MAX, sprite_core::frame::Layer { bgra, name: Some(name.to_owned()) });
            doc.checkpoint();
            cx.notify();
        });
        cx.notify();
    });
    cx.run_until_parked();
}

/// A layer over the picture in hand of the parts view, 10 x 8, transparent but for a block of red in its
/// top-left quarter.
fn red_over(parts: &Entity<Parts>, cx: &mut VisualTestContext) {
    let mut bgra = vec![0u8; 10 * 8 * 4];
    for y in 1..4 {
        for x in 1..4 {
            let at = ((y * 10 + x) * 4) as usize;
            bgra[at..at + 4].copy_from_slice(&[0, 0, 255, 255]);
        }
    }
    a_layer(parts, bgra, "red", cx);
}

/// The centre of what is found by its name for the checks; it has to be laid out.
fn centre(cx: &mut VisualTestContext, name: &'static str) -> Point<Pixels> {
    cx.debug_bounds(name).unwrap_or_else(|| panic!("{name} is laid out")).center()
}

/// Clicks what is found by `name`, and lets the window settle.
fn press(cx: &mut VisualTestContext, name: &'static str) {
    let at = centre(cx, name);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn the_parts_view_opens_with_a_picture_of_its_own_and_closes_back_to_where_it_stood(cx: &mut TestAppContext) {
    let path = framed("parts.png");
    let (editor, cx) = editor(cx, args(&path, 8.0));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    let canvas = canvas(&editor, cx);
    let stood = canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport()));
    let parts = open(&editor, cx);
    assert!(editor.read_with(cx, |editor, _| editor.parts_open()));
    assert!(!parts.read_with(cx, |parts, cx| parts.has_picture(cx)), "opened over nothing");
    assert_eq!(parts.read_with(cx, |parts, _| parts.over()), None, "and nothing is held on the canvas");
    first_slice(&editor, &parts, cx);
    let canvas_state = canvas.read_with(cx, |canvas, _| {
        (canvas.laid_aside(), canvas.shows_frame(), canvas.options().drawn, canvas.options().locked)
    });
    assert_eq!(canvas_state, (true, None, true, false), "the picture is the view's to draw on, and the keys are the canvas's");
    // The canvas shows the picture: the lowest layer of the view's frame, alone, with no part over it yet.
    let (w, h) = canvas.read_with(cx, |canvas, _| canvas.image().map(|image| (image.w, image.h))).expect("a picture");
    assert_eq!((w, h), (10, 8));
    assert_eq!(parts.read_with(cx, |parts, _| parts.frame()), 0);
    assert_eq!(cx.update(|_, cx| parts.read_with(cx, |parts, cx| parts.layers_len(cx))), 1, "the source alone");
    // The picture is a frame of a document of the view's own: the editor's has none, and nothing to undo.
    assert!(
        editor.read_with(cx, |editor, cx| {
            let doc = editor.doc().read(cx);
            parts.read(cx).document().entity_id() != editor.doc().entity_id()
                && doc.frames.is_empty()
                && !doc.can_undo()
        }),
        "nothing of it is the editor's"
    );
    assert_eq!(frames(&editor, cx), 0);
    // A tool key is a tool of the region, and the keys of the sheet do nothing.
    canvas.update(cx, |canvas, _| canvas.ask_for_focus());
    cx.run_until_parked();
    cx.simulate_keystrokes("r");
    cx.run_until_parked();
    assert_eq!(parts.read_with(cx, |parts, _| parts.tool()), RegionTool::Box);
    cx.simulate_keystrokes("delete");
    cx.run_until_parked();
    let slices = editor.read_with(cx, |editor, cx| editor.doc().read(cx).slices.len());
    assert_eq!(slices, 3, "no slice went");
    // Ctrl+Z steps the view's document, not the editor's: the picture was a step there, and goes; and comes back.
    cx.simulate_keystrokes("ctrl-z");
    cx.run_until_parked();
    assert_eq!(held(&parts, cx), (0, 0), "the picture was one step of the view's document, and none is in hand");
    assert_eq!(parts.read_with(cx, |parts, _| parts.over()), None, "nothing is held any more");
    assert!(canvas.read_with(cx, |canvas, _| canvas.image().is_none()), "and the canvas shows nothing of the view's");
    cx.simulate_keystrokes("ctrl-shift-z");
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (1, 0));
    assert!(canvas.read_with(cx, |canvas, _| canvas.image().is_some()), "the picture is held again");
    // Ctrl+K closes it, and the canvas is back where it stood.
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    draw(cx);
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()));
    let back = canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport()));
    assert_eq!(back, stood);
    assert_eq!(frames(&editor, cx), 0);
    // Opened again, it is the same view, with its picture still in hand.
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.parts_open()));
    let again = view(&editor, cx);
    assert_eq!(again.entity_id(), parts.entity_id(), "kept, not made again");
    assert_eq!(held(&parts, cx), (1, 0), "its picture still in hand");
}

#[gpui::test]
fn with_no_sheet_open_the_view_opens_with_no_picture_and_a_file_makes_one(cx: &mut TestAppContext) {
    let (editor, cx) = editor(cx, Args::default());
    cx.run_until_parked();
    draw(cx);
    // The welcome page: no sheet, and the view opens from it, asking for a file at once.
    assert_eq!(frames(&editor, cx), 0);
    let parts = open(&editor, cx);
    assert!(cx.cx.did_prompt_for_paths(), "with no sheet open and nothing in the view, the file dialog is asked");
    assert_eq!(held(&parts, cx), (0, 0));

    assert_eq!(frames(&editor, cx), 0, "the editor's document has no frames");
    // A file given: one picture, in hand and held on the canvas; the editor's document none the more.
    let path = one_frame("added.png", 10, 8);
    parts.update(cx, |parts, cx| parts.add_file(path.clone(), cx));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (1, 0));
    assert_eq!(name(&parts, 0, cx), Some("added".to_owned()), "called after its file");
    assert_eq!(parts.read_with(cx, |parts, _| parts.source().pixel(0, 0)), Some([0x66, 0xFF, 0x66, 255]));

    assert!(parts.read_with(cx, |parts, _| parts.over().is_some()), "held on the canvas");
    let shown = shown(&editor, cx);
    assert_eq!((shown.w, shown.h), (16, 14), "the canvas shows the file whole, the paper round the frame with it");
    // A small picture goes on crisp, as large as the zoom steps take it whole, as a frame did.
    for _ in 0..8 {
        draw(cx);
    }
    assert!(
        canvas(&editor, cx).read_with(cx, |canvas, _| canvas.percent()) > 100,
        "a small picture is not left at one pixel a point"
    );
    assert_eq!(frames(&editor, cx), 0, "and the editor's document still has none");
    assert!(editor.read_with(cx, |editor, cx| !editor.doc().read(cx).can_undo()));
    // What the dialog brings goes in the same way: two files, one step.
    let (one, two) = (one_frame("one.png", 10, 8), one_frame("two.png", 12, 9));
    cx.cx.simulate_path_prompt_response(|_| Some(vec![one.clone(), two.clone()]));
    cx.run_until_parked();
    assert_eq!(held(&parts, cx), (3, 2), "the last brought is in hand");
    let names: Vec<_> = (0..3).map(|at| name(&parts, at, cx)).collect();
    assert_eq!(names, ["added", "one", "two"].map(|name| Some(name.to_owned())));
    // Two steps back: the files, then the first picture; nothing in hand, and the canvas blank again.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(held(&parts, cx), (1, 0));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (0, 0));
    assert_eq!(parts.read_with(cx, |parts, _| parts.over()), None, "nothing in hand, nothing held");
    assert!(canvas(&editor, cx).read_with(cx, |canvas, _| canvas.image().is_none()), "nothing held on the canvas");
    // Cancelled, the dialog adds nothing: opened again with nothing in hand, it is asked again, and a cancelled
    // dialog leaves the view open and empty.
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    assert!(cx.cx.did_prompt_for_paths(), "asked again, for the view holds no picture");
    assert!(editor.read_with(cx, |editor, _| editor.parts_open()), "the view stays open, the dialog cancelled or not");
    cx.cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (0, 0), "nothing came of it");
    assert!(cx.debug_bounds("parts-no-pictures").is_some(), "the column says there is no picture");
    assert!(cx.debug_bounds("parts-picture-0").is_none(), "and lays out no picture");
    for path in [path, one, two] {
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}

#[gpui::test]
fn three_pictures_each_keep_their_own_layers_and_the_editor_s_document_none(cx: &mut TestAppContext) {
    let path = framed("parts.png");
    let (editor, cx) = editor(cx, args(&path, 1.0));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    // What the editor's document stands at, to be the same from start to end.
    let stood = |cx: &mut VisualTestContext| {
        editor.read_with(cx, |editor, cx| {
            let doc = editor.doc().read(cx);
            (doc.frames.len(), doc.layers(0).len(), doc.can_undo(), doc.can_redo())
        })
    };
    let before = stood(cx);
    let parts = open(&editor, cx);
    // Two slices through the dialog, as the generating view takes its references.
    cx.update(|window, cx| parts.update(cx, |parts, cx| parts.pick_slices(window, cx)));
    cx.run_until_parked();
    draw(cx);
    assert!(editor.read_with(cx, |editor, _| editor.picker().is_some()));
    for name in ["pick-check-0", "pick-check-2"] {
        press(cx, name);
    }
    press(cx, "pick-add");
    assert!(editor.read_with(cx, |editor, _| editor.picker().is_none()), "the dialog is gone");
    assert_eq!(held(&parts, cx), (2, 1), "two pictures, the last ticked in hand");
    assert_eq!(stood(cx), before, "the dialog made no frame of the editor's");
    // And one of a file: a third, in hand, with its small picture in the column.
    let file = one_frame("added.png", 12, 9);
    parts.update(cx, |parts, cx| parts.add_file(file.clone(), cx));
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (3, 2));
    assert!(cx.debug_bounds("parts-picture-2").is_some(), "the third is laid out");
    // A part over the first: a layer of its own, one step of the view's document.
    parts.update(cx, |parts, cx| parts.take_picture(0, cx));
    red_over(&parts, cx);
    let names = |cx: &mut VisualTestContext| layers(&parts, cx).iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    assert_eq!(names(cx), vec![None, Some("red".to_owned())]);
    // The second, taken in hand by a click on its small picture: its own stack, the source alone, and nothing
    // of the first in hand.
    press(cx, "parts-picture-1");
    assert_eq!((parts.read_with(cx, |parts, _| parts.frame()), name(&parts, 1, cx)), (1, Some("Slice 3".to_owned())));
    assert_eq!(layers(&parts, cx).len(), 1, "the stack shown is the second picture's");
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), None);
    // And the first again: its part where it was.
    press(cx, "parts-picture-0");
    assert_eq!(names(cx), vec![None, Some("red".to_owned())]);
    // The picture in hand taken away is one step: the one after it is in hand meanwhile, and one back brings it.
    press(cx, "parts-remove-picture");
    assert_eq!(held(&parts, cx), (2, 0));
    assert_eq!(layers(&parts, cx).len(), 1, "the second picture, where the first stood");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(held(&parts, cx), (3, 0), "back, and in hand again");
    assert_eq!(names(cx), vec![None, Some("red".to_owned())], "with its part");
    assert_eq!(stood(cx), before, "the editor's document never changed");
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}

#[gpui::test]
fn a_drag_on_the_canvas_draws_the_region_and_the_right_button_takes_out(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Box, cx));
    // A box from (2, 2) to (5, 5): the picture point 6.5 is the pixel 6, so to its near corner.
    drag(&editor, cx, (2.5, 2.5), (5.5, 5.5), MouseButton::Left);
    let region = parts.read_with(cx, |parts, _| parts.region().clone());
    assert_eq!(region.bounds(), Some(Rect::new(2, 2, 4, 4)), "a box four wide");
    assert_eq!(region.count(), 16);
    // What the canvas shows has the region in red over the source.
    let shown = canvas(&editor, cx).read_with(cx, |canvas, _| canvas.image().cloned()).expect("a picture");
    let outside = pixel(&shown, 8, 1);
    let inside = pixel(&shown, 3, 3);
    assert_eq!(outside, pixel(&parts.read_with(cx, |parts, _| parts.source()), 8, 1), "outside the region: the source");
    assert_ne!(inside, pixel(&parts.read_with(cx, |parts, _| parts.source()), 3, 3), "inside: shaded");
    assert!(inside[2] > inside[0] && inside[2] > inside[1], "shaded red, not blue or green");
    // The right button takes out: a box inside the box.
    drag(&editor, cx, (3.5, 3.5), (4.5, 4.5), MouseButton::Right);
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().clone()).bounds(), Some(Rect::new(2, 2, 4, 4)));
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().count()), 12, "the two by two in the middle is out");
    // The brush draws a line, and the eraser one of nothing.
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Brush, cx));
    parts.update(cx, |parts, cx| parts.set_width(1.0, cx));
    drag(&editor, cx, (0.5, 7.5), (9.5, 7.5), MouseButton::Left);
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().count()), 22, "ten along the bottom row");
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Eraser, cx));
    drag(&editor, cx, (7.5, 7.5), (7.5, 7.5), MouseButton::Left);
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().count()), 21, "the pixel (7, 7) of the line, out");
    // Off the picture the drag is brought back onto its edge, and the sheet's slices are untouched.
    let slices = editor.read_with(cx, |editor, cx| editor.doc().read(cx).slices.len());
    drag(&editor, cx, (-3.5, -3.5), (12.5, 9.5), MouseButton::Left);
    assert_eq!(slices, 3);
    assert_eq!(frames(&editor, cx), 0, "and the editor's document has no frame");
}

#[gpui::test]
fn the_wand_the_lasso_and_the_polygon_take_their_shapes_in(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    // The wand reads the layer in hand, the red one: on the red block it takes every pixel of it that shows.
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Wand, cx));
    let at = over(&editor, cx, 2.5, 2.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().clone()).bounds(), Some(Rect::new(1, 1, 3, 3)));
    parts.update(cx, |parts, cx| parts.clear_region(cx));
    // The wand on the clear takes the clear, up to the red.
    let at = over(&editor, cx, 6.5, 6.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().clone().count()), 80 - 9, "all but the red block");
    // With no layer in hand the wand reads what the canvas shows, the parts over the source: the magenta there,
    // and neither the ink nor the red. Of the 80 pixels, 16 are ink and the red stands over 5 more.
    parts.update(cx, |parts, cx| {
        parts.take_in_hand(None, cx);
        parts.clear_region(cx);
    });
    let at = over(&editor, cx, 6.5, 6.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().clone().count()), 59, "the magenta that shows");
    parts.update(cx, |parts, cx| parts.clear_region(cx));
    // The lasso round a triangle: the drag's way, closed.
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Lasso, cx));
    let a = over(&editor, cx, 1.5, 1.5);
    let b = over(&editor, cx, 7.5, 1.5);
    let c = over(&editor, cx, 1.5, 6.5);
    cx.simulate_mouse_move(a, None, Modifiers::default());
    cx.simulate_mouse_down(a, MouseButton::Left, Modifiers::default());
    // The first move past the window's threshold for a drag, two points, only starts the drag; the drag's
    // moves are told from the second on, and this one, four points on, adds no corner.
    let near = point(a.x + px(4.0), a.y + px(4.0));
    cx.simulate_mouse_move(near, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_move(b, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_move(c, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(c, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    let lasso = parts.read_with(cx, |parts, _| parts.region().clone());
    assert!(lasso.inside(1, 1) && lasso.inside(7, 1) && lasso.inside(1, 6), "the corners");
    assert!(lasso.inside(2, 2) && lasso.inside(3, 2), "inside");
    assert!(!lasso.inside(7, 6) && !lasso.inside(6, 5), "outside the hypotenuse");
    parts.update(cx, |parts, cx| parts.clear_region(cx));
    // The polygon by clicks: three corners, and the fourth on the first closes it.
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Polygon, cx));
    for (x, y) in [(1.5, 1.5), (7.5, 1.5), (7.5, 6.5), (1.6, 1.4)] {
        let at = over(&editor, cx, x, y);
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }
    // Three corners and the click on the first that closes them: a right triangle, its legs along the top and
    // the right, and its hypotenuse the line the pencil draws from (1, 1) to (7, 6).
    let polygon = parts.read_with(cx, |parts, _| parts.region().clone());
    assert_eq!(
        rows(&polygon),
        [
            "..........", //
            ".#######..", // seven along the top
            "..######..",
            "...#####..", // the line's own pixel at (3, 3), beside the fill
            ".....###..",
            "......##..",
            ".......#..", // one at the bottom of the right side
            "..........",
        ]
    );
    // Inverted, the rest of the picture; grown and taken in again, nothing of it lost; cleared, nothing.
    parts.update(cx, |parts, cx| parts.invert(cx));
    let count = |cx: &mut VisualTestContext| parts.read_with(cx, |parts, _| parts.region().clone().count());
    assert_eq!(count(cx), 80 - 24);
    parts.update(cx, |parts, cx| parts.invert(cx));
    assert_eq!(count(cx), 24);
    parts.update(cx, |parts, cx| parts.resize(1, cx));
    assert!(count(cx) > 24, "grown");
    parts.update(cx, |parts, cx| parts.resize(-1, cx));
    assert!(count(cx) >= 24, "taken in again: every pixel of the triangle is still in");
    parts.update(cx, |parts, cx| parts.clear_region(cx));
    assert!(parts.read_with(cx, |parts, _| parts.region().is_empty()));
}

#[gpui::test]
fn splitting_the_layer_in_hand_along_the_region_is_one_step(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    // The red layer in hand, and the region its left half.
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Box, cx));
    drag(&editor, cx, (0.5, 0.5), (2.5, 7.5), MouseButton::Left);
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().count()), 24);
    parts.update(cx, |parts, cx| parts.set_moving(Move::Split, cx));
    parts.update(cx, |parts, cx| parts.go(cx));
    let split = layers(&parts, cx);
    assert_eq!(split.len(), 3, "the source, the back, the front");
    assert_eq!(
        split.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
        vec![None, Some("red·back".to_owned()), Some("red·front".to_owned())]
    );
    // The front is the left column of the block, the back the right; together they are what the layer was.
    let layer = |at: usize| split[at].1.clone();
    let front = layer(2);
    let back = layer(1);
    assert_eq!(&front[(1 * 10 + 1) * 4..(1 * 10 + 1) * 4 + 4], &[0, 0, 255, 255], "front at (1, 1)");
    assert_eq!(&front[(1 * 10 + 3) * 4 + 3..(1 * 10 + 3) * 4 + 4], &[0], "front clear at (3, 1), the colour kept under");
    assert_eq!(&back[(1 * 10 + 3) * 4..(1 * 10 + 3) * 4 + 4], &[0, 0, 255, 255], "back at (3, 1)");
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), Some(2), "the front in hand");
    assert!(parts.read_with(cx, |parts, _| parts.region().is_empty()), "the region is spent");
    // One step back: the layer as it was.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    let undone = layers(&parts, cx);
    assert_eq!(undone.len(), 2);
    assert_eq!(undone[1].1, {
        let mut whole = front.clone();
        for at in 0..80 {
            let f = &front[at * 4..at * 4 + 4];
            if f[3] == 0 {
                whole[at * 4..at * 4 + 4].copy_from_slice(&back[at * 4..at * 4 + 4]);
            }
        }
        whole
    });
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&parts, cx).len(), 3);
}

#[gpui::test]
fn what_is_done_with_no_model_is_one_step_each_and_undone(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    // The red block drawn otherwise than the source has it: the source there is blue ink.
    parts.update(cx, |parts, cx| parts.recolour(cx));
    let recoloured = layers(&parts, cx);
    let source = parts.read_with(cx, |parts, _| parts.source());
    assert_eq!(&recoloured[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], &pixel(&source, 2, 2), "the source's colour where the layer shows");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&parts, cx)[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], [0, 0, 255, 255], "red again");
    // One bit of alpha: a pixel at 7 shows nothing, one at 8 stays.
    parts.update(cx, |parts, cx| {
        let doc = parts.document().clone();
        doc.update(cx, |doc, cx| {
            doc.edit_layer(0, 1, |edit| {
                use sprite_core::paint::Surface;
                edit.set(0, 0, [0, 0, 255, 7]);
                edit.set(9, 7, [0, 0, 255, 8]);
            });
            cx.notify();
        });
    });
    parts.update(cx, |parts, cx| parts.one_bit(cx));
    let floored = layers(&parts, cx);
    assert_eq!(&floored[1].1[3..4], &[0], "under the mark: nothing");
    assert_eq!(&floored[1].1[((7 * 10 + 9) * 4 + 3)..((7 * 10 + 9) * 4 + 4)], &[8], "at the mark: as it was");
    // Called by the field, carried up, and taken away.
    let name = parts.read_with(cx, |parts, _| parts.name_input().clone());
    name.update(cx, |input, cx| input.set_text("staff".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.rename(cx));
    assert_eq!(layers(&parts, cx)[1].0.as_deref(), Some("staff"));
    assert_eq!(parts.read_with(cx, |parts, _| parts.reading().source), 16, "the ink block shows; the key colour does not");
    // Merge down is refused over the source, and the view says so.
    parts.update(cx, |parts, cx| parts.merge_down(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some(), "nothing under it to merge into");
    parts.update(cx, |parts, cx| parts.delete_in_hand(cx));
    assert_eq!(layers(&parts, cx).len(), 1);
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), None);
}

#[gpui::test]
fn a_kept_part_comes_back_from_the_stand_in_and_is_taken_as_a_layer(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    parts.update(cx, |parts, cx| parts.set_cli(cli.clone(), cx));
    // Nothing said of the part: the view says so, and nothing is asked.
    parts.update(cx, |parts, cx| parts.go(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some());
    assert_eq!(parts.read_with(cx, |parts, _| parts.asking_now()), false);
    ask(&parts, cx, "the skull-topped staff");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    assert_eq!(parts.read_with(cx, |parts, _| parts.candidates_len()), 1);
    assert_eq!(parts.read_with(cx, |parts, _| parts.accept().cloned()), Some(Accept::Layers));
    assert_eq!(layers(&parts, cx).len(), 1, "not taken yet");
    // The prompt is the sentence with the part's name in it.
    let prompt = parts.read_with(cx, |parts, cx| parts.prompt().read(cx).text().to_owned());
    assert!(prompt.starts_with("Keep only the skull-topped staff."), "{prompt}");
    assert!(!prompt.contains("Remove ."), "nothing asked to be removed, and so nothing said of it: {prompt}");
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 2);
    assert_eq!(taken[1].0.as_deref(), Some("the skull-topped staff"));
    assert_eq!(&taken[1].1[..4], &[0, 0, 7, 255], "the stand-in's colour of the seed");
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), Some(1));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&parts, cx).len(), 1, "one step");
    assert_eq!((held(&parts, cx), frames(&editor, cx)), ((1, 0), 0), "the picture stands; the editor's has no frame");
}

#[gpui::test]
fn the_ring_is_shown_to_the_model_and_only_the_inside_of_it_is_taken(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/services/aigc",
        vec![Reply::ok(json!({ "output": { "choices": [{ "message": { "content": [
            { "image": format!("{}/tos/one.png", server.url) }
        ] } }] } }))],
    );
    server.script().with("/tos/", vec![Reply::flat(10, 8, [30, 20, 10, 255])]);
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.choose_model("qwen-2.1-turbo", cx);
        parts.set_key("sk-b", cx);
        parts.set_moving(Move::Circle, cx);
        parts.set_tool(RegionTool::Ellipse, cx);
    });
    // The ring is the region's edge: an ellipse six wide is mostly ring, so the region is a large one.
    drag(&editor, cx, (0.5, 0.5), (9.5, 7.5), MouseButton::Left);
    assert!(parts.read_with(cx, |parts, _| parts.region().count()) > 40);
    ask(&parts, cx, "the staff");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None);
    // What went out: the picture shown has a red ring on it, and no mask goes to a service.
    let body = &server.bodies_at("/services/aigc")[0];
    let shown = sprite_ai::fake::shown_in(body, "/input/messages/0/content/0/image");
    let ring = shown.bgra.chunks_exact(4).filter(|pixel| pixel[..3] == [0, 0, 255]).count();
    assert!(ring > 0, "the ring is in the picture the service is shown");
    assert!(body["input"]["messages"][0]["content"][1]["text"].as_str().unwrap().contains("inside the red circle"));
    // What came is cut to the ring's inside: the service's colour there, and nothing outside.
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 2);
    let inside = &taken[1].1[((4 * 10 + 5) * 4)..((4 * 10 + 5) * 4 + 4)];
    assert_eq!(inside, &[30, 20, 10, 255], "the middle of the picture: the service's");
    assert_eq!(&taken[1].1[3..4], &[0], "the corner: outside the ring, nothing shows");
    assert_eq!(&taken[1].1[((4 * 10 + 9) * 4 + 3)..((4 * 10 + 9) * 4 + 4)], &[0], "the ring's own place: nothing shows, so the ring is not taken");
}

#[gpui::test]
fn erasing_makes_the_picture_to_cut_from_next_and_no_layer(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    parts.update(cx, |parts, cx| parts.set_cli(cli.clone(), cx));
    parts.update(cx, |parts, cx| {
        parts.set_moving(Move::Erase, cx);
        parts.set_tool(RegionTool::Box, cx);
    });
    drag(&editor, cx, (2.5, 2.5), (5.5, 5.5), MouseButton::Left);
    ask(&parts, cx, "the skirt front");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None);
    assert_eq!(parts.read_with(cx, |parts, _| parts.accept().cloned()), Some(Accept::Working));
    parts.update(cx, |parts, cx| parts.take(cx));
    assert_eq!(layers(&parts, cx).len(), 1, "nothing in the document");
    assert!(parts.read_with(cx, |parts, _| parts.cutting_from_answer()));
    // Inside the region the stand-in's colour: the picture to cut from has the thing drawn over.
    let from = parts.read_with(cx, |parts, _| parts.cutting_from());
    assert_eq!(pixel(&from, 3, 3), [0, 0, 7, 255]);
    // Outside: the source, made solid as the model was shown it.
    assert_eq!(pixel(&from, 0, 0), pixel(&sprite_core::parts::solid(&parts.read_with(cx, |parts, _| parts.source())), 0, 0));
    // Back to the source, and the region is gone with the answer.
    parts.update(cx, |parts, cx| parts.back_to_source(cx));
    assert!(!parts.read_with(cx, |parts, _| parts.cutting_from_answer()));
    assert!(parts.read_with(cx, |parts, _| Arc::ptr_eq(&parts.cutting_from(), &parts.source())));
}

#[gpui::test]
fn filling_a_hole_puts_the_answer_into_the_layer_in_hand_and_nothing_else(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    parts.update(cx, |parts, cx| parts.set_cli(cli.clone(), cx));
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    // The hole is the clear of the layer: the wand in it.
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Wand, cx));
    let at = over(&editor, cx, 6.5, 6.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.set_moving(Move::Fill, cx);
        let into = parts.fill_with().clone();
        into.update(cx, |input, cx| input.set_text("hair".to_owned(), cx));
    });
    cx.run_until_parked();
    // Without a layer in hand the move says so; with one, it asks.
    parts.update(cx, |parts, cx| parts.go(cx));
    followed(&parts, cx);
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    assert_eq!(parts.read_with(cx, |parts, _| parts.accept().cloned()), Some(Accept::InPlaceOf { at: 1 }));
    parts.update(cx, |parts, cx| parts.take(cx));
    let filled = layers(&parts, cx);
    // Inside the hole the stand-in's colour; the red block as it was; and the hole's pixels are the layer's now.
    assert_eq!(&filled[1].1[(6 * 10 + 6) * 4..(6 * 10 + 6) * 4 + 4], &[0, 0, 7, 255], "the hole filled");
    assert_eq!(&filled[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], &[0, 0, 255, 255], "the red as it was");
    assert_eq!(filled[1].0.as_deref(), Some("red"), "called what it was");
    assert!(parts.read_with(cx, |parts, _| parts.region().is_empty()));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(&layers(&parts, cx)[1].1[(6 * 10 + 6) * 4..(6 * 10 + 6) * 4 + 4], &[0, 0, 0, 0], "the hole again");
}

#[gpui::test]
fn the_split_into_layers_lays_them_into_the_stack_with_their_names_and_the_base_lowest(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/images/generations",
        vec![Reply::ok(json!({ "data": [
            {"url": format!("{}/tos/staff.png", server.url), "z_index": 2, "name": "法杖", "bounding_box": {"absolute": [0, 0, 10, 8]}},
            {"url": format!("{}/tos/base.png", server.url), "z_index": 5, "name": "身体底模", "bounding_box": {"absolute": [0, 0, 10, 8]}},
            {"url": format!("{}/tos/head.png", server.url), "z_index": 1, "name": "头", "bounding_box": {"absolute": [0, 0, 10, 8]}}
        ] }))],
    );
    server.script().with("/tos/staff.png", vec![Reply::flat(10, 8, [1, 2, 3, 255])]);
    server.script().with("/tos/base.png", vec![Reply::flat(10, 8, [4, 5, 6, 255])]);
    server.script().with("/tos/head.png", vec![Reply::flat(10, 8, [7, 8, 9, 255])]);
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.choose_model("seedream-5.5", cx);
        parts.set_key("sk-v", cx);
        parts.set_moving(Move::Decompose, cx);
    });
    // The split needs no thing named; its prompt is the Chinese sentence.
    view(&editor, cx).update(cx, |view, cx| view.go(cx));
    followed(&parts, cx);
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None);
    assert_eq!(parts.read_with(cx, |parts, _| parts.pieces().len()), 3);
    assert_eq!(server.bodies_at("/images/generations")[0]["layer_decomposition"], json!(true));
    parts.update(cx, |parts, cx| parts.take(cx));
    let laid = layers(&parts, cx);
    assert_eq!(laid.len(), 4, "the source and three layers");
    assert_eq!(
        laid.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
        vec![None, Some("身体底模".to_owned()), Some("头".to_owned()), Some("法杖".to_owned())],
        "the base lowest, then as the service stacked them"
    );
    assert_eq!(&laid[1].1[..4], &[4, 5, 6, 255]);
    assert_eq!(&laid[2].1[..4], &[7, 8, 9, 255]);
}

#[gpui::test]
fn a_batch_asks_once_for_each_name_after_the_number_was_said(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/services/aigc",
        vec![Reply::ok(json!({ "output": { "choices": [{ "message": { "content": [
            { "image": format!("{}/tos/one.png", server.url) }
        ] } }] } }))],
    );
    server.script().with("/tos/", vec![Reply::flat(10, 8, [30, 20, 10, 255])]);
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.choose_model("qwen-2.1-turbo", cx);
        parts.set_key("sk-b", cx);
        parts.set_moving(Move::Batch, cx);
        parts.names().update(cx, |input, cx| input.set_text("the staff\n\nthe headpiece\nthe back hair".to_owned(), cx));
    });
    cx.run_until_parked();
    assert_eq!(parts.read_with(cx, |parts, cx| parts.askings(cx)), 3, "blank lines left out");
    // The batch's prompt keeps the thing's place, and each line is put there when it is asked. A prompt with no
    // place asks nothing: it would ask the same of every name.
    let prompt = parts.read_with(cx, |parts, cx| parts.prompt().read(cx).text().to_owned());
    assert!(prompt.contains("Keep only {thing}."), "{prompt}");
    let prompt_input = parts.read_with(cx, |parts, _| parts.prompt().clone());
    prompt_input.update(cx, |input, cx| input.set_text("Keep only the staff.".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.go(cx));
    assert_eq!(
        parts.read_with(cx, |parts, _| parts.problem()).as_deref().map(|said| said.contains("{thing}")),
        Some(true),
        "said that the place is gone"
    );
    assert!(server.asked_at("/services/aigc").is_empty(), "nothing was asked");
    parts.update(cx, |parts, cx| parts.prompt_from_sentence(cx));
    cx.run_until_parked();
    // The first press says the number, and asks nothing.
    parts.update(cx, |parts, cx| parts.go(cx));
    assert_eq!(parts.read_with(cx, |parts, _| parts.said_askings()), Some(3));
    assert_eq!(parts.read_with(cx, |parts, _| parts.asking_now()), false);
    assert!(server.asked_at("/services/aigc").is_empty());
    // The second goes, once for each name, each with its own sentence.
    parts.update(cx, |parts, cx| parts.go(cx));
    followed(&parts, cx);
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "they came");
    let asked = server.bodies_at("/services/aigc");
    assert_eq!(asked.len(), 3);
    let texts: Vec<String> = asked
        .iter()
        .map(|body| body["input"]["messages"][0]["content"][1]["text"].as_str().unwrap().to_owned())
        .collect();
    assert!(texts[0].contains("Keep only the staff.") && texts[1].contains("Keep only the headpiece.") && texts[2].contains("Keep only the back hair."), "{texts:?}");
    assert_eq!(parts.read_with(cx, |parts, _| parts.candidates_len()), 3);
    // Taken one by one or all at once: all at once is one step.
    parts.update(cx, |parts, cx| parts.take_all(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 4);
    assert_eq!(taken[1].0.as_deref(), Some("the staff"));
    assert_eq!(taken[3].0.as_deref(), Some("the back hair"));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&parts, cx).len(), 1, "one step");
}

#[gpui::test]
fn the_parts_are_written_under_their_number_in_the_stack_and_their_name(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    let name = parts.read_with(cx, |parts, _| parts.name_input().clone());
    name.update(cx, |input, cx| input.set_text("staff/top".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.rename(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some(), "a slash is no name for a file");
    name.update(cx, |input, cx| input.set_text("法杖".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.rename(cx));
    let ((w, h), plan) = parts.read_with(cx, |parts, cx| parts.export_plan(cx)).expect("a plan");
    assert_eq!((w, h), (10, 8));
    assert_eq!(plan.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), vec!["01-法杖.png"], "the lowest part is 01");
    assert_eq!(plan[0].1.len(), 10 * 8 * 4);
    // A second part over it, and both written as the view writes them, to a folder of the test's.
    red_over(&parts, cx);
    let (_, plan) = parts.read_with(cx, |parts, cx| parts.export_plan(cx)).expect("a plan");
    assert_eq!(plan.len(), 2);
    let dir = scratch("exported");
    std::fs::create_dir_all(&dir).expect("make a folder");
    let went = sprite_core::parts::written(&dir, w, h, &plan).expect("written");
    assert_eq!(went.len(), 2);
    // Each reads back, by another reader than ours, as its layer: pixel for pixel, alpha and all.
    for (path, (_, bgra)) in went.iter().zip(&plan) {
        let read = image::open(path).expect("another reader reads it").to_rgba8();
        assert_eq!((read.width(), read.height()), (w as u32, h as u32), "as large as the source");
        let mine = SheetImage::load(path).expect("read back");
        assert_eq!(mine.bgra, *bgra, "{}", path.display());
        for (mine, theirs) in mine.bgra.chunks_exact(4).zip(read.pixels()) {
            assert_eq!([mine[2], mine[1], mine[0], mine[3]], theirs.0, "{}", path.display());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn the_reading_says_how_far_the_stack_stands_from_the_source_and_what_is_hidden_is_not_read(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    let reading = parts.read_with(cx, |parts, _| parts.reading().clone());
    // The source shows the ink block alone, the key colour being clear; the red block covers four of its pixels
    // and stands from them, and the other twelve are uncovered.
    assert_eq!(reading.source, 16);
    assert_eq!((reading.over.clone(), reading.uncovered), (vec![4], 12));
    assert!(reading.off_per_myriad() > 0);
    // Hidden, the layer is not read: everything is uncovered.
    parts.update(cx, |parts, cx| parts.show_layer(1, false, cx));
    let hidden = parts.read_with(cx, |parts, _| parts.reading().clone());
    assert_eq!((hidden.over.clone(), hidden.uncovered), (Vec::<usize>::new(), reading.source));
    // The difference and the shadow are shown, one at a time, and the canvas shows it.
    parts.update(cx, |parts, cx| parts.show_layer(1, true, cx));
    parts.update(cx, |parts, cx| parts.set_difference(true, cx));
    assert!(parts.read_with(cx, |parts, _| parts.difference()) && !parts.read_with(cx, |parts, _| parts.shadow()));
    let shown = canvas(&editor, cx).read_with(cx, |canvas, _| canvas.image().cloned()).expect("a picture");
    assert_eq!(pixel(&shown, 2, 2), sprite_core::parts::OFF, "where the red stands from the ink: marked");
    assert_eq!(pixel(&shown, 5, 5), sprite_core::parts::BARE, "where the ink shows and nothing covers it: marked");
    assert_eq!(pixel(&shown, 7, 7), [0, 0, 0, 0], "where the source shows nothing, nothing is marked");
    parts.update(cx, |parts, cx| parts.set_shadow(true, cx));
    assert!(parts.read_with(cx, |parts, _| parts.shadow()) && !parts.read_with(cx, |parts, _| parts.difference()));
}

/// A models file that has the three services answered by the stand-in, every model asked of it with a key: the
/// view set up for the moves that go to a service.
fn online_parts<'a>(
    cx: &'a mut TestAppContext,
    server: &Server,
    model: &str,
    key: &str,
) -> (Entity<Editor>, Entity<Parts>, &'a mut VisualTestContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(server)), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.choose_model(model, cx);
        parts.set_key(key, cx);
    });
    (editor, parts, cx)
}

/// The answer of a stand-in Bailian: a picture at an address, fetched as large as was asked.
fn bailian_answer(server: &Server, colour: [u8; 4]) {
    server.script().with(
        "/services/aigc",
        vec![Reply::ok(json!({ "output": { "choices": [{ "message": { "content": [
            { "image": format!("{}/tos/one.png", server.url) }
        ] } }] } }))],
    );
    server.script().with("/tos/", vec![Reply::as_asked(colour)]);
}

#[gpui::test]
fn the_body_layer_is_asked_for_in_a_sentence_that_keeps_its_clothing(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    parts.update(cx, |parts, cx| {
        parts.set_cli(cli, cx);
        parts.set_moving(Move::Body, cx);
    });
    let prompt = |cx: &mut VisualTestContext| {
        parts.read_with(cx, |parts, cx| parts.prompt().read(cx).text().to_owned())
    };
    // The view's own sentence, with the least of clothing in it as the view has it chosen; what asks for a clear
    // background is the model layer's to say.
    let bikini = prompt(cx);
    assert!(bikini.contains("close-fitting plain black skimpy bikini, a triangle top and briefs that cover the chest and hips"), "{bikini}");
    assert!(!bikini.contains("{wear}") && !bikini.contains("This is an RGBA"), "{bikini}");
    parts.update(cx, |parts, cx| parts.set_wear(Wear::Briefs, cx));
    assert!(prompt(cx).contains("close-fitting plain black pair of briefs that cover the hips"), "{}", prompt(cx));
    // The layer is called by the thing said, and with nothing said nothing is asked.
    parts.update(cx, |parts, cx| parts.go(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some(), "no thing said");
    ask(&parts, cx, "the body");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 2);
    assert_eq!(taken[1].0.as_deref(), Some("the body"));
}

#[gpui::test]
fn an_erasing_shows_the_service_a_flat_red_patch_and_the_next_part_is_cut_from_what_it_left(cx: &mut TestAppContext) {
    const CAME: [u8; 4] = [30, 20, 10, 255];
    let server = Server::start(Default::default());
    bailian_answer(&server, CAME);
    let (editor, parts, cx) = online_parts(cx, &server, "qwen-2.1-turbo", "sk-b");
    parts.update(cx, |parts, cx| {
        parts.set_moving(Move::Erase, cx);
        parts.set_tool(RegionTool::Box, cx);
    });
    drag(&editor, cx, (2.5, 2.5), (5.5, 5.5), MouseButton::Left);
    // A service sees a patch and not a mask: it has to be told what lies behind the thing taken away.
    ask(&parts, cx, "the skirt front");
    let problem = parts.read_with(cx, |parts, _| parts.problem()).expect("said").to_string();
    assert!(problem.contains(&said(cx, "parts.needs_behind")), "{problem}");
    assert!(server.asked_at("/services/aigc").is_empty(), "nothing was asked");
    let behind = parts.read_with(cx, |parts, _| parts.behind().clone());
    behind.update(cx, |input, cx| input.set_text("the side of her torso".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.go(cx));
    followed(&parts, cx);
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    // What went out: the source as it stood on its sheet, its clear made solid, with the box painted flat red
    // over it; and no other pixel of the picture touched.
    let bodies = server.bodies_at("/services/aigc");
    assert_eq!(bodies.len(), 1);
    let shown = sprite_ai::fake::shown_in(&bodies[0], "/input/messages/0/content/0/image");
    // The picture goes out grown, fifty-eight times each way, for the service's least size: each pixel a block.
    let source = sprite_core::parts::solid(&parts.read_with(cx, |parts, _| parts.source()));
    assert_eq!(((shown.w, shown.h), (source.w, source.h)), ((580, 464), (10, 8)));
    for y in 0..8 {
        for x in 0..10 {
            let in_box = (2..6).contains(&x) && (2..6).contains(&y);
            let want = if in_box { [0, 0, 255, 255] } else { pixel(&source, x, y) };
            assert_eq!(shown.pixel(x * 58 + 29, y * 58 + 29), Some(want), "the block of ({x}, {y})");
        }
    }
    assert_eq!(shown.pixel(116, 116), Some([0, 0, 255, 255]), "the patch begins where the box does");
    assert_eq!(shown.pixel(348, 116), Some(pixel(&source, 6, 2)), "and ends where it does");
    let text = bodies[0]["input"]["messages"][0]["content"][1]["text"].as_str().unwrap();
    assert!(text.contains("Replace the flat red patch completely with the side of her torso"), "{text}");
    // What came is the picture to cut from next: the service's inside the box, the source outside it.
    parts.update(cx, |parts, cx| parts.take(cx));
    let from = parts.read_with(cx, |parts, _| parts.cutting_from());
    assert_eq!(pixel(&from, 3, 3), CAME, "inside");
    assert_eq!(pixel(&from, 0, 0), pixel(&source, 0, 0), "outside, solid as the service was shown it");
    assert_eq!(layers(&parts, cx).len(), 1, "and no layer of the document");
    // The next part is cut from that, and comes back over the source as a layer.
    parts.update(cx, |parts, cx| parts.set_moving(Move::Keep, cx));
    ask(&parts, cx, "the staff");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    let bodies = server.bodies_at("/services/aigc");
    assert_eq!(bodies.len(), 2);
    let shown_again = sprite_ai::fake::shown_in(&bodies[1], "/input/messages/0/content/0/image");
    assert_eq!((shown_again.w, shown_again.h), (580, 464), "grown as the first was");
    for y in 0..8 {
        for x in 0..10 {
            assert_eq!(shown_again.pixel(x * 58 + 29, y * 58 + 29), from.pixel(x, y), "the block of ({x}, {y})");
        }
    }
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 2);
    assert_eq!(taken[1].0.as_deref(), Some("the staff"));
}

#[gpui::test]
fn a_hole_is_shown_to_a_service_as_a_flat_red_patch_and_only_the_hole_takes_what_came(cx: &mut TestAppContext) {
    const CAME: [u8; 4] = [30, 20, 10, 255];
    let server = Server::start(Default::default());
    bailian_answer(&server, CAME);
    let (editor, parts, cx) = online_parts(cx, &server, "qwen-2.1-turbo", "sk-b");
    red_over(&parts, cx);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    // The hole is the clear of the layer: the wand in it.
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Wand, cx));
    let at = over(&editor, cx, 6.5, 6.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.set_moving(Move::Fill, cx);
        let into = parts.fill_with().clone();
        into.update(cx, |input, cx| input.set_text("hair".to_owned(), cx));
    });
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.go(cx));
    followed(&parts, cx);
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    // The layer over white with its hole in red: the red block is the same red, so the whole picture is.
    let bodies = server.bodies_at("/services/aigc");
    assert_eq!(bodies.len(), 1);
    let shown = sprite_ai::fake::shown_in(&bodies[0], "/input/messages/0/content/0/image");
    assert!(shown.bgra.chunks_exact(4).all(|pixel| pixel == [0, 0, 255, 255]));
    let text = bodies[0]["input"]["messages"][0]["content"][1]["text"].as_str().unwrap();
    assert!(text.contains("Replace the flat red patch completely with hair"), "{text}");
    // Only the hole is the service's.
    parts.update(cx, |parts, cx| parts.take(cx));
    let filled = layers(&parts, cx);
    assert_eq!(&filled[1].1[(6 * 10 + 6) * 4..(6 * 10 + 6) * 4 + 4], &CAME, "the hole filled");
    assert_eq!(&filled[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], &[0, 0, 255, 255], "the red as it was");
}

#[gpui::test]
fn a_small_picture_goes_out_grown_and_the_part_comes_back_in_its_place(cx: &mut TestAppContext) {
    const CAME: [u8; 4] = [30, 20, 10, 255];
    let server = Server::start(Default::default());
    server.script().with(
        "/images/generations",
        vec![Reply::ok(json!({ "data": [{ "url": format!("{}/tos/one.png", server.url) }] }))],
    );
    // What comes is as large as what goes out, 864 x 1152: one block of nine by nine where the part is, at the
    // ninth pixel of the picture's own size.
    let mut came = SheetImage::new(864, 1152);
    for y in 180..189 {
        for x in 90..99 {
            came.bgra[((y * 864 + x) * 4)..((y * 864 + x) * 4 + 4)].copy_from_slice(&CAME);
        }
    }
    server.script().with("/tos/", vec![Reply::png(&came)]);
    let (editor, cx) = sized_open(cx, "parts.png", 96, 128, 2.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| {
        parts.choose_model("seedream-5.5", cx);
        parts.set_key("sk-v", cx);
    });
    ask(&parts, cx, "the staff");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    // Out: nine times each way, each pixel of the picture a block of nine.
    let bodies = server.bodies_at("/images/generations");
    assert_eq!(bodies[0]["size"], "864x1152");
    let shown = sprite_ai::fake::shown_in(&bodies[0], "/image");
    assert_eq!((shown.w, shown.h), (864, 1152));
    // The picture as it stood on its sheet, its clear made solid in the colour under it.
    let source = sprite_core::parts::solid(&parts.read_with(cx, |parts, _| parts.source()));
    assert_eq!(parts.read_with(cx, |parts, _| parts.source()).pixel(0, 0), Some([0xFF, 0x00, 0xFF, 0]), "the key colour is clear in the frame");
    for (x, y) in [(0, 0), (95, 127), (32, 42), (10, 20), (50, 60)] {
        assert_eq!(shown.pixel(x * 9 + 4, y * 9 + 4), Some(pixel(&source, x, y)), "the block of ({x}, {y})");
    }
    // Back: the size of the picture again, and the part where it was.
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&parts, cx);
    assert_eq!(taken.len(), 2);
    let layer = SheetImage::from_bgra(96, 128, taken[1].1.clone()).expect("a layer is its frame's size");
    assert_eq!(pixel(&layer, 10, 20), CAME, "the block's pixel, and only it");
    assert_eq!(layer.bgra.chunks_exact(4).filter(|pixel| pixel[3] > 0).count(), 1);
    assert_eq!(&taken[1].1[..4], &[0, 0, 0, 0]);
}

#[gpui::test]
fn the_models_are_listed_with_what_keeps_each_from_being_asked_and_what_it_can_do(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    editor.update(cx, |editor, cx| editor.set_models_text(Some(answered_from(&server)), cx));
    cx.run_until_parked();
    // Only the services that keep the place of what they draw, and change a picture from one shown: each
    // waiting for its key, said by the variable's name.
    let offered = parts.read_with(cx, |parts, cx| parts.offered_all(cx));
    let ids: Vec<&str> = offered.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["qwen-2.1-turbo", "qwen-2.1-pro", "seedream-5.5", "seedream-5.0-pro", "seedream-5.0-flash"]);
    let lacking: Vec<String> = offered.iter().map(|model| model.lacking.as_deref().unwrap_or_default().to_owned()).collect();
    assert!(lacking[0].contains("BAILIAN_API_KEY") && lacking[2].contains("ARK_API_KEY"), "{lacking:?}");
    // A key said for Bailian: its two can be asked, the Ark's wait as before.
    parts.update(cx, |parts, cx| {
        parts.choose_model("qwen-2.1-turbo", cx);
        parts.set_key("sk-b", cx);
    });
    let offered = parts.read_with(cx, |parts, cx| parts.offered_all(cx));
    assert!(offered[0].lacking.is_none() && offered[1].lacking.is_none() && offered[2].lacking.is_some());
    assert!(offered[0].name.contains("Qwen Image 2.1 Turbo"), "{}", offered[0].name);
    // What each can do: only the Ark's split a picture into layers.
    parts.update(cx, |parts, cx| parts.set_moving(Move::Decompose, cx));
    let can: Vec<bool> = parts.read_with(cx, |parts, cx| parts.offered_all(cx)).iter().map(|model| model.can).collect();
    assert_eq!(can, [false, false, true, true, true]);
    // `sd-cli` said: a model of this machine comes first, by its profile's name, and splits nothing.
    let cli = fake("ok");
    parts.update(cx, |parts, cx| parts.set_cli(cli, cx));
    let offered = parts.read_with(cx, |parts, cx| parts.offered_all(cx));
    assert_eq!(offered.len(), 6);
    assert!(offered[0].name.contains("Model 1") && !offered[0].can, "{}", offered[0].name);
    assert!(offered[0].lacking.is_none(), "sd-cli is said to be where it is");
}

#[gpui::test]
fn what_a_service_says_in_refusing_is_said_in_the_view_s_words_and_a_stop_at_once_sends_nothing_more(cx: &mut TestAppContext) {
    let server = Server::start(Default::default());
    server.script().with(
        "/services/aigc",
        vec![
            Reply::refused(401, "InvalidApiKey", "Invalid API-key provided."),
        ],
    );
    server.script().with(
        "/images/generations",
        vec![Reply::refused(404, "ModelNotOpen", "The model `doubao-seedream-5-5-261028` has not been activated")],
    );
    let (_, parts, cx) = online_parts(cx, &server, "qwen-2.1-turbo", "sk-wrong");
    // The key is not taken: said so, with what the service said and its mark of the request; the key never.
    ask(&parts, cx, "the staff");
    let problem = parts.read_with(cx, |parts, _| parts.problem()).expect("refused").to_string();
    assert!(problem.starts_with(&said(cx, "ai.kind_auth")), "{problem}");
    assert!(problem.contains("InvalidApiKey") && problem.contains("request id"), "{problem}");
    assert!(!problem.contains("sk-wrong"), "the key is not said back: {problem}");
    assert_eq!(parts.read_with(cx, |parts, _| parts.candidates_len()), 0);
    // Not switched on, on the Ark: said so.
    parts.update(cx, |parts, cx| {
        parts.choose_model("seedream-5.5", cx);
        parts.set_key("sk-v", cx);
    });
    ask(&parts, cx, "the staff");
    let problem = parts.read_with(cx, |parts, _| parts.problem()).expect("refused").to_string();
    assert!(problem.starts_with(&said(cx, "ai.kind_not_activated")) && problem.contains("ModelNotOpen"), "{problem}");
    // Stopped at once: nothing more is sent, the view is free, and it says what a stop of an online run is. (A
    // run stopped while the service holds its answer comes back within a tick of the model layer is the model
    // layer's to show, and its tests do; a run waiting on a service holds this test's one thread, so it cannot
    // be stopped from here meanwhile. The self-check does it in a real window.)
    parts.update(cx, |parts, cx| parts.choose_model("qwen-2.1-turbo", cx));
    parts.update(cx, |parts, cx| parts.go(cx));
    assert!(parts.read_with(cx, |parts, _| parts.asking_now()));
    parts.update(cx, |parts, cx| parts.stop(cx));
    let stopped = std::time::Instant::now();
    for _ in 0..100 {
        cx.executor().advance_clock(std::time::Duration::from_millis(50));
        cx.run_until_parked();
        if !parts.read_with(cx, |parts, _| parts.asking_now()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!parts.read_with(cx, |parts, _| parts.asking_now()), "the view is free again");
    assert!(stopped.elapsed() < std::time::Duration::from_secs(1), "{} ms", stopped.elapsed().as_millis());
    assert_eq!(server.asked_at("/services/aigc").len(), 1, "nothing more was sent");
    assert_eq!(
        parts.read_with(cx, |parts, _| (parts.candidates_len(), parts.problem())),
        (0, Some(said(cx, "ai.stopped_online").into()))
    );
    assert_eq!(layers(&parts, cx).len(), 1, "nothing came into the document");
}

/// A second layer over the red one, 10 x 8, blue in a block one pixel to the right, called "blue".
fn blue_over(parts: &Entity<Parts>, cx: &mut VisualTestContext) {
    let mut bgra = vec![0u8; 10 * 8 * 4];
    for y in 1..4 {
        for x in 2..5 {
            let at = ((y * 10 + x) * 4) as usize;
            bgra[at..at + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
    }
    a_layer(parts, bgra, "blue", cx);
}

/// What the canvas shows, as a picture.
fn shown(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Arc<SheetImage> {
    canvas(editor, cx).read_with(cx, |canvas, _| canvas.image().cloned()).expect("a picture")
}

#[gpui::test]
fn a_layer_in_hand_is_carried_up_and_down_and_goes_into_the_one_under_it_each_one_step(cx: &mut TestAppContext) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    red_over(&parts, cx);
    blue_over(&parts, cx);
    let names = |cx: &mut VisualTestContext| {
        layers(&parts, cx).iter().map(|(name, _)| name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(names(cx), vec![None, Some("red".to_owned()), Some("blue".to_owned())]);
    // Nothing in hand goes nowhere, and the top one goes no higher.
    parts.update(cx, |parts, cx| parts.carry(true, cx));
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(2), cx));
    parts.update(cx, |parts, cx| parts.carry(true, cx));
    assert_eq!(names(cx), vec![None, Some("red".to_owned()), Some("blue".to_owned())]);
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), Some(2));
    // Down one place: under the red, and still in hand. One step: gone with one back, back with one forward.
    parts.update(cx, |parts, cx| parts.carry(false, cx));
    assert_eq!(names(cx), vec![None, Some("blue".to_owned()), Some("red".to_owned())]);
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), Some(1), "in hand still, where it went");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(names(cx), vec![None, Some("red".to_owned()), Some("blue".to_owned())]);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.redo(cx)));
    cx.run_until_parked();
    assert_eq!(names(cx), vec![None, Some("blue".to_owned()), Some("red".to_owned())]);
    // A hidden one stays hidden where it is carried, and so does the one it passes. What the canvas shows is
    // read once the view has handed it over, which it does after its own update.
    const RED: [u8; 4] = [0, 0, 255, 255];
    const BLUE: [u8; 4] = [255, 0, 0, 255];
    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    let canvas_shows = |cx: &mut VisualTestContext, at: (i32, i32)| {
        cx.run_until_parked();
        pixel(&shown(&editor, cx), at.0, at.1)
    };
    assert_eq!(canvas_shows(cx, (4, 1)), BLUE, "the blue alone, under the red that does not reach so far");
    parts.update(cx, |parts, cx| parts.show_layer(1, false, cx));
    assert_eq!(canvas_shows(cx, (4, 1)), CLEAR, "the blue hidden");
    // The blue, hidden, carried up over the red: hidden where it goes, and the red shows alone.
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    parts.update(cx, |parts, cx| parts.carry(true, cx));
    assert_eq!(names(cx), vec![None, Some("red".to_owned()), Some("blue".to_owned())]);
    assert_eq!(parts.read_with(cx, |parts, _| (parts.shows(1), parts.shows(2))), (true, false));
    assert_eq!((canvas_shows(cx, (2, 1)), canvas_shows(cx, (4, 1))), (RED, CLEAR), "the red alone shows");
    // The red hidden, and the blue carried back down under it: the red hidden still, on top.
    parts.update(cx, |parts, cx| parts.show_layer(2, true, cx));
    parts.update(cx, |parts, cx| parts.show_layer(1, false, cx));
    assert_eq!((canvas_shows(cx, (2, 1)), canvas_shows(cx, (1, 1))), (BLUE, CLEAR), "the blue alone shows");
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(2), cx));
    parts.update(cx, |parts, cx| parts.carry(false, cx));
    assert_eq!(names(cx), vec![None, Some("blue".to_owned()), Some("red".to_owned())]);
    assert_eq!(parts.read_with(cx, |parts, _| (parts.shows(1), parts.shows(2))), (true, false), "the red hidden still, on top");
    assert_eq!((canvas_shows(cx, (2, 1)), canvas_shows(cx, (1, 1))), (BLUE, CLEAR), "and still the blue alone shows");
    // The red shown again and taken in hand: into the one under it, the two as they show together, called as
    // that one is.
    parts.update(cx, |parts, cx| parts.show_layer(2, true, cx));
    assert_eq!(canvas_shows(cx, (2, 1)), RED);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(2), cx));
    parts.update(cx, |parts, cx| parts.merge_down(cx));
    assert_eq!(names(cx), vec![None, Some("blue".to_owned())], "called as the one under it is");
    let merged = &layers(&parts, cx)[1].1;
    assert_eq!(&merged[(1 * 10 + 1) * 4..(1 * 10 + 1) * 4 + 4], &RED, "the red alone where only it is");
    assert_eq!(&merged[(1 * 10 + 2) * 4..(1 * 10 + 2) * 4 + 4], &RED, "the red over the blue");
    assert_eq!(&merged[(1 * 10 + 4) * 4..(1 * 10 + 4) * 4 + 4], &BLUE, "the blue alone");
    assert_eq!(&merged[..4], &CLEAR);
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(names(cx), vec![None, Some("blue".to_owned()), Some("red".to_owned())], "one step");
}

/// The pictures of the view as the editor's document would hold them: each frame's name, and
/// the name and pixels of each of its layers, the lowest first.
fn frames_of(doc: &sprite_core::Document) -> Vec<(String, Vec<(Option<String>, Vec<u8>)>)> {
    doc.frames
        .iter()
        .map(|frame| {
            (
                frame.name.clone(),
                frame.layers.iter().map(|layer| (layer.name.clone(), layer.bgra.clone())).collect(),
            )
        })
        .collect()
}

/// An editor with the parts view over the sheet of [`slices_open`], a second picture of a file in
/// the view, and a part over the first called "法杖": the editor, the view, the first picture's
/// pixels as they were with no part over them, and the file the second picture came from.
fn two_pictures<'a>(
    cx: &'a mut TestAppContext,
) -> (Entity<Editor>, Entity<Parts>, &'a mut VisualTestContext, Vec<u8>, PathBuf) {
    let (editor, cx) = slices_open(cx, "parts.png", 8.0);
    let parts = view(&editor, cx);
    let file = one_frame("added.png", 12, 9);
    parts.update(cx, |parts, cx| parts.add_file(file.clone(), cx));
    cx.run_until_parked();
    assert_eq!(held(&parts, cx), (2, 1));
    // A part over the first, and named.
    parts.update(cx, |parts, cx| parts.take_picture(0, cx));
    let picture = layers(&parts, cx)[0].1.clone();
    red_over(&parts, cx);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    let name = parts.read_with(cx, |parts, _| parts.name_input().clone());
    name.update(cx, |input, cx| input.set_text("法杖".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.rename(cx));
    assert_eq!(
        layers(&parts, cx).iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(),
        vec![None, Some("法杖".to_owned())]
    );
    (editor, parts, cx, picture, file)
}

/// The toasts on show, each as what it says and how much it matters.
fn said_of(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<(String, Option<Severity>)> {
    let toaster = editor.read_with(cx, |editor, _| editor.toaster().clone());
    toaster
        .read_with(cx, |toaster, _| toaster.shown())
        .into_iter()
        .map(|(said, severity)| (said.to_string(), severity))
        .collect()
}

#[gpui::test]
fn a_picture_and_its_parts_are_saved_as_a_file_and_opened_back(cx: &mut TestAppContext) {
    let (editor, parts, cx, picture, file) = two_pictures(cx);
    let unsaved = |cx: &mut VisualTestContext| parts.read_with(cx, |parts, cx| parts.unsaved(cx));
    let kept_file = |cx: &mut VisualTestContext| {
        parts.read_with(cx, |parts, _| parts.file().map(Path::to_path_buf))
    };
    assert!(unsaved(cx), "nothing was kept yet: the caption says so");
    assert_eq!(kept_file(cx), None, "and no file is known");
    // Kept: the file is a project file, the caption is plain again, the file is the one to save to
    // again, and the keeping is said of.
    let path = scratch("parts.sprite");
    parts.update(cx, |parts, cx| parts.save_to(path.clone(), cx).expect("a picture in hand"));
    cx.run_until_parked();
    cx.run_until_parked();
    let bytes = std::fs::read(&path).expect("written");
    assert!(project::is_project(&bytes), "a project file, as the editor's own are");
    assert!(!unsaved(cx), "kept: the caption is plain again");
    assert_eq!(kept_file(cx), Some(path.clone()));
    assert_eq!(
        said_of(&editor, cx),
        vec![(
            said_with(cx, "parts.saved_to", &[("path", &path.display().to_string())]),
            Some(Severity::Success)
        )],
        "said of as a keeping"
    );
    // A writing that fails is said of in the view, and is no file to save to again.
    let nowhere = scratch("nowhere/parts.sprite");
    parts.update(cx, |parts, cx| parts.save_to(nowhere.clone(), cx).expect("a picture in hand"));
    cx.run_until_parked();
    cx.run_until_parked();
    let problem = parts.read_with(cx, |parts, _| parts.problem()).expect("said of");
    let not_written = said_with(cx, "parts.not_written", &[("message", "")]);
    assert!(problem.starts_with(&not_written), "{problem}");
    assert_eq!(kept_file(cx), Some(path.clone()));
    assert!(!nowhere.exists());
    // All the pictures taken away: nothing in hand, and nothing to keep.
    parts.update(cx, |parts, cx| parts.remove_picture(0, cx));
    parts.update(cx, |parts, cx| parts.remove_picture(0, cx));
    assert_eq!(held(&parts, cx), (0, 0));
    let nothing = scratch("nothing.sprite");
    assert!(
        parts.update(cx, |parts, cx| parts.save_to(nothing.clone(), cx)).is_err(),
        "nothing in hand, nothing to keep"
    );
    assert!(!nothing.exists());
    // Opened back: the two pictures with their names, the first with its part as it was kept,
    // called as it was, the picture's pixels to the byte under it; in hand, as the file says was
    // on show; and nothing unsaved, nor to step back to.
    parts.update(cx, |parts, cx| parts.open_file(path.clone(), cx));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert_eq!(held(&parts, cx), (2, 0));
    let names: Vec<_> = (0..2).map(|at| name(&parts, at, cx)).collect();
    assert_eq!(names, ["Slice 1", "added"].map(|name| Some(name.to_owned())));
    let opened = layers(&parts, cx);
    let called: Vec<_> = opened.iter().map(|(name, _)| name.clone()).collect();
    assert_eq!(called, vec![None, Some("法杖".to_owned())]);
    assert_eq!(opened[0].1, picture, "the picture's pixels, to the byte");
    assert_eq!(kept_file(cx), Some(path.clone()));
    assert!(!unsaved(cx), "as it was kept");
    assert!(!parts.read_with(cx, |parts, cx| parts.can_undo(cx)), "opening is no step");
    let shown = shown(&editor, cx);
    assert_eq!((shown.w, shown.h), (10, 8), "the picture in hand is held on the canvas");
    // A picture's file is no parts file: the button asks for one, and the file picked is said of;
    // nothing changes.
    draw(cx);
    assert!(
        cx.debug_bounds("parts-save").is_some() && cx.debug_bounds("parts-open").is_some(),
        "the buttons are in the column"
    );
    assert!(!cx.did_prompt_for_paths());
    press(cx, "parts-open");
    assert!(cx.did_prompt_for_paths(), "asked for a file");
    cx.cx.simulate_path_prompt_response(|_| Some(vec![file.clone()]));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(
        parts.read_with(cx, |parts, _| parts.problem()),
        Some(said_with(cx, "parts.not_a_file", &[("name", "added.png")]).into())
    );
    assert_eq!(held(&parts, cx), (2, 0));
    assert_eq!(layers(&parts, cx), opened);
    // An edit, and the caption says unsaved again; the button keeps where it was kept, with no
    // dialog asked, and it is plain again.
    blue_over(&parts, cx);
    assert!(unsaved(cx), "an edit: unsaved again");
    assert!(!cx.did_prompt_for_new_path());
    press(cx, "parts-save");
    assert!(!cx.did_prompt_for_new_path(), "kept where it was, without asking");
    cx.run_until_parked();
    assert!(!unsaved(cx));
    let again = project::read(&std::fs::read(&path).expect("written again")).expect("a project");
    assert_eq!(again.document.frames[0].layers.len(), 3, "the file holds the edit");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "the keeping went");
    // Under another name: asked where, in the folder of the file kept, always; a name with no
    // extension of its own gets the project's.
    let chosen = scratch("other").with_extension("sprite");
    cx.update(|window, cx| parts.update(cx, |parts, cx| parts.save_as(window, cx)));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_new_path(), "asked where");
    let folder = path.parent().expect("the folder kept in").to_path_buf();
    let picked = chosen.clone();
    cx.simulate_new_path_selection(move |directory| {
        assert_eq!(directory, folder, "asked in the folder of the file kept");
        Some(picked.clone())
    });
    cx.run_until_parked();
    cx.run_until_parked();
    assert!(project::is_project(&std::fs::read(&chosen).expect("written")), "kept where chosen");
    assert_eq!(kept_file(cx), Some(chosen.clone()));
    assert!(!unsaved(cx));
    // The button opens a file kept: asked for one, and it comes back as it was kept, the picture
    // in hand included.
    parts.update(cx, |parts, cx| parts.take_picture(1, cx));
    press(cx, "parts-open");
    assert!(cx.did_prompt_for_paths(), "asked for a file");
    cx.cx.simulate_path_prompt_response(|_| Some(vec![chosen.clone()]));
    cx.run_until_parked();
    cx.run_until_parked();
    assert_eq!(kept_file(cx), Some(chosen.clone()));
    assert_eq!(held(&parts, cx), (2, 0), "the picture the file says was in hand");
    assert_eq!(layers(&parts, cx).len(), 3, "as it was kept, the blue over the rest");
    assert!(!unsaved(cx));
    // With no picture in hand there is nothing to save: the button does nothing, and asks for
    // nowhere.
    parts.update(cx, |parts, cx| parts.remove_picture(0, cx));
    parts.update(cx, |parts, cx| parts.remove_picture(0, cx));
    draw(cx);
    press(cx, "parts-save");
    assert!(
        !cx.did_prompt_for_new_path() && !cx.did_prompt_for_paths(),
        "nothing to keep, nowhere asked"
    );
    for path in [path, chosen, file] {
        let _ = std::fs::remove_file(path);
    }
}

#[gpui::test]
fn the_parts_file_opens_in_the_editor_with_the_parts_as_layers_of_frames(cx: &mut TestAppContext) {
    let (editor, parts, cx, picture, file) = two_pictures(cx);
    let kept = parts.read_with(cx, |parts, cx| frames_of(&parts.document().read(cx)));
    // The second picture in hand when the file is kept: what the file says was on show.
    parts.update(cx, |parts, cx| parts.take_picture(1, cx));
    let path = scratch("parts.sprite");
    parts.update(cx, |parts, cx| parts.save_to(path.clone(), cx).expect("a picture in hand"));
    cx.run_until_parked();
    cx.run_until_parked();
    // The editor opens it as any project file of its own: the pictures are its frames, the parts
    // the layers of each, and the first picture its sheet, showing the picture that was in hand.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.open_path(path.clone(), cx)));
    cx.run_until_parked();
    cx.run_until_parked();
    draw(cx);
    assert!(
        matches!(
            editor.read_with(cx, |editor, _| editor.opened().cloned()),
            Some(Opened::Project(opened)) if opened == path
        ),
        "opened as a project, without complaint"
    );
    assert_eq!(
        said_of(&editor, cx),
        vec![(
            said_with(cx, "parts.saved_to", &[("path", &path.display().to_string())]),
            Some(Severity::Success)
        )],
        "nothing said of the opening beyond the keeping's own"
    );
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.frame()),
        Some(1),
        "showing what was in hand"
    );
    editor.read_with(cx, |editor, _| editor.doc().clone()).read_with(cx, |doc, _| {
        assert_eq!(frames_of(doc), kept, "a frame a picture, its parts the layers of it, as kept");
        assert_eq!((doc.source.w, doc.source.h), (10, 8), "the first picture is the sheet");
        assert_eq!(doc.source.bgra, picture, "its pixels, to the byte");
        assert!(doc.slices.is_empty() && !doc.unsaved() && !doc.can_undo());
    });
    // The view is closed by the opening, kept with what it held.
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()));
    assert_eq!(held(&parts, cx), (2, 1));
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(file.parent().unwrap());
}
