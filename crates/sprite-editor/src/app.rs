//! The window's root: the shell around the canvas, and the ways a sheet gets opened.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use ely_core::{
    feedback::{Toast, ToastViewport, Toaster},
    forms::{InputEvent, TextInput},
    primitives::{FocusScope, Severity},
    shell::{ResizeBorder, TitleBar},
    theme::{ActiveTheme, TextSize, Theme},
};
use gpui::{
    AnyElement, App, Context, Decorations, Entity, ExternalPaths, FocusHandle, IntoElement,
    ParentElement, PathPromptOptions, Render, SharedString, Subscription, Task, Window, div,
    prelude::*,
};

use sprite_core::SheetImage;

use crate::{
    args::Args,
    canvas::{Canvas, Cursor, PerfReport, Start, Verify},
    i18n, keys::Open, panels, settings::Settings,
};

/// What the status bar shows.
pub struct Readout {
    /// The open sheet's file name.
    pub file: Option<SharedString>,
    /// The sheet's size in pixels.
    pub size: Option<(i32, i32)>,
    /// The sheet pixel under the cursor.
    pub cursor: Option<Cursor>,
    /// The zoom, in percent.
    pub percent: i32,
}

/// The window's root view.
pub struct Editor {
    /// The focus scope of the whole window.
    root: FocusHandle,
    canvas: Entity<Canvas>,
    toaster: Entity<Toaster>,
    /// The field a path can be typed into, for when the file dialog is no use.
    path_input: Entity<TextInput>,
    settings: Settings,
    /// The sheet on screen.
    path: Option<PathBuf>,
    /// The sheet being read.
    opening: Option<PathBuf>,
    /// The scale the first sheet is shown at, when the command line asks for one.
    start_scale: Option<f32>,
    /// Counts the requests to open a sheet, so a slow read cannot overwrite a later one.
    generation: u64,
    loading: Option<Task<()>>,
    /// Where the settings are written when they change; `None` keeps them in memory.
    settings_path: Option<PathBuf>,
    _subscriptions: Vec<Subscription>,
}

impl Editor {
    /// An editor that keeps its settings in `settings_path`.
    pub fn new(
        start: Args,
        settings: Settings,
        settings_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(start, settings, Some(settings_path), window, cx)
    }

    /// An editor for tests: its settings stay in memory and never reach a file.
    pub fn in_memory(start: Args, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(start, Settings::default(), None, window, cx)
    }

    fn build(
        start: Args,
        settings: Settings,
        settings_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let root = cx.focus_handle();
        window.focus(&root, cx);
        let canvas = cx.new(Canvas::new);
        let toaster = cx.new(|_| Toaster::default());
        let path_input = cx.new(|cx| {
            TextInput::new(window, cx).placeholder_key("welcome.path_placeholder")
        });
        let subscriptions = vec![
            // Follow the system's light and dark. A desktop may also hand the title bar over
            // while the window is up, so the shell is laid out again.
            cx.observe_window_appearance(window, |_, window, cx| {
                Theme::set_mode(window.appearance().into(), cx);
                cx.notify();
            }),
            cx.subscribe(&canvas, |_, _, _: &crate::canvas::CanvasEvent, cx| cx.notify()),
            cx.subscribe(&path_input, |this, _, event: &InputEvent, cx| {
                if *event == InputEvent::Submit {
                    let typed = this.path_input.read(cx).text().to_string();
                    this.open_typed(typed, cx);
                }
            }),
        ];
        let mut editor = Self {
            root,
            canvas,
            toaster,
            path_input,
            settings,
            path: None,
            opening: None,
            start_scale: start.scale,
            generation: 0,
            loading: None,
            settings_path,
            _subscriptions: subscriptions,
        };
        if let Some(path) = &start.path {
            editor.open_path(path.clone(), cx);
        }
        editor
    }

    /// The canvas, which shows the sheet.
    pub fn canvas(&self) -> &Entity<Canvas> {
        &self.canvas
    }

    /// The toaster that reports failures.
    pub fn toaster(&self) -> &Entity<Toaster> {
        &self.toaster
    }

    /// The settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Writes the settings to their file, when this editor keeps one; a failure is logged.
    fn save_settings(&self) {
        let Some(path) = &self.settings_path else {
            return;
        };
        if let Err(error) = self.settings.save_to(path) {
            log::warn!("settings: could not save to {}: {error:#}", path.display());
        }
    }

    pub(crate) fn has_image(&self, cx: &App) -> bool {
        self.canvas.read(cx).has_image()
    }

    pub(crate) fn zoom_percent(&self, cx: &App) -> SharedString {
        format!("{}%", self.canvas.read(cx).percent()).into()
    }

    pub(crate) fn zoom(&mut self, up: bool, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.zoom(up, None, cx));
    }

    pub(crate) fn actual_size(&mut self, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.actual_size(cx));
    }

    pub(crate) fn fit(&mut self, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.fit(cx));
    }

    pub(crate) fn path_input(&self) -> &Entity<TextInput> {
        &self.path_input
    }

    pub(crate) fn readout(&self, cx: &App) -> Readout {
        let canvas = self.canvas.read(cx);
        Readout {
            file: self
                .path
                .as_ref()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned().into()),
            size: canvas
                .image()
                .map(|image| (image.w, image.h)),
            cursor: canvas.hover(),
            percent: canvas.percent(),
        }
    }

    pub fn is_settled(&self, cx: &App) -> bool {
        self.canvas.read(cx).is_settled(cx)
    }

    /// The canvas's size in device pixels.
    pub fn canvas_size(&self, cx: &App) -> (f32, f32) {
        self.canvas.read(cx).view_size()
    }

    pub fn start_perf(&mut self, seconds: f32, cx: &mut Context<Self>) {
        self.canvas.update(cx, |canvas, cx| canvas.start_perf(seconds, cx));
    }

    pub fn perf_report(&self, cx: &App) -> Option<PerfReport> {
        self.canvas.read(cx).perf_report().cloned()
    }

    pub fn verify(&self, shot: &[u8], width: i32, height: i32, cx: &App) -> Option<Verify> {
        self.canvas.read(cx).verify(shot, width, height)
    }

    pub fn toggle_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        i18n::toggle(cx);
        self.settings.locale = Some(i18n::locale(cx).to_string());
        self.save_settings();
        window.set_window_title(&i18n::text(cx, "app.title"));
        cx.notify();
    }

    /// Opens the file dialog and opens what it picks.
    pub(crate) fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(i18n::text(cx, "toolbar.open")),
        });
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => Some(paths),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    log::error!("open: the file dialog failed: {error:#}");
                    let _ = this.update(cx, |editor, cx| {
                        editor.toast(
                            i18n::text_with(cx, "error.dialog_failed", &[("message", &format!("{error:#}"))]),
                            cx,
                        )
                    });
                    None
                }
                Err(error) => {
                    log::error!("open: the file dialog was dropped: {error}");
                    None
                }
            };
            if let Some(paths) = picked {
                let _ = cx.update(|window, cx| this.update(cx, |editor, cx| editor.open_picked(paths, window, cx)));
            }
        }));
    }

    fn open_action(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_open(window, cx);
    }

    /// Opens the first file among `paths`: what a drop or the dialog brings.
    fn open_picked(&mut self, paths: Vec<PathBuf>, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = paths.into_iter().find(|path| path.is_file()) {
            self.open_path(path, cx);
        }
    }

    /// Opens the path typed into the welcome page's field.
    pub fn open_typed(&mut self, typed: String, cx: &mut Context<Self>) {
        let typed = typed.trim().trim_matches('"');
        if typed.is_empty() {
            return;
        }
        let mut path = PathBuf::from(typed);
        if let Ok(home) = std::env::var("HOME") {
            if let Ok(rest) = path.strip_prefix("~") {
                path = Path::new(&home).join(rest);
            }
        }
        if !path.is_file() {
            self.toast(
                i18n::text_with(cx, "error.not_found", &[("path", &path.display().to_string())]),
                cx,
            );
            return;
        }
        self.open_path(path, cx);
    }

    /// Reads `path` on a background thread and shows it.
    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let started = Instant::now();
        log::info!("open: reading {}", path.display());
        self.opening = Some(path.clone());
        let loader = cx.background_spawn(async move { SheetImage::load(&path) });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let sheet = loader.await;
            let _ = this.update(cx, |editor, cx| editor.shown(sheet, generation, started, cx));
        }));
    }

    fn shown(
        &mut self,
        sheet: anyhow::Result<SheetImage>,
        generation: u64,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.loading = None;
        let opening = self.opening.take().unwrap_or_default();
        match sheet {
            Ok(sheet) => {
                log::info!(
                    "open: {} decoded in {} ms",
                    opening.display(),
                    started.elapsed().as_millis()
                );
                self.settings.last_dir = opening.parent().map(Path::to_path_buf);
                self.save_settings();
                self.path = Some(opening);
                let start = self.start_scale.map_or(Start::Fit, Start::Scale);
                // The zoom keys are the canvas's, so it takes the keyboard.
                self.canvas.update(cx, |canvas, cx| {
                    canvas.show(sheet, start, cx);
                    canvas.ask_for_focus();
                });
                cx.notify();
            }
            Err(error) => {
                log::error!("open: {}: {error:#}", opening.display());
                self.toast(
                    i18n::text_with(cx, "error.open_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    fn toast(&mut self, message: SharedString, cx: &mut Context<Self>) {
        self.toaster.update(cx, |toaster, cx| {
            toaster.push(Toast::new(message).severity(Severity::Danger), cx);
        });
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.root.clone();
        let toaster = self.toaster.clone();
        let (has_image, zoom) = (self.has_image(cx), self.zoom_percent(cx));
        let readout = self.readout(cx);
        let path_input = self.path_input().clone();
        let body: AnyElement = if has_image {
            self.canvas.clone().into_any_element()
        } else {
            panels::welcome::view(&path_input, cx).into_any_element()
        };
        let theme = cx.theme();
        // GNOME's desktop, among others, draws no title bar and leaves it to the app: it brings
        // the window's buttons, and its empty space drags the window. Where the system draws its
        // own there is nothing to add.
        let title_bar = matches!(window.window_decorations(), Decorations::Client { .. }).then(|| {
            TitleBar::new("title-bar").title(i18n::text(cx, "app.title"))
        });

        div()
            .size_full()
            .on_action(cx.listener(Self::open_action))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.open_picked(paths.paths().to_vec(), window, cx)
            }))
            // On such a desktop the edges to resize by, the rounded corner and the shadow are
            // the app's too; where the system decorates, this is a plain box.
            .child(
                ResizeBorder::new().child(
                    FocusScope::new(&root)
                        .root()
                        .size_full()
                        .flex()
                        .flex_col()
                        .bg(theme.colors.bg)
                        .text_color(theme.colors.fg)
                        .font_family(theme.font_family.clone())
                        .text_size(theme.text_size(TextSize::Base))
                        .children(title_bar)
                        .child(panels::toolbar::view(has_image, zoom, cx))
                        .child(div().flex_1().min_h_0().child(body))
                        .child(panels::status_bar::view(&readout, cx)),
                ),
            )
            .child(ToastViewport::new("toasts", &toaster))
    }
}
