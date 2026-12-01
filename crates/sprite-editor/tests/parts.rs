//! The parts view with a window behind it, and a stand-in for `sd-cli` that runs as a real process, and a
//! stand-in for the services on this machine: opened over a frame, the region drawn from the pointer, the stack
//! changed one step at a time, and every move asked and taken.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicU32, Ordering},
};

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use serde_json::json;
use sprite_ai::fake::{Reply, server::Server};
use sprite_core::{Mask, Rect, SheetImage};
use sprite_editor::{
    app::Editor,
    args::Args,
    canvas::Canvas,
    i18n,
    keys,
    parts::{Accept, Move, Parts, RegionTool},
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
    let at = over(&editor, cx, 8.5, 7.5);
    cx.simulate_click(at, Modifiers::default());
    cx.run_until_parked();
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.make_frame(cx)));
    cx.run_until_parked();
    draw(cx);
    (editor, cx)
}

/// How many frames the document holds.
fn frames(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, cx| editor.doc().read(cx).frames.len())
}

/// The layers of the frame on show, each as what it is called and its pixels.
fn layers(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> Vec<(Option<String>, Vec<u8>)> {
    editor.read_with(cx, |editor, cx| {
        let doc = editor.doc().read(cx);
        let frame = editor.frame().expect("a frame on show");
        doc.layers(frame)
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

/// Opens the parts view over `editor`; the view.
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

/// A frame's layer of 10 x 8 over the source, transparent but for a block of red in its top-left quarter.
fn red_over(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    cx.cx.update(|cx| {
        editor.update(cx, |editor, cx| {
            let doc = editor.doc();
            let frame = editor.frame().expect("a frame on show");
            doc.update(cx, |doc, cx| {
                doc.checkpoint();
                let mut bgra = vec![0u8; 10 * 8 * 4];
                for y in 1..4 {
                    for x in 1..4 {
                        let at = ((y * 10 + x) * 4) as usize;
                        bgra[at..at + 4].copy_from_slice(&[0, 0, 255, 255]);
                    }
                }
                doc.add_layer(frame, usize::MAX, sprite_core::frame::Layer { bgra, name: Some("red".to_owned()) });
                doc.checkpoint();
                cx.notify();
            });
            cx.notify();
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_parts_view_opens_over_the_frame_and_closes_back_to_where_it_stood(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let canvas = canvas(&editor, cx);
    let stood = canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport()));
    let parts = open(&editor, cx);
    assert!(editor.read_with(cx, |editor, _| editor.parts_open()));
    let canvas_state = canvas.read_with(cx, |canvas, _| {
        (canvas.laid_aside(), canvas.shows_frame(), canvas.options().drawn, canvas.options().locked)
    });
    assert_eq!(canvas_state, (true, None, true, false), "the picture is the view's to draw on, and the keys are the canvas's");
    // The canvas shows the source: the frame's lowest layer, alone, with no part over it yet.
    let (w, h) = canvas.read_with(cx, |canvas, _| canvas.image().map(|image| (image.w, image.h))).expect("a picture");
    assert_eq!((w, h), (10, 8));
    assert_eq!(parts.read_with(cx, |parts, _| parts.frame()), 0);
    assert_eq!(cx.update(|_, cx| parts.read_with(cx, |parts, cx| parts.layers_len(cx))), 1, "the source alone");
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
    // Ctrl+K closes it, and the canvas is back where it stood.
    cx.simulate_keystrokes("ctrl-k");
    cx.run_until_parked();
    draw(cx);
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()));
    let back = canvas.read_with(cx, |canvas, _| (canvas.shows_frame(), canvas.percent(), canvas.viewport()));
    assert_eq!(back, stood);
    assert_eq!(frames(&editor, cx), 1);
}

#[gpui::test]
fn with_no_frame_on_show_the_whole_sheet_is_made_one_and_the_view_opens_over_it(cx: &mut TestAppContext) {
    let path = framed("parts.png");
    let (editor, cx) = editor(cx, args(&path, 1.0));
    cx.run_until_parked();
    draw(cx);
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
    assert_eq!(frames(&editor, cx), 0);
    let parts = open(&editor, cx);
    assert_eq!(frames(&editor, cx), 1, "a frame of the whole sheet, as a step");
    assert_eq!(parts.read_with(cx, |parts, _| parts.frame()), 0);
    let size = canvas(&editor, cx).read_with(cx, |canvas, _| canvas.image().map(|image| (image.w, image.h))).expect("a picture");
    assert_eq!(size, (50, 20));
    // Undoing takes the frame away, and the view with it.
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(frames(&editor, cx), 0);
    assert!(!editor.read_with(cx, |editor, _| editor.parts_open()), "the frame is gone, and the view goes");
}

#[gpui::test]
fn a_drag_on_the_canvas_draws_the_region_and_the_right_button_takes_out(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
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
    assert_eq!(frames(&editor, cx), 1);
}

#[gpui::test]
fn the_wand_the_lasso_and_the_polygon_take_their_shapes_in(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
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
    // moves are told from the second on. Half a pixel of the picture is four.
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
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
    // The red layer in hand, and the region its left half.
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    parts.update(cx, |parts, cx| parts.set_tool(RegionTool::Box, cx));
    drag(&editor, cx, (0.5, 0.5), (2.5, 7.5), MouseButton::Left);
    assert_eq!(parts.read_with(cx, |parts, _| parts.region().count()), 24);
    parts.update(cx, |parts, cx| parts.set_moving(Move::Split, cx));
    parts.update(cx, |parts, cx| parts.go(cx));
    let split = layers(&editor, cx);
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
    let undone = layers(&editor, cx);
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
    assert_eq!(layers(&editor, cx).len(), 3);
}

#[gpui::test]
fn what_is_done_with_no_model_is_one_step_each_and_undone(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
    parts.update(cx, |parts, cx| parts.take_in_hand(Some(1), cx));
    // The red block drawn otherwise than the source has it: the source there is blue ink.
    parts.update(cx, |parts, cx| parts.recolour(cx));
    let recoloured = layers(&editor, cx);
    let source = parts.read_with(cx, |parts, _| parts.source());
    assert_eq!(&recoloured[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], &pixel(&source, 2, 2), "the source's colour where the layer shows");
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&editor, cx)[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], [0, 0, 255, 255], "red again");
    // One bit of alpha: a pixel at 7 shows nothing, one at 8 stays.
    editor.update(cx, |editor, cx| {
        editor.doc().update(cx, |doc, cx| {
            doc.edit_layer(0, 1, |edit| {
                use sprite_core::paint::Surface;
                edit.set(0, 0, [0, 0, 255, 7]);
                edit.set(9, 7, [0, 0, 255, 8]);
            });
            cx.notify();
        });
    });
    parts.update(cx, |parts, cx| parts.one_bit(cx));
    let floored = layers(&editor, cx);
    assert_eq!(&floored[1].1[3..4], &[0], "under the mark: nothing");
    assert_eq!(&floored[1].1[((7 * 10 + 9) * 4 + 3)..((7 * 10 + 9) * 4 + 4)], &[8], "at the mark: as it was");
    // Called by the field, carried up, and taken away.
    let name = parts.read_with(cx, |parts, _| parts.name_input().clone());
    name.update(cx, |input, cx| input.set_text("staff".to_owned(), cx));
    cx.run_until_parked();
    parts.update(cx, |parts, cx| parts.rename(cx));
    assert_eq!(layers(&editor, cx)[1].0.as_deref(), Some("staff"));
    assert_eq!(parts.read_with(cx, |parts, _| parts.reading().source), 16, "the ink block shows; the key colour does not");
    // Merge down is refused over the source, and the view says so.
    parts.update(cx, |parts, cx| parts.merge_down(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some(), "nothing under it to merge into");
    parts.update(cx, |parts, cx| parts.delete_in_hand(cx));
    assert_eq!(layers(&editor, cx).len(), 1);
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), None);
}

#[gpui::test]
fn a_kept_part_comes_back_from_the_stand_in_and_is_taken_as_a_layer(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
    parts.update(cx, |parts, cx| parts.set_cli(cli.clone(), cx));
    // Nothing said of the part: the view says so, and nothing is asked.
    parts.update(cx, |parts, cx| parts.go(cx));
    assert!(parts.read_with(cx, |parts, _| parts.problem()).is_some());
    assert_eq!(parts.read_with(cx, |parts, _| parts.asking_now()), false);
    ask(&parts, cx, "the skull-topped staff");
    assert_eq!(parts.read_with(cx, |parts, _| parts.problem()), None, "it came");
    assert_eq!(parts.read_with(cx, |parts, _| parts.candidates_len()), 1);
    assert_eq!(parts.read_with(cx, |parts, _| parts.accept().cloned()), Some(Accept::Layers));
    assert_eq!(layers(&editor, cx).len(), 1, "not taken yet");
    // The prompt is the sentence with the part's name in it.
    let prompt = parts.read_with(cx, |parts, cx| parts.prompt().read(cx).text().to_owned());
    assert!(prompt.starts_with("Keep only the skull-topped staff."), "{prompt}");
    assert!(!prompt.contains("Remove ."), "nothing asked to be removed, and so nothing said of it: {prompt}");
    parts.update(cx, |parts, cx| parts.take(cx));
    let taken = layers(&editor, cx);
    assert_eq!(taken.len(), 2);
    assert_eq!(taken[1].0.as_deref(), Some("the skull-topped staff"));
    assert_eq!(&taken[1].1[..4], &[0, 0, 7, 255], "the stand-in's colour of the seed");
    assert_eq!(parts.read_with(cx, |parts, _| parts.hand()), Some(1));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&editor, cx).len(), 1, "one step");
    assert_eq!(frames(&editor, cx), 1);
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
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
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
    let taken = layers(&editor, cx);
    assert_eq!(taken.len(), 2);
    let inside = &taken[1].1[((4 * 10 + 5) * 4)..((4 * 10 + 5) * 4 + 4)];
    assert_eq!(inside, &[30, 20, 10, 255], "the middle of the picture: the service's");
    assert_eq!(&taken[1].1[3..4], &[0], "the corner: outside the ring, nothing shows");
    assert_eq!(&taken[1].1[((4 * 10 + 9) * 4 + 3)..((4 * 10 + 9) * 4 + 4)], &[0], "the ring's own place: nothing shows, so the ring is not taken");
}

#[gpui::test]
fn erasing_makes_the_picture_to_cut_from_next_and_no_layer(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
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
    assert_eq!(layers(&editor, cx).len(), 1, "nothing in the document");
    assert!(parts.read_with(cx, |parts, _| parts.cutting_from_answer()));
    // Inside the region the stand-in's colour: the picture to cut from has the thing drawn over.
    let from = parts.read_with(cx, |parts, _| parts.cutting_from());
    assert_eq!(pixel(&from, 3, 3), [0, 0, 7, 255]);
    assert_eq!(pixel(&from, 0, 0), pixel(&parts.read_with(cx, |parts, _| parts.source()), 0, 0), "outside: the source");
    // Back to the source, and the region is gone with the answer.
    parts.update(cx, |parts, cx| parts.back_to_source(cx));
    assert!(!parts.read_with(cx, |parts, _| parts.cutting_from_answer()));
    assert!(parts.read_with(cx, |parts, _| Arc::ptr_eq(&parts.cutting_from(), &parts.source())));
}

#[gpui::test]
fn filling_a_hole_puts_the_answer_into_the_layer_in_hand_and_nothing_else(cx: &mut TestAppContext) {
    let cli = fake("ok");
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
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
    let filled = layers(&editor, cx);
    // Inside the hole the stand-in's colour; the red block as it was; and the hole's pixels are the layer's now.
    assert_eq!(&filled[1].1[(6 * 10 + 6) * 4..(6 * 10 + 6) * 4 + 4], &[0, 0, 7, 255], "the hole filled");
    assert_eq!(&filled[1].1[(2 * 10 + 2) * 4..(2 * 10 + 2) * 4 + 4], &[0, 0, 255, 255], "the red as it was");
    assert_eq!(filled[1].0.as_deref(), Some("red"), "called what it was");
    assert!(parts.read_with(cx, |parts, _| parts.region().is_empty()));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(&layers(&editor, cx)[1].1[(6 * 10 + 6) * 4..(6 * 10 + 6) * 4 + 4], &[0, 0, 0, 0], "the hole again");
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
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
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
    let laid = layers(&editor, cx);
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
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    let parts = open(&editor, cx);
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
    let taken = layers(&editor, cx);
    assert_eq!(taken.len(), 4);
    assert_eq!(taken[1].0.as_deref(), Some("the staff"));
    assert_eq!(taken[3].0.as_deref(), Some("the back hair"));
    cx.cx.update(|cx| editor.update(cx, |editor, cx| editor.undo(cx)));
    cx.run_until_parked();
    assert_eq!(layers(&editor, cx).len(), 1, "one step");
}

#[gpui::test]
fn the_parts_are_written_under_their_number_in_the_stack_and_their_name(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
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
    // What is written reads back as the layer, on a thread of its own, to a folder of the test's.
    let dir = scratch("exported");
    std::fs::create_dir_all(&dir).expect("make a folder");
    for (name, bgra) in &plan {
        let png = SheetImage::png_of(w, h, bgra).expect("a PNG");
        std::fs::write(dir.join(name), png).expect("written");
    }
    let back = SheetImage::load(&dir.join("01-法杖.png")).expect("read back");
    assert_eq!(back.bgra, layers(&editor, cx)[1].1, "pixel for pixel, alpha and all");
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn the_reading_says_how_far_the_stack_stands_from_the_source_and_what_is_hidden_is_not_read(cx: &mut TestAppContext) {
    let (editor, cx) = frame_open(cx, "parts.png", 8.0);
    red_over(&editor, cx);
    let parts = open(&editor, cx);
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
