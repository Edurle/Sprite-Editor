//! Starts the sprite editor.

use ely_core::Assets;
use gpui::{prelude::*, App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use sprite_editor::{args, i18n, keys, settings};

fn main() {
    let args = args::Args::parse().unwrap_or_else(|error| {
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
            if args.shot.is_some() || args.perf.is_some() {
                sprite_editor::shot::run(window, args.clone(), cx);
            }
            cx.activate(true);
        });
}
