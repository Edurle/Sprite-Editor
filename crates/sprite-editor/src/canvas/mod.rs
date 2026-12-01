//! The canvas: the sheet drawn as tiles with the slices drawn over them, or one frame of the document in its
//! place, with zoom, pan, tools, and a readout of the pixel under the cursor.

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
    EventEmitter, FocusHandle, Font, FontWeight, Hsla, IntoElement, KeyDownEvent, KeyUpEvent,
    Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, Pixels, Point, Render, ScrollEvent, ShapedLine, Window, black, canvas, div,
    font, point, px, size, white,
};
use sprite_core::{
    Colour, Document, Rect, SheetImage, Skin, Viewport, paint, tiles, viewport,
};

pub use check::Verify;

use crate::keys::{
    self, CarryDown, CarryDownFar, CarryLeft, CarryLeftFar, CarryRight, CarryRightFar, CarryUp,
    CarryUpFar, Delete, Deselect, NextSlice, NudgeDown, NudgeDownFar, NudgeLeft, NudgeLeftFar,
    NudgeRight, NudgeRightFar, NudgeUp, NudgeUpFar, PrevSlice, Redo, ToolEraser, ToolEllipse,
    ToolEyedropper, ToolFill, ToolLine, ToolMarquee, ToolMove, ToolPencil, ToolRectangle, TogglePlay,
    Undo, ZoomActual, ZoomFit, ZoomIn, ZoomOut,
};

/// Room around a fitted sheet, in device pixels.
const MARGIN: f32 = 24.0;

/// Trackpad scrolling that adds up to one zoom step, in points.
const SCROLL_STEP: f32 = 50.0;

/// What the canvas tells its owner.
pub enum CanvasEvent {
    /// The sheet pixel under the cursor changed.
    Hover(Option<Cursor>),
    /// The eyedropper read a pixel: its colour, and whether it is to be the key colour rather than the paper.
    /// Off a frame it is opaque, being one to draw with.
    Pick {
        bgra: [u8; 4],
        key: bool,
    },
    /// Tab: on to the next frame, or back to the one before. The editor knows the frames.
    StepFrame(bool),
    /// The pointer asked for the menu of the slice at this sheet pixel, to open at this point of the window.
    Menu {
        at: Point<Pixels>,
        sheet: Cursor,
    },
    /// A key chose a tool. Whether the pointer can use it where it is, is the editor's to say.
    Tool(Tool),
    /// There is nothing left to step back from in the frame on show, and the editor may leave it.
    LeaveFrame,
    /// P: play the animation on show, or pause it. Whether one is on show is the editor's to know.
    TogglePlay,
    /// Ctrl and an arrow: carry the frame of the moment on show this far right and down. Whether an animation
    /// is on show is the canvas's to know, and it says nothing when none is.
    Carry(i32, i32),
    /// The frame the canvas showed is gone from the document.
    FrameGone,
    /// Escape, with a picture over the frame on show: the picture goes first, and the editor knows what it is.
    LeaveBatch,
    /// The pointer on a picture the view draws on ([`Options::drawn`]): where it went down, moved to while down,
    /// or was let go, in the picture's pixels, brought back onto the picture when it is off it. `erase` is the
    /// right button, which takes away where the left adds.
    Draw(Draw),
    /// Ctrl+Z, or its shift, with a picture the view draws on ([`Options::drawn`]): the step is the
    /// view's document's, back when true and forth again when not.
    Step(bool),
}

/// What the pointer did on a picture the view draws on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draw {
    Down {
        at: (i32, i32),
        erase: bool,
    },
    Move {
        at: (i32, i32),
        erase: bool,
    },
    Up {
        at: (i32, i32),
        erase: bool,
    },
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
    /// As large as the zoom steps go and still whole on the canvas, centred: its pixels stay squares.
    Crisp,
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
    /// Draws a line of the colour, a pixel wide.
    Pencil,
    /// Draws a line of nothing.
    Eraser,
    /// Fills the pixels of one colour with the colour.
    Fill,
    /// Draws a straight line from where the pointer went down to where it is.
    Line,
    /// Draws a rectangle from where the pointer went down to where it is.
    Rectangle,
    /// Draws the ellipse that fills the rectangle from where the pointer went down to where it is.
    Ellipse,
    /// Draws a selection, a rectangle the other tools keep to.
    Marquee,
    /// Carries the pixels of the selection.
    Move,
    /// Reads the colour of the pixel under the pointer.
    Eyedropper,
}

impl Tool {
    /// Its name, as an element's.
    pub const fn name(self) -> &'static str {
        match self {
            Tool::Select => "tool-select",
            Tool::New => "tool-new-slice",
            Tool::Pencil => "tool-pencil",
            Tool::Eraser => "tool-eraser",
            Tool::Fill => "tool-fill",
            Tool::Line => "tool-line",
            Tool::Rectangle => "tool-rectangle",
            Tool::Ellipse => "tool-ellipse",
            Tool::Marquee => "tool-marquee",
            Tool::Move => "tool-move",
            Tool::Eyedropper => "tool-eyedropper",
        }
    }

    /// The key that puts it in hand while the canvas has the keyboard.
    pub const fn key(self) -> Option<&'static str> {
        match self {
            Tool::Select | Tool::New => None,
            Tool::Pencil => Some("b"),
            Tool::Eraser => Some("e"),
            Tool::Fill => Some("g"),
            Tool::Line => Some("l"),
            Tool::Rectangle => Some("r"),
            Tool::Ellipse => Some("o"),
            Tool::Marquee => Some("m"),
            Tool::Move => Some("v"),
            Tool::Eyedropper => Some("i"),
        }
    }

    /// Whether the pointer uses it on the sheet.
    pub const fn on_sheet(self) -> bool {
        matches!(self, Tool::Select | Tool::New | Tool::Eyedropper)
    }

    /// Whether the pointer uses it on a frame.
    pub const fn on_frame(self) -> bool {
        !matches!(self, Tool::Select | Tool::New)
    }

    /// The tool to hold where this one does nothing, when going from where it does something: the select tool
    /// on the sheet, the pencil on a frame.
    pub const fn elsewhere(self) -> Tool {
        if self.on_frame() {
            Tool::Select
        } else {
            Tool::Pencil
        }
    }
}

/// A line, a rectangle or an ellipse from one pixel to another, as a tool draws it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub tool: Tool,
    pub from: (i32, i32),
    pub to: (i32, i32),
}

impl Shape {
    /// The rectangle from one corner to the pixel at `to`, whichever is up or left of the other.
    pub fn rect(&self) -> Rect {
        Rect::spanning(self.from.0, self.from.1, self.to.0, self.to.1)
    }

    /// The pixels it paints, drawn filled when `filled`, and off the pixels outside `clip` when there is one.
    pub fn pixels(&self, filled: bool, clip: Option<Rect>) -> Vec<(i32, i32)> {
        // A line's box runs from one end to the other; a shape's is the rectangle itself.
        let rect = match self.tool {
            Tool::Line => Rect::new(
                self.from.0.min(self.to.0),
                self.from.1.min(self.to.1),
                (self.to.0 - self.from.0).abs() + 1,
                (self.to.1 - self.from.1).abs() + 1,
            ),
            _ => self.rect(),
        };
        let mut dots = Dots {
            size: (rect.w.max(1), rect.h.max(1)),
            origin: (rect.x, rect.y),
            at: Vec::new(),
        };
        match self.tool {
            Tool::Line => paint::line(&mut dots, self.from, self.to, paint::CLEAR, clip),
            Tool::Rectangle => paint::rectangle(&mut dots, self.rect(), paint::CLEAR, filled, clip),
            _ => paint::ellipse(&mut dots, self.rect(), paint::CLEAR, filled, clip),
        };
        dots.at
    }
}

/// Where a shape's pixels fall, for the canvas to draw them as it is drawn.
struct Dots {
    size: (i32, i32),
    origin: (i32, i32),
    at: Vec<(i32, i32)>,
}

impl paint::Surface for Dots {
    fn size(&self) -> (i32, i32) {
        self.size
    }

    fn get(&self, _: i32, _: i32) -> Option<[u8; 4]> {
        None
    }

    fn set(&mut self, x: i32, y: i32, _: [u8; 4]) {
        let inside = Rect::new(self.origin.0, self.origin.1, self.size.0, self.size.1).contains(x, y);
        if inside {
            self.at.push((x, y));
        }
    }
}

/// How the editor wants the canvas to look and act.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub tool: Tool,
    /// The frame to show in place of the sheet, by its place in the document's frames; `None` shows the sheet.
    pub frame: Option<usize>,
    /// The colour the pencil, the fill and the shapes draw in.
    pub colour: Colour,
    /// Whether the rectangle and the ellipse are drawn filled.
    pub filled: bool,
    /// How far a pixel may be from the colour the fill starts at, each channel from its own, and be filled with it.
    pub fill_tolerance: u8,
    /// Show the key colour and the paper inside the frames the way export writes them: transparent.
    pub preview: bool,
    /// Mark the regions the slicer left out as too small to be a frame.
    pub show_ignored: bool,
    /// Draw the slices over the sheet. Off for the screenshot check, which reads the sheet's own pixels.
    pub overlay: bool,
    /// The frame on show is a moment of an animation: the image is the animation's stage. `None` shows the frame
    /// alone, as large as itself.
    pub stage: Option<Stage>,
    /// The picture on show is only looked at: a press pans, the right button and the keys do nothing, and no slice
    /// is read under the pointer. For a picture the editor lays over what it shows, as in the generating view.
    pub locked: bool,
    /// The picture on show is drawn on by the view: a press, its drag and its letting go are told to the view in
    /// the picture's pixels, and no tool of the canvas works; the space bar and the middle button still pan, and
    /// the zoom and the steps back and forth still work. For a picture the view lays over what it shows and
    /// composes itself, as in the parts view.
    pub drawn: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tool: Tool::Select,
            frame: None,
            colour: Colour([0, 0, 0, 255]),
            filled: false,
            fill_tolerance: 0,
            preview: false,
            show_ignored: false,
            overlay: true,
            stage: None,
            locked: false,
            drawn: false,
        }
    }
}

/// A moment of an animation on show in place of the sheet.
///
/// The image is then the animation's stage, as large as its largest frame, and never changes size while the
/// animation is on show: a frame stands on it with its bottom on the stage's, and the frames the skin shows lie
/// under it. The stage is drawn again whole when the moment or the skin changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    /// The animation, by its place among the document's.
    pub animation: usize,
    pub moment: usize,
    /// The onion skin under the frame. `None` while nothing of the frames around is to show, as while playing.
    pub skin: Option<Skin>,
}

/// What the canvas showed before another picture was laid over it, kept to go back as it stood: the picture on show
/// and where it stood, whether it was a frame or a stage, and what lay over the frame.
struct Aside {
    image: Option<Arc<SheetImage>>,
    viewport: Viewport,
    place: Option<Start>,
    fitting: bool,
    shown: Option<usize>,
    frame_place: Option<Start>,
    sheet_view: Option<Viewport>,
    stage: Option<Stage>,
    frame_at: Rect,
    over: Option<Arc<SheetImage>>,
    asked_over: Option<Arc<SheetImage>>,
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
    /// Frames that took a tenth of a second or more. The compositor sends a window another window covers one frame a second, so these say the window was covered, not that the canvas was slow.
    pub stalled: usize,
    /// The canvas's size, in device pixels.
    pub view: (f32, f32),
}

/// What a drag on the canvas carries: the canvas that started it.
#[derive(Clone)]
struct Drag {
    owner: EntityId,
}

/// A drag draws nothing.
struct Ghost;

/// Either kind of key event, for what both say the same way.
enum KeyPress<'a> {
    Down(&'a KeyDownEvent),
    Up(&'a KeyUpEvent),
}

impl KeyPress<'_> {
    fn keystroke(&self) -> &gpui::Keystroke {
        match self {
            KeyPress::Down(event) => &event.keystroke,
            KeyPress::Up(event) => &event.keystroke,
        }
    }
}

/// What a press on the canvas set out to do, until its button is let go of.
#[derive(Clone, Debug, PartialEq)]
pub enum Press {
    /// Pan the sheet; `last` is where the pointer was.
    Pan {
        last: Point<Pixels>,
    },
    /// Move the selected slices. `from` is where the pointer went down, in sheet pixels, and `rects` where the
    /// slices stood, in the order of the selection. `step` tells whether the step to undo has been begun.
    Move {
        from: (f32, f32),
        rects: Vec<Rect>,
        step: bool,
    },
    /// Resize the slice `index` by its handle `anchor`, which is [`overlay::ANCHORS`]'s number for it; `rect` is
    /// the slice as it stands.
    Resize {
        index: usize,
        anchor: usize,
        rect: Rect,
        step: bool,
    },
    /// Draw a slice from this sheet pixel.
    Draw {
        from: (i32, i32),
    },
    /// Read the colour under the pointer when the button is let go: the key colour when `key`, else the paper.
    Pick {
        key: bool,
    },
    /// Filled, where the pointer went down; the press is over.
    Fill,
    /// Draw with the pencil or the eraser from this pixel of the frame on show, which is where the stroke has
    /// got to.
    Stroke {
        last: (i32, i32),
        tool: Tool,
    },
    /// Draw a line, a rectangle or an ellipse from this pixel of the frame.
    Shape {
        from: (i32, i32),
        tool: Tool,
    },
    /// Draw a selection from this pixel of the frame; `dragged` once the pointer has moved.
    Marquee {
        from: (i32, i32),
        dragged: bool,
    },
    /// Carry the selection from this pixel of the frame; its corner stood at `corner`.
    Carry {
        from: (i32, i32),
        corner: (i32, i32),
    },
    /// Draw on the picture from where the pointer went down; `erase` is the right button.
    Drawn {
        erase: bool,
    },
}

/// What the move tool carries: a frame's pixels cut out of it, standing with their corner at `at`.
struct Floating {
    pixels: sprite_core::Frame,
    at: (i32, i32),
}

impl Floating {
    /// Where the pixels stand, in the frame's pixels.
    fn place(&self) -> Rect {
        Rect::new(self.at.0, self.at.1, self.pixels.w, self.pixels.h)
    }
}

/// `rect` with its handle `anchor` dragged to the sheet pixel `to`. An edge dragged past the one across from it
/// stops a pixel short, so the slice never turns inside out.
fn resized(rect: Rect, anchor: usize, to: (i32, i32)) -> Rect {
    let (across, down) = overlay::ANCHORS[anchor];
    let (mut x0, mut y0, mut x1, mut y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    if across == 0.0 {
        x0 = to.0.min(x1 - 1);
    } else if across == 1.0 {
        x1 = (to.0 + 1).max(x0 + 1);
    }
    if down == 0.0 {
        y0 = to.1.min(y1 - 1);
    } else if down == 1.0 {
        y1 = (to.1 + 1).max(y0 + 1);
    }
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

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
    /// Whether it stays put, as while an animation plays, and only the times are taken.
    still: bool,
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

/// What the overlay draws, read once while a frame of the window is laid out.
struct Drawn {
    /// What belongs to the frame on show, in place of the slices.
    frame: Option<overlay::OnFrame>,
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

/// What one pass of the canvas paints, and where: its tiles, what is drawn over them, and how the sheet stood.
struct Pass {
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
    /// A press with the left button under way, and what it set out to do.
    press: Option<Press>,
    /// A middle-button drag under way, and where its pointer was.
    middle: Option<Point<Pixels>>,
    /// Where the pointer last was over the canvas, in the window.
    pointer: Option<Point<Pixels>>,
    /// Whether the space bar is held, which makes a press with the left button pan.
    space: bool,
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
    /// The frame on show in place of the sheet, by its place in the document; `None` while the sheet is on show.
    shown: Option<usize>,
    /// How the editor wants the next frame placed; set until the canvas shows it.
    frame_place: Option<Start>,
    /// Where the sheet stood when a frame took its place, to go back to.
    sheet_view: Option<Viewport>,
    /// What the move tool carries, while it carries it.
    floating: Option<Floating>,
    /// The selection in the frame on show, in its pixels.
    marquee: Option<Rect>,
    /// The line, rectangle or ellipse being drawn, as it stands so far.
    shape: Option<Shape>,
    /// The moment of an animation the image shows, when the image is a stage; `None` while it is the sheet or
    /// a frame alone.
    stage: Option<Stage>,
    /// Where the frame on show stands in the image, in the image's pixels: at its corner while the image is the
    /// frame, in the middle at the bottom while the image is a stage. The tools work in the frame's own pixels.
    frame_at: Rect,
    /// Whether the document said something changed since the image was last made to show.
    noted: bool,
    /// How many frames the canvas has painted, for a check to wait for one to reach the screen.
    paints: u64,
    /// A picture the editor asks to show over the frame on show, as a batch operation would leave it: while one
    /// is asked for, the image is it and no tool works on the frame but the selection.
    asked_over: Option<Arc<SheetImage>>,
    /// The picture over the frame that the image is; `None` while the image is the frame's own picture.
    over: Option<Arc<SheetImage>>,
    /// What was on show before a picture was laid over it, while one is.
    aside: Option<Box<Aside>>,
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
            press: None,
            middle: None,
            pointer: None,
            space: false,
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
            shown: None,
            frame_place: None,
            sheet_view: None,
            floating: None,
            marquee: None,
            shape: None,
            stage: None,
            frame_at: Rect::default(),
            noted: false,
            paints: 0,
            asked_over: None,
            over: None,
            aside: None,
        }
    }

    /// Shows `image`, placed by `start` once the canvas has a size.
    pub fn show(&mut self, image: Arc<SheetImage>, start: Start, cx: &mut Context<Self>) {
        self.fitting = start == Start::Fit;
        self.place = Some(start);
        self.hover = None;
        self.hover_slice = None;
        self.live = None;
        self.press = None;
        self.settled = false;
        self.arrived = Some(Instant::now());
        self.image = Some(image);
        self.labels.clear();
        self.transparency = None;
        self.stale = Rect::default();
        self.shown = None;
        self.sheet_view = None;
        self.floating = None;
        self.marquee = None;
        self.shape = None;
        self.stage = None;
        self.frame_at = Rect::default();
        self.noted = false;
        self.asked_over = None;
        self.over = None;
        cx.notify();
    }

    /// Shows the frame the editor asks for in place of the sheet, placed by `start` when it first comes on show.
    pub fn show_frame(&mut self, start: Start, cx: &mut Context<Self>) {
        if self.shown.is_none() {
            self.frame_place = Some(start);
        }
        self.marquee = None;
        self.shape = None;
        cx.notify();
    }

    /// Shows `picture` over the frame on show, the frame's own picture again when it is `None`. The picture is
    /// as large as the frame, and the tools work in the frame's pixels still.
    pub fn preview(&mut self, picture: Option<Arc<SheetImage>>, cx: &mut Context<Self>) {
        // The same picture by its address is the same asking.
        let same = match (&self.asked_over, &picture) {
            (Some(now), Some(asked)) => Arc::ptr_eq(now, asked),
            (None, None) => true,
            _ => false,
        };
        if same {
            return;
        }
        self.asked_over = picture;
        cx.notify();
    }

    /// Whether a picture the editor asked for is over the frame on show.
    pub fn previewing(&self) -> bool {
        self.over.is_some()
    }

    /// The picture over the frame on show, when there is one.
    pub fn previewed(&self) -> Option<&Arc<SheetImage>> {
        self.over.as_ref()
    }

    /// Lays aside what the canvas shows, the sheet, a frame or a stage and where it stood, to show `picture` in its
    /// place, fitted to the canvas: for a picture that is only looked at, as in the generating view. What was on
    /// show goes back with [`Self::back`]. Nothing comes of asking twice: the picture on show is held with
    /// [`Self::hold`].
    pub fn aside(&mut self, picture: Option<Arc<SheetImage>>, cx: &mut Context<Self>) {
        if self.aside.is_some() {
            return;
        }
        self.aside = Some(Box::new(Aside {
            image: self.image.take(),
            viewport: self.viewport,
            place: self.place,
            fitting: self.fitting,
            shown: self.shown,
            frame_place: self.frame_place,
            sheet_view: self.sheet_view,
            stage: self.stage,
            frame_at: self.frame_at,
            over: self.over.take(),
            asked_over: self.asked_over.take(),
        }));
        self.hover = None;
        self.hover_slice = None;
        self.press = None;
        self.middle = None;
        self.labels.clear();
        self.stale = Rect::default();
        self.shown = None;
        self.sheet_view = None;
        self.floating = None;
        self.marquee = None;
        self.shape = None;
        self.stage = None;
        self.frame_at = Rect::default();
        self.settled = false;
        self.arrived = Some(Instant::now());
        self.image = picture;
        self.place = Some(Start::Fit);
        self.fitting = true;
        cx.notify();
    }

    /// Whether a picture is laid over what the canvas shows.
    pub fn laid_aside(&self) -> bool {
        self.aside.is_some()
    }

    /// Shows `picture` where the picture laid over the canvas stands: where the one before it stood when it is of
    /// the same size, placed as `start` says when it is not, or there was none. Whether it went on show: nothing
    /// comes of it with nothing laid aside.
    pub fn hold(&mut self, picture: Arc<SheetImage>, start: Start, cx: &mut Context<Self>) -> bool {
        if self.aside.is_none() {
            return false;
        }
        let size = (picture.w, picture.h);
        let same = self
            .image
            .as_ref()
            .is_some_and(|image| (image.w, image.h) == size);
        self.hover = None;
        self.hover_slice = None;
        // A press the view draws with goes on: the picture changes under it as the view draws, stroke by stroke.
        if !matches!(self.press, Some(Press::Drawn { .. })) {
            self.press = None;
        }
        self.image = Some(picture);
        if !same {
            self.place = Some(start);
            self.fitting = start == Start::Fit;
            self.settled = false;
            self.arrived = Some(Instant::now());
        }
        cx.notify();
        true
    }

    /// Shows nothing more over what was laid aside, as right after [`Self::aside`] was asked for
    /// nothing, until a picture is held again. Whether a picture went.
    pub fn unhold(&mut self, cx: &mut Context<Self>) -> bool {
        if self.aside.is_none() || self.image.is_none() {
            return false;
        }
        self.hover = None;
        self.hover_slice = None;
        self.press = None;
        self.image = None;
        cx.notify();
        true
    }

    /// Puts back what the canvas showed before [`Self::aside`], where it stood. The document may have changed
    /// meanwhile, so a frame or a stage is made to show again whole. Whether anything had been laid aside.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(laid) = self.aside.take() else {
            return false;
        };
        self.image = laid.image;
        self.viewport = laid.viewport;
        self.place = laid.place;
        self.fitting = laid.fitting;
        self.shown = laid.shown;
        self.frame_place = laid.frame_place;
        self.sheet_view = laid.sheet_view;
        self.stage = laid.stage;
        self.frame_at = laid.frame_at;
        self.over = laid.over;
        self.asked_over = laid.asked_over;
        self.hover = None;
        self.hover_slice = None;
        self.press = None;
        self.labels.clear();
        self.transparency = None;
        self.noted = true;
        self.stale = self
            .image
            .as_ref()
            .map_or(Rect::default(), |image| image.rect());
        self.settled = false;
        cx.notify();
        true
    }

    /// The frame on show in place of the sheet, if any.
    pub fn shows_frame(&self) -> Option<usize> {
        self.shown
    }

    /// The selection in the frame on show, in its pixels.
    pub fn marquee(&self) -> Option<Rect> {
        self.marquee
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

    /// The document changed: what the slices show may have, their numbers may be other ones, and the frame on
    /// show may have other pixels, or be gone.
    fn slices_changed(&mut self, cx: &mut Context<Self>) {
        // While another picture is laid over the canvas, what the document came to is settled when that goes back.
        if self.aside.is_some() {
            return;
        }
        let doc = self.doc.read(cx);
        // What changed is said in the pixels of the frame on show: on a stage, where the frame stands.
        let changed = if self.stage.is_some() {
            doc.dirty.translated(self.frame_at.x, self.frame_at.y)
        } else {
            doc.dirty
        };
        self.stale = self.stale.union(changed);
        self.noted = true;
        if self.shown.is_some_and(|index| doc.frames.get(index).is_none()) {
            cx.emit(CanvasEvent::FrameGone);
        }
        self.transparency = None;
        self.labels.clear();
        cx.notify();
    }

    /// Makes the image on show the frame the editor asks for, as it stands in the document: one other than was
    /// on show, whole, or the same one changed over `stale`. A sheet asked for goes back to where it stood.
    ///
    /// While the frame is a moment of an animation the image is the animation's stage, drawn again whole
    /// whenever the moment or the skin changes. While a picture is asked for over the frame, the image is that,
    /// drawn again whole whenever another picture is asked for.
    ///
    /// Called from the canvas's prepaint. Whether every tile is to be cut again, and this frame at once.
    fn settle_frame(&mut self, stale: Rect, cx: &mut Context<Self>) -> bool {
        let doc = self.doc.read(cx);
        let noted = std::mem::take(&mut self.noted);
        let asked = self.options.frame;
        let frame = asked.and_then(|index| Some((index, doc.frames.get(index)?)));
        let Some((index, frame)) = frame else {
            if self.shown.take().is_none() {
                return false;
            };
            // Back to the sheet, where it stood.
            self.stage = None;
            self.over = None;
            self.frame_at = Rect::default();
            self.image = Some(doc.source.clone());
            self.floating = None;
            self.marquee = None;
            self.shape = None;
            self.transparency = None;
            self.labels.clear();
            self.fitting = false;
            if let Some(view) = self.sheet_view.take() {
                self.viewport = view;
            }
            return true;
        };
        // A moment of an animation, while the animation is still there to size its stage and to say where the
        // frame of the moment stands on it.
        let stage = self.options.stage.and_then(|stage| {
            let placed = doc.animations.get(stage.animation)?.stage(&doc.frames)?;
            Some((stage, placed.at.get(stage.moment).copied()?, placed.size))
        });
        if let Some((stage, (x, y), size)) = stage {
            // Drawn again whole when the moment or the skin changes, or the stage or the frame changes size, or
            // the frame stands elsewhere than it did, as it does when its moment's offset is changed; with a
            // skin on show, whenever the document changed, since any frame under it may have; and when the
            // frame on show is stale whole, since it may be another frame than stood there, and what lies
            // around it on the stage has to go too.
            let skin = stage.skin;
            let at = self.frame_at;
            let whole_frame = at.w == frame.w
                && at.h == frame.h
                && stale.x <= at.x
                && stale.y <= at.y
                && stale.right() >= at.right()
                && stale.bottom() >= at.bottom();
            let again = self.stage != Some(stage)
                || self.shown != Some(index)
                || self
                    .image
                    .as_ref()
                    .is_none_or(|image| (image.w, image.h) != size)
                || (at.w, at.h) != (frame.w, frame.h)
                || (at.x, at.y) != (x, y)
                || whole_frame
                || (skin.is_some() && (noted || !stale.is_empty()));
            if again && let Ok(picture) = doc.stage(stage.animation, stage.moment, skin) {
                if self.shown.is_none() {
                    // A frame takes the sheet's place; the sheet's view is kept for going back.
                    self.sheet_view = Some(self.viewport);
                    self.place = Some(self.frame_place.take().unwrap_or(Start::Crisp));
                } else if self
                    .image
                    .as_ref()
                    .is_none_or(|image| (image.w, image.h) != size)
                {
                    // The zoom stays, about the middle.
                    self.viewport = self.centred(self.viewport.scale);
                }
                // Written over in place where it can be: the tiles cut from it stay the same tiles.
                match self
                    .image
                    .as_mut()
                    .filter(|image| (image.w, image.h) == size)
                {
                    Some(image) => Arc::make_mut(image).bgra.copy_from_slice(&picture.bgra),
                    None => {
                        self.image = Some(Arc::new(
                            SheetImage::from_bgra(size.0, size.1, picture.bgra)
                                .expect("a stage is the size it says"),
                        ));
                    }
                }
                self.shown = Some(index);
                self.stage = Some(stage);
                self.frame_at = Rect::new(x, y, frame.w, frame.h);
                self.carry(Rect::new(0, 0, size.0, size.1));
                return true;
            }
            if !stale.is_empty() {
                self.refresh(stale, cx);
            }
            return false;
        }
        // A picture over the frame, as a batch operation would leave it: the image is it, drawn again whole when
        // another picture is asked for. What the document has is not looked at meanwhile: the editor takes the
        // picture away when the document changes.
        if let Some(over) = self.asked_over.clone() {
            let same = self.shown == Some(index)
                && self.over.as_ref().is_some_and(|shown| Arc::ptr_eq(shown, &over))
                && self
                    .image
                    .as_ref()
                    .is_some_and(|image| (image.w, image.h) == (over.w, over.h));
            if !same {
                if self.shown.is_none() {
                    // The frame takes the sheet's place under the picture; the sheet's view is kept for going back.
                    self.sheet_view = Some(self.viewport);
                    self.place = Some(self.frame_place.take().unwrap_or(Start::Crisp));
                }
                self.image = Some(over.clone());
                self.over = Some(over);
                self.shown = Some(index);
                self.floating = None;
                self.transparency = None;
                self.labels.clear();
            }
            self.stage = None;
            self.frame_at = Rect::new(0, 0, frame.w, frame.h);
            return !same;
        }
        // The frame's own picture: another is laid over it when a picture stood over it, or the frame is another
        // one or another size.
        let same = self.shown == Some(index)
            && self.over.is_none()
            && self
                .image
                .as_ref()
                .is_some_and(|image| (image.w, image.h) == (frame.w, frame.h));
        if same && self.stage.is_none() {
            if !stale.is_empty() {
                self.refresh(stale, cx);
            }
            return false;
        }
        let image = SheetImage::from_bgra(frame.w, frame.h, doc.composite(index, frame.rect()))
            .expect("a frame's composite is the size of the frame");
        if self.shown.is_none() {
            // A frame takes the sheet's place; the sheet's view is kept for going back.
            self.sheet_view = Some(self.viewport);
            self.place = Some(self.frame_place.take().unwrap_or(Start::Crisp));
        } else {
            // Another frame, or the same one after another size: the zoom stays, about the middle.
            self.viewport = self.centred(self.viewport.scale);
        }
        self.image = Some(Arc::new(image));
        self.shown = Some(index);
        self.stage = None;
        self.over = None;
        self.frame_at = Rect::new(0, 0, frame.w, frame.h);
        self.floating = None;
        self.transparency = None;
        self.labels.clear();
        true
    }

    /// Writes into the image on show what the frame on show shows over `region` of it, in the image's pixels,
    /// and what the move tool carries there. Nothing comes of it while the sheet is on show.
    fn refresh(&mut self, region: Rect, cx: &mut Context<Self>) {
        let Some(index) = self.shown else {
            return;
        };
        let image = Arc::make_mut(self.image.as_mut().expect("a frame is on show"));
        // The part of the frame that lies in the region, in the frame's own pixels.
        let at = self.frame_at;
        let part = region
            .clip_to(image.rect())
            .clip_to(at)
            .translated(-at.x, -at.y);
        if !part.is_empty() {
            let shown = self.doc.read(cx).composite(index, part);
            let row = (part.w * 4) as usize;
            for (y, pixels) in (part.y..part.bottom()).zip(shown.chunks_exact(row)) {
                let to = ((y + at.y) * image.w + part.x + at.x) as usize * 4;
                image.bgra[to..to + row].copy_from_slice(pixels);
            }
        }
        self.carry(region);
    }

    /// Writes into the image on show what the move tool carries that stands in `region` of it.
    fn carry(&mut self, region: Rect) {
        let Some(floating) = &self.floating else {
            return;
        };
        let pixels = &floating.pixels;
        let carried = pixels.top().expect("a layer");
        let image = Arc::make_mut(self.image.as_mut().expect("a frame is on show"));
        let (ox, oy) = (self.frame_at.x + floating.at.0, self.frame_at.y + floating.at.1);
        for y in 0..pixels.h {
            for x in 0..pixels.w {
                let (tx, ty) = (ox + x, oy + y);
                if !region.contains(tx, ty) {
                    continue;
                }
                let from = ((y * pixels.w + x) * 4) as usize;
                let to = ((ty * image.w + tx) * 4) as usize;
                image.bgra[to..to + 4].copy_from_slice(&carried.bgra[from..from + 4]);
            }
        }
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
        self.stage = None;
        self.frame_at = Rect::default();
        // What was laid aside was of the document that goes.
        self.aside = None;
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
        self.middle.is_some() || matches!(self.press, Some(Press::Pan { .. }))
    }

    /// What the press under way set out to do.
    pub fn press(&self) -> Option<&Press> {
        self.press.as_ref()
    }

    /// Whether the space bar is held.
    pub fn space_held(&self) -> bool {
        self.space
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

    /// Whether the canvas has the keyboard.
    pub fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self
                .focus
                .contains_focused(window, cx)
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
        log::info!("perf: panning {swing} device pixels for {seconds} s");
        self.start_timing(seconds, swing, false, cx);
    }

    /// Measures the time between frames for `seconds` while the canvas stays where it is: as while an
    /// animation plays on it.
    pub fn start_still(&mut self, seconds: f32, cx: &mut Context<Self>) {
        log::info!("perf: standing still for {seconds} s");
        self.start_timing(seconds, 0.0, true, cx);
    }

    fn start_timing(&mut self, seconds: f32, swing: f32, still: bool, cx: &mut Context<Self>) {
        self.perf = Some(Perf {
            start: Instant::now(),
            until: Instant::now() + Duration::from_secs_f32(seconds.max(0.0)),
            base: self.viewport,
            swing,
            still,
            last: None,
            gaps: Vec::new(),
            work: Vec::new(),
        });
        cx.notify();
    }

    /// How many frames the canvas has painted. The renderer lets a frame be presented before it starts
    /// the next, so once two have been painted since something changed on the canvas, it is on screen
    /// however slowly the compositor takes the window.
    pub fn paints(&self) -> u64 {
        self.paints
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

    /// Compares a capture of the window with `picture`, pixel for pixel where it is opaque; see
    /// [`check::against_opaque`].
    pub fn verify_against(
        &self,
        picture: &SheetImage,
        shot: &[u8],
        width: i32,
        height: i32,
    ) -> Option<Verify> {
        check::against_opaque(
            picture,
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
        let resized = self.view != view;
        self.view = view;
        // Where the editor asked to have the sheet or a frame placed it is placed, whenever that is asked.
        let placed = self.place.take().is_some_and(|start| {
            self.viewport = match start {
                Start::Fit => self.fitted(),
                Start::Crisp => self.crisp(),
                Start::Scale(scale) => self.centred(scale),
            };
            self.fitting = start == Start::Fit;
            true
        });
        if !placed && resized && self.fitting {
            self.viewport = self.fitted();
        }
        if placed || resized {
            cx.notify();
        }
    }

    /// The view that shows what is on show as large as the zoom steps go and still whole, in the middle.
    fn crisp(&self) -> Viewport {
        let Some(image) = &self.image else {
            return self.viewport;
        };
        let fit = Viewport::fit_scale(self.view.0, self.view.1, image.w as f32, image.h as f32, MARGIN);
        let scale = viewport::STEPS
            .iter()
            .rev()
            .copied()
            .find(|step| *step <= fit)
            .unwrap_or(viewport::STEPS[0]);
        Viewport::centred(self.view.0, self.view.1, image.w as f32, image.h as f32, scale)
    }

    /// Each frame's share of an automatic pan; called from the canvas's prepaint.
    fn tick(&mut self, cx: &mut Context<Self>) {
        let Some(perf) = &mut self.perf else {
            return;
        };
        let now = Instant::now();
        if let Some(last) = perf.last.replace(now) {
            let gap = now - last;
            // A frame that took a tenth of a second or more is worth knowing when it came.
            if gap >= Duration::from_millis(100) {
                log::warn!(
                    "perf: a frame took {gap:?}, {:?} into the pan",
                    now.duration_since(perf.start)
                );
            }
            perf.gaps.push(gap);
        }
        // Up and back down every four seconds, unless only the times are taken.
        if !perf.still {
            let t = now.duration_since(perf.start).as_secs_f32();
            self.viewport.y =
                (perf.base.y + perf.swing * (t * std::f32::consts::FRAC_PI_2).sin()).round();
        }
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
        self.pointer = Some(at);
        // Only a middle button that went down on the canvas pans: the pointer moving over
        // the canvas with nothing held must not start a drag.
        if let Some(last) = self.middle {
            self.middle = Some(at);
            self.pan_by(at.x - last.x, at.y - last.y, cx);
        }
        // The right button draws on a picture the view draws on, taking away. Its drag is not one of the window's,
        // which are the left button's alone, so the move is told to the view from here.
        if event.pressed_button == Some(MouseButton::Right)
            && matches!(self.press, Some(Press::Drawn { erase: true }))
            && let Some(at) = self.sheet_pixel_near(at)
        {
            cx.emit(CanvasEvent::Draw(Draw::Move { at, erase: true }));
        }
        let (cxp, cyp) = self.to_canvas(at);
        let hover = self.pixel_under(cxp, cyp, cx);
        if hover != self.hover {
            self.hover = hover;
            cx.emit(CanvasEvent::Hover(hover));
        }
        // A frame has no slices over it, nor has a picture that is only looked at.
        let under = if self.shown.is_some() || self.options.locked {
            None
        } else {
            hover.and_then(|hover| self.doc.read(cx).slice_at(hover.x, hover.y))
        };
        if under != self.hover_slice {
            self.hover_slice = under;
            cx.notify();
        }
    }

    /// Reads what lies under the pointer where it last was, as after the sheet moved under it or another
    /// frame came on show, and tells if it is another thing.
    fn hover_again(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.pointer else {
            return;
        };
        let (across, down) = self.to_canvas(at);
        let hover = self.pixel_under(across, down, cx);
        let under = if self.shown.is_some() || self.options.locked {
            None
        } else {
            hover.and_then(|hover| self.doc.read(cx).slice_at(hover.x, hover.y))
        };
        if hover != self.hover {
            self.hover = hover;
            cx.emit(CanvasEvent::Hover(hover));
        }
        if under != self.hover_slice {
            self.hover_slice = under;
        }
    }

    fn mouse_exit(&mut self, _: &MouseExitEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.pointer = None;
        self.hover_slice = None;
        if self.hover.take().is_some() {
            cx.emit(CanvasEvent::Hover(None));
        }
        cx.notify();
    }

    fn middle_down(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.middle = Some(event.position);
        cx.notify();
    }

    /// The sheet point under a window point, when it lies on the sheet.
    fn sheet_point(&self, at: Point<Pixels>) -> Option<(f32, f32)> {
        let image = self.image.as_ref()?;
        let (sx, sy) = self.sheet_point_beyond(at)?;
        (sx >= 0.0 && sy >= 0.0 && sx < image.w as f32 && sy < image.h as f32).then_some((sx, sy))
    }

    /// The sheet point under a window point, as far off the sheet as the pointer may be.
    fn sheet_point_beyond(&self, at: Point<Pixels>) -> Option<(f32, f32)> {
        self.image.as_ref()?;
        let (cxp, cyp) = self.to_canvas(at);
        Some(self.viewport.to_sheet(cxp, cyp))
    }

    /// The sheet pixel under a window point, brought back onto the sheet when the pointer is off it; onto the
    /// frame on show, in its own pixels, while one is on show.
    fn sheet_pixel_near(&self, at: Point<Pixels>) -> Option<(i32, i32)> {
        let image = self.image.as_ref()?;
        let (sx, sy) = self.sheet_point_beyond(at)?;
        let near = |at: f32, least: i32, most: i32| (at.floor() as i32).clamp(least, most - 1);
        if self.shown.is_some() {
            let frame = self.frame_at;
            return Some((
                near(sx, frame.x, frame.right()) - frame.x,
                near(sy, frame.y, frame.bottom()) - frame.y,
            ));
        }
        Some((near(sx, 0, image.w), near(sy, 0, image.h)))
    }

    /// The sheet pixel under a window point, with its colour.
    fn cursor_at(&self, at: Point<Pixels>, cx: &App) -> Option<Cursor> {
        let (cxp, cyp) = self.to_canvas(at);
        self.pixel_under(cxp, cyp, cx)
    }

    /// The pixel under a canvas point, in device pixels: of the sheet, or of the frame on show in its own pixels,
    /// as the frame shows them whatever lies under them on the stage. Off the frame there is none.
    fn pixel_under(&self, cx: f32, cy: f32, app: &App) -> Option<Cursor> {
        if let Some(index) = self.shown {
            let (sx, sy) = self.viewport.to_sheet(cx, cy);
            let frame = self.frame_at;
            if sx < 0.0 || sy < 0.0 || !frame.contains(sx as i32, sy as i32) {
                return None;
            }
            let (x, y) = (sx as i32 - frame.x, sy as i32 - frame.y);
            // Under a picture the editor asked for, what is read is read off it: the frame's own pixel may be
            // another, as the picture is of what a batch operation would leave.
            if let Some(over) = &self.over {
                return Some(Cursor {
                    x,
                    y,
                    bgra: over.pixel(x, y).expect("the picture is the frame's size"),
                });
            }
            let shown = self.doc.read(app).composite(index, Rect::new(x, y, 1, 1));
            return Some(Cursor {
                x,
                y,
                bgra: shown[..4].try_into().expect("a pixel"),
            });
        }
        self.sheet_pixel(cx, cy)
    }

    /// Where the tools keep to, in the pixels they work in: the sheet while it is on show, the frame on show in
    /// its own pixels while one is.
    fn bounds(&self) -> Rect {
        if self.shown.is_some() {
            Rect::new(0, 0, self.frame_at.w, self.frame_at.h)
        } else {
            self.image.as_ref().map_or(Rect::default(), |image| image.rect())
        }
    }

    /// The handle of the one selected slice under the window point `at`, if any: its slice and which handle.
    fn handle_at(&self, at: Point<Pixels>, cx: &App) -> Option<(usize, usize)> {
        let doc = self.doc.read(cx);
        let [only] = doc.selection.as_slice() else {
            return None;
        };
        let place = overlay::place(doc.slices.get(*only)?.rect, self.viewport);
        let reach = overlay::HANDLE / 2.0 + 2.0;
        let (x, y) = self.to_canvas(at);
        for (anchor, (across, down)) in overlay::ANCHORS.iter().enumerate() {
            let (hx, hy) = (
                place.0 + (place.2 - place.0) * across,
                place.1 + (place.3 - place.1) * down,
            );
            if (x - hx).abs() <= reach && (y - hy).abs() <= reach {
                return Some((*only, anchor));
            }
        }
        None
    }

    /// The left button went down on the canvas: the tool says what the press set out to do.
    fn pressed(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let at = event.position;
        self.pointer = Some(at);
        let on_frame = self.shown.is_some();
        let press = match self.options.tool {
            // The space bar pans, whatever the tool.
            _ if self.space => Some(Press::Pan { last: at }),
            // A picture that is only looked at: a press pans and nothing else.
            _ if self.options.locked => Some(Press::Pan { last: at }),
            // A picture the view draws on: where the press is, is told to the view.
            _ if self.options.drawn => self.sheet_pixel_near(at).map(|at| {
                    cx.emit(CanvasEvent::Draw(Draw::Down { at, erase: false }));
                    Press::Drawn { erase: false }
                }),
            // While a picture is over the frame only the selection works: the eyedropper reads nothing off it.
            _ if self.over.is_some() && self.options.tool != Tool::Marquee => None,
            Tool::Eyedropper => Some(Press::Pick { key: false }),
            Tool::New if !on_frame => self.sheet_pixel_near(at).map(|from| Press::Draw { from }),
            Tool::Select if !on_frame => self.select_or_move(at, event.modifiers, cx),
            _ if on_frame => self.frame_pressed(at, self.options.tool, cx),
            _ => None,
        }
        .or(Some(Press::Pan { last: at }));
        self.press = press;
        cx.notify();
    }

    /// A press with the left button on a frame that is on show: the tool says what the press set out to do. Off
    /// the frame, or over what the tool has nothing to hold of, it is `None`.
    fn frame_pressed(&mut self, at: Point<Pixels>, tool: Tool, cx: &mut Context<Self>) -> Option<Press> {
        let index = self.shown?;
        // While a picture is over the frame, only the selection is drawn: a batch operation is kept to it.
        if self.over.is_some() && tool != Tool::Marquee {
            return None;
        }
        let on = self.cursor_at(at, cx)?;
        let pixel = (on.x, on.y);
        let clip = self.marquee;
        let colour = self.options.colour;
        Some(match tool {
            Tool::Pencil | Tool::Eraser => {
                self.doc.update(cx, |doc, cx| {
                    doc.checkpoint();
                    if tool == Tool::Pencil {
                        doc.line(index, pixel, pixel, colour, clip);
                    } else {
                        doc.erase(index, pixel, pixel, clip);
                    }
                    cx.notify();
                });
                Press::Stroke {
                    last: pixel,
                    tool,
                }
            }
            Tool::Fill => {
                self.doc.update(cx, |doc, cx| {
                    doc.checkpoint();
                    doc.fill_near(index, pixel, colour, self.options.fill_tolerance, clip);
                    cx.notify();
                });
                Press::Fill
            }
            Tool::Line | Tool::Rectangle | Tool::Ellipse => Press::Shape {
                from: pixel,
                tool,
            },
            Tool::Marquee => Press::Marquee {
                from: pixel,
                dragged: false,
            },
            Tool::Move => {
                let rect = clip.filter(|rect| rect.contains(pixel.0, pixel.1))?;
                // The step begins with the cut: putting the pixels back where they stood undoes it all.
                let pixels = self.doc.update(cx, |doc, cx| {
                    doc.checkpoint();
                    let carried = doc.cut(index, rect);
                    cx.notify();
                    carried
                })?;
                self.floating = Some(Floating {
                    pixels,
                    at: (rect.x, rect.y),
                });
                Press::Carry {
                    from: pixel,
                    corner: (rect.x, rect.y),
                }
            }
            _ => return None,
        })
    }

    /// A press with the select tool: a handle of the selected slice resizes it, a slice is selected to be moved,
    /// and where there is no slice the press has nothing to do but pan.
    fn select_or_move(
        &mut self,
        at: Point<Pixels>,
        modifiers: Modifiers,
        cx: &mut Context<Self>,
    ) -> Option<Press> {
        if let Some((index, anchor)) = self.handle_at(at, cx) {
            let rect = self.doc.read(cx).slices.get(index)?.rect;
            return Some(Press::Resize {
                index,
                anchor,
                rect,
                step: false,
            });
        }
        let from = self.sheet_point(at)?;
        let index = self
            .doc
            .read(cx)
            .slice_at(from.0.floor() as i32, from.1.floor() as i32)?;
        // Control toggles a slice and Shift adds it; a plain press makes it the whole selection.
        let was = self.doc.read(cx).is_selected(index);
        if !was || modifiers.control || modifiers.shift {
            self.doc.update(cx, |doc, cx| {
                if modifiers.control || modifiers.shift {
                    doc.toggle_selected(index);
                } else {
                    doc.select([index]);
                }
                cx.notify();
            });
        }
        if !self.doc.read(cx).is_selected(index) {
            // A press that switched a slice off leaves nothing to move.
            return None;
        }
        let doc = self.doc.read(cx);
        let rects = doc
            .selection
            .iter()
            .filter_map(|&index| doc.slices.get(index))
            .map(|slice| slice.rect)
            .collect();
        Some(Press::Move {
            from,
            rects,
            step: false,
        })
    }

    /// The right button went down on the canvas: the eyedropper reads a colour, anything else asks for a menu of
    /// the slice under the pointer, where there are slices.
    fn right_pressed(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        // A picture that is only looked at has no colour to read and no menu.
        if self.options.locked {
            return;
        }
        // A picture the view draws on: the right button draws too, and takes away.
        if self.options.drawn {
            if let Some(at) = self.sheet_pixel_near(event.position) {
                self.pointer = Some(event.position);
                self.press = Some(Press::Drawn { erase: true });
                cx.emit(CanvasEvent::Draw(Draw::Down { at, erase: true }));
                cx.notify();
            }
            return;
        }
        if self.options.tool == Tool::Eyedropper {
            // On the sheet the right button reads the key colour; on a frame there is one colour to read.
            self.pick(event.position, self.shown.is_none(), cx);
            return;
        }
        if self.shown.is_some() {
            return;
        }
        let Some(sheet) = self.cursor_at(event.position, cx) else {
            return;
        };
        // The menu acts on the slice under the pointer, which joins the selection when it is not in it.
        let under = self.doc.read(cx).slice_at(sheet.x, sheet.y);
        if let Some(index) = under
            && !self.doc.read(cx).is_selected(index)
        {
            self.doc.update(cx, |doc, cx| {
                doc.select([index]);
                cx.notify();
            });
        }
        cx.emit(CanvasEvent::Menu {
            at: event.position,
            sheet,
        });
    }

    /// Reads the pixel under `at` and tells the editor: the key colour when `key`, the paper otherwise. Off a
    /// frame, whatever shows or not under the pointer, the colour is one to draw with.
    fn pick(&mut self, at: Point<Pixels>, key: bool, cx: &mut Context<Self>) {
        if let Some(cursor) = self.cursor_at(at, cx) {
            let bgra = if self.shown.is_some() {
                let [blue, green, red, _] = cursor.bgra;
                [blue, green, red, 255]
            } else {
                cursor.bgra
            };
            cx.emit(CanvasEvent::Pick { bgra, key });
        }
    }

    /// A button was let go, wherever in the window that was: what its press set out to do is finished.
    fn released(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let middle = event.button == MouseButton::Middle && self.middle.take().is_some();
        // The right button, drawing on a picture the view draws on, ends its press as the left one does.
        let right = event.button == MouseButton::Right && matches!(self.press, Some(Press::Drawn { erase: true }));
        if event.button != MouseButton::Left && !right {
            if middle {
                cx.notify();
            }
            return;
        }
        let Some(press) = self.press.take() else {
            return;
        };
        match press {
            Press::Draw { .. } => {
                if let Some(rect) = self.live.take() {
                    self.doc.update(cx, |doc, cx| {
                        doc.checkpoint();
                        if let Err(error) = doc.add(rect) {
                            log::debug!("canvas: the slice drawn was not kept: {error}");
                        }
                        cx.notify();
                    });
                }
            }
            Press::Drawn { erase } => {
                if let Some(at) = self.sheet_pixel_near(event.position) {
                    cx.emit(CanvasEvent::Draw(Draw::Up { at, erase }));
                }
            }
            Press::Pick { key } => self.pick(event.position, key, cx),
            Press::Shape { from, tool } => {
                // Let go over a panel or past the window, it is drawn to the frame's nearest pixel.
                if let Some(to) = self.sheet_pixel_near(event.position) {
                    self.put_shape(Shape { tool, from, to }, cx);
                } else {
                    self.shape = None;
                }
            }
            // A click that did not drag draws no selection: it takes the one there is away.
            Press::Marquee { dragged, .. } => {
                if !dragged && self.marquee.take().is_some() {
                    cx.notify();
                }
            }
            Press::Carry { .. } => {
                if let Some(floating) = self.floating.take()
                    && let Some(index) = self.shown
                {
                    self.doc.update(cx, |doc, cx| {
                        doc.paste(index, &floating.pixels, floating.at);
                        cx.notify();
                    });
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// Draws `shape` on the frame on show, as a step.
    fn put_shape(&mut self, shape: Shape, cx: &mut Context<Self>) {
        self.shape = None;
        let Some(index) = self.shown else {
            return;
        };
        let (colour, filled, clip) = (self.options.colour, self.options.filled, self.marquee);
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            match shape.tool {
                Tool::Line => {
                    doc.line(index, shape.from, shape.to, colour, clip);
                }
                Tool::Rectangle => {
                    doc.rectangle(index, shape.rect(), colour, filled, clip);
                }
                _ => {
                    doc.ellipse(index, shape.rect(), colour, filled, clip);
                }
            }
            cx.notify();
        });
    }

    /// The selection from one pixel of the frame on show to another, cut to the frame; `None` when it is no
    /// pixel thick.
    fn rect_between(&self, from: (i32, i32), to: (i32, i32)) -> Option<Rect> {
        let inside = self.bounds();
        let rect = Rect::spanning(from.0, from.1, to.0, to.1).clip_to(inside);
        (!rect.is_empty()).then_some(rect)
    }

    /// A drag with the left button reaches the canvas from anywhere in the window, so a slice follows the
    /// pointer over a panel too.
    fn drag_move(&mut self, event: &DragMoveEvent<Drag>, window: &mut Window, cx: &mut Context<Self>) {
        if event.drag(cx).owner != cx.entity_id() {
            return;
        }
        let at = event.event.position;
        self.pointer = Some(at);
        let Some(press) = self.press.clone() else {
            return;
        };
        let press = match press {
            Press::Pan { last } => {
                self.pan_by(at.x - last.x, at.y - last.y, cx);
                // A drag keeps the cursor its element wore when it began: the open hand, closed for the drag.
                cx.set_active_drag_cursor_style(CursorStyle::ClosedHand, window);
                Press::Pan { last: at }
            }
            Press::Move {
                from,
                rects,
                step,
            } => {
                let Some((sx, sy)) = self.sheet_point_beyond(at) else {
                    return;
                };
                let to = ((sx - from.0).round() as i32, (sy - from.1).round() as i32);
                self.doc.update(cx, |doc, cx| {
                    if !step {
                        doc.checkpoint();
                    }
                    doc.place_selection(&rects, to.0, to.1);
                    cx.notify();
                });
                Press::Move {
                    from,
                    rects,
                    step: true,
                }
            }
            Press::Resize {
                index,
                anchor,
                rect,
                step,
            } => {
                let Some(to) = self.sheet_pixel_near(at) else {
                    return;
                };
                let inside = self.image.as_ref().map_or(Rect::default(), |image| image.rect());
                let now = resized(rect, anchor, to).clip_to(inside);
                self.doc.update(cx, |doc, cx| {
                    if !step {
                        doc.checkpoint();
                    }
                    let _ = doc.set_rect(index, now);
                    cx.notify();
                });
                // What the slice is now is what the next move resizes.
                let rect = self.doc.read(cx).slices.get(index).map_or(rect, |slice| slice.rect);
                Press::Resize {
                    index,
                    anchor,
                    rect,
                    step: true,
                }
            }
            press @ Press::Draw { from } => {
                let Some(to) = self.sheet_pixel_near(at) else {
                    return;
                };
                let inside = self.image.as_ref().map_or(Rect::default(), |image| image.rect());
                self.live = Some(Rect::spanning(from.0, from.1, to.0, to.1).clip_to(inside));
                cx.notify();
                press
            }
            // The pencil and the eraser join where the stroke was to where the pointer is, a pixel a step, so
            // that a stroke has no gap however fast the pointer goes.
            press @ Press::Stroke { .. } => {
                let Press::Stroke { last, tool } = press else {
                    unreachable!("a stroke");
                };
                let Some((index, to)) = self.shown.zip(self.sheet_pixel_near(at)) else {
                    return;
                };
                if to == last {
                    return;
                }
                let (colour, clip) = (self.options.colour, self.marquee);
                self.doc.update(cx, |doc, cx| {
                    if tool == Tool::Pencil {
                        doc.line(index, last, to, colour, clip);
                    } else {
                        doc.erase(index, last, to, clip);
                    }
                    cx.notify();
                });
                Press::Stroke {
                    last: to,
                    tool,
                }
            }
            press @ Press::Drawn { erase } => {
                let Some(at) = self.sheet_pixel_near(at) else {
                    return;
                };
                cx.emit(CanvasEvent::Draw(Draw::Move { at, erase }));
                press
            }
            press @ Press::Shape { from, tool } => {
                let Some(to) = self.sheet_pixel_near(at) else {
                    return;
                };
                let shape = Shape { tool, from, to };
                if self.shape != Some(shape) {
                    self.shape = Some(shape);
                    cx.notify();
                }
                press
            }
            Press::Marquee { from, .. } => {
                let Some(to) = self.sheet_pixel_near(at) else {
                    return;
                };
                if self.marquee != self.rect_between(from, to) {
                    self.marquee = self.rect_between(from, to);
                    cx.notify();
                }
                Press::Marquee {
                    from,
                    dragged: true,
                }
            }
            // The selection follows the pointer from where it went down, as far as the frame lets it go.
            press @ Press::Carry { from, corner } => {
                let Some(to) = self.sheet_pixel_near(at) else {
                    return;
                };
                let Some(size) = self.floating.as_ref().map(|carried| (carried.pixels.w, carried.pixels.h))
                else {
                    return;
                };
                let inside = self.bounds();
                let want = Rect::new(corner.0 + to.0 - from.0, corner.1 + to.1 - from.1, size.0, size.1)
                    .moved_inside(inside);
                let was = self.floating.as_ref().map(Floating::place).expect("carried");
                if (want.x, want.y) != (was.x, was.y) {
                    let (stood, stands) = (was, want);
                    self.floating.as_mut().expect("carried").at = (want.x, want.y);
                    // In the image's pixels, which are the frame's own unless it stands on a stage.
                    let changed = stood
                        .union(stands)
                        .translated(self.frame_at.x, self.frame_at.y);
                    self.stale = self.stale.union(changed);
                    self.refresh(changed, cx);
                    cx.notify();
                }
                press
            }
            // The fill and the eyedropper are over with the press.
            press @ (Press::Pick { .. } | Press::Fill) => press,
        };
        self.press = Some(press);
    }

    /// Takes back a step, or brings one back.
    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        // On a picture a view draws on, the step is the view's document's, and the editor's to
        // take.
        if self.options.drawn {
            cx.emit(CanvasEvent::Step(back));
            return;
        }
        // Nothing is taken back or brought again while a picture is over the frame: the picture is of the
        // document as it stands.
        if self.over.is_some() {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            if back {
                doc.undo();
            } else {
                doc.redo();
            }
            cx.notify();
        });
    }

    /// Takes the selection away: the slices on the sheet, the pixels inside the selection on a frame.
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.over.is_some() || self.options.drawn {
            // On a picture the view draws on, the key is the view's, if it is anyone's.
            cx.propagate();
            return;
        }
        let inside = self.shown.zip(self.marquee);
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if let Some((index, rect)) = inside {
                doc.clear(index, rect, None);
            } else {
                doc.delete_selection();
            }
            cx.notify();
        });
    }

    /// Moves the selection by (`dx`, `dy`) pixels; `far` makes it ten of them. On the sheet the selected slices
    /// go; on a frame the pixels inside the selection, and the selection with them.
    fn nudge(&mut self, dx: i32, dy: i32, far: bool, cx: &mut Context<Self>) {
        if self.over.is_some() || self.options.drawn {
            return;
        }
        let times = if far { 10 } else { 1 };
        let (dx, dy) = (dx * times, dy * times);
        let carried = self.shown.zip(self.marquee);
        if let Some((index, rect)) = carried {
            // As far as the frame lets the selection go.
            let inside = self.bounds();
            let to = rect.translated(dx, dy).moved_inside(inside);
            self.doc.update(cx, |doc, cx| {
                doc.checkpoint();
                if let Some(pixels) = doc.cut(index, rect) {
                    doc.paste(index, &pixels, (to.x, to.y));
                }
                cx.notify();
            });
            self.marquee = Some(to);
            cx.notify();
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.move_selection(dx, dy);
            cx.notify();
        });
    }

    /// Selects the next slice round the list, or the one before. With nothing selected the key goes on to move
    /// the focus, so that the keyboard is not held by the canvas.
    fn step_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.options.drawn {
            // The key goes on to move the focus: the view's list may take it.
            cx.propagate();
            return;
        }
        // On a frame, Tab goes on to the next frame and back: the editor knows them.
        if self.shown.is_some() {
            cx.emit(CanvasEvent::StepFrame(forward));
            return;
        }
        let stepped = self.doc.update(cx, |doc, cx| {
            if doc.selection.is_empty() {
                return false;
            }
            doc.step_selection(forward);
            cx.notify();
            true
        });
        if !stepped {
            cx.propagate();
        }
    }

    /// Escape: on the sheet the slices are unselected; on a frame the selection goes, and with none there the
    /// editor may leave the frame.
    fn deselect(&mut self, cx: &mut Context<Self>) {
        if self.options.drawn {
            // On a picture the view draws on, Escape is the view's.
            cx.propagate();
            return;
        }
        if self.over.is_some() {
            // The picture over the frame goes first, before the selection; the editor knows what it is.
            cx.emit(CanvasEvent::LeaveBatch);
            return;
        }
        if self.shown.is_some() {
            if self.marquee.take().is_some() {
                cx.notify();
            } else {
                cx.emit(CanvasEvent::LeaveFrame);
            }
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.select(Vec::new());
            cx.notify();
        });
    }

    /// A key chose a tool.
    fn take_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        cx.emit(CanvasEvent::Tool(tool));
    }

    /// Ctrl and an arrow asked to carry the frame of the moment on show. With no animation on show, nothing.
    fn carry_moment(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        if self.options.stage.is_some() {
            cx.emit(CanvasEvent::Carry(dx, dy));
        }
    }

    /// A key went down or came up: the canvas pans while the space bar is held.
    fn space_key(&mut self, event: &KeyPress, down: bool, cx: &mut Context<Self>) {
        let held = down && event.keystroke().key == "space";
        if held != self.space {
            self.space = held;
            cx.notify();
        }
    }

    /// Whether the pointer is over the selection in the frame on show.
    fn over_marquee(&self) -> bool {
        self.marquee.is_some_and(|rect| {
            self.hover
                .is_some_and(|hover| rect.contains(hover.x, hover.y))
        })
    }

    /// The cursor over the canvas: what the pointer would do there.
    fn cursor_style(&self, cx: &App) -> CursorStyle {
        if self.space {
            return CursorStyle::OpenHand;
        }
        // A picture that is only looked at is panned.
        if self.options.locked {
            return CursorStyle::OpenHand;
        }
        // On a frame the tools draw in a crosshair, the move tool holds a hand over what it carries.
        if self.shown.is_some() {
            return match self.options.tool {
                Tool::Move if self.over_marquee() => CursorStyle::PointingHand,
                Tool::Eyedropper => CursorStyle::Crosshair,
                _ if self.hover.is_some() => CursorStyle::Crosshair,
                _ => CursorStyle::Arrow,
            };
        }
        match self.options.tool {
            Tool::Eyedropper => CursorStyle::Crosshair,
            Tool::New => {
                if self.hover.is_some() {
                    CursorStyle::Crosshair
                } else {
                    CursorStyle::Arrow
                }
            }
            // The other tools are for frames, where the pointer is not; there they would pan.
            _ => {
                if let Some((_, anchor)) = self.pointer.and_then(|at| self.handle_at(at, cx)) {
                    let (_, down) = overlay::ANCHORS[anchor];
                    // gpui has no cursor for a diagonal pull.
                    return if down == 0.5 {
                        CursorStyle::ResizeLeftRight
                    } else {
                        CursorStyle::ResizeUpDown
                    };
                }
                if self.hover_slice.is_some() {
                    CursorStyle::Arrow
                } else {
                    CursorStyle::OpenHand
                }
            }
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
        let stalled = gaps.iter().filter(|gap| **gap >= Duration::from_millis(100)).count();
        Self {
            frames,
            seconds,
            mean_ms: mean(&gaps),
            p95_ms: stats(&mut gaps.clone()).1,
            max_ms: stats(&mut gaps).2,
            work_mean_ms,
            work_p95_ms,
            work_max_ms,
            stalled,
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
        let cursor = self.cursor_style(cx);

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
        let prepaint = move |bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App| -> (Pass, Instant) {
            let begun = Instant::now();
            let scale_factor = window.scale_factor();
            let device = bounds.to_device_pixels(scale_factor);
            let view = (device.size.width.0 as f32, device.size.height.0 as f32);
            let origin = (device.origin.x.0 as f32, device.origin.y.0 as f32);
            let (stale, whole, hidden, options) = this.update(cx, |canvas, cx| {
                canvas.origin = origin;
                canvas.view_resized(view, scale_factor, cx);
                canvas.tick(cx);
                let stale = std::mem::take(&mut canvas.stale);
                // The frame the editor asks for takes the sheet's place, or gives it back, and the part of it
                // that changed is written into what is on show, before a tile is cut from it. A stage drawn
                // again whole makes every tile stale.
                let whole = canvas.settle_frame(stale, cx);
                canvas.view_resized(view, scale_factor, cx);
                // Another image, or the same one drawn again whole: what lies under the pointer is read again.
                if whole {
                    canvas.hover_again(cx);
                }
                let stale = if whole {
                    canvas.image.as_ref().map_or(stale, |image| image.rect())
                } else {
                    stale
                };
                // The preview leaves out what export leaves out of the slices; a frame already shows that.
                let hidden = (canvas.options.preview && canvas.shown.is_none()).then_some(());
                (stale, whole, hidden, canvas.options)
            });
            let (image, viewport) = {
                let canvas = this.read(cx);
                let Some(image) = canvas.image.clone() else {
                    return (
                        Pass {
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
                store.tiles(&image, viewport, view, hidden.as_deref(), whole, window)
            });
            let drawn = options.overlay.then(|| {
                let canvas = this.read(cx);
                let doc = canvas.doc.read(cx);
                let frame = canvas.shown.is_some().then(|| {
                    // All of it in the image's pixels: the tools keep to the frame's own, where the frame
                    // stands in the image.
                    let at = canvas.frame_at;
                    let over = |rect: Rect| rect.translated(at.x, at.y);
                    overlay::OnFrame {
                        frame: at,
                        marquee: canvas.marquee.map(over),
                        carried: canvas.floating.as_ref().map(Floating::place).map(over),
                        shape: canvas
                            .shape
                            .map(|shape| {
                                shape
                                    .pixels(canvas.options.filled, canvas.marquee)
                                    .into_iter()
                                    .map(|(x, y)| (x + at.x, y + at.y))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    }
                });
                Drawn {
                    frame,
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
                Pass {
                    tiles,
                    drawn,
                    viewport,
                    scale_factor,
                },
                begun,
            )
        };

        let paint = move |bounds: Bounds<Pixels>, (pass, begun): (Pass, Instant), window: &mut Window, cx: &mut App| {
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    released(event, window, cx);
                }
            });
            for tile in &pass.tiles {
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
            if let Some(drawn) = &pass.drawn {
                // The slices large enough to hold a number get one.
                let least = f32::from(overlay::NUMBER_SIZE) * 1.3 * pass.scale_factor;
                let numbered: Vec<usize> = drawn
                    .slices
                    .iter()
                    .enumerate()
                    .filter(|(_, rect)| {
                        rect.intersects(drawn.seen) && rect.h as f32 * pass.viewport.scale >= least
                    })
                    .map(|(index, _)| index)
                    .collect();
                let labels = painted.update(cx, |canvas, _| canvas.labels(&numbered, window, &font, ink.number));
                overlay::paint(window, cx, drawn, bounds, pass.viewport, pass.scale_factor, &ink, &labels);
            }
            painted.update(cx, |canvas, cx| {
                canvas.worked(begun.elapsed());
                canvas.paints += 1;
                canvas.painted(cx)
            });
            if painted.read(cx).wants_frame(cx) {
                window.request_animation_frame();
            }
        };

        div()
            .id("canvas")
            // A picture that is only looked at takes no keys: the tools and the steps through the frames are for
            // what the canvas shows of the document.
            .when(!self.options.locked, |canvas| {
                canvas.key_context(keys::CONTEXT)
            })
            .track_focus(&focus)
            .size_full()
            .bg(gpui::checkerboard(theme.colors.sunken, 8.0))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_exit(cx.listener(Self::mouse_exit))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::middle_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::pressed))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::right_pressed))
            .on_scroll(cx.listener(Self::scroll))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(true, None, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(false, None, cx)))
            .on_action(cx.listener(|this, _: &ZoomActual, _, cx| this.actual_size(cx)))
            .on_action(cx.listener(|this, _: &ZoomFit, _, cx| this.fit(cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| this.step(true, cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| this.step(false, cx)))
            .on_action(cx.listener(|this, _: &Delete, _, cx| this.delete(cx)))
            .on_action(cx.listener(|this, _: &NudgeUp, _, cx| this.nudge(0, -1, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeDown, _, cx| this.nudge(0, 1, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeLeft, _, cx| this.nudge(-1, 0, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeRight, _, cx| this.nudge(1, 0, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeUpFar, _, cx| this.nudge(0, -10, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeDownFar, _, cx| this.nudge(0, 10, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeLeftFar, _, cx| this.nudge(-10, 0, false, cx)))
            .on_action(cx.listener(|this, _: &NudgeRightFar, _, cx| this.nudge(10, 0, false, cx)))
            .on_action(cx.listener(|this, _: &NextSlice, _, cx| this.step_selection(true, cx)))
            .on_action(cx.listener(|this, _: &PrevSlice, _, cx| this.step_selection(false, cx)))
            .on_action(cx.listener(|this, _: &Deselect, _, cx| this.deselect(cx)))
            .on_action(cx.listener(|this, _: &ToolPencil, _, cx| this.take_tool(Tool::Pencil, cx)))
            .on_action(cx.listener(|this, _: &ToolEraser, _, cx| this.take_tool(Tool::Eraser, cx)))
            .on_action(cx.listener(|this, _: &ToolFill, _, cx| this.take_tool(Tool::Fill, cx)))
            .on_action(cx.listener(|this, _: &ToolLine, _, cx| this.take_tool(Tool::Line, cx)))
            .on_action(cx.listener(|this, _: &ToolRectangle, _, cx| this.take_tool(Tool::Rectangle, cx)))
            .on_action(cx.listener(|this, _: &ToolEllipse, _, cx| this.take_tool(Tool::Ellipse, cx)))
            .on_action(cx.listener(|this, _: &ToolMarquee, _, cx| this.take_tool(Tool::Marquee, cx)))
            .on_action(cx.listener(|this, _: &ToolMove, _, cx| this.take_tool(Tool::Move, cx)))
            .on_action(cx.listener(|this, _: &ToolEyedropper, _, cx| this.take_tool(Tool::Eyedropper, cx)))
            .on_action(cx.listener(|_, _: &TogglePlay, _, cx| cx.emit(CanvasEvent::TogglePlay)))
            .on_action(cx.listener(|this, _: &CarryUp, _, cx| this.carry_moment(0, -1, cx)))
            .on_action(cx.listener(|this, _: &CarryDown, _, cx| this.carry_moment(0, 1, cx)))
            .on_action(cx.listener(|this, _: &CarryLeft, _, cx| this.carry_moment(-1, 0, cx)))
            .on_action(cx.listener(|this, _: &CarryRight, _, cx| this.carry_moment(1, 0, cx)))
            .on_action(cx.listener(|this, _: &CarryUpFar, _, cx| this.carry_moment(0, -10, cx)))
            .on_action(cx.listener(|this, _: &CarryDownFar, _, cx| this.carry_moment(0, 10, cx)))
            .on_action(cx.listener(|this, _: &CarryLeftFar, _, cx| this.carry_moment(-10, 0, cx)))
            .on_action(cx.listener(|this, _: &CarryRightFar, _, cx| this.carry_moment(10, 0, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.space_key(&KeyPress::Down(event), true, cx)
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                this.space_key(&KeyPress::Up(event), false, cx)
            }))
            .on_drag(Drag { owner: cx.entity_id() }, |_, _, _, cx| cx.new(|_| Ghost))
            .on_drag_move::<Drag>(cx.listener(Self::drag_move))
            .when(panning, |el| el.cursor_grabbing())
            .when(!panning, |el| el.cursor(cursor))
            // A canvas with no size of its own lays out at nothing, so it covers its box.
            .child(canvas(prepaint, paint).absolute().top_0().left_0().size_full())
    }
}
