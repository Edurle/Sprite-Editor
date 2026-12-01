//! Starts the sprite editor.

use std::time::Instant;

use ely_core::Assets;
use gpui::{prelude::*, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use sprite_editor::{args, i18n, keys, pack, settings, slice};

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    // The subcommand needs no display, so it runs before the editor starts a graphical session.
    if words.first().is_some_and(|word| word == "slice") {
        let args = args::SliceArgs::from(words.into_iter().skip(1)).unwrap_or_else(|error| {
            eprintln!("{error:#}\n\n{}", args::SliceArgs::USAGE);
            std::process::exit(2);
        });
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
        let started = Instant::now();
        match slice::run(&args) {
            Ok(sliced) => slice::report(&sliced, started),
            Err(error) => {
                eprintln!("sprite-editor: {error:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    // So does packing, which needs what the first subcommand reads: a sheet or a project.
    if words.first().is_some_and(|word| word == "pack") {
        let args = args::PackArgs::from(words.into_iter().skip(1)).unwrap_or_else(|error| {
            eprintln!("{error:#}\n\n{}", args::PackArgs::USAGE);
            std::process::exit(2);
        });
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
        let started = Instant::now();
        match pack::run(&args) {
            Ok(packed) => pack::report(&packed, started),
            Err(error) => {
                eprintln!("sprite-editor: {error:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    let args = args::Args::from(words).unwrap_or_else(|error| {
        eprintln!("{}\n\n{}", error, args::Args::USAGE);
        std::process::exit(2);
    });
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let settings = settings::Settings::load();
    let (width, height) = args.size.or(settings.window).unwrap_or((1280.0, 800.0));
    let start = args.clone();
    let locale = settings.locale.clone();

    gpui_platform::application()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            if let Err(error) = ely_core::init(cx) {
                log::error!("ely: {error:#}");
                std::process::exit(1);
            }
            i18n::install(cx, locale.as_deref());
            // The first frame wears the system's appearance.
            ely_core::theme::Theme::set_mode_now(cx.window_appearance().into(), cx);
            keys::bind(cx);

            let bounds = Bounds::centered(None, size(px(width), px(height)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(640.0), px(420.0))),
                titlebar: Some(TitlebarOptions {
                    title: Some(i18n::text(cx, "app.title")),
                    ..Default::default()
                }),
                app_id: Some("sprite-editor".into()),
                // Draw at the display's pace whether or not the window is the active one.
                inactive_frame_interval: None,
                ..Default::default()
            };
            let window = cx.open_window(options, |window, cx| {
                cx.new(|cx| {
                    sprite_editor::app::Editor::new(
                        start.clone(),
                        settings.clone(),
                        settings::path(),
                        window,
                        cx,
                    )
                })
            });
            let window = match window {
                Ok(window) => window,
                Err(error) => {
                    log::error!("window: {error:#}");
                    std::process::exit(1);
                }
            };
            #[cfg(target_os = "linux")]
            if args.shot.is_some() || args.perf.is_some() || args.generate || args.split {
                sprite_editor::shot::run(window, args.clone(), cx);
            }
            cx.activate(true);
        });
}
