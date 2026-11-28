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
use sprite_core::SheetImage;
use crate::{app::Editor, args::Args, canvas::Verify};

/// How long to wait for the sheet to come on screen.
const PATIENCE: Duration = Duration::from_secs(20);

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
        if let Some(path) = &args.shot {
            code |= screenshot(&window, path, args.verify, painted.as_deref(), cx).await;
        }
        if let Some(seconds) = args.perf {
            code |= frame_times(&window, seconds, cx).await;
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

/// Reads the window into `path`, and compares it with the sheet, or with the frame saved to `painted`, when
/// asked. The status is 0 when all is well.
async fn screenshot(
    window: &WindowHandle<Editor>,
    path: &Path,
    verify: bool,
    painted: Option<&Path>,
    cx: &mut gpui::AsyncApp,
) -> i32 {
    // Let the frame that drew the last tiles reach the screen.
    let _ = cx
        .background_executor()
        .timer(Duration::from_millis(300))
        .await;
    let number = match window.update(cx, |_, window, _| number(window)) {
        Ok(Ok(number)) => number,
        Ok(Err(error)) => {
            eprintln!("shot: {error}");
            return 1;
        }
        Err(error) => {
            eprintln!("shot: the window is gone: {error}");
            return 1;
        }
    };
    let (width, height, bgrx) = match snapshot(number) {
        Ok(shot) => shot,
        Err(error) => {
            eprintln!("shot: {error}");
            return 1;
        }
    };
    if let Err(error) = write_png(path, width, height, &bgrx) {
        eprintln!("shot: {error}");
        return 1;
    }
    println!("shot: {width}x{height} written to {}", path.display());
    if !verify {
        return 0;
    }
    // The check reads red, green, blue; the window came back blue, green, red.
    let rgba: Vec<u8> = bgrx
        .chunks_exact(4)
        .flat_map(|p| [p[2], p[1], p[0], 255])
        .collect();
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

/// Pans the sheet for `seconds` and prints how long each frame took. The status is 0 when the pan ran.
async fn frame_times(window: &WindowHandle<Editor>, seconds: f32, cx: &mut gpui::AsyncApp) -> i32 {
    let view = match window.update(cx, |editor, _, cx| {
        editor.start_perf(seconds, cx);
        editor.canvas_size(cx)
    }) {
        Ok(view) => view,
        Err(error) => {
            eprintln!("perf: the window is gone: {error}");
            return 1;
        }
    };
    let deadline = Instant::now() + PATIENCE;
    loop {
        let report = window
            .read_with(cx, |editor, cx| editor.perf_report(cx))
            .unwrap_or(None);
        if let Some(report) = report {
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
            return 0;
        }
        if Instant::now() >= deadline {
            eprintln!("perf: the pan did not finish in time");
            return 1;
        }
        let _ = cx.background_executor().timer(Duration::from_millis(100)).await;
    }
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
