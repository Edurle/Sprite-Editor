//! The canvas: the sheet drawn as tiles with the slices drawn over them, with zoom, pan, tools, and a readout of
//! the pixel under the cursor.

mod cache;
mod check;
mod overlay;

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use ely_core::theme::ActiveTheme;
use gpui::{
    prelude::*,
    App, Bounds, Context, Corners, CursorStyle, DispatchPhase, DragMoveEvent, Entity, EntityId,
    EventEmitter, FocusHandle, Font, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent,
    MouseExitEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render,
    ScrollEvent, ShapedLine, Window, black, canvas, div, font, point, px, size, white,
};
use sprite_core::{Document, Rect, SheetImage, Viewport, tiles, viewport};

pub use check::Verify;

use crate::keys::{self, ZoomActual, ZoomFit, ZoomIn, ZoomOut};

/// Room around a fitted sheet, in device pixels.
const MARGIN: f32 = 24.0;

/// Trackpad scrolling that adds up to one zoom step, in points.
const SCROLL_STEP: f32 = 50.0;

/// What the canvas tells its owner.
pub enum CanvasEvent {
    /// The sheet pixel under the cursor changed.
    Hover(Option<Cursor>),
}

/// A sheet pixel and its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub x: i32,
    pub y: i32,
    /// Blue, green, red, alpha.
    pub bgra: [u8; 4],
}

/// How a sheet is first placed on the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Start {
    /// Fit it to the canvas.
    Fit,
    /// Show it at this scale, device pixels per sheet pixel, centred.
    Scale(f32),
}

/// What the pointer does on the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// Selects slices and moves them; on the paper it pans the sheet.
    #[default]
    Select,
    /// Draws a new slice.
    New,
    /// Reads the colour of the pixel under the pointer.
    Eyedropper,
}

/// How the editor wants the canvas to look and act.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub tool: Tool,
    /// Show the key colour and the paper inside the frames the way export writes them: transparent.
    pub preview: bool,
    /// Mark the regions the slicer left out as too small to be a frame.
    pub show_ignored: bool,
    /// Draw the slices over the sheet. Off for the screenshot check, which reads the sheet's own pixels.
    pub overlay: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tool: Tool::Select,
            preview: false,
            show_ignored: false,
            overlay: true,
        }
    }
}

/// The frame times of an automatic pan.
#[derive(Clone, Debug, PartialEq)]
pub struct PerfReport {
    pub frames: usize,
    pub seconds: f64,
    pub mean_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    /// The canvas's own work per frame, from laying its tiles out to having painted them: mean, 95th percentile and maximum, in milliseconds. What is left of a frame is waiting for the display.
    pub work_mean_ms: f64,
    pub work_p95_ms: f64,
    pub work_max_ms: f64,
    /// The canvas's size, in device pixels.
    pub view: (f32, f32),
}

/// What a pan drag carries: the canvas that started it.
#[derive(Clone)]
struct Pan {
    owner: EntityId,
}

/// A pan drag draws nothing.
struct Ghost;

impl Render for Ghost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// An automatic pan while the frame times are measured.
struct Perf {
    start: Instant,
    until: Instant,
    base: Viewport,
    /// How far up and down the sheet travels, in device pixels.
    swing: f32,
    last: Option<Instant>,
    gaps: Vec<Duration>,
    /// The canvas's own work in each frame.
    work: Vec<Duration>,
}

/// A tile with its place in the window, in points.
struct Painted {
    image: Arc<gpui::RenderImage>,
    bounds: Bounds<Pixels>,
}

/// The slices as the overlay draws them, read once while a frame is laid out.
struct Drawn {
    slices: Vec<Rect>,
    selection: Vec<usize>,
    /// The regions too small to be frames, when they are to be marked.
    ignored: Vec<Rect>,
    /// The slice under the pointer, if any.
    hovered: Option<usize>,
    /// The slice being drawn with the new-slice tool.
    live: Option<Rect>,
    /// The part of the sheet the canvas shows.
    seen: Rect,
}

/// What one frame paints, and where: its tiles, the slices over them, and how the sheet stood.
struct Frame {
    tiles: Vec<Painted>,
    /// `None` when the sheet is drawn bare, for the screenshot check.
    drawn: Option<Drawn>,
    viewport: Viewport,
    scale_factor: f32,
}

/// The sheet on screen.
pub struct Canvas {
    focus: FocusHandle,
    image: Option<Arc<SheetImage>>,
    viewport: Viewport,
    /// How the next view size places the sheet; set until the canvas has a size.
    place: Option<Start>,
    /// Keep fitting the sheet while the canvas resizes, until the user zooms or pans.
    fitting: bool,
    /// The canvas's size, in device pixels.
    view: (f32, f32),
    /// The canvas's top-left corner in the window, in device pixels.
    origin: (f32, f32),
    /// Device pixels per point.
    scale_factor: f32,
    store: Entity<cache::TileStore>,
    hover: Option<Cursor>,
    /// A left-button drag under way, and where its pointer was.
    drag: Option<Point<Pixels>>,
    /// A middle-button drag under way, and where its pointer was.
    middle: Option<Point<Pixels>>,
    /// Trackpad scrolling since the last zoom step, in points.
    scroll: f32,
    perf: Option<Perf>,
    perf_report: Option<PerfReport>,
    /// Whether the sheet was last drawn whole.
    settled: bool,
    /// When the current sheet arrived, to log how long it took to come on screen.
    arrived: Option<Instant>,
    /// Take the keyboard at the next render.
    wants_focus: bool,
    /// The open sheet's slices.
    doc: Entity<Document>,
    /// What the editor asked of the canvas.
    options: Options,
    /// The part of the sheet whose slices changed since its tiles were cut.
    stale: Rect,
    /// How export makes the slices transparent, worked out again whenever they change.
    transparency: Option<Arc<tiles::Preview>>,
    /// The slice under the pointer, if any.
    hover_slice: Option<usize>,
    /// The slice being drawn with the new-slice tool, as it stands so far.
    live: Option<Rect>,
    /// The slices' numbers, shaped once each and kept until the slices change.
    labels: HashMap<usize, ShapedLine>,
}

impl EventEmitter<CanvasEvent> for Canvas {}

impl Canvas {
    /// A canvas showing the slices of `doc`.
    pub fn new(doc: Entity<Document>, cx: &mut Context<Self>) -> Self {
        cx.observe(&doc, |this, _, cx| this.slices_changed(cx)).detach();
        Self {
            focus: cx.focus_handle(),
            image: None,
            viewport: Viewport::new(0.0, 0.0, 1.0),
            place: None,
            fitting: false,
            view: (0.0, 0.0),
            origin: (0.0, 0.0),
            scale_factor: 1.0,
            store: cx.new(|_| cache::TileStore::default()),
            hover: None,
            drag: None,
            middle: None,
            scroll: 0.0,
            perf: None,
            perf_report: None,
            settled: false,
            arrived: None,
            wants_focus: false,
            doc,
            options: Options::default(),
            stale: Rect::default(),
            transparency: None,
            hover_slice: None,
            live: None,
            labels: HashMap::new(),
        }
    }

    /// Shows `image`, placed by `start` once the canvas has a size.
    pub fn show(&mut self, image: Arc<SheetImage>, start: Start, cx: &mut Context<Self>) {
        self.fitting = start == Start::Fit;
        self.place = Some(start);
        self.hover = None;
        self.hover_slice = None;
        self.live = None;
        self.settled = false;
        self.arrived = Some(Instant::now());
        self.image = Some(image);
        self.labels.clear();
        self.transparency = None;
        self.stale = Rect::default();
        cx.notify();
    }

    /// What the editor asked of the canvas.
    pub fn options(&self) -> Options {
        self.options
    }

    /// Takes what the editor asks of the canvas. Turning the preview on or off cuts every tile again.
    pub fn set_options(&mut self, options: Options, cx: &mut Context<Self>) {
        if self.options != options {
            self.options = options;
            cx.notify();
        }
    }

    /// The slice under the pointer, if any.
    pub fn hover_slice(&self) -> Option<usize> {
        self.hover_slice
    }

    /// The slices changed: what they show may have, and their numbers may be other ones.
    fn slices_changed(&mut self, cx: &mut Context<Self>) {
        self.stale = self.stale.union(self.doc.read(cx).dirty);
        self.transparency = None;
        self.labels.clear();
        cx.notify();
    }

    /// How export makes the slices transparent, worked out again when they changed.
    fn transparency(&mut self, cx: &mut Context<Self>) -> Arc<tiles::Preview> {
        if self.transparency.is_none() {
            let transparency = tiles::Preview::of(self.doc.read(cx));
            self.transparency = Some(Arc::new(transparency));
        }
        self.transparency.clone().expect("set just above")
    }

    /// The numbers of the slices at `indices`, shaping those not shaped yet.
    fn labels(
        &mut self,
        indices: &[usize],
        window: &mut Window,
        font: &Font,
        colour: Hsla,
    ) -> HashMap<usize, ShapedLine> {
        for &index in indices {
            self.labels.entry(index).or_insert_with_key(|index| {
                let text = format!("{:04}", index + 1);
                let run = gpui::TextRun {
                    len: text.len(),
                    font: font.clone(),
                    color: colour,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                window
                    .text_system()
                    .shape_line(text.into(), overlay::NUMBER_SIZE, &[run], None)
            });
        }
        self.labels.clone()
    }

    /// Takes the sheet away, leaving an empty canvas.
    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.image = None;
        self.hover = None;
        self.store.update(cx, |store, _| store.clear(window));
        cx.notify();
    }

    pub fn image(&self) -> Option<&Arc<SheetImage>> {
        self.image.as_ref()
    }

    pub fn has_image(&self) -> bool {
        self.image.is_some()
    }

    pub fn hover(&self) -> Option<Cursor> {
        self.hover
    }

    /// Whether a drag is panning the sheet, which the cursor shows as a closed hand.
    pub fn is_panning(&self) -> bool {
        self.drag.is_some() || self.middle.is_some()
    }

    pub fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The canvas's size, in device pixels.
    pub fn view_size(&self) -> (f32, f32) {
        self.view
    }

    /// The canvas's size, in points.
    pub fn view_points(&self) -> (f32, f32) {
        (self.view.0 / self.scale_factor, self.view.1 / self.scale_factor)
    }

    /// The canvas's top-left corner in the window, in points.
    pub fn origin_points(&self) -> Point<Pixels> {
        point(
            px(self.origin.0 / self.scale_factor),
            px(self.origin.1 / self.scale_factor),
        )
    }

    /// Device pixels per point in the window.
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Hands the keyboard to the canvas when it next renders.
    pub fn ask_for_focus(&mut self) {
        self.wants_focus = true;
    }

    /// The zoom the user sees: sheet pixels per point, in percent.
    pub fn percent(&self) -> i32 {
        (self.viewport.scale / self.scale_factor * 100.0).round() as i32
    }

    /// Whether the sheet is on screen whole: placed, and every tile it needs drawn.
    pub fn is_settled(&self, cx: &App) -> bool {
        self.image.is_some() && self.place.is_none() && self.pending(cx) == 0
    }

    /// Gives the canvas the keyboard.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
    }

    /// Zooms one step up or down, about the centre unless `anchor` names a point in the window.
    pub fn zoom(&mut self, up: bool, anchor: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        if self.image.is_none() {
            return;
        }
        let Some(scale) = viewport::step_from(self.viewport.scale, up) else {
            return;
        };
        let anchor = anchor
            .map(|at| self.to_canvas(at))
            .unwrap_or_else(|| (self.view.0 / 2.0, self.view.1 / 2.0));
        self.zoom_to(scale, anchor, cx);
    }

    /// Shows one sheet pixel per point.
    pub fn actual_size(&mut self, cx: &mut Context<Self>) {
        self.zoom_to(self.scale_factor, (self.view.0 / 2.0, self.view.1 / 2.0), cx);
    }

    /// Fits the sheet to the canvas, and keeps it fitted while the canvas resizes.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.fitting = true;
        self.viewport = self.fitted();
        cx.notify();
    }

    /// Pans the sheet up and down for `seconds`, measuring the time between frames.
    pub fn start_perf(&mut self, seconds: f32, cx: &mut Context<Self>) {
        let sheet_h = self
            .image
            .as_ref()
            .map_or(0.0, |image| image.h as f32 * self.viewport.scale);
        let swing = ((sheet_h - self.view.1) / 2.0).abs().max(120.0);
        self.perf = Some(Perf {
            start: Instant::now(),
            until: Instant::now() + Duration::from_secs_f32(seconds.max(0.0)),
            base: self.viewport,
            swing,
            last: None,
            gaps: Vec::new(),
            work: Vec::new(),
        });
        log::info!("perf: panning {swing} device pixels for {seconds} s");
        cx.notify();
    }

    /// The frame times of the last automatic pan, once it has run.
    pub fn perf_report(&self) -> Option<&PerfReport> {
        self.perf_report.as_ref()
    }

    /// Compares a capture of the window with the sheet; see [`check::against_sheet`].
    pub fn verify(&self, shot: &[u8], width: i32, height: i32) -> Option<Verify> {
        check::against_sheet(
            self.image.as_ref()?,
            self.viewport,
            self.view,
            self.origin,
            shot,
            width,
            height,
        )
    }

    fn zoom_to(&mut self, scale: f32, anchor: (f32, f32), cx: &mut Context<Self>) {
        let factor = scale / self.viewport.scale;
        self.viewport = self.viewport.zoomed(factor, anchor).snapped();
        self.viewport.scale = scale;
        self.fitting = false;
        cx.notify();
    }

    fn fitted(&self) -> Viewport {
        let Some(image) = &self.image else {
            return self.viewport;
        };
        // A fitted sheet is never enlarged past one sheet pixel per point.
        Viewport::fitted(
            self.view.0,
            self.view.1,
            image.w as f32,
            image.h as f32,
            MARGIN,
            self.scale_factor,
        )
    }

    fn centred(&self, scale: f32) -> Viewport {
        let Some(image) = &self.image else {
            return self.viewport;
        };
        Viewport::centred(
            self.view.0,
            self.view.1,
            image.w as f32,
            image.h as f32,
            scale,
        )
    }

    /// Tiles the view still needs.
    fn pending(&self, cx: &App) -> usize {
        cx.read_entity(&self.store, |store, _| store.pending)
    }

    /// A window point as canvas device pixels.
    fn to_canvas(&self, at: Point<Pixels>) -> (f32, f32) {
        (
            f32::from(at.x) * self.scale_factor - self.origin.0,
            f32::from(at.y) * self.scale_factor - self.origin.1,
        )
    }

    /// The sheet pixel under a canvas point, in device pixels.
    fn sheet_pixel(&self, cx: f32, cy: f32) -> Option<Cursor> {
        let image = self.image.as_ref()?;
        let (sx, sy) = self.viewport.to_sheet(cx, cy);
        if sx < 0.0 || sy < 0.0 || sx >= image.w as f32 || sy >= image.h as f32 {
            return None;
        }
        let (x, y) = (sx as i32, sy as i32);
        Some(Cursor {
            x,
            y,
            bgra: image.pixel(x, y)?,
        })
    }

    fn pan_by(&mut self, dx: Pixels, dy: Pixels, cx: &mut Context<Self>) {
        self.viewport = self
            .viewport
            .panned(
                f32::from(dx) * self.scale_factor,
                f32::from(dy) * self.scale_factor,
            )
            .snapped();
        self.fitting = false;
        cx.notify();
    }

    /// Called from the canvas's prepaint with its size in device pixels and the window's scale factor.
    fn view_resized(&mut self, view: (f32, f32), scale_factor: f32, cx: &mut Context<Self>) {
        self.scale_factor = scale_factor;
        if self.view == view {
            return;
        }
        self.view = view;
        match self.place.take() {
            Some(Start::Fit) => self.viewport = self.fitted(),
            Some(Start::Scale(scale)) => self.viewport = self.centred(scale),
            None if self.fitting => self.viewport = self.fitted(),
            None => {}
        }
        cx.notify();
    }

    /// Each frame's share of an automatic pan; called from the canvas's prepaint.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(perf) = &mut self.perf else {
            return;
        };
        let now = Instant::now();
        if let Some(last) = perf.last.replace(now) {
            perf.gaps.push(now - last);
        }
        // Up and back down every four seconds.
        let t = now.duration_since(perf.start).as_secs_f32();
        self.viewport.y =
            (perf.base.y + perf.swing * (t * std::f32::consts::FRAC_PI_2).sin()).round();
        if now >= perf.until {
            let perf = self.perf.take().expect("a pan is under way");
            self.viewport = perf.base;
            self.perf_report = Some(PerfReport::new(perf.gaps, perf.work, self.view));
            cx.notify();
        }
    }

    /// Called once a frame's tiles are painted, to tell when a sheet first comes on screen whole.
    fn painted(&mut self, cx: &mut Context<Self>) {
        let whole = self.is_settled(cx);
        if whole && !self.settled {
            if let Some(arrived) = self.arrived.take() {
                log::info!(
                    "canvas: the sheet is whole on screen {} ms after it arrived",
                    arrived.elapsed().as_millis()
                );
            }
        }
        self.settled = whole;
    }

    /// Records the canvas's work in the frame just painted.
    fn worked(&mut self, spent: Duration) {
        if let Some(perf) = &mut self.perf {
            perf.work.push(spent);
        }
    }

    /// Whether another frame is owed: tiles are still to draw, or a pan is being measured.
    fn wants_frame(&self, cx: &App) -> bool {
        self.perf.is_some() || self.pending(cx) > 0
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let at = event.position;
        // Only a middle button that went down on the canvas pans: the pointer moving over
        // the canvas with nothing held must not start a drag.
        if let Some(last) = self.middle {
            self.middle = Some(at);
            self.pan_by(at.x - last.x, at.y - last.y, cx);
        }
        let (cxp, cyp) = self.to_canvas(at);
        let hover = self.sheet_pixel(cxp, cyp);
        if hover != self.hover {
            self.hover = hover;
            cx.emit(CanvasEvent::Hover(hover));
        }
    }

    fn mouse_exit(&mut self, _: &MouseExitEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.hover.take().is_some() {
            cx.emit(CanvasEvent::Hover(None));
        }
    }

    fn middle_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.middle = Some(event.position);
        cx.notify();
    }

    /// A button was let go, wherever in the window that was: the drag it was making ends.
    fn released(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let ended = match event.button {
            MouseButton::Left => self.drag.take(),
            MouseButton::Middle => self.middle.take(),
            _ => None,
        };
        if ended.is_some() {
            cx.notify();
        }
    }

    /// A drag move reaches the canvas from anywhere in the window, so the sheet follows the
    /// pointer over the toolbar too.
    fn drag_move(&mut self, event: &DragMoveEvent<Pan>, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.entity_id();
        if event.drag(cx).owner != me {
            return;
        }
        let at = event.event.position;
        // The drag starts here: nothing moves until the pointer does.
        if let Some(last) = self.drag.replace(at) {
            self.pan_by(at.x - last.x, at.y - last.y, cx);
        } else {
            // A drag keeps the cursor its element wore when it began, the open hand.
            cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
        }
    }

    fn scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let delta = event.delta.pixel_delta(window.line_height());
        // A wheel is one step per notch; a trackpad adds up to a step. Scrolling up zooms in.
        let steps = if event.delta.precise() {
            self.scroll -= f32::from(delta.y);
            let steps = (self.scroll / SCROLL_STEP).trunc() as i32;
            self.scroll -= steps as f32 * SCROLL_STEP;
            steps
        } else if delta.y < px(0.0) {
            1
        } else if delta.y > px(0.0) {
            -1
        } else {
            0
        };
        for _ in 0..steps.abs() {
            self.zoom(steps > 0, Some(event.position), cx);
        }
    }
}

impl PerfReport {
    fn new(mut gaps: Vec<Duration>, work: Vec<Duration>, view: (f32, f32)) -> Self {
        let frames = gaps.len();
        let seconds = gaps.iter().sum::<Duration>().as_secs_f64();
        let mean = |spans: &[Duration]| {
            let total = spans.iter().sum::<Duration>().as_secs_f64();
            if spans.is_empty() {
                0.0
            } else {
                total * 1000.0 / spans.len() as f64
            }
        };
        // A span's mean, 95th percentile and maximum, in milliseconds.
        let stats = |spans: &mut Vec<Duration>| {
            spans.sort();
            let at = |i: usize| {
                spans
                    .get(i)
                    .map_or(0.0, |span| span.as_secs_f64() * 1000.0)
            };
            (mean(spans), at(spans.len() * 95 / 100), at(spans.len().saturating_sub(1)))
        };
        let (work_mean_ms, work_p95_ms, work_max_ms) = stats(&mut work.clone());
        Self {
            frames,
            seconds,
            mean_ms: mean(&gaps),
            p95_ms: stats(&mut gaps.clone()).1,
            max_ms: stats(&mut gaps).2,
            work_mean_ms,
            work_p95_ms,
            work_max_ms,
            view,
        }
    }

    /// Frames per second over the pan.
    pub fn fps(&self) -> f64 {
        if self.seconds > 0.0 {
            self.frames as f64 / self.seconds
        } else {
            0.0
        }
    }
}

impl Render for Canvas {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.wants_focus) {
            self.focus.focus(window, cx);
        }
        let theme = cx.theme();
        let this = cx.entity();
        let store = self.store.clone();
        let focus = self.focus.clone();
        let panning = self.is_panning();

        // The canvas's own handlers only fire while the pointer is over it, but a drag can be
        // let go over the toolbar, the status bar or beyond the window, and would then outlive
        // its button. So the canvas takes every mouse up in the window.
        let released = cx.listener(Self::released);

        // What the overlay draws in: lines that read on a sheet of any colour, and the theme's
        // accent for what is selected.
        let ink = overlay::Ink {
            line: white().opacity(0.8),
            shade: black().opacity(0.6),
            hovered: white(),
            selected: theme.colors.accent,
            handle: white(),
            ignored: theme.colors.danger,
            number: white(),
            ground: black().opacity(0.65),
            grid_dark: black().opacity(0.25),
            grid_light: white().opacity(0.25),
        };
        let font = Font {
            weight: FontWeight::SEMIBOLD,
            ..font(theme.font_family.clone())
        };

        let painted = this.clone();
        let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| -> (Frame, Instant) {
            let begun = Instant::now();
            let scale_factor = window.scale_factor();
            let device = bounds.to_device_pixels(scale_factor);
            let view = (device.size.width.0 as f32, device.size.height.0 as f32);
            let origin = (device.origin.x.0 as f32, device.origin.y.0 as f32);
            let (stale, hidden, options) = this.update(cx, |canvas, cx| {
                canvas.origin = origin;
                canvas.view_resized(view, scale_factor, cx);
                canvas.tick(cx);
                let stale = std::mem::take(&mut canvas.stale);
                let hidden = canvas.options.preview.then_some(());
                (stale, hidden, canvas.options)
            });
            let (image, viewport) = {
                let canvas = this.read(cx);
                let Some(image) = canvas.image.clone() else {
                    return (
                        Frame {
                            tiles: Vec::new(),
                            drawn: None,
                            viewport: canvas.viewport,
                            scale_factor,
                        },
                        begun,
                    );
                };
                (image, canvas.viewport)
            };
            // The tiles over the part of the sheet whose slices changed are cut again; so is the
            // sheet's transparency when the preview is on.
            let hidden = hidden.map(|_| {
                this.update(cx, |canvas, cx| canvas.transparency(cx))
            });
            if !stale.is_empty() {
                store.update(cx, |store, _| store.invalidate(stale, window));
            }
            let tiles = store.update(cx, |store, _| {
                store.tiles(&image, viewport, view, hidden.as_deref(), window)
            });
            let drawn = options.overlay.then(|| {
                let canvas = this.read(cx);
                let doc = canvas.doc.read(cx);
                Drawn {
                    slices: doc.slices.iter().map(|slice| slice.rect).collect(),
                    selection: doc.selection.clone(),
                    ignored: if options.show_ignored {
                        doc.ignored.clone()
                    } else {
                        Vec::new()
                    },
                    hovered: canvas.hover_slice,
                    live: canvas.live,
                    seen: overlay::seen(viewport, view),
                }
            });
            let (ox, oy) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let tiles = tiles
                .into_iter()
                .map(|tile| {
                    let at = point(
                        px(ox + tile.x as f32 / scale_factor),
                        px(oy + tile.y as f32 / scale_factor),
                    );
                    let size = size(
                        px(tile.w as f32 / scale_factor),
                        px(tile.h as f32 / scale_factor),
                    );
                    Painted {
                        image: tile.image,
                        bounds: window.pixel_snap_bounds(Bounds::new(at, size)),
                    }
                })
                .collect();
            (
                Frame {
                    tiles,
                    drawn,
                    viewport,
                    scale_factor,
                },
                begun,
            )
        };

        let paint = move |bounds: Bounds<Pixels>, (frame, begun): (Frame, Instant), window: &mut Window, cx: &mut App| {
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    released(event, window, cx);
                }
            });
            for tile in &frame.tiles {
                let visible = tile.bounds.intersect(&bounds);
                if visible.size.width > px(0.0) && visible.size.height > px(0.0) {
                    if let Err(error) = window.paint_image(
                        visible,
                        tile.bounds,
                        Corners::default(),
                        tile.image.clone(),
                        0,
                        false,
                    ) {
                        log::error!("canvas: a tile did not paint: {error}");
                    }
                }
            }
            if let Some(drawn) = &frame.drawn {
                // The slices large enough to hold a number get one.
                let least = f32::from(overlay::NUMBER_SIZE) * 1.3 * frame.scale_factor;
                let numbered: Vec<usize> = drawn
                    .slices
                    .iter()
                    .enumerate()
                    .filter(|(_, rect)| {
                        rect.intersects(drawn.seen) && rect.h as f32 * frame.viewport.scale >= least
                    })
                    .map(|(index, _)| index)
                    .collect();
                let labels = painted.update(cx, |canvas, _| canvas.labels(&numbered, window, &font, ink.number));
                overlay::paint(window, cx, drawn, bounds, frame.viewport, frame.scale_factor, &ink, &labels);
            }
            painted.update(cx, |canvas, cx| {
                canvas.worked(begun.elapsed());
                canvas.painted(cx)
            });
            if painted.read(cx).wants_frame(cx) {
                window.request_animation_frame();
            }
        };

        div()
            .id("canvas")
            .key_context(keys::CONTEXT)
            .track_focus(&focus)
            .size_full()
            .bg(gpui::checkerboard(theme.colors.sunken, 8.0))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_exit(cx.listener(Self::mouse_exit))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::middle_down))
            .on_scroll(cx.listener(Self::scroll))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(true, None, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(false, None, cx)))
            .on_action(cx.listener(|this, _: &ZoomActual, _, cx| this.actual_size(cx)))
            .on_action(cx.listener(|this, _: &ZoomFit, _, cx| this.fit(cx)))
            .on_drag(Pan { owner: cx.entity_id() }, |_, _, _, cx| cx.new(|_| Ghost))
            .on_drag_move::<Pan>(cx.listener(Self::drag_move))
            .when(panning, |el| el.cursor_grabbing())
            .when(!panning, |el| el.cursor_grab())
            // A canvas with no size of its own lays out at nothing, so it covers its box.
            .child(canvas(prepaint, paint).absolute().top_0().left_0().size_full())
    }
}
