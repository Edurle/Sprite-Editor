//! Reading the window back on Linux, for the screenshot check and the frame-time run.
//!
//! A Wayland client cannot read its own window, so both run through XWayland: start
//! the editor with `WAYLAND_DISPLAY` unset.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use std::path::PathBuf;

use gpui::{App, Context, Entity, Window, WindowHandle};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sprite_core::{Rect, SheetImage, Viewport, export};
use crate::{
    app::{Editor, Opened},
    args::Args,
    canvas::{Draw, PerfReport, Verify},
    parts::{Move, Parts, RegionTool},
    settings::Profile,
};

/// How long to wait for the sheet to come on screen.
const PATIENCE: Duration = Duration::from_secs(20);

/// How long a model may take with a picture: it loads some gigabytes before it says anything.
const MODEL: Duration = Duration::from_secs(600);

/// Why a window can be long about coming on screen, when it is nothing the editor did.
const COVERED: &str = "Another window may be covering this one: the compositor sends a covered window a \
                       frame a second, and a hidden one none. Keep it in front and run again.";

/// The picture of a moment that did not pass: beside the picture of the window, `-moment-N` after its stem.
fn beside(shot: &Path, what: &str) -> PathBuf {
    let stem = shot
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("shot");
    shot.with_file_name(format!("{stem}-{what}.png"))
}

/// Where `--project` keeps the project when `--save` names nowhere: beside the picture of the window when there
/// is one, else in the temporary folder.
fn kept_at(args: &Args) -> PathBuf {
    if let Some(path) = &args.save {
        return path.clone();
    }
    let name = format!("sprite-editor-project-{}.sprite", std::process::id());
    match &args.shot {
        Some(shot) => shot.with_file_name(name),
        None => std::env::temp_dir().join(name),
    }
}

/// Where `--paint` keeps the frame it paints on: beside the picture of the window, `-frame` after its stem.
fn painted(shot: &Path) -> PathBuf {
    let stem = shot
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("frame");
    shot.with_file_name(format!("{stem}-frame.png"))
}

/// Runs the checks `args` asks for, then closes the editor. The exit status is 0 when they pass.
pub fn run(window: WindowHandle<Editor>, args: Args, cx: &mut App) {
    cx.spawn(async move |cx| {
        if !wait_settled(&window, cx).await {
            std::process::exit(1);
        }
        let mut code = 0;
        // A frame of the first slice, painted on with every tool, takes the sheet's place; the picture of the
        // window is then held against it as it was saved, not against the sheet.
        let painted = args.paint.then(|| args.shot.as_deref().map(painted)).flatten();
        if args.paint {
            let kept = painted
                .as_deref()
                .map_or_else(|| "in memory".to_string(), |path| path.display().to_string());
            match window.update(cx, |editor, _, cx| editor.paint_check(painted.as_deref(), cx)) {
                Ok(Ok(())) => {
                    if !wait_settled(&window, cx).await {
                        std::process::exit(1);
                    }
                    println!("paint: a frame painted with every tool, kept {kept}");
                }
                Ok(Err(error)) => {
                    eprintln!("paint: {error:#}");
                    code |= 1;
                }
                Err(error) => {
                    eprintln!("paint: the window is gone: {error}");
                    code |= 1;
                }
            }
        }
        // An animation of the first slices takes the sheet's place too: one or the other, never both.
        if args.animate {
            match window.update(cx, |editor, _, cx| editor.animate_check(args.onion, cx)) {
                Ok(Ok(_)) => {
                    if !wait_settled(&window, cx).await {
                        std::process::exit(1);
                    }
                    println!(
                        "animate: an animation of the first slices on show{}",
                        if args.onion { ", with the onion skin" } else { "" }
                    );
                }
                Ok(Err(error)) => {
                    eprintln!("animate: {error:#}");
                    code |= 1;
                }
                Err(error) => {
                    eprintln!("animate: the window is gone: {error}");
                    code |= 1;
                }
            }
        }
        // A palette: the sheet's colours kept to a number, and a frame showing them alone.
        if args.palette {
            let colours = args.colours.unwrap_or(16);
            match window.update(cx, |editor, _, cx| editor.palette_check(colours, cx)) {
                Ok(Ok((found, kept))) => {
                    if !wait_settled(&window, cx).await {
                        std::process::exit(1);
                    }
                    println!("palette: {found} colours in what the sheet's slices show, kept to {kept}; the frame on show in the indexed mode");
                }
                Ok(Err(error)) => {
                    eprintln!("palette: {error:#}");
                    code |= 1;
                }
                Err(error) => {
                    eprintln!("palette: the window is gone: {error}");
                    code |= 1;
                }
            }
        }
        // A project of the sheet is kept and opened again, and held against what was kept; what was opened is
        // then on show, as its animation.
        if args.project {
            let colours = args.colours.unwrap_or(16);
            let path = kept_at(&args);
            let plan = match window.update(cx, |editor, _, cx| {
                editor.project_check(colours, &path, cx)
            }) {
                Ok(Ok(plan)) => {
                    if !wait_settled(&window, cx).await {
                        std::process::exit(1);
                    }
                    let (slices, frames, animations) = plan.counts();
                    println!(
                        "project: {slices} slices, {frames} frames and {animations} animations, the palette kept to {colours} colours, kept to {}",
                        path.display()
                    );
                    Some(plan)
                }
                Ok(Err(error)) => {
                    eprintln!("project: {error:#}");
                    code |= 1;
                    None
                }
                Err(error) => {
                    eprintln!("project: the window is gone: {error}");
                    code |= 1;
                    None
                }
            };
            if let Some(plan) = plan {
                // Opened again the way the toolbar's list or a drop opens one: read on a thread of its own.
                let gone = window.update(cx, |editor, _, cx| editor.open_path(path.clone(), cx));
                if let Err(error) = gone {
                    eprintln!("project: the window is gone: {error}");
                    code |= 1;
                } else if !wait_settled(&window, cx).await {
                    std::process::exit(1);
                } else {
                    // What is open has to be the file: a document compared with itself would pass. And it has to
                    // have come back to what was kept showing by itself, with nothing here to show it.
                    let opened = window
                        .update(cx, |editor, _, cx| {
                            if editor.opened().map(Opened::path) != Some(path.as_path()) {
                                return Err("it is not what stands open, so there is nothing of it to hold".to_string());
                            }
                            editor
                                .project_opened(cx)
                                .map_err(|wrong| format!("{wrong:#}"))
                        })
                        .ok()
                        .and_then(|held| held.ok());
                    match opened {
                        Some(opened) => {
                            println!(
                                "project: opened again showing what it was kept showing: the animation at its third moment, the skin on"
                            );
                            let (slices, frames, animations) = opened.counts();
                            let apart = plan.apart(&opened);
                            println!(
                                "project: opened again from {}: {slices} slices, {frames} frames, {animations} animations; {}",
                                path.display(),
                                if apart.is_empty() {
                                    "every setting and every pixel as they were kept"
                                } else {
                                    "these stand otherwise"
                                }
                            );
                            if apart.is_empty() {
                                println!("project: PASS");
                            } else {
                                eprintln!(
                                    "project: FAIL: {} stand otherwise than they were kept: {}",
                                    apart.len(),
                                    apart.join(", ")
                                );
                                code |= 1;
                            }
                        }
                        None => {
                            eprintln!(
                                "project: FAIL: {} is not what stands open, so there is nothing of it to hold",
                                path.display()
                            );
                            code |= 1;
                        }
                    }
                }
            }
        }
        if let Some(dir) = &args.pack {
            code |= atlas(&window, dir, cx).await;
        }
        if let Some(path) = &args.gif {
            code |= gif_check(&window, path, cx).await;
        }
        if let Some(path) = &args.png {
            code |= indexed_png(&window, path, cx).await;
        }
        // A picture is asked of sd-cli from the generating view, made a frame and shown. With a picture asked
        // for, it is of the view with what came on show, kept by the check itself, and what came is held against
        // the window.
        let generated = args.generate;
        if generated && args.online {
            // Asked of a stand-in for a service inside the program, and nothing of `sd-cli`.
            code |= online(&window, args.shot.as_deref(), args.verify, cx).await;
        } else if generated {
            code |= generating(
                &window,
                args.shot.as_deref(),
                args.verify,
                args.gen_cli.as_deref(),
                args.gen_models.as_deref(),
                cx,
            )
            .await;
        }
        // A frame is split into parts in the parts view, asked of a model, and what comes is taken and undone.
        // With a picture asked for, it is of the view with what came on show, kept by the check itself.
        let split = args.split;
        if split {
            // What is asked for, as a case file says or as the check asks by default.
            match split_case(args.split_case.as_deref(), "split") {
                // Asked of a stand-in for a service inside the program, and nothing of `sd-cli`.
                Ok(case) if args.online => {
                    code |= splitting_online(&window, args.shot.as_deref(), args.verify, case, cx).await;
                }
                Ok(case) => {
                    code |= splitting(
                        &window,
                        args.shot.as_deref(),
                        args.verify,
                        args.gen_cli.as_deref(),
                        args.gen_models.as_deref(),
                        case,
                        cx,
                    )
                    .await;
                }
                Err(failed) => code |= failed,
            }
        }
        // Something is changed and the window is asked to close: whether to save first is asked, and the
        // window stays for the answer. With a picture asked for, it is of the question, once on screen.
        if args.ask {
            code |= asking(&window, args.shot.as_deref(), cx).await;
        }
        if let Some(path) = &args.shot
            && !args.ask
            && !generated
            && !split
        {
            // An animation is held against each of its moments in turn, a palette against the batch operation
            // previewed and done, and a project against each moment of the animation opened again; anything
            // else, against the one picture.
            if (args.animate || args.project) && args.verify {
                code |= moments(&window, path, cx).await;
            } else if args.palette {
                code |= batch(&window, path, args.verify, cx).await;
            } else {
                code |= screenshot(&window, path, args.verify, painted.as_deref(), cx).await;
            }
        }
        if let Some(seconds) = args.perf {
            if args.animate {
                code |= playing(&window, seconds, cx).await;
            } else {
                code |= frame_times(&window, seconds, args.still, cx).await;
            }
        }
        let _ = cx.update(|cx| cx.quit());
        if code != 0 {
            std::process::exit(code);
        }
    })
    .detach();
}

/// Waits until what the canvas shows is on screen whole, the slices in; `false` when that takes too long.
async fn wait_settled(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> bool {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if window
            .read_with(cx, |editor, cx| editor.is_settled(cx))
            .unwrap_or(false)
        {
            return true;
        }
        if Instant::now() >= deadline {
            eprintln!("shot: what the canvas shows did not come on screen whole in time");
            return false;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(20)).await;
    }
}

/// Packs the frames of the document on show into `dir` as the window's button would, then reads the atlas and
/// the file beside it back, cuts the frames apart, and holds each against the document's frame. The status is 0
/// when there is a frame and every one comes back showing what it shows.
async fn atlas(window: &WindowHandle<Editor>, dir: &Path, cx: &mut gpui::AsyncApp) -> i32 {
    // Nothing packed is no pass: the failure is said either way.
    let packed = window
        .update(cx, |editor, _, cx| editor.pack_check(dir, cx))
        .ok()
        .and_then(|packed| match packed {
            Ok(packed) => Some(packed),
            Err(error) => {
                eprintln!("pack: {error:#}");
                None
            }
        });
    let Some((frames, alike, (w, h), full)) = packed else {
        eprintln!("pack: FAIL: the frames were not packed as the document stands");
        return 1;
    };
    let holds = frames > 0 && alike == frames;
    println!(
        "pack: {frames} frames in a {w} x {h} atlas, {full}% full, written to {}; {alike} of them cut back showing what they show",
        dir.display()
    );
    println!("pack: {}", if holds { "PASS" } else { "FAIL" });
    i32::from(!holds)
}

/// The window's pixels once they have stopped changing: read twice, a moment apart, and read again while
/// the two differ. A window caught as it is redrawn could show one frame above and another below, which a
/// picture of it would keep flat and wrong. `None` when they do not settle in time.
async fn still_capture(
    window: &WindowHandle<Editor>,
    cx: &mut gpui::AsyncApp,
) -> Option<(i32, i32, Vec<u8>)> {
    let deadline = Instant::now() + PATIENCE;
    let (width, height, last) = capture(window, cx).await?;
    let mut last = last;
    loop {
        let _ = cx.background_executor().timer(Duration::from_millis(120)).await;
        let (w, h, next) = read_window(window, cx).await?;
        if (w, h) == (width, height) && next == last {
            return Some((width, height, next));
        }
        if Instant::now() >= deadline {
            eprintln!("shot: the window did not stand still in time. {COVERED}");
            return None;
        }
        last = next;
    }
}

/// Brings the canvas to draw again and to stand still, then reads the window; see [`changed`] and
/// [`still_capture`]. `None` when that takes too long, and then it is said. A window the compositor takes
/// slowly shows a change seconds after it was made, so a picture read after a count of milliseconds may be
/// of what stood before: the picture is taken once frames have been drawn.
async fn standing(
    window: &WindowHandle<Editor>,
    what: &str,
    cx: &mut gpui::AsyncApp,
) -> Option<(i32, i32, Vec<u8>)> {
    if !changed(window, what, |_, cx| cx.notify(), cx).await {
        return None;
    }
    still_capture(window, cx).await
}

/// Waits until the canvas shows what the editor asks of it, as the document has it, and two frames more have
/// been painted after the one that drew it. The frames are asked for: a window with nothing left to change
/// draws none of itself, and the renderer is let present a frame before it starts the next, so two after it
/// say it has reached the screen, however slowly the compositor takes the window. `false` in time for none.
async fn wait_shown(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> bool {
    let deadline = Instant::now() + PATIENCE;
    let mut settled = None;
    loop {
        let shown = window
            .update(cx, |editor, _, cx| {
                // Ask for the next frame, whether to draw the moment or to follow it: the canvas is told
                // to draw again, as anything on screen is.
                editor.canvas().update(cx, |_, cx| cx.notify());
                editor.shows_asked(cx).then_some(editor.paints(cx))
            })
            .ok()
            .flatten();
        match (shown, settled) {
            (Some(painted), None) => settled = Some(painted + 2),
            (Some(painted), Some(until)) if painted >= until => return true,
            _ => {}
        }
        if Instant::now() >= deadline {
            return false;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(20)).await;
    }
}

/// The window's pixels once the frame just drawn has reached the screen; see [`read_window`].
async fn capture(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> Option<(i32, i32, Vec<u8>)> {
    let _ = cx
        .background_executor()
        .timer(Duration::from_millis(300))
        .await;
    read_window(window, cx).await
}

/// The window's pixels, read back through XWayland, with its size. `None` when they cannot be read.
async fn read_window(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> Option<(i32, i32, Vec<u8>)> {
    let number = match window.update(cx, |_, window, _| number(window)) {
        Ok(Ok(number)) => number,
        Ok(Err(error)) => {
            eprintln!("shot: {error}");
            return None;
        }
        Err(error) => {
            eprintln!("shot: the window is gone: {error}");
            return None;
        }
    };
    match snapshot(number) {
        Ok(shot) => Some(shot),
        Err(error) => {
            eprintln!("shot: {error}");
            None
        }
    }
}

/// Where the capture differs from the picture, as the check maps one to the other: how many opaque pixels of
/// the picture are shown wrong, and the box they lie in, counted from the picture's corner.
fn differences(
    picture: &SheetImage,
    rgba: &[u8],
    width: i32,
    height: i32,
    viewport: Viewport,
    view: (f32, f32),
    origin: (f32, f32),
) -> Option<Rect> {
    let mut wrong: Option<Rect> = None;
    for y in 0..height {
        for x in 0..width {
            let (cx, cy) = (x as f32 - origin.0, y as f32 - origin.1);
            if cx < 0.0 || cy < 0.0 || cx >= view.0 || cy >= view.1 {
                continue;
            }
            let (sx, sy) = viewport.to_sheet(cx + 0.5, cy + 0.5);
            let Some(bgra) = picture.pixel(sx as i32, sy as i32).filter(|bgra| bgra[3] == 255) else {
                continue;
            };
            let at = ((y * width + x) * 4) as usize;
            if [rgba[at], rgba[at + 1], rgba[at + 2]] != [bgra[2], bgra[1], bgra[0]] {
                let at = Rect::new(sx as i32, sy as i32, 1, 1);
                wrong = Some(wrong.map_or(at, |wrong| wrong.union(at)));
            }
        }
    }
    wrong
}

/// The capture as the check reads it: red, green, blue and opaque for each pixel. The window came back
/// blue, green, red.
fn colours(bgrx: &[u8]) -> Vec<u8> {
    bgrx.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect()
}

/// Reads the window into `path`, and compares it with the sheet, or with the frame saved to `painted`, when
/// asked. The status is 0 when all is well.
async fn screenshot(
    window: &WindowHandle<Editor>,
    path: &Path,
    verify: bool,
    painted: Option<&Path>,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    let Some((width, height, bgrx)) = standing(window, "the picture", cx).await else {
        return 1;
    };
    if let Err(error) = write_png(path, width, height, &bgrx) {
        eprintln!("shot: {error}");
        return 1;
    }
    println!("shot: {width}x{height} written to {}", path.display());
    if !verify {
        return 0;
    }
    let rgba = colours(&bgrx);
    let compared = match painted {
        Some(painted) => match SheetImage::load(painted) {
            // Only the opaque pixels can be held against the window: the canvas shows through the rest.
            Ok(picture) => {
                let opaque = picture
                    .bgra
                    .chunks_exact(4)
                    .filter(|pixel| pixel[3] == 255)
                    .count() as u32;
                window
                    .update(cx, |editor, _, cx| {
                        editor.verify_against(&picture, &rgba, width, height, cx)
                    })
                    .ok()
                    .flatten()
                    .map(|verify| (verify, opaque))
            }
            Err(error) => {
                eprintln!("verify: {error:#}");
                return 1;
            }
        },
        None => window
            .update(cx, |editor, _, cx| editor.verify(&rgba, width, height, cx))
            .ok()
            .flatten()
            .map(|verify| (verify, verify.blocks)),
    };
    let Some((Verify { pixels, blocks, mixed_blocks, max_diff }, whole)) = compared else {
        eprintln!("verify: nothing to compare with");
        return 1;
    };
    // The renderer may round a channel by one; it must never blend pixels. A check that saw no pixel proves
    // nothing, and every pixel that could be seen must have been on screen.
    let flat = mixed_blocks == 0 && pixels > 0;
    let close = max_diff <= 1;
    let entire = blocks == whole;
    println!(
        "verify: {pixels} captured pixels on {blocks} of {whole} picture pixels; \
         {mixed_blocks} not flat; largest channel difference {max_diff}"
    );
    println!(
        "verify: {}",
        if flat && close && entire { "PASS" } else { "FAIL" }
    );
    i32::from(!(flat && close && entire))
}

/// For the checks on generating. A frame of the first slice is made and the generating view opened over it;
/// `sd-cli` at `cli` (the stand-in beside the editor when `None`) is asked for a picture from the seed 7 as the
/// model in `models` says, a file as the settings are written (a made-up model when `None`, which only the
/// stand-in takes for one, with the frame as the reference). What comes is written beside the picture of the
/// window as `sd-cli` wrote it; with the view on show, the window is held against the picture when the picture is
/// whole on the screen at a whole scale, and said not held when it is not. The picture is made a frame, and the
/// frame's pixels held against it; undone, the frame is gone. The status is 0 when all of this holds.
async fn generating(
    window: &WindowHandle<Editor>,
    shot: Option<&Path>,
    verify: bool,
    cli: Option<&Path>,
    models: Option<&Path>,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    let model = match models {
        Some(path) => match std::fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str::<Profile>(&text) {
                Ok(model) => Some(model),
                Err(error) => {
                    eprintln!("generate: {} does not say a model as the settings do: {error}", path.display());
                    return 1;
                }
            },
            Err(error) => {
                eprintln!("generate: {} cannot be read: {error}", path.display());
                return 1;
            }
        },
        None => None,
    };
    let said = cli.map_or_else(|| "the stand-in beside the editor".to_string(), |cli| cli.display().to_string());
    let opened = window.update(cx, |editor, window, cx| {
        editor.generate_check(cli.map(Path::to_path_buf), window, cx)
    });
    let (studio, cli) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(error)) => {
            eprintln!("generate: {error:#}");
            return 1;
        }
        Err(error) => {
            eprintln!("generate: the window is gone: {error}");
            return 1;
        }
    };
    // Set up and asked in an update of the view's own: asking keeps the settings in the editor, which is not
    // updated from within an update of its own.
    let asked = cx.update(|cx| studio.update(cx, |view, cx| view.check_setup(cli, model, cx)));
    let (width, height) = match asked {
        Ok(size) => size,
        Err(error) => {
            // The view is gone, or the canvas has no size.
            eprintln!("generate: {error:#}");
            return 1;
        }
    };
    println!("generate: asked {said} for a picture {width} x {height} from the seed 7");
    // The end is waited for by the clock, not by frames: a model loads for seconds before it says a word. The
    // graphics card running out while decoding is sd-cli's own doing, some times in ten on a card that is nearly
    // full: the view asks again at once, with the decoding in tiles, and that is said below.
    let deadline = Instant::now() + MODEL;
    loop {
        let busy = window.update(cx, |editor, _, cx| {
            let Some(view) = editor.studio() else {
                return false;
            };
            view.read(cx).generating()
        });
        match busy {
            Ok(false) => break,
            Ok(true) => {}
            Err(error) => {
                eprintln!("generate: the window is gone: {error}");
                return 1;
            }
        }
        if Instant::now() >= deadline {
            eprintln!("generate: it did not end in ten minutes");
            return 1;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(200)).await;
    }
    // What came, as the view holds it.
    let came = window
        .update(cx, |editor, _, cx| {
            let view = editor.studio()?.read(cx);
            Some((
                view.results_len(),
                view.problem(),
                view.asked_again(),
                view.reached(),
                view.result_png(0),
                view.result(0),
            ))
        })
        .ok()
        .flatten();
    let Some((results, problem, asked_again, reached, png, picture)) = came else {
        eprintln!("generate: the view is gone");
        return 1;
    };
    if asked_again {
        println!("generate: the graphics card ran out; the view asked again with the decoding in tiles");
    }
    if let Some(problem) = problem {
        eprintln!("generate: FAIL: {problem}");
        // What a failed generation left for looking into stays after the check does.
        let kept = window
            .update(cx, |editor, _, cx| {
                editor.studio().and_then(|view| view.read(cx).failed().map(PathBuf::from))
            })
            .ok()
            .flatten();
        if let Some(kept) = kept {
            eprintln!("generate: what it wrote is kept in {}", kept.display());
        }
        return 1;
    }
    if results == 0 {
        eprintln!("generate: FAIL: no picture came");
        return 1;
    }
    let (Some(png), Some(picture)) = (png, picture) else {
        eprintln!("generate: FAIL: no picture is held");
        return 1;
    };
    let steps = reached.map_or_else(|| "none was read".to_string(), |(done, total)| format!("{done} of {total} were read"));
    println!("generate: {results} picture came, {} x {}; the steps said: {steps}", picture.w, picture.h);
    let mut code = 0;
    if let Some(shot) = shot {
        let path = beside(shot, "generated");
        match std::fs::write(&path, &png) {
            Ok(()) => println!("generate: the picture as it came written to {}", path.display()),
            Err(error) => {
                eprintln!("generate: {} cannot be written: {error}", path.display());
                code |= 1;
            }
        }
    }
    // Whether the picture is whole on the screen at a whole scale: only then is a capture of the window a
    // picture of it, pixel for pixel. Asked once the canvas has painted with the picture held.
    if !repainted(window, cx).await {
        eprintln!("generate: the view did not come on screen in time. {COVERED}");
        return code | 1;
    }
    let not_whole = window
        .update(cx, |editor, _, cx| not_whole_on_screen(editor, picture.w, picture.h, cx))
        .unwrap_or_else(|error| Some(format!("the window is gone: {error}")));
    if let Some(shot) = shot {
        match still_capture(window, cx).await {
            Some((width, height, bgrx)) => match write_png(shot, width, height, &bgrx) {
                Ok(()) => println!("shot: {width}x{height} written to {}", shot.display()),
                Err(error) => {
                    eprintln!("shot: {error}");
                    code |= 1;
                }
            },
            None => code |= 1,
        }
    }
    if verify {
        code |= held(window, &picture, "the picture as it came, the view on show", not_whole, cx).await;
    }
    // Made a frame: its pixels are the picture's, to the byte, and it is on show with the view closed. Asked of
    // the view in an update of its own, as its button asks it: from there the editor is asked, and neither looks
    // the other up while the other is being updated.
    let before = window.update(cx, |editor, _, cx| editor.doc().read(cx).frames.len());
    cx.update(|cx| studio.update(cx, |view, cx| view.make_frame(cx)));
    // The canvas shows the new frame from its next painting on: that is waited for before it is asked.
    if !repainted(window, cx).await {
        eprintln!("generate: the frame did not come on screen in time. {COVERED}");
        code |= 1;
    }
    let stood = window.update(cx, |editor, _, cx| {
        let doc = editor.doc().read(cx);
        let frame = doc.frames.last()?;
        Some((
            doc.frames.len(),
            frame.w == picture.w && frame.h == picture.h && frame.top()?.bgra == picture.bgra,
            editor.studio_open(),
            editor.canvas().read(cx).shows_frame(),
            editor.studio().and_then(|view| view.read(cx).problem()),
        ))
    });
    let mut made = 0;
    let mut frames_before = None;
    match (before, stood) {
        (Ok(before), Ok(Some((after, same, open, shown, None)))) => {
            println!(
                "generate: a frame made of the picture, {} the picture's pixels to the byte; the view {}, the frame on show {}",
                if same { "with" } else { "WITHOUT" },
                if open { "still open" } else { "closed" },
                if shown == Some(after - 1) { "as it should be" } else { "is not" }
            );
            if after != before + 1 || !same || open || shown != Some(after - 1) {
                made = 1;
            }
            frames_before = Some(before);
        }
        (_, Ok(Some((.., Some(problem))))) => {
            eprintln!("generate: FAIL: the frame could not be made: {problem}");
            made = 1;
        }
        (before, after) => {
            eprintln!(
                "generate: FAIL: the frame could not be made: before {}, after {}",
                match before { Ok(before) => before.to_string(), Err(error) => format!("the window is gone: {error}") },
                match after { Ok(Some((after, ..))) => format!("{after} frames"), Ok(None) => "no frame".to_string(), Err(error) => format!("the window is gone: {error}") },
            );
            made = 1;
        }
    }
    code |= made;
    if verify && code == 0 {
        // The frame is shown as large as it stands; it is held against the picture when whole on the screen,
        // asked once the canvas has painted with the frame on show.
        if !repainted(window, cx).await {
            eprintln!("generate: the frame did not come on screen in time. {COVERED}");
            return code | 1;
        }
        let not_whole = window
            .update(cx, |editor, _, cx| not_whole_on_screen(editor, picture.w, picture.h, cx))
            .unwrap_or_else(|error| Some(format!("the window is gone: {error}")));
        code |= held(window, &picture, "the picture made a frame, the frame on show", not_whole, cx).await;
    }
    // Undone, the frame is gone, as nothing had been generated: the frame of the first slice stands alone.
    let undone = window.update(cx, |editor, _, cx| {
        editor.undo(cx);
        Some(editor.doc().read(cx).frames.len())
    });
    match (undone, frames_before) {
        (Ok(Some(frames)), Some(before)) if frames == before => {
            println!("generate: undone, {frames} frame stands, as before the picture was made a frame");
        }
        _ => {
            eprintln!("generate: FAIL: the frame made of the picture was not undone");
            code |= 1;
        }
    }
    println!("generate: {}", if code == 0 { "PASS" } else { "FAIL" });
    code
}

/// Whether the picture `w x h` on the canvas is whole on the screen, at a whole number of device pixels to a
/// pixel: only then does a capture of the window show each of its pixels as a block of one colour.
/// For the checks on asking a service: one stands in inside the program, on this machine, and answers the
/// generating view asked of Seedream 5.5 with a key said in the view. Nothing leaves the machine and nothing is
/// paid for. What comes is kept beside the picture of the window, made a frame, and undone. The status is 0 when
/// all of this holds.
#[cfg(feature = "stand-in")]
async fn online(
    window: &WindowHandle<Editor>,
    shot: Option<&Path>,
    verify: bool,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    use anyhow::Context as _;
    use serde_json::json;
    use sprite_ai::fake::{Reply, Script, server::Server};

    use crate::studio::Canvas;

    /// The colour the stand-in service paints: a flat one, so that a capture of the window can be held against
    /// it a pixel at a time.
    const PAINTED: [u8; 4] = [30, 20, 10, 255];
    /// The key the check says in the view: made up, and not shaped like a key, so that the check's own search
    /// for a key in its logs finds none.
    const KEY: &str = "sk-check-key";

    let server = Server::start(Script::new());
    let picture = format!("{}/tos/one.png", server.url);
    server
        .script()
        .with("/tos/", vec![Reply::flat(960, 960, PAINTED)])
        .with(
            "/images/generations",
            vec![Reply::ok(json!({ "data": [{ "url": picture, "size": "960x960" }] }))],
        );
    // The service's address, as the models file in the configuration folder would say it.
    let models = format!(
        r#"{{"providers": {{"volcengine": {{"base_url": "{}", "timeout": 30}}}}}}"#,
        server.url
    );
    let opened = window.update(cx, |editor, window, cx| -> anyhow::Result<_> {
        let studio = editor.studio_check(window, cx)?;
        editor.set_models_text(Some(models.clone()), cx);
        Ok(studio)
    });
    let studio = match opened {
        Ok(Ok(studio)) => studio,
        Ok(Err(error)) => {
            eprintln!("online: {error:#}");
            return 1;
        }
        Err(error) => {
            eprintln!("online: the window is gone: {error}");
            return 1;
        }
    };
    // Set up and asked in an update of the view's own, as its button asks it.
    let asked = cx.update(|cx| {
        studio.update(cx, |view, cx| -> anyhow::Result<(i32, i32)> {
            view.choose_model("seedream-5.5", cx);
            // The canvas is said by hand, small enough to be whole on the screen. The service takes no picture
            // under 1280 x 720: 64 x 64 goes out fifteen times larger, and comes back the size it was asked in.
            view.set_canvas(Canvas::Custom, cx);
            view.set_width(64.0, cx);
            view.set_height(64.0, cx);
            view.set_key(KEY, cx);
            let prompt = view.prompt().clone();
            prompt.update(cx, |input, cx| input.set_text("a blue slime", cx));
            let size = view.canvas_size().context("the canvas has no size")?;
            view.generate(cx);
            Ok(size)
        })
    });
    let (width, height) = match asked {
        Ok(size) => size,
        Err(error) => {
            // The view is gone, or the canvas has no size.
            eprintln!("online: {error:#}");
            return 1;
        }
    };
    println!(
        "online: asked Seedream 5.5 of the stand-in service at {} for a picture {width} x {height}, the key said in the view",
        server.url
    );
    // The end is waited for by the clock, not by frames.
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let busy = window.update(cx, |editor, _, cx| {
            editor.studio().is_some_and(|view| view.read(cx).generating())
        });
        match busy {
            Ok(false) => break,
            Ok(true) => {}
            Err(error) => {
                eprintln!("online: the window is gone: {error}");
                return 1;
            }
        }
        if Instant::now() >= deadline {
            eprintln!("online: FAIL: it did not end in two minutes");
            return 1;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(100)).await;
    }
    let came = window
        .update(cx, |editor, _, cx| {
            let view = editor.studio()?.read(cx);
            Some((
                view.is_online(),
                view.results_len(),
                view.problem(),
                view.result_png(0),
                view.result(0),
            ))
        })
        .ok()
        .flatten();
    let Some((online, results, problem, png, picture)) = came else {
        eprintln!("online: FAIL: the view is gone");
        return 1;
    };
    let mut code = 0;
    if !online {
        eprintln!("online: FAIL: the view is not asking a service");
        code |= 1;
    }
    if let Some(problem) = problem {
        eprintln!("online: FAIL: {problem}");
        return code | 1;
    }
    let (Some(png), Some(picture)) = (png, picture) else {
        eprintln!("online: FAIL: no picture came");
        return code | 1;
    };
    let flat = picture.bgra.chunks_exact(4).all(|pixel| pixel == PAINTED);
    println!("online: {results} picture came, {} x {}; every pixel the service's colour: {flat}", picture.w, picture.h);
    if picture.w != width || picture.h != height {
        eprintln!(
            "online: FAIL: the picture came {} x {}, not the {width} x {height} asked for",
            picture.w, picture.h
        );
        code |= 1;
    }
    // What the service was asked: once with the key in the header alone, at the size the model takes, and once
    // for the picture with no key.
    let asks = server.asked();
    let with_key = asks.iter().any(|ask| {
        ask.method == "POST" && ask.header("authorization") == Some(format!("Bearer {KEY}").as_str())
    });
    let fetched = asks.iter().filter(|ask| ask.method == "GET" && ask.header("authorization").is_none()).count();
    let sent = server
        .bodies_at("/images/generations")
        .first()
        .and_then(|body| body["size"].as_str())
        .unwrap_or("nothing")
        .to_owned();
    println!(
        "online: the service was asked {} time(s), the size sent {sent}, the key in the header alone: {with_key}; the picture fetched {fetched} time(s)",
        asks.len()
    );
    if asks.len() != 2 || !with_key || sent != "960x960" || fetched != 1 {
        eprintln!("online: FAIL: what the service was asked is not as it should be");
        code |= 1;
    }
    if let Some(shot) = shot {
        let path = beside(shot, "online");
        match std::fs::write(&path, &png) {
            Ok(()) => println!("online: the picture as it came written to {}", path.display()),
            Err(error) => {
                eprintln!("online: {} cannot be written: {error}", path.display());
                code |= 1;
            }
        }
    }
    // Whether the picture is whole on the screen at a whole scale: asked once the canvas has painted with the
    // picture held, for it places what it holds when it paints.
    if !repainted(window, cx).await {
        eprintln!("online: the view did not come on screen in time. {COVERED}");
        return code | 1;
    }
    let not_whole = window
        .update(cx, |editor, _, cx| not_whole_on_screen(editor, picture.w, picture.h, cx))
        .unwrap_or_else(|error| Some(format!("the window is gone: {error}")));
    if let Some(shot) = shot {
        match still_capture(window, cx).await {
            Some((width, height, bgrx)) => match write_png(shot, width, height, &bgrx) {
                Ok(()) => println!("shot: {width}x{height} written to {}", shot.display()),
                Err(error) => {
                    eprintln!("shot: {error}");
                    code |= 1;
                }
            },
            None => code |= 1,
        }
    }
    if verify {
        code |= held(window, &picture, "the picture the service gave, the view on show", not_whole, cx).await;
    }
    // Made a frame: its pixels are the picture's, to the byte, and it is on show with the view closed.
    let before = window.update(cx, |editor, _, cx| editor.doc().read(cx).frames.len()).ok();
    cx.update(|cx| studio.update(cx, |view, cx| view.make_frame(cx)));
    if !repainted(window, cx).await {
        eprintln!("online: the frame did not come on screen in time. {COVERED}");
        return code | 1;
    }
    let stood = window.update(cx, |editor, _, cx| {
        let doc = editor.doc().read(cx);
        let frame = doc.frames.last()?;
        Some((
            doc.frames.len(),
            frame.w == picture.w && frame.h == picture.h && frame.top()?.bgra == picture.bgra,
            editor.studio_open(),
            editor.canvas().read(cx).shows_frame(),
        ))
    });
    let mut made = 0;
    match (before, stood) {
        (Some(before), Ok(Some((after, same, open, shown)))) => {
            println!(
                "online: a frame made of the picture, {} the picture's pixels to the byte; the view {}, the frame on show {}",
                if same { "with" } else { "WITHOUT" },
                if open { "still open" } else { "closed" },
                if shown == Some(after - 1) { "as it should be" } else { "is not" }
            );
            if after != before + 1 || !same || open || shown != Some(after - 1) {
                made = 1;
            }
        }
        (before, stood) => {
            eprintln!(
                "online: FAIL: the frame could not be made: before {}, after {}",
                before.map_or_else(|| "no window".to_string(), |before| before.to_string()),
                match stood {
                    Ok(Some((after, ..))) => format!("{after} frames"),
                    Ok(None) => "no frame".to_string(),
                    Err(error) => format!("the window is gone: {error}"),
                },
            );
            made = 1;
        }
    }
    code |= made;
    if verify && made == 0 {
        // The frame is shown as large as it stands; it is held against the picture when whole on the screen,
        // asked once the canvas has painted with the frame on show.
        if !repainted(window, cx).await {
            eprintln!("online: the frame did not come on screen in time. {COVERED}");
            return code | 1;
        }
        let not_whole = window
            .update(cx, |editor, _, cx| not_whole_on_screen(editor, picture.w, picture.h, cx))
            .unwrap_or_else(|error| Some(format!("the window is gone: {error}")));
        code |= held(window, &picture, "the picture made a frame, the frame on show", not_whole, cx).await;
    }
    // Undone, the frame is gone, as nothing had been asked.
    let undone = window.update(cx, |editor, _, cx| {
        editor.undo(cx);
        editor.doc().read(cx).frames.len()
    });
    match undone {
        Ok(frames) if Some(frames) == before => {
            println!("online: undone, {frames} frame stands, as before the picture was made a frame");
        }
        Ok(frames) => {
            eprintln!("online: FAIL: the frame made of the picture was not undone: {frames} frames stand");
            code |= 1;
        }
        Err(error) => {
            eprintln!("online: FAIL: the window is gone: {error}");
            code |= 1;
        }
    }
    println!("online: {}", if code == 0 { "PASS" } else { "FAIL" });
    code
}

/// Without the stand-in built in there is nothing to ask online for free.
#[cfg(not(feature = "stand-in"))]
async fn online(
    _window: &WindowHandle<Editor>,
    _shot: Option<&Path>,
    _verify: bool,
    _cx: &mut gpui::AsyncApp,
) -> i32 {
    eprintln!(
        "online: FAIL: this program was built without the stand-in service; build it with --features stand-in to check asking online"
    );
    1
}

/// Waits until the parts view asks nothing more, by the clock: a model loads for seconds before it says a word,
/// and an asking of several goes on one after another. Why it could not be waited for, when it could not.
async fn parts_quiet(window: &WindowHandle<Editor>, patience: Duration, cx: &mut gpui::AsyncApp) -> Result<(), String> {
    let deadline = Instant::now() + patience;
    loop {
        let busy = window.update(cx, |editor, _, cx| editor.parts().is_some_and(|view| view.read(cx).asking_now()));
        match busy {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(error) => return Err(format!("the window is gone: {error}")),
        }
        if Instant::now() >= deadline {
            return Err("it did not end in time".to_owned());
        }
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
}

/// What the parts view holds once an asking has ended.
struct Came {
    /// What it says went wrong, when something did.
    problem: Option<String>,
    /// How many candidates wait to be taken.
    candidates: usize,
    /// What the candidate on show is to be once taken.
    accept: Option<crate::parts::Accept>,
    /// The first piece of the candidate on show, and what it is to be called.
    piece: Option<(Option<String>, SheetImage)>,
    /// What the canvas shows.
    shown: Arc<SheetImage>,
    /// The layers of the frame, the source first, and what each is called.
    stack: Vec<String>,
}

/// What the parts view holds, read once an asking has ended; `None` when the view or its frame is gone.
fn what_it_holds(editor: &Editor, cx: &gpui::App) -> Option<Came> {
    let view = editor.parts()?.read(cx);
    let doc = editor.doc().read(cx);
    let stack = doc.layers(editor.frame()?).iter().map(|layer| layer.name.clone().unwrap_or_default()).collect();
    Some(Came {
        problem: view.problem().map(|said| said.to_string()),
        candidates: view.candidates_len(),
        accept: view.accept().cloned(),
        piece: view
            .pieces()
            .first()
            .map(|piece| (piece.name.clone(), (*piece.image).clone())),
        shown: view.over()?,
        stack,
    })
}

/// The frame under the parts view: how many layers it has.
fn layers(editor: &Editor, cx: &gpui::App) -> Option<usize> {
    let doc = editor.doc().read(cx);
    Some(doc.layers(editor.frame()?).len())
}

/// The models file of `--gen-models` as the settings say a model; `None` when none was given. Said, with `what`
/// as the check's name, when it cannot be read.
fn model_file(path: Option<&Path>, what: &str) -> Result<Option<Profile>, i32> {
    let Some(path) = path else {
        return Ok(None);
    };
    match std::fs::read_to_string(path) {
        Ok(text) => match serde_json::from_str::<Profile>(&text) {
            Ok(model) => Ok(Some(model)),
            Err(error) => {
                eprintln!("{what}: {} does not say a model as the settings do: {error}", path.display());
                Err(1)
            }
        },
        Err(error) => {
            eprintln!("{what}: {} cannot be read: {error}", path.display());
            Err(1)
        }
    }
}

/// Takes the candidate on show into the document, as the view's button asks it; what stands afterwards. `Err`
/// when the view could not be asked or nothing stands to be read.
async fn taken(window: &WindowHandle<Editor>, parts: &Entity<Parts>, cx: &mut gpui::AsyncApp) -> Result<Came, String> {
    let _ = cx.update(|cx| parts.update(cx, |view, cx| view.take(cx)));
    window
        .update(cx, |editor, _, cx| what_it_holds(editor, cx))
        .map_err(|error| format!("the window is gone: {error}"))?
        .ok_or_else(|| "the view or its frame is gone".to_owned())
}

/// What the split check asks for on the picture it is given, as the parts view's fields say it.
#[derive(Clone, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
struct SplitCase {
    /// What is kept, and what the ring is drawn about.
    thing: String,
    /// What goes, when anything is said of it.
    remove: String,
    /// Where the ellipse is drawn: its box, `x0, y0, x1, y1`, in the picture's pixels.
    ring: Option<[i32; 4]>,
    /// What is kept inside the ring, when anything is said of it; else the thing.
    ringed: Option<String>,
}

/// What the check asks for when no file says: a part called this, and the middle third of the frame ringed.
const ASKED: &str = "her hair";

/// The case of `--split-case`: the one asked for by default when no file was given. Said, with `what` as the
/// check's name, when the file cannot be read or says no thing to keep.
fn split_case(path: Option<&Path>, what: &str) -> Result<SplitCase, i32> {
    let Some(path) = path else {
        return Ok(SplitCase { thing: ASKED.to_owned(), ..SplitCase::default() });
    };
    let read = std::fs::read_to_string(path).map_err(|error| format!("{} cannot be read: {error}", path.display()));
    let read = read.and_then(|text| {
        serde_json::from_str::<SplitCase>(&text).map_err(|error| format!("{} does not say a case as the check does: {error}", path.display()))
    });
    match read {
        Ok(case) if !case.thing.trim().is_empty() => Ok(case),
        Ok(_) => {
            eprintln!("{what}: {} says no thing to keep", path.display());
            Err(1)
        }
        Err(said) => {
            eprintln!("{what}: {said}");
            Err(1)
        }
    }
}

/// The box the ring is drawn in on a `w x h` picture: the case's, kept to the picture, else its middle third.
fn ring_of(case: &SplitCase, (w, h): (i32, i32)) -> ((i32, i32), (i32, i32)) {
    match case.ring {
        Some([x0, y0, x1, y1]) if x0 < x1 && y0 < y1 => ((x0.max(0), y0.max(0)), (x1.min(w - 1), y1.min(h - 1))),
        _ => ((w / 3, h / 3), (w * 2 / 3, h * 2 / 3)),
    }
}

/// Draws an ellipse into the region with the ellipse tool, as the pointer would draw it, and asks for the move
/// `moving` with what the case keeps inside the ring said. The ring is drawn only when no region stands: the
/// part inside the ring and the taking away of the same thing share one ring.
fn ask_in_a_ring(parts: &Entity<Parts>, moving: Move, case: &SplitCase, size: (i32, i32), cx: &mut App) {
    let ringed = case.ringed.clone().unwrap_or_else(|| case.thing.clone());
    parts.update(cx, |view, cx| {
        view.set_moving(moving, cx);
        let thing = view.thing().clone();
        thing.update(cx, |input, cx| input.set_text(ringed, cx));
        // What was typed reaches the prompt when the view is told of it, after this update: it is made here.
        view.prompt_from_sentence(cx);
        if moving.wants_region() && view.region().is_empty() {
            let (from, to) = ring_of(case, size);
            view.set_tool(RegionTool::Ellipse, cx);
            view.drawn(Draw::Down { at: from, erase: false }, cx);
            view.drawn(Draw::Move { at: to, erase: false }, cx);
            view.drawn(Draw::Up { at: to, erase: false }, cx);
        }
        view.go(cx);
    })
}

/// The candidate on show, kept beside `shot` as `-what.png`, and what it shows: how many of its pixels show, of
/// how many. `Err` when no candidate is on show or it cannot be written.
async fn candidate_kept(
    window: &WindowHandle<Editor>,
    shot: Option<&Path>,
    what: &str,
    cx: &mut gpui::AsyncApp,
) -> Result<(usize, usize), String> {
    let on_show = window
        .update(cx, |editor, _, cx| what_it_holds(editor, cx).and_then(|came| came.piece))
        .map_err(|error| format!("the window is gone: {error}"))?
        .ok_or_else(|| "no candidate is on show".to_owned())?;
    let (_, piece) = on_show;
    let shows = piece.bgra.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
    if let Some(shot) = shot {
        let path = beside(shot, what);
        let png = piece.png().map_err(|error| format!("the candidate cannot be written as a PNG: {error:#}"))?;
        std::fs::write(&path, &png).map_err(|error| format!("{} cannot be written: {error}", path.display()))?;
        println!("split: the candidate as it came written to {}", path.display());
    }
    Ok((shows, (piece.w * piece.h) as usize))
}

/// The picture of the window with the candidate on show kept as `shot`, and with `verify` the window held
/// against what the view shows, when it is whole on the screen at a whole scale and every pixel of it that shows
/// shows whole: a pixel that shows in part is drawn blended, and is no pixel of the picture to compare.
async fn window_held(window: &WindowHandle<Editor>, shot: Option<&Path>, verify: bool, cx: &mut gpui::AsyncApp) -> i32 {
    let Some(shot) = shot else {
        return 0;
    };
    let shown = window
        .update(cx, |editor, _, cx| what_it_holds(editor, cx).map(|came| came.shown))
        .ok()
        .flatten();
    let Some(shown) = shown else {
        eprintln!("split: FAIL: the view shows nothing to be photographed");
        return 1;
    };
    let whole = shown.bgra.chunks_exact(4).filter(|pixel| pixel[3] == 255).count();
    let showing = shown.bgra.chunks_exact(4).filter(|pixel| pixel[3] > 0).count();
    if whole < showing {
        println!(
            "verify: the candidate as it came, the view on show: not held against the window; {} of its {showing} showing pixels show in part",
            showing - whole
        );
        return 0;
    }
    // The canvas places what it holds when it paints: that is waited for before the window is read.
    if !repainted(window, cx).await {
        eprintln!("split: the view did not come on screen in time. {COVERED}");
        return 1;
    }
    let not_whole = window
        .update(cx, |editor, _, cx| not_whole_on_screen(editor, shown.w, shown.h, cx))
        .unwrap_or_else(|error| Some(format!("the window is gone: {error}")));
    match still_capture(window, cx).await {
        Some((width, height, bgrx)) => match write_png(shot, width, height, &bgrx) {
            Ok(()) => println!("shot: {width}x{height} written to {}", shot.display()),
            Err(error) => {
                eprintln!("shot: {error}");
                return 1;
            }
        },
        None => return 1,
    }
    if verify {
        return held(window, &shown, "the candidate as it came, the view on show", not_whole, cx).await;
    }
    0
}

/// For the checks on splitting a frame into parts with `sd-cli`, the stand-in beside the editor or the real one
/// as `--gen-cli` and `--gen-models` say: the parts view opens over a frame of the first slice, and asks for a
/// part of the frame, for the part inside a ring, and to take the thing away from the frame. What comes of the
/// first two is taken, each a step, and undone; what comes of the third is the picture to cut from next, and
/// goes. Each candidate is kept beside `shot`; the picture of the window is of the view with the first on show,
/// and with `--verify` the window is held against it. A candidate that shows nothing fails the check: there is
/// nothing to hold the window against, and no part in it. The status is 0 when all of this holds.
async fn splitting(
    window: &WindowHandle<Editor>,
    shot: Option<&Path>,
    verify: bool,
    cli: Option<&Path>,
    models: Option<&Path>,
    case: SplitCase,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    use crate::parts::Accept;

    let thing = case.thing.clone();
    let model = match model_file(models, "split") {
        Ok(model) => model,
        Err(code) => return code,
    };
    let said = cli.map_or_else(|| "the stand-in beside the editor".to_string(), |cli| cli.display().to_string());
    let opened = window.update(cx, |editor, window, cx| editor.parts_check(window, cx));
    let parts = match opened {
        Ok(Ok(parts)) => parts,
        Ok(Err(error)) => {
            eprintln!("split: {error:#}");
            return 1;
        }
        Err(error) => {
            eprintln!("split: the window is gone: {error}");
            return 1;
        }
    };
    // Without `--gen-cli`, the stand-in beside the editor, as for generating.
    let stand_in = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|folder| folder.join("sd-cli-fake")));
    let Some(cli) = cli.map(Path::to_path_buf).or(stand_in) else {
        eprintln!("split: the editor runs from nowhere, and no --gen-cli was given");
        return 1;
    };
    // Set up and asked in an update of the view's own: asking keeps the settings in the editor, which is not
    // updated from within an update of its own.
    let asked = cx.update(|cx| {
        parts.update(cx, |view, cx| view.check_setup(cli, model, &case.thing, &case.remove, cx))
    });
    let (width, height) = match asked {
        Ok(size) => size,
        Err(error) => {
            eprintln!("split: {error:#}");
            return 1;
        }
    };
    println!("split: asked {said} over the parts view for a part of a frame {width} x {height}, called {thing:?}");
    let mut code = 0;
    let fail = |why: String, code: &mut i32| -> i32 {
        eprintln!("split: FAIL: {why}");
        *code |= 1;
        *code
    };
    if let Err(why) = parts_quiet(window, MODEL, cx).await {
        return fail(why, &mut code);
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        return fail("the view or its frame is gone".to_owned(), &mut code);
    };
    if let Some(problem) = came.problem {
        // What a failed run left for looking into stays after the check does.
        let kept = window
            .update(cx, |editor, _, cx| editor.parts().and_then(|view| view.read(cx).failed().map(PathBuf::from)))
            .ok()
            .flatten();
        if let Some(kept) = kept {
            eprintln!("split: what it wrote is kept in {}", kept.display());
        }
        return fail(problem, &mut code);
    }
    let (Some(Accept::Layers), Some((_, piece))) = (came.accept, came.piece) else {
        return fail(format!("{} candidates came, none a layer over the picture", came.candidates), &mut code);
    };
    let kept = match candidate_kept(window, shot, "part", cx).await {
        Ok(kept) => kept,
        Err(why) => return fail(why, &mut code),
    };
    println!(
        "split: 1 candidate came, {} x {}, to be called {:?}; it shows {} of {} pixels",
        piece.w, piece.h, thing, kept.0, kept.1
    );
    if (piece.w, piece.h) != (width, height) {
        code = fail(format!("the candidate is {} x {}, and the frame is {width} x {height}", piece.w, piece.h), &mut code);
    }
    if kept.0 == 0 {
        code = fail("the candidate shows nothing: every pixel of it is clear, and the model made no part of the picture".to_owned(), &mut code);
    } else {
        code |= window_held(window, shot, verify, cx).await;
    }
    // Taken: a layer over the source, called as the thing said; one step, undone by one back.
    let before = came.stack.len();
    let after = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => return fail(why, &mut code),
    };
    let standing = (before, after.stack.len(), after.stack.last().cloned());
    println!(
        "split: taken: {} layer(s) before, {} after, the top called {:?}",
        standing.0,
        standing.1,
        standing.2.as_deref().unwrap_or("")
    );
    if standing != (before, before + 1, Some(thing.clone())) {
        code = fail("the candidate was not taken as one layer called as the thing said".to_owned(), &mut code);
    }
    let plan = window
        .update(cx, |editor, _, cx| editor.parts().and_then(|view| view.read(cx).export_plan(cx)))
        .ok()
        .flatten();
    let wanted = sprite_core::parts::export_name(0, Some(thing.as_str()));
    match plan {
        Some(((w, h), plan)) if (w, h) == (width, height) && plan.len() == 1 && plan[0].0 == wanted => {
            println!("split: the parts would be written as {:?}", plan.iter().map(|part| &part.0).collect::<Vec<_>>());
        }
        plan => code = fail(format!("the parts would be written as {plan:?}, and not as one picture of the frame called {wanted}"), &mut code),
    }
    // The part inside a ring: an ellipse in red on the picture the model is shown, and only its inside taken.
    cx.update(|cx| ask_in_a_ring(&parts, Move::Circle, &case, (width, height), cx));
    if let Err(why) = parts_quiet(window, MODEL, cx).await {
        return fail(why, &mut code);
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        return fail("the view or its frame is gone".to_owned(), &mut code);
    };
    if let Some(problem) = came.problem {
        return fail(format!("asked for the part inside a ring: {problem}"), &mut code);
    }
    if came.accept != Some(Accept::Layers) {
        return fail(format!("asked for the part inside a ring: {} candidates came", came.candidates), &mut code);
    }
    if let Err(why) = candidate_kept(window, shot, "ring", cx).await {
        return fail(why, &mut code);
    }
    let after_ring = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => return fail(why, &mut code),
    };
    println!("split: taken: the ring's part as a layer; {} layers stand", after_ring.stack.len());
    if after_ring.stack.len() != before + 2 {
        code = fail(format!("{} layers stand, and {} should", after_ring.stack.len(), before + 2), &mut code);
    }
    // The thing taken away from the frame, in the same ring: the picture to cut from next, and no layer.
    cx.update(|cx| ask_in_a_ring(&parts, Move::Erase, &case, (width, height), cx));
    if let Err(why) = parts_quiet(window, MODEL, cx).await {
        return fail(why, &mut code);
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        return fail("the view or its frame is gone".to_owned(), &mut code);
    };
    if let Some(problem) = came.problem {
        return fail(format!("asked to take the thing away: {problem}"), &mut code);
    }
    if came.accept != Some(Accept::Working) {
        return fail(
            format!("asked to take the thing away: the candidate is {:?}, and not the picture to cut from next", came.accept),
            &mut code,
        );
    }
    if let Err(why) = candidate_kept(window, shot, "erased", cx).await {
        return fail(why, &mut code);
    }
    let after_erasing = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => return fail(why, &mut code),
    };
    let cutting = window
        .update(cx, |editor, _, cx| editor.parts().is_some_and(|view| view.read(cx).cutting_from_answer()))
        .unwrap_or(false);
    println!(
        "split: taken: the picture to cut from next {}, {} layers stand",
        if cutting { "is what came" } else { "is NOT what came" },
        after_erasing.stack.len()
    );
    if !cutting || after_erasing.stack.len() != before + 2 {
        code = fail("what came of the erasing is not the picture to cut from next, or a layer came of it".to_owned(), &mut code);
    }
    let _ = cx.update(|cx| parts.update(cx, |view, cx| view.back_to_source(cx)));
    // Two steps back: the source alone, as before anything was asked.
    let undone = window.update(cx, |editor, _, cx| {
        editor.undo(cx);
        editor.undo(cx);
        layers(editor, cx)
    });
    match undone {
        Ok(Some(count)) if count == before => println!("split: two steps back, {count} layer stands, the source alone"),
        Ok(Some(count)) => code = fail(format!("two steps back leave {count} layers, and {before} should stand"), &mut code),
        Ok(None) => code = fail("two steps back, and the frame is gone".to_owned(), &mut code),
        Err(error) => return fail(format!("the window is gone: {error}"), &mut code),
    }
    println!("split: {}", if code == 0 { "PASS" } else { "FAIL" });
    code
}

/// For the checks on splitting a frame into parts by a service: one stands in inside the program, on this
/// machine, and answers the parts view asked of Seedream 5.5 with a key said in the view. Nothing leaves the
/// machine and nothing is paid for. A part of the frame is kept, the part inside a ring is kept, the frame is
/// split into layers, and an asking is stopped while the service holds its answer. Each candidate is kept beside
/// `shot`; the picture of the window is of the view with the first on show, and with `--verify` the window is
/// held against it. The status is 0 when all of this holds.
#[cfg(feature = "stand-in")]
async fn splitting_online(
    window: &WindowHandle<Editor>,
    shot: Option<&Path>,
    verify: bool,
    case: SplitCase,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    use serde_json::json;
    use sprite_ai::fake::{Reply, Script, server::Server};

    use crate::parts::Accept;

    /// The colour the stand-in service paints: a flat one, so that a capture of the window can be held against
    /// it a pixel at a time.
    const PAINTED: [u8; 4] = [30, 20, 10, 255];
    /// The key the check says in the view: made up, and not shaped like a key.
    const KEY: &str = "sk-check-key";
    /// The layers the stand-in says it split the frame into: where each is fetched from, what it is called, and
    /// how the service stacks them, the base lowest. An address has no room for the spaces of a name.
    const LAYERS: [(&str, &str, u32); 3] = [("base", "the body as a base", 0), ("head", "the head", 1), ("staff", "the staff", 2)];

    let thing = case.thing.clone();
    let server = Server::start(Script::new());
    server.script().with("/tos/", vec![Reply::as_asked(PAINTED)]);

    let opened = window.update(cx, |editor, window, cx| -> anyhow::Result<_> {
        let parts = editor.parts_check(window, cx)?;
        let size = editor.parts().and_then(|view| {
            let source = view.read(cx).source();
            Some((source.w, source.h))
        });
        Ok((parts, size))
    });
    let (parts, (width, height)) = match opened {
        Ok(Ok((parts, Some(size)))) => (parts, size),
        Ok(Ok((_, None))) => {
            eprintln!("split: the view shows no picture to cut parts from");
            return 1;
        }
        Ok(Err(error)) => {
            eprintln!("split: {error:#}");
            return 1;
        }
        Err(error) => {
            eprintln!("split: the window is gone: {error}");
            return 1;
        }
    };
    // The layers the stand-in says it split the frame into come as large as the frame was sent, in boxes of
    // their own over all of it: the service hands back each layer as large as its box.
    let rule = sprite_ai::Catalog::new(sprite_ai::built_in(), None, Vec::new(), std::collections::BTreeMap::new())
        .0
        .model("seedream-5.5")
        .map_or(sprite_ai::job::SizeRule::ANY, |model| model.size);
    let sent = match sprite_ai::job::fit(&rule, width, height) {
        Ok(fit) => fit.size,
        Err(error) => {
            eprintln!("split: a picture {width} x {height} cannot be sent to Seedream 5.5: {error:#}");
            return 1;
        }
    };
    let at = |file: &str| format!("{}/tos/{file}.png", server.url);
    let one = || {
        Reply::ok(json!({ "data": [{
            "url": at("one"), "size": format!("{}x{}", sent.0, sent.1)
        }] }))
    };
    let split_layers = Reply::ok(json!({ "data": LAYERS.iter().map(|(file, name, z)| json!({
        "url": at(file), "z_index": z, "name": name, "bounding_box": {"absolute": [0, 0, sent.0, sent.1]}
    })).collect::<Vec<_>>() }));
    server.script().with(
        "/images/generations",
        vec![
            one(),
            one(),
            split_layers,
            // Held for longer than the view is waited for.
            Reply::Hold(Duration::from_secs(3), Box::new(one())),
        ],
    );
    // The service's address, as the models file in the configuration folder would say it.
    let models = format!(
        r#"{{"providers": {{"volcengine": {{"base_url": "{}", "timeout": 30}}}}}}"#,
        server.url
    );
    // The models file is the editor's to hand to the view: in an update of the editor's own, the view at rest.
    let models_kept = window.update(cx, |editor, _, cx| editor.set_models_text(Some(models), cx));
    if let Err(error) = models_kept {
        eprintln!("split: the window is gone: {error}");
        return 1;
    }
    // Set up and asked in an update of the view's own, as its button asks it.
    cx.update(|cx| {
        parts.update(cx, |view, cx| {
            view.choose_model("seedream-5.5", cx);
            view.set_key(KEY, cx);
            let thing = view.thing().clone();
            thing.update(cx, |input, cx| input.set_text(case.thing.clone(), cx));
            let remove = view.remove().clone();
            remove.update(cx, |input, cx| input.set_text(case.remove.clone(), cx));
            view.prompt_from_sentence(cx);
            view.go(cx);
        })
    });
    println!(
        "split: asked Seedream 5.5 of the stand-in service at {} over the parts view for a part of a frame {width} x {height}, called {thing:?}, the key said in the view",
        server.url
    );
    let mut code = 0;
    let fail = |why: String, code: &mut i32| {
        eprintln!("split: FAIL: {why}");
        *code |= 1;
    };
    if let Err(why) = parts_quiet(window, Duration::from_secs(120), cx).await {
        fail(why, &mut code);
        return code;
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        fail("the view or its frame is gone".to_owned(), &mut code);
        return code;
    };
    if let Some(problem) = came.problem {
        fail(problem, &mut code);
        return code;
    }
    let (Some(Accept::Layers), Some((_, piece))) = (came.accept, came.piece) else {
        fail(format!("{} candidates came, none a layer over the picture", came.candidates), &mut code);
        return code;
    };
    let sent_said = server
        .bodies_at("/images/generations")
        .first()
        .and_then(|body| body["size"].as_str())
        .unwrap_or("nothing")
        .to_owned();
    let kept = match candidate_kept(window, shot, "part", cx).await {
        Ok(kept) => kept,
        Err(why) => {
            fail(why, &mut code);
            return code;
        }
    };
    println!(
        "split: 1 candidate came, {} x {}; the size sent {sent_said}, and it comes back the size of the frame: {}; it shows {} of {} pixels",
        piece.w,
        piece.h,
        piece.w == width && piece.h == height,
        kept.0,
        kept.1
    );
    if (piece.w, piece.h) != (width, height) {
        fail(format!("the candidate is {} x {}, and the frame is {width} x {height}", piece.w, piece.h), &mut code);
    }
    if kept.0 == 0 {
        fail("the candidate shows nothing: every pixel of it is clear".to_owned(), &mut code);
    } else {
        code |= window_held(window, shot, verify, cx).await;
    }
    let before = came.stack.len();
    let after = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => {
            fail(why, &mut code);
            return code;
        }
    };
    println!("split: taken: {} layers stand, the top called {:?}", after.stack.len(), after.stack.last().map(String::as_str).unwrap_or(""));
    if after.stack.len() != before + 1 || after.stack.last().map(String::as_str) != Some(thing.as_str()) {
        fail("the candidate was not taken as one layer called as the thing said".to_owned(), &mut code);
    }
    // The part inside a ring: the picture the service is shown has the ring in red, and only its inside is taken.
    cx.update(|cx| ask_in_a_ring(&parts, Move::Circle, &case, (width, height), cx));
    if let Err(why) = parts_quiet(window, Duration::from_secs(120), cx).await {
        fail(why, &mut code);
        return code;
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        fail("the view or its frame is gone".to_owned(), &mut code);
        return code;
    };
    if let Some(problem) = came.problem {
        fail(format!("asked for the part inside a ring: {problem}"), &mut code);
        return code;
    }
    let ringed = server
        .bodies_at("/images/generations")
        .get(1)
        .map(|body| sprite_ai::fake::shown_in(body, "/image"))
        .map(|shown| shown.bgra.chunks_exact(4).filter(|pixel| pixel[..3] == [0, 0, 255] && pixel[3] > 0).count())
        .unwrap_or(0);
    println!("split: the ring is in the picture the service was shown: {} pixel(s) of red", ringed);
    if ringed == 0 {
        fail("no ring is in the picture the service was shown".to_owned(), &mut code);
    }
    if let Err(why) = candidate_kept(window, shot, "ring", cx).await {
        fail(why, &mut code);
        return code;
    }
    let after_ring = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => {
            fail(why, &mut code);
            return code;
        }
    };
    println!("split: taken: the ring's part as a layer; {} layers stand", after_ring.stack.len());
    if after_ring.stack.len() != before + 2 {
        fail(format!("{} layers stand, and {} should", after_ring.stack.len(), before + 2), &mut code);
    }
    // The frame split into layers: three of one asking, one step.
    cx.update(|cx| {
        parts.update(cx, |view, cx| {
            view.set_moving(Move::Decompose, cx);
            view.go(cx);
        })
    });
    if let Err(why) = parts_quiet(window, Duration::from_secs(120), cx).await {
        fail(why, &mut code);
        return code;
    }
    let Some(came) = window.update(cx, |editor, _, cx| what_it_holds(editor, cx)).ok().flatten() else {
        fail("the view or its frame is gone".to_owned(), &mut code);
        return code;
    };
    if let Some(problem) = came.problem {
        fail(format!("asked for the frame's layers: {problem}"), &mut code);
        return code;
    }
    let asked_layers = server
        .bodies_at("/images/generations")
        .get(2)
        .and_then(|body| body["layer_decomposition"].as_bool())
        .unwrap_or(false);
    if let Err(why) = candidate_kept(window, shot, "layers", cx).await {
        fail(why, &mut code);
        return code;
    }
    let after_layers = match taken(window, &parts, cx).await {
        Ok(after) => after,
        Err(why) => {
            fail(why, &mut code);
            return code;
        }
    };
    let laid: Vec<&str> = after_layers.stack.iter().map(String::as_str).collect();
    println!("split: taken: the layers: {laid:?}; the split asked for: {asked_layers}");
    if !asked_layers || laid[before + 2..] != ["the body as a base", "the head", "the staff"] {
        fail("the layers came otherwise than the service stacked them, the base lowest".to_owned(), &mut code);
    }
    // Stopped while the service holds its answer: the view is free within a second, and says what a stop is.
    cx.update(|cx| {
        parts.update(cx, |view, cx| {
            view.set_moving(Move::Keep, cx);
            view.go(cx);
        })
    });
    let until = Instant::now() + Duration::from_secs(10);
    let asked_yet = loop {
        let count = server.asked_at("/images/generations").len();
        if count >= 4 || Instant::now() >= until {
            break count;
        }
        cx.background_executor().timer(Duration::from_millis(20)).await;
    };
    cx.background_executor().timer(Duration::from_millis(200)).await;
    let stopped = Instant::now();
    let _ = cx.update(|cx| parts.update(cx, |view, cx| view.stop(cx)));
    let mut free = false;
    let mut said = None;
    for _ in 0..100 {
        cx.background_executor().timer(Duration::from_millis(20)).await;
        let now = window.update(cx, |editor, _, cx| {
            editor.parts().map(|view| (view.read(cx).asking_now(), view.read(cx).problem().map(|said| said.to_string())))
        });
        match now {
            Ok(Some((false, problem))) => {
                free = true;
                said = problem;
                break;
            }
            Ok(Some((true, _))) => {}
            Ok(None) => break,
            Err(_) => break,
        }
    }
    let stopped_said = cx.update(|cx| crate::i18n::text(cx, "ai.stopped_online").to_string());
    println!(
        "split: stopped while the service held its answer: the view free in {} ms, and it said {:?}",
        stopped.elapsed().as_millis(),
        said.as_deref().unwrap_or("nothing")
    );
    if !free || stopped.elapsed() >= Duration::from_secs(1) || asked_yet != 4 || said.as_deref() != Some(stopped_said.as_str()) {
        fail("stopping did not free the view within a second, or the request did not go out, or the view said nothing of it".to_owned(), &mut code);
    }
    // What the service was asked: the key in the header alone, and the pictures fetched with none.
    let asks = server.asked();
    let with_key = asks.iter().filter(|ask| {
        ask.method == "POST" && ask.header("authorization") == Some(format!("Bearer {KEY}").as_str())
    }).count();
    let fetched = asks.iter().filter(|ask| ask.method == "GET" && ask.header("authorization").is_none()).count();
    let key_elsewhere = asks.iter().any(|ask| ask.method == "GET" && ask.header("authorization").is_some());
    println!(
        "split: the service was asked {} time(s) with the key in the header alone, and {fetched} picture(s) fetched with none",
        with_key
    );
    if with_key != 4 || fetched != 5 || key_elsewhere {
        fail("what the service was asked is not as it should be".to_owned(), &mut code);
    }
    // Three steps back: the source alone.
    let undone = window.update(cx, |editor, _, cx| {
        for _ in 0..3 {
            editor.undo(cx);
        }
        layers(editor, cx)
    });
    match undone {
        Ok(Some(count)) if count == before => println!("split: three steps back, {count} layer stands, the source alone"),
        Ok(Some(count)) => fail(format!("three steps back leave {count} layers, and {before} should stand"), &mut code),
        Ok(None) => fail("three steps back, and the frame is gone".to_owned(), &mut code),
        Err(error) => fail(format!("the window is gone: {error}"), &mut code),
    }
    println!("split: {}", if code == 0 { "PASS" } else { "FAIL" });
    code
}

/// Without the stand-in built in there is nothing to split by for free.
#[cfg(not(feature = "stand-in"))]
async fn splitting_online(
    _window: &WindowHandle<Editor>,
    _shot: Option<&Path>,
    _verify: bool,
    _case: SplitCase,
    _cx: &mut gpui::AsyncApp,
) -> i32 {
    eprintln!(
        "split: FAIL: this program was built without the stand-in service; build it with --features stand-in to check splitting by a service"
    );
    1
}

/// Why the picture `w x h` on the canvas is not whole on the screen, at a whole number of device pixels to a
/// pixel: only then does a capture of the window show each of its pixels as a block of one colour. `None` when it
/// is whole. Asked once the canvas has painted with the picture held, for it places what it holds when it paints.
fn not_whole_on_screen(editor: &Editor, w: i32, h: i32, cx: &gpui::App) -> Option<String> {
    let canvas = editor.canvas().read(cx);
    let viewport = canvas.viewport();
    let shown = canvas.image().map(|image| (image.w, image.h));
    let (view_w, view_h) = canvas.view_size();
    // The picture's corner on a device pixel, its scale a whole number, and its far corner inside the canvas.
    if shown != Some((w, h)) {
        return Some(format!("the canvas shows {shown:?}, and not the {w} x {h} picture"));
    }
    let (x, y, scale) = (viewport.x, viewport.y, viewport.scale);
    if scale < 1.0 || scale.fract() != 0.0 {
        Some(format!("shown at {scale}, and not a whole number of device pixels to a pixel"))
    } else if x.fract() != 0.0 || y.fract() != 0.0 {
        Some(format!("shown from ({x}, {y}), and not on a device pixel"))
    } else if x < 0.0 || y < 0.0 || x + w as f32 * scale > view_w || y + h as f32 * scale > view_h {
        Some(format!(
            "shown at ({x}, {y}) at {scale}, and its far corner lies outside the canvas {view_w} x {view_h}"
        ))
    } else {
        None
    }
}

/// Brings the canvas to draw again until two frames more than now have been painted, so that what is read
/// afterwards is the change and not what stood before, however slowly the compositor takes the window. `false`
/// when that takes too long.
async fn repainted(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> bool {
    let first = window
        .update(cx, |editor, _, cx| {
            editor.canvas().update(cx, |_, cx| cx.notify());
            editor.paints(cx)
        })
        .ok();
    let Some(first) = first else {
        return false;
    };
    let deadline = Instant::now() + PATIENCE;
    loop {
        let painted = window
            .update(cx, |editor, _, cx| {
                editor.canvas().update(cx, |_, cx| cx.notify());
                editor.paints(cx)
            })
            .ok();
        if painted.is_some_and(|painted| painted >= first + 2) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(20)).await;
    }
}

/// Holds the still window against `picture`; when it cannot be held whole, that is said, with why, and nothing
/// is held. The status is 0 when it was held and held, or said not held.
async fn held(
    window: &WindowHandle<Editor>,
    picture: &SheetImage,
    what: &str,
    not_whole: Option<String>,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    if let Some(why) = not_whole {
        println!("verify: {what}: not held against the window; the picture is not whole on the screen at a whole scale: {why}");
        return 0;
    }
    match hold(window, picture, what, cx).await {
        Some((Verify { pixels, blocks, mixed_blocks, max_diff }, opaque)) => {
            let flat = mixed_blocks == 0 && pixels > 0;
            let close = max_diff <= 1;
            let entire = blocks == opaque;
            println!("verify: {what}: {}", if flat && close && entire { "PASS" } else { "FAIL" });
            i32::from(!(flat && close && entire))
        }
        None => 1,
    }
}

/// For the checks on leaving what is not saved. Something in what is open is changed, and the window is asked
/// to close, as the system's close and the drawn close button ask: whether to save first has to be asked, and
/// the window has to stay for the answer. With `shot`, the window is read as it stands before the question
/// and again once the question is on screen: the picture kept is of the question, and the window has to stand
/// under the question's scrim, darker along its edges than it stood, where the question's card does not
/// reach; a picture of the window before the question says nothing. The question is then put away without an
/// answer, and nothing goes anywhere. The status is 0 when all of this holds.
async fn asking(window: &WindowHandle<Editor>, shot: Option<&Path>, cx: &mut gpui::AsyncApp) -> i32 {
    // The window as it stands before the question, for what the question dims.
    let before = match shot {
        Some(_) => standing(window, "the window before the question", cx).await,
        None => None,
    };
    let mut holds = true;
    match window.update(cx, |editor, window, cx| editor.ask_check(window, cx)) {
        Ok(Ok(())) => println!(
            "ask: a slice moved, the window asked to close: asked whether to save first, and it stayed"
        ),
        Ok(Err(error)) => {
            eprintln!("ask: FAIL: {error:#}");
            holds = false;
        }
        Err(error) => {
            eprintln!("ask: the window is gone: {error}");
            return 1;
        }
    }
    if let Some(path) = shot {
        // As with any picture: once frames have been drawn, not after a count of milliseconds. The
        // question's scrim takes a moment to darken, so the window is read again until it stands still.
        match standing(window, "the question", cx).await {
            Some((width, height, asked)) => {
                if let Err(error) = write_png(path, width, height, &asked) {
                    eprintln!("shot: {error}");
                    holds = false;
                } else {
                    println!("shot: {width}x{height} written to {}", path.display());
                }
                // The same window, read before: what stands dimmed now stood undimmed then.
                match before.filter(|(w, h, _)| (*w, *h) == (width, height)) {
                    Some((_, _, before)) => {
                        let (darker, lighter, sampled) = dimmed(&before, &asked, width, height);
                        // Nearly every edge pixel darker, and none lighter. A picture of the window as it
                        // stood, with the question not on screen, has no pixel darker.
                        let under = sampled > 0 && darker * 10 >= sampled * 9 && lighter == 0;
                        println!(
                            "ask: the question on screen: the window stands under its scrim, {darker} of {sampled} pixels along its edges darker, {lighter} lighter"
                        );
                        if !under {
                            eprintln!("ask: FAIL: the window does not stand under the question's scrim");
                            holds = false;
                        }
                    }
                    None => {
                        eprintln!("ask: FAIL: the window was not read before the question, so nothing says the question is on screen");
                        holds = false;
                    }
                }
            }
            None => {
                eprintln!("ask: FAIL: the question was not read on screen");
                holds = false;
            }
        }
    }
    // The question put away without an answer: nothing goes anywhere.
    match window.update(cx, |editor, _, cx| editor.put_away(cx)) {
        Ok(Ok(())) => println!("ask: the question put away without an answer, the window and what is open as they were"),
        Ok(Err(error)) => {
            eprintln!("ask: FAIL: {error:#}");
            holds = false;
        }
        Err(error) => {
            eprintln!("ask: the window is gone: {error}");
            return 1;
        }
    }
    println!("ask: {}", if holds { "PASS" } else { "FAIL" });
    i32::from(!holds)
}

/// How the window's edges stand between two pictures of it: of the pixels sampled along its left and right
/// edges, where a question's card does not reach, how many are darker in the second picture, how many
/// lighter, and how many were sampled.
fn dimmed(before: &[u8], after: &[u8], width: i32, height: i32) -> (usize, usize, usize) {
    let (mut darker, mut lighter, mut sampled) = (0, 0, 0);
    // Four pixels in from either edge, one every eight down.
    for x in [4, width - 5] {
        for y in (4..height - 4).step_by(8) {
            let at = ((y * width + x) * 4) as usize;
            let (was, stands) = (&before[at..at + 3], &after[at..at + 3]);
            // A channel may round by one; four is a dimming and not a rounding.
            sampled += 1;
            darker += usize::from(shade(stands) <= shade(was) - 4);
            lighter += usize::from(shade(stands) >= shade(was) + 4);
        }
    }
    (darker, lighter, sampled)
}

/// A pixel's brightness, as the eye weighs red, green and blue. The picture came back blue, green, red.
fn shade(bgr: &[u8]) -> i32 {
    (i32::from(bgr[2]) * 30 + i32::from(bgr[1]) * 59 + i32::from(bgr[0]) * 11) / 100
}

/// Holds the window against each moment of the animation on show in turn: the canvas must show what the
/// document says the moment shows, pixel for pixel where it is opaque, and the whole of it on screen. The
/// picture of the window is kept as the first moment stands. The status is 0 when every moment passes.
async fn moments(window: &WindowHandle<Editor>, path: &Path, cx: &mut gpui::AsyncApp) -> i32 {
    let count = window
        .read_with(cx, |editor, cx| editor.moment_count(cx))
        .unwrap_or(0);
    if count == 0 {
        eprintln!("verify: there is no animation on show to hold the window against");
        return 1;
    }
    let (mut pixels, mut blocks, mut mixed, mut largest, mut entire) = (0u32, 0u32, 0u32, 0u8, true);
    for at in 0..count {
        if window
            .update(cx, |editor, _, cx| editor.show_moment(at, cx))
            .is_err()
        {
            eprintln!("verify: the window is gone");
            return 1;
        }
        // Not a count of milliseconds but of frames: a window the compositor takes slowly shows a frame
        // a second, and the pixels read back would be of the moment before.
        if !wait_shown(&window, cx).await {
            eprintln!("verify: moment {at} did not come on screen in time. {COVERED}");
            return 1;
        }
        if !wait_settled(window, cx).await {
            return 1;
        }
        let Some((width, height, bgrx)) = still_capture(window, cx).await else {
            return 1;
        };
        if at == 0 && let Err(error) = write_png(path, width, height, &bgrx) {
            eprintln!("shot: {error}");
            return 1;
        }
        let compared = window
            .update(cx, |editor, _, cx| {
                let Some(stage) = editor.shown_stage(cx) else {
                    return None;
                };
                // Only the opaque pixels can be held against the window, as ever with a frame.
                let opaque = stage
                    .bgra
                    .chunks_exact(4)
                    .filter(|pixel| pixel[3] == 255)
                    .count() as u32;
                editor
                    .verify_against(&stage, &colours(&bgrx), width, height, cx)
                    .map(|verify| (verify, opaque))
            })
            .ok()
            .flatten();
        let Some((verify, opaque)) = compared else {
            eprintln!("verify: moment {at}: nothing to compare with");
            return 1;
        };
        println!(
            "verify: moment {at}: {} captured pixels on {} of {opaque} opaque pixels; {} not flat; largest channel difference {}",
            verify.pixels, verify.blocks, verify.mixed_blocks, verify.max_diff
        );
        // A moment that does not pass has its picture kept beside the first one's, to see what was on
        // screen, and the box of the picture's pixels that differ is said.
        if verify.mixed_blocks > 0 || verify.max_diff > 1 || verify.blocks != opaque {
            let kept = beside(path, &format!("moment-{at}"));
            let _ = write_png(&kept, width, height, &bgrx);
            println!("verify: moment {at} kept in {}", kept.display());
            let placed = window
                .update(cx, |editor, _, cx| Some((editor.shown_stage(cx)?, editor.placement(cx)?)))
                .ok()
                .flatten();
            if let Some((stage, (viewport, view, origin, _))) = placed {
                let rgba = colours(&bgrx);
                if let Some(wrong) = differences(&stage, &rgba, width, height, viewport, view, origin) {
                    println!("verify: moment {at}: the picture's pixels differ within {wrong:?}");
                }
            }
        }
        pixels += verify.pixels;
        blocks += verify.blocks;
        mixed += verify.mixed_blocks;
        largest = largest.max(verify.max_diff);
        entire &= verify.blocks == opaque;
    }
    // Back to the first moment, where the animation was left.
    if window.update(cx, |editor, _, cx| editor.show_moment(0, cx)).is_ok() {
        let _ = wait_settled(window, cx).await;
    }
    // As with one picture: no pixel blended, no channel off by more than one, and every opaque pixel seen.
    let flat = mixed == 0 && pixels > 0;
    let close = largest <= 1;
    println!(
        "verify: {pixels} captured pixels on {blocks} opaque stage pixels over {count} moments; \
         {mixed} not flat; largest channel difference {largest}"
    );
    println!(
        "verify: {}",
        if flat && close && entire { "PASS" } else { "FAIL" }
    );
    i32::from(!(flat && close && entire))
}

/// Writes the frame on show as an indexed PNG to `path`, as the indexed mode writes frames out, reads it back,
/// and holds it against the frame: a PNG of a palette, its palette no larger than the document's, and every
/// pixel that shows in the frame's colour. The status is 0 when it holds.
async fn indexed_png(window: &WindowHandle<Editor>, path: &Path, cx: &mut gpui::AsyncApp) -> i32 {
    let written = window
        .update(cx, |editor, _, cx| editor.write_indexed(path, cx))
        .ok()
        .and_then(|written| written.ok());
    let Some((colours, stood)) = written else {
        eprintln!("png: the frame was not written as the document stands");
        return 1;
    };
    let png = export::read_indexed(&std::fs::read(path).expect("the PNG's bytes")).expect("a PNG");
    let Some(png) = png.filter(|png| png.size == (stood.w, stood.h)) else {
        eprintln!("png: FAIL: not an indexed PNG the size of the frame");
        return 1;
    };
    // The place for the pixels that show nothing is black, and no colour of the palette.
    let kept = png.entries.len() - usize::from(png.clear.is_some());
    let back = SheetImage::load(path).expect("the PNG reads");
    let alike = stood.bgra.len() == back.bgra.len()
        && stood
            .bgra
            .chunks_exact(4)
            .zip(back.bgra.chunks_exact(4))
            .all(|(stood, back)| {
                if stood[3] == 0 {
                    back[3] == 0
                } else {
                    stood == back
                }
            });
    let holds = kept <= colours && alike;
    println!(
        "png: indexed, {kept} colours of the palette's {colours}, {} x {}; every pixel that shows {} as on the frame",
        stood.w,
        stood.h,
        if alike { "is" } else { "is NOT" }
    );
    println!("png: {}", if holds { "PASS" } else { "FAIL" });
    i32::from(!holds)
}

/// What the checks on a batch operation came to over the frames of the window held.
#[derive(Default)]
struct Tally {
    pixels: u32,
    blocks: u32,
    mixed: u32,
    largest: u8,
    /// Whether everything that was to be seen was, and every picture was as the document has it.
    entire: bool,
}

impl Tally {
    /// Takes in the verdict of one frame of the window held against a picture.
    fn take(&mut self, verify: &Verify, opaque: u32) {
        self.pixels += verify.pixels;
        self.blocks += verify.blocks;
        self.mixed += verify.mixed_blocks;
        self.largest = self.largest.max(verify.max_diff);
        self.entire &= verify.blocks == opaque;
    }
}

/// How many pixels of a picture show.
fn opaque_pixels(picture: &SheetImage) -> u32 {
    picture
        .bgra
        .chunks_exact(4)
        .filter(|pixel| pixel[3] == 255)
        .count() as u32
}

/// Holds the still window against `expected`, pixel for pixel where it is opaque. The verdict, and how many
/// pixels of the picture show; `None` when the window cannot be read or compared.
async fn hold(
    window: &WindowHandle<Editor>,
    expected: &SheetImage,
    what: &str,
    cx: &mut gpui::AsyncApp,
) -> Option<(Verify, u32)> {
    let (width, height, bgrx) = still_capture(window, cx).await?;
    let opaque = opaque_pixels(expected);
    let verify = window
        .update(cx, |editor, _, cx| {
            editor.verify_against(expected, &colours(&bgrx), width, height, cx)
        })
        .ok()
        .flatten();
    let Some(verify) = verify else {
        eprintln!("verify: {what}: nothing to compare with");
        return None;
    };
    println!(
        "verify: {what}: {} captured pixels on {} of {opaque} opaque pixels; {} not flat; largest channel difference {}",
        verify.pixels, verify.blocks, verify.mixed_blocks, verify.max_diff
    );
    Some((verify, opaque))
}

/// Brings the canvas to show what the editor asks of it after `change`, and to stand still: `false` when that
/// takes too long, and then it is said.
async fn changed(
    window: &WindowHandle<Editor>,
    what: &str,
    change: impl FnOnce(&mut Editor, &mut Context<Editor>) + Send + 'static,
    cx: &mut gpui::AsyncApp,
) -> bool {
    if window.update(cx, |editor, _, cx| change(editor, cx)).is_err() {
        eprintln!("verify: {what}: the window is gone");
        return false;
    }
    // Not a count of milliseconds but of frames, as ever with a window the compositor may take slowly.
    if !wait_shown(window, cx).await {
        eprintln!("verify: {what} did not come on screen in time. {COVERED}");
        return false;
    }
    wait_settled(window, cx).await
}

/// Holds the window against a batch operation on the frame on show, as the document has it in the indexed mode:
/// the operation previewed over the frame; done, when the canvas must show what the preview showed; and taken
/// back, when it must show the frame as it stood before, to the pixel. The picture of the window is kept with
/// the preview on show. The status is 0 when all three hold.
async fn batch(window: &WindowHandle<Editor>, path: &Path, verify: bool, cx: &mut gpui::AsyncApp) -> i32 {
    // The frame as it stands before anything is done to it.
    let stood = window
        .read_with(cx, |editor, cx| editor.stood_frame(cx))
        .ok()
        .flatten();
    let Some(stood) = stood else {
        eprintln!("batch: no frame is on show to preview an operation over");
        return 1;
    };
    let preview = window
        .update(cx, |editor, _, cx| editor.outline_check(cx))
        .ok()
        .flatten();
    let Some(preview) = preview else {
        eprintln!("batch: no preview of an operation came");
        return 1;
    };
    if !changed(window, "the preview", |_, cx| cx.notify(), cx).await {
        return 1;
    }
    let Some((width, height, bgrx)) = still_capture(window, cx).await else {
        return 1;
    };
    if let Err(error) = write_png(path, width, height, &bgrx) {
        eprintln!("shot: {error}");
        return 1;
    }
    println!("shot: {width}x{height} written to {}", path.display());
    if !verify {
        return 0;
    }

    let mut tally = Tally {
        entire: true,
        ..Tally::default()
    };
    let Some((verify, opaque)) = hold(window, &preview, "the preview", cx).await else {
        return 1;
    };
    tally.take(&verify, opaque);

    // Done: the frame is what the preview showed, pixel for pixel, and the canvas shows it.
    let done = window
        .update(cx, |editor, _, cx| {
            editor.apply_batch(cx);
            editor.stood_frame(cx)
        })
        .ok()
        .flatten();
    let Some(done) = done else {
        eprintln!("verify: the frame is gone once the operation was done");
        return 1;
    };
    let alike = done.bgra == preview.bgra;
    println!(
        "verify: done, the frame is what the preview showed, pixel for pixel: {}",
        if alike { "yes" } else { "NO" }
    );
    tally.entire &= alike;
    if !changed(window, "the operation done", |_, cx| cx.notify(), cx).await {
        return 1;
    }
    let Some((verify, opaque)) = hold(window, &done, "the operation done", cx).await else {
        return 1;
    };
    tally.take(&verify, opaque);

    // Taken back: the frame is as it stood, to the pixel, and the canvas shows it.
    let back = window
        .update(cx, |editor, _, cx| {
            editor.undo(cx);
            editor.stood_frame(cx)
        })
        .ok()
        .flatten();
    let Some(back) = back else {
        eprintln!("verify: the frame is gone once the operation was taken back");
        return 1;
    };
    let alike = back.bgra == stood.bgra;
    println!(
        "verify: taken back, the frame is as it stood, to the pixel: {}",
        if alike { "yes" } else { "NO" }
    );
    tally.entire &= alike;
    if !changed(window, "the operation taken back", |_, cx| cx.notify(), cx).await {
        return 1;
    }
    let Some((verify, opaque)) = hold(window, &back, "the operation taken back", cx).await else {
        return 1;
    };
    tally.take(&verify, opaque);

    // As ever with a frame: no pixel blended, no channel off by more than one, and every opaque pixel seen.
    let flat = tally.mixed == 0 && tally.pixels > 0;
    let close = tally.largest <= 1;
    println!(
        "verify: {} captured pixels on {} opaque pixels over the preview, the operation done and taken back; \
         {} not flat; largest channel difference {}",
        tally.pixels, tally.blocks, tally.mixed, tally.largest
    );
    println!(
        "verify: {}",
        if flat && close && tally.entire {
            "PASS"
        } else {
            "FAIL"
        }
    );
    i32::from(!(flat && close && tally.entire))
}

/// Writes the animation on show as a GIF to `path`, reads it back, and says whether it keeps the animation: a
/// frame for each moment, each for its time, on the animation's stage. The status is 0 when it does.
async fn gif_check(window: &WindowHandle<Editor>, path: &Path, cx: &mut gpui::AsyncApp) -> i32 {
    let timed = window
        .update(cx, |editor, _, cx| {
            editor.write_gif_to(path.to_path_buf(), cx);
            editor.animation_times(cx)
        })
        .ok()
        .flatten();
    let Some((stage, repeat, ms)) = timed else {
        eprintln!("gif: there is no animation on show to write");
        return 1;
    };
    // The writing goes on in the background.
    let deadline = Instant::now() + PATIENCE;
    while window
        .read_with(cx, |editor, _| editor.writing())
        .unwrap_or(false)
    {
        if Instant::now() >= deadline {
            eprintln!("gif: the file was not written in time");
            return 1;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(20)).await;
    }
    let back = match sprite_core::reel::read(path) {
        Ok(back) => back,
        Err(error) => {
            eprintln!("gif: {error:#}");
            return 1;
        }
    };
    let kept = (back.size.0, back.size.1) == (stage.w, stage.h) && back.repeat == repeat && back.ms == ms;
    println!(
        "gif: {} frames of {} x {}, {} ms in all, {}; the animation: {} moments of {} x {}, {} ms in all, {}",
        back.ms.len(),
        back.size.0,
        back.size.1,
        back.ms.iter().sum::<u32>(),
        if back.repeat { "repeating" } else { "once" },
        ms.len(),
        stage.w,
        stage.h,
        ms.iter().sum::<u32>(),
        if repeat { "repeating" } else { "once" },
    );
    println!("gif: {}", if kept { "PASS" } else { "FAIL" });
    i32::from(!kept)
}

/// Waits for the canvas's timing to run out, and gives its report of the frame times.
async fn timed(window: &WindowHandle<Editor>, cx: &mut gpui::AsyncApp) -> Option<PerfReport> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        let report = window
            .read_with(cx, |editor, cx| editor.perf_report(cx))
            .unwrap_or(None);
        if report.is_some() {
            return report;
        }
        if Instant::now() >= deadline {
            eprintln!("perf: the run did not finish in time");
            return None;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(100)).await;
    }
}

/// Says how the frame times went, and warns when a frame took a tenth of a second.
fn say_frames(report: &PerfReport, view: (f32, f32)) {
    println!(
        "perf: {} frames in {:.2} s ({:.1} fps); frame time mean {:.2} ms, p95 {:.2} ms, max {:.2} ms",
        report.frames,
        report.seconds,
        report.fps(),
        report.mean_ms,
        report.p95_ms,
        report.max_ms,
    );
    println!(
        "perf: canvas work per frame mean {:.2} ms, p95 {:.2} ms, max {:.2} ms; \
         canvas {} x {} device pixels",
        report.work_mean_ms, report.work_p95_ms, report.work_max_ms, view.0, view.1
    );
    if report.stalled > 0 {
        println!(
            "perf: WARNING: {} frames took over 100 ms. Another window may have covered this one, \
             which the compositor sends a frame a second; keep it unobstructed and run again.",
            report.stalled
        );
    }
}

/// Pans the sheet for `seconds`, or leaves it be with `still`, and prints how long each frame took. The status
/// is 0 when the run finished.
async fn frame_times(
    window: &WindowHandle<Editor>,
    seconds: f32,
    still: bool,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    let view = match window.update(cx, |editor, _, cx| {
        if still {
            editor.start_timing(seconds, cx);
        } else {
            editor.start_perf(seconds, cx);
        }
        editor.canvas_size(cx)
    }) {
        Ok(view) => view,
        Err(error) => {
            eprintln!("perf: the window is gone: {error}");
            return 1;
        }
    };
    let Some(report) = timed(window, cx).await else {
        return 1;
    };
    say_frames(&report, view);
    0
}

/// Plays the animation on show for `seconds` and reports how it went: the frame times, and how far each
/// moment's time on screen was from its own. The status is 0 when it played as it is timed, and did not stall.
async fn playing(window: &WindowHandle<Editor>, seconds: f32, cx: &mut gpui::AsyncApp) -> i32 {
    let started = Instant::now();
    let view = match window.update(cx, |editor, _, cx| {
        editor.play(cx);
        editor.start_timing(seconds, cx);
        editor.canvas_size(cx)
    }) {
        Ok(view) => view,
        Err(error) => {
            eprintln!("play: the window is gone: {error}");
            return 1;
        }
    };
    let Some(report) = timed(window, cx).await else {
        return 1;
    };
    let elapsed = started.elapsed().as_secs_f64();
    // Stopped where it stands, the play says how each moment kept its time.
    let play = window
        .update(cx, |editor, _, cx| {
            editor.pause(cx);
            editor.play_report()
        })
        .ok()
        .flatten();
    let Some(play) = play else {
        eprintln!("play: no moment's time ran out");
        return 1;
    };
    println!(
        "play: {} moments in {:.2} s, {:.1} a second; each stayed on screen within {:.2} ms of its time on average and {:.2} ms at most",
        play.moments,
        play.seconds,
        f64::from(play.moments as u32) / play.seconds.max(1e-9),
        play.mean_off_ms,
        play.most_off_ms
    );
    say_frames(&report, view);
    // Held to three things. The canvas's own work in a frame is not a tenth of a second: that would be the
    // editor's doing. The moments took the time that passed: counted from the moment before, they fall due
    // whether the task woke late or not, so a stretch where nothing moved is made up at once, and the
    // moments on screen add up to the time the animation played, the one cut short at the end aside. And
    // each kept its time, unless frames were stalled, which is the window's being covered and not the
    // editor's: a frame the compositor holds up holds the moment with it. That is warned of, as the pan's
    // frame times are, and the run passes.
    let a_moment = play.seconds * 1000.0 / play.moments as f64;
    let took_the_time = (play.seconds - elapsed).abs() <= a_moment / 1000.0 + elapsed * 0.1;
    let slow = report.work_max_ms >= 100.0;
    let kept_time = play.most_off_ms <= 50.0;
    if slow {
        println!(
            "play: FAIL: the canvas took {:.1} ms over one frame",
            report.work_max_ms
        );
    } else if !took_the_time {
        println!(
            "play: FAIL: the moments on screen add up to {:.2} s where {:.2} s passed",
            play.seconds, elapsed
        );
    } else if !kept_time && report.stalled == 0 {
        println!("play: FAIL: a moment kept its time by more than fifty milliseconds");
    } else {
        if report.stalled > 0 {
            println!(
                "play: PASS, though {} frames were held up, and a moment with them: how far each kept its time \
                 says nothing of the editor here",
                report.stalled
            );
        } else {
            println!("play: PASS");
        }
    }
    i32::from(slow || !took_the_time || (!kept_time && report.stalled == 0))
}

/// The X11 window behind a gpui window.
fn number(window: &Window) -> Result<u32, String> {
    let handle = HasWindowHandle::window_handle(window)
        .map_err(|error| format!("the window has no native handle: {error:?}"))?;
    match handle.as_raw() {
        RawWindowHandle::Xcb(xcb) => Ok(xcb.window.get()),
        RawWindowHandle::Xlib(xlib) => Ok(u32::try_from(xlib.window).unwrap_or(0)),
        other => Err(format!(
            "not an X11 window ({other:?}); start the editor with WAYLAND_DISPLAY unset"
        )),
    }
}

/// The window's pixels: its size, and blue, green, red and a pad byte for each pixel.
fn snapshot(window: u32) -> Result<(i32, i32, Vec<u8>), String> {
    use x11rb::{
        connection::Connection as _,
        protocol::xproto::{ConnectionExt as _, ImageFormat, ImageOrder},
    };
    let (conn, _) = x11rb::connect(None).map_err(|error| format!("X connection: {error}"))?;
    if conn.setup().image_byte_order != ImageOrder::LSB_FIRST {
        return Err("the X server sends pixels most significant byte first".into());
    }
    let geometry = conn
        .get_geometry(window)
        .map_err(|error| format!("get_geometry: {error}"))?
        .reply()
        .map_err(|error| format!("get_geometry reply: {error}"))?;
    let (width, height) = (i32::from(geometry.width), i32::from(geometry.height));
    let shot = conn
        .get_image(ImageFormat::Z_PIXMAP, window, 0, 0, geometry.width, geometry.height, u32::MAX)
        .map_err(|error| format!("get_image: {error}"))?
        .reply()
        .map_err(|error| format!("get_image reply: {error}"))?;
    if !matches!(shot.depth, 24 | 32) || shot.data.len() != (width * height * 4) as usize {
        return Err(format!(
            "depth {} with {} bytes, not {}",
            shot.depth,
            shot.data.len(),
            width * height * 4
        ));
    }
    Ok((width, height, shot.data))
}

fn write_png(path: &Path, width: i32, height: i32, bgrx: &[u8]) -> Result<(), String> {
    let rgb: Vec<u8> = bgrx
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect();
    image::save_buffer(path, &rgb, width as u32, height as u32, image::ColorType::Rgb8)
        .map_err(|error| format!("write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::{dimmed, shade};

    /// A picture of a window, as the window comes back: eight pixels of `edge` down either side and `middle`
    /// between them, blue, green, red and a pad byte for each.
    fn picture(width: i32, height: i32, edge: [u8; 3], middle: [u8; 3]) -> Vec<u8> {
        (0..height)
            .flat_map(|_| {
                (0..width).map(move |x| {
                    if x < 8 || x >= width - 8 {
                        edge
                    } else {
                        middle
                    }
                })
            })
            .flat_map(|bgr| [bgr[0], bgr[1], bgr[2], 0])
            .collect()
    }

    #[test]
    fn the_eye_weighs_green_more_than_red_and_red_more_than_blue() {
        assert_eq!(shade(&[0, 0, 255]), 76);
        assert_eq!(shade(&[0, 255, 0]), 150);
        assert_eq!(shade(&[255, 0, 0]), 28);
    }

    #[test]
    fn a_window_dimmed_along_its_edges_stands_under_a_scrim() {
        let white = [255, 255, 255];
        let black = [0, 0, 0];
        let stood = picture(1280, 800, white, black);
        // A third of the way to black, as the scrim takes a light window; the card between stays light.
        let asked = picture(1280, 800, [170, 170, 170], [248, 248, 248]);
        let (darker, lighter, sampled) = dimmed(&stood, &asked, 1280, 800);
        assert_eq!((darker, lighter), (sampled, 0));
        // Four pixels in from either edge, one every eight down.
        assert_eq!(sampled, 2 * (4..796).step_by(8).count());
    }

    #[test]
    fn the_window_as_it_stood_is_not_under_a_scrim() {
        let stood = picture(1280, 800, [255, 255, 255], [0, 0, 0]);
        // The same picture twice, as a window read before its question came on screen.
        assert_eq!(dimmed(&stood, &stood, 1280, 800), (0, 0, 198));
        // Changed between its edges only, as by something that is no scrim: a card, a toast.
        let changed = picture(1280, 800, [255, 255, 255], [255, 255, 255]);
        assert_eq!(dimmed(&stood, &changed, 1280, 800), (0, 0, 198));
        // A channel rounded by one is no dimming.
        let rounded = picture(1280, 800, [254, 254, 254], [0, 0, 0]);
        assert_eq!(dimmed(&stood, &rounded, 1280, 800), (0, 0, 198));
        // Lighter is not under a scrim either.
        let lit = picture(640, 400, [0, 0, 0], [0, 0, 0]);
        let lit_er = picture(640, 400, [60, 60, 60], [0, 0, 0]);
        assert_eq!(dimmed(&lit, &lit_er, 640, 400), (0, 98, 98));
    }
}
