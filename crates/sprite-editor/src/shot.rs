//! Reading the window back on Linux, for the screenshot check and the frame-time run.
//!
//! A Wayland client cannot read its own window, so both run through XWayland: start
//! the editor with `WAYLAND_DISPLAY` unset.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use std::path::PathBuf;

use gpui::{App, Window, WindowHandle};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use sprite_core::{Rect, SheetImage, Viewport};
use crate::{
    app::Editor,
    args::Args,
    canvas::{PerfReport, Verify},
};

/// How long to wait for the sheet to come on screen.
const PATIENCE: Duration = Duration::from_secs(20);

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
        if let Some(path) = &args.gif {
            code |= gif_check(&window, path, cx).await;
        }
        if let Some(path) = &args.shot {
            // An animation is held against each of its moments in turn; anything else, against the one picture.
            if args.animate && args.verify {
                code |= moments(&window, path, cx).await;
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

/// Waits until the canvas has taken the animation on show as the document has it, and two frames more have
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
                editor.shows_stage(cx).then_some(editor.paints(cx))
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
    let Some((width, height, bgrx)) = capture(window, cx).await else {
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
