//! The window's root: the shell around the canvas, and the ways a sheet gets opened and cut, a frame made of it
//! and shown, frames and slices written out, and all of it kept in a project file and read back from one.

use std::{
    io::Read as _,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use ely_core::{
    buttons::{Button, ButtonVariant},
    feedback::{Toast, ToastViewport, Toaster},
    forms::{InputEvent, TextInput},
    menus::{ContextMenu, Menu, MenuItem},
    overlays::Dialog,
    primitives::{FocusScope, Severity},
    shell::{ResizeBorder, TitleBar, guard_close},
    theme::{ActiveTheme, TextSize, Theme},
};
use anyhow::Context as _;
use gpui::{
    AnyElement, AnyWindowHandle, App, Context, Decorations, Entity, ExternalPaths, FocusHandle, Hsla,
    IntoElement, InteractiveElement, ParentElement, PathPromptOptions, Pixels, Point, Render,
    SharedString, Subscription, Task, Window, div, px,
    prelude::*,
};

use sprite_core::{
    DEFAULT_TEMPLATE, Document, ExportOptions, FrameSize, Rect, SheetImage, Skin, SliceMode,
    SliceParams, SliceRun, Viewport,
    animation::{Animation, DEFAULT_MS, FARTHEST, LEAST_MS, MOST_MS, Moment},
    background::Background,
    batch,
    colour::Colour,
    export::{self, FramePlan, FramesReport},
    pack,
    palette::{self, Palette, Source},
    project,
    reel::{self, Reel},
    slicer,
};

use crate::{
    args::Args,
    canvas::{Canvas, CanvasEvent, Cursor, Options, PerfReport, Stage, Start, Tool, Verify},
    i18n,
    keys::{Export, Generate, Open, Save, SaveAs, Split},
    parts::{Parts, thumbs::Thumbs},
    panels::{
        self,
        animation_list::AnimationList,
        columns::{ColumnDrag, ColumnPress, Side, column},
        frame_list::FrameList,
        pick::{self, Picked, Picker},
        slice_list::SliceList,
        timeline::Timeline,
        toolbar::Bar,
    },
    settings::{Column, Generator, Settings, Source as ConfigSource},
    slice::sheet_names,
    studio::Studio,
};

/// How many moments before and after the one on show the onion skin can reach.
const SKIN_MOST: u8 = 5;

/// How many slices the checks' animation is made of.
const ANIMATED: usize = 13;

/// How narrow and how wide a column beside the canvas may be dragged.
const COLUMN_LEAST: f32 = 200.0;
const COLUMN_MOST: f32 = 520.0;

/// How long the settings wait to be written after their last change, while a column is dragged or the window
/// resized: changed again before that, the writing waits again.
const SETTLE: Duration = Duration::from_millis(500);

/// Which list the column right of the canvas shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Slices,
    Frames,
    Animations,
    Palette,
}

/// Which batch operation the panel has chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Replace,
    Despeckle,
    Outline,
}

/// Which frames a batch operation is done to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Frame,
    All,
}

/// What the eyedropper's next reading is for, when it is not the brush's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picking {
    /// The colour a replace takes from a frame.
    ReplaceFrom,
}

/// What is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opened {
    /// A sheet read from its own file.
    Sheet(PathBuf),
    /// A project file: the sheet and everything made of it.
    Project(PathBuf),
}

impl Opened {
    /// The file.
    pub fn path(&self) -> &Path {
        match self {
            Self::Sheet(path) | Self::Project(path) => path,
        }
    }
}

impl From<List> for project::Listing {
    fn from(list: List) -> Self {
        match list {
            List::Slices => Self::Slices,
            List::Frames => Self::Frames,
            List::Animations => Self::Animations,
            List::Palette => Self::Palette,
        }
    }
}

impl From<project::Listing> for List {
    fn from(list: project::Listing) -> Self {
        match list {
            project::Listing::Slices => Self::Slices,
            project::Listing::Frames => Self::Frames,
            project::Listing::Animations => Self::Animations,
            project::Listing::Palette => Self::Palette,
        }
    }
}

/// What a file held, read on a background thread.
pub(crate) enum Loaded {
    /// A sheet, as an image file holds it.
    Sheet(Arc<SheetImage>),
    /// A project file: its sheet and the document made of it.
    Project(Box<project::Opened>),
}

/// What waits on whether what is open is saved first: the window closing, or another file opening.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Going {
    Close,
    Open(PathBuf),
}

/// How wide a column is, as its settings hold it: within the limits a column can be dragged to, and as wide as
/// a column opens when the settings say nothing sensible.
fn column_width(width: f32) -> Pixels {
    let width = width.is_finite().then_some(width).unwrap_or(crate::settings::COLUMN);
    px(width.clamp(COLUMN_LEAST, COLUMN_MOST))
}

/// How wide a column is, as its settings keep it.
fn column_kept(width: Pixels) -> f32 {
    f32::from(width).clamp(COLUMN_LEAST, COLUMN_MOST)
}

/// The size to keep of a window whose bounds are `bounds`, when it kept `kept` until now: a window that is not
/// an ordinary one, maximized or full screen, keeps what it kept; an ordinary one keeps how large it is now.
fn kept_size(bounds: gpui::WindowBounds, kept: Option<(f32, f32)>) -> Option<(f32, f32)> {
    let gpui::WindowBounds::Windowed(bounds) = bounds else {
        return kept;
    };
    let size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    (size.0 >= 1.0 && size.1 >= 1.0).then_some(size)
}

/// A project file that could not be read, so that its failure is said as one of a project and not of a picture.
struct NotProject(anyhow::Error);

impl std::fmt::Debug for NotProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the project could not be read: {:?}", self.0)
    }
}

impl std::fmt::Display for NotProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the project could not be read: {:#}", self.0)
    }
}

impl std::error::Error for NotProject {}

/// What the file at `path` holds: a project, told by its first bytes, or a picture.
pub(crate) fn load(path: &Path) -> anyhow::Result<Loaded> {
    let mut head = [0u8; 64];
    let read = std::fs::File::open(path)
        .with_context(|| format!("could not open {}", path.display()))?
        .read(&mut head)?;
    if project::is_project(&head[..read]) {
        let bytes = std::fs::read(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        return Ok(Loaded::Project(Box::new(
            project::read(&bytes).map_err(|error| anyhow::Error::new(NotProject(error)))?,
        )));
    }
    Ok(Loaded::Sheet(Arc::new(SheetImage::load(path)?)))
}

/// The frame on show as the batch operation would leave it, which the canvas shows in the frame's place.
#[derive(Clone, Debug)]
pub struct Preview {
    /// The picture, as large as the frame.
    pub picture: Arc<SheetImage>,
    /// How many pixels the operation would set.
    pub set: usize,
    /// The selection it was kept to.
    pub clip: Option<Rect>,
}

/// Under this many pixels a blob is a speck, until the panel says otherwise.
const SPECK: u32 = 2;

/// What is to be written once a folder is chosen for it.
enum Writing {
    Frames(FramePlan),
    Frame(FramePlan),
    Reel(Reel, ReelForm),
    /// The frames packed into an atlas.
    Atlas(pack::Plan),
}

/// How wide an atlas is packed unless the panel says otherwise.
const ATLAS_WIDTH: i32 = pack::WIDTH;

/// The form an animation is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReelForm {
    Gif,
    Strip,
}

/// How an animation's playing went, to be held against its times.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayReport {
    /// How many moments had their time on screen measured: every one whose time ran out, the first
    /// among them.
    pub moments: usize,
    /// How long they stayed on screen in all, in seconds.
    pub seconds: f64,
    /// How far each moment's time on screen was from its own, in milliseconds: the mean, and the most.
    pub mean_off_ms: f64,
    pub most_off_ms: f64,
}

/// Whether `back` shows what `shown` does, pixel for pixel where they show. What shows nothing in a picture cut
/// from an atlas, or read from an indexed PNG, keeps no colour: what the frame keeps under it is not the atlas's
/// to say.
fn shows_the_same(back: &export::Picture, shown: &export::Picture) -> bool {
    (back.w, back.h) == (shown.w, shown.h)
        && back
            .bgra
            .chunks_exact(4)
            .zip(shown.bgra.chunks_exact(4))
            .all(|(a, b)| a[3] == b[3] && (a[3] == 0 || a == b))
}

/// `colour` as the colour picker has it.
pub(crate) fn shown(colour: Colour) -> Hsla {
    let [blue, green, red, alpha] = colour.0;
    let share = |channel: u8| f32::from(channel) / 255.0;
    gpui::Rgba {
        r: share(red),
        g: share(green),
        b: share(blue),
        a: share(alpha),
    }
    .into()
}

/// `colour` as the document stores it: blue, green, red, alpha, each the nearest whole share of 255.
fn stored(colour: Hsla) -> Colour {
    let rgba = colour.to_rgb();
    let byte = |share: f32| (share.clamp(0.0, 1.0) * 255.0).round() as u8;
    Colour([byte(rgba.b), byte(rgba.g), byte(rgba.r), byte(rgba.a)])
}

/// What the status bar shows.
pub struct Readout {
    /// The open sheet's file name, or the frame's name while one is on show.
    pub file: Option<SharedString>,
    /// The sheet's size in pixels, or the frame's while one is on show.
    pub size: Option<(i32, i32)>,
    /// The sheet pixel under the cursor.
    pub cursor: Option<Cursor>,
    /// The zoom, in percent.
    pub percent: i32,
    /// How many slices the sheet is cut into; `None` with no sheet, or with a frame on show.
    pub slices: Option<usize>,
    /// How many of them are selected.
    pub selected: usize,
    /// With an animation on show, which of its moments is on show, and how many there are.
    pub moment: Option<(usize, usize)>,
    /// While the document is indexed, how many colours its palette holds.
    pub indexed: Option<usize>,
    /// Whether anything stands otherwise than when the document was last saved.
    pub unsaved: bool,
    /// While a picture is being generated, the steps done and those there are.
    pub generating: Option<(u32, u32)>,
}

/// The window's root view.
pub struct Editor {
    /// The focus scope of the whole window.
    root: FocusHandle,
    canvas: Entity<Canvas>,
    toaster: Entity<Toaster>,
    /// The field a path can be typed into, for when the file dialog is no use.
    path_input: Entity<TextInput>,
    /// The field holding the template the exported files are named by.
    template: Entity<TextInput>,
    /// The field a selected slice's name is typed into.
    name_input: Entity<TextInput>,
    /// The field the frame on show's name is typed into.
    frame_name: Entity<TextInput>,
    /// The list of the slices, in the column right of the canvas.
    list: Entity<SliceList>,
    /// The list of the frames, in the same column.
    frames: Entity<FrameList>,
    /// The list of the animations, in the same column, and the timeline of the one on show.
    animations: Entity<AnimationList>,
    timeline: Entity<Timeline>,
    /// The field the animation on show's name is typed into.
    animation_name: Entity<TextInput>,
    /// Which of the two lists that column shows.
    listing: List,
    settings: Settings,
    /// What is open: the sheet on screen by its file, or the project holding it.
    opened: Option<Opened>,
    /// The sheet's file name, and the same without its extension, as what is open records them: what the
    /// exported files and an atlas are named by.
    sheet: (String, String),
    /// The files opened last, the most recent first, as the toolbar and the welcome page list them.
    recent: Vec<PathBuf>,
    /// The sheet being read.
    opening: Option<PathBuf>,
    /// The scale the first sheet is shown at, when the command line asks for one.
    start_scale: Option<f32>,
    /// Counts the requests to open a sheet, so a slow read cannot overwrite a later one.
    generation: u64,
    loading: Option<Task<()>>,
    /// Where the settings are written when they change; `None` keeps them in memory.
    settings_path: Option<PathBuf>,
    /// What the configuration folder says to the generating view: its models file, and the keys said in the view.
    source: ConfigSource,
    /// The open sheet's slices; empty until a sheet is opened.
    doc: Entity<Document>,
    /// The sheet being cut on a background thread.
    cutting: Option<Task<()>>,
    /// Whether the open sheet's slices are in.
    sliced: bool,
    /// How large the exported pictures are.
    export_size: FrameSize,
    /// The folder the slices were last exported to; one is chosen when there is none.
    export_dir: Option<PathBuf>,
    /// The folder dialog being shown.
    choosing: Option<Task<()>>,
    /// The slices being written on a background thread.
    exporting: Option<Task<()>>,
    /// Whether the column of tools is open, and how wide.
    left_open: bool,
    left_width: Pixels,
    /// Whether the column of slices is open, and how wide.
    right_open: bool,
    right_width: Pixels,
    /// A press on a column's handle, until the drag it starts is over.
    column_press: Option<ColumnPress>,
    /// Whether the canvas is drawn bare, without its slices: for the screenshot check, which reads the sheet's pixels.
    bare: bool,
    /// Whether the canvas shows the frames as export writes them, transparent.
    preview: bool,
    /// Whether the canvas marks the regions the slicer left out.
    show_ignored: bool,
    /// What the pointer does on the canvas.
    tool: Tool,
    /// The frame on show in place of the sheet, by its place among the document's frames. While an animation
    /// is on show it is the frame of its moment.
    frame: Option<usize>,
    /// The animation on show in place of the sheet, by its place among the document's animations, and which of
    /// its moments is on show.
    animation: Option<usize>,
    moment: usize,
    /// Whether the onion skin shows, and how.
    skin_on: bool,
    skin: Skin,
    /// The animation on show playing: the task that carries it from moment to moment, let go of to stop it.
    playing: Option<Task<()>>,
    /// When the moment on show came on show, and how long each moment before it stayed, with its own time.
    since: Instant,
    stays: Vec<(Duration, u32)>,
    /// The colour the pencil, the fill and the shapes draw in.
    colour: Colour,
    /// Whether the rectangle and the ellipse are drawn filled.
    filled: bool,
    /// How far a pixel may be from the colour the fill starts at, each channel from its own, and be filled with it.
    fill_tolerance: u8,
    /// What the folder dialog being shown is to choose a folder for.
    writing: Option<Writing>,
    /// The slice the pointer asked a menu for, and the request to open it: a number new each time, and where.
    menu_at: Option<Cursor>,
    menu: Option<(u64, Point<Pixels>)>,
    /// Counts the requests to cut the sheet again, so a slow one cannot overwrite a later one.
    cut_serial: u64,
    /// Whether the template in its field can name files, and why not when it cannot.
    template_ok: bool,
    template_problem: Option<SharedString>,
    /// How wide an atlas is packed.
    atlas_width: i32,
    /// How many colours the palette is kept to when one is extracted.
    palette_limit: u16,
    /// The palette being looked for on a background thread.
    extracting: Option<Task<()>>,
    /// Which batch operation the panel has chosen.
    operation: Operation,
    /// The colour a replace takes from a frame; what it puts there is the brush's colour.
    replace_from: Colour,
    /// How far a pixel may be from that colour, each channel from its own, and still be of it.
    tolerance: u8,
    /// Under how many pixels a blob is a speck.
    speck: u32,
    /// Whether the outline takes the pixels a sprite touches only at a corner too.
    corners: bool,
    /// Which frames a batch operation is done to.
    scope: Scope,
    /// Whether the frame on show is shown as the batch operation would leave it.
    previewing: bool,
    /// The preview as it last came back from the thread that worked it out.
    batch_preview: Option<Preview>,
    /// Counts the previews asked for, so that one which comes back late stands for nothing.
    preview_serial: u64,
    /// The preview being worked out on a background thread.
    preview_task: Option<Task<()>>,
    /// What the eyedropper's next reading is for, when it is not the brush's colour.
    picking: Option<Picking>,
    /// The tool that was in hand before the eyedropper was taken up to read one colour.
    before_picking: Option<Tool>,
    /// Whether to save first is being asked: the window is to close or another file to open, and something in
    /// what is open is not saved.
    asking: Option<Going>,
    /// Answered that it is to be saved first: the window closes or the other file opens once it is written,
    /// and stays if it is not.
    leaving: Option<Going>,
    /// The window the editor is the root of, to close it when it may.
    window: AnyWindowHandle,
    /// The title the window was last given, so that it is given a new one only when it changes.
    title: SharedString,
    /// The generating view, made the first time it is opened and kept, with its results, until the window goes.
    studio: Option<Entity<Studio>>,
    /// Whether the generating view stands in place of the sheet and the columns.
    studio_open: bool,
    /// The parts view, made the first time it is opened and kept, with its pictures, until the
    /// window goes.
    parts: Option<Entity<Parts>>,
    /// Whether the parts view stands in place of the sheet and the columns.
    parts_open: bool,
    /// The dialog picking slices of the open sheet for a view, while it is open.
    picker: Option<pick::Pick>,
    /// The small pictures the dialog shows of the slices, kept while it is open.
    pick_thumbs: Thumbs,
    /// While a picture is being generated, the steps done and those there are, whether or not the view is open.
    generating: Option<(u32, u32)>,
    /// The writing of the settings that waits for them to stop changing; let go of when they change again.
    settling: Option<Task<()>>,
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
        // The system's close and the close button of a title bar the app draws both ask first whether the window
        // may go.
        let guard = cx.weak_entity();
        guard_close(window, cx, move |window, cx| {
            guard
                .update(cx, |editor, cx| editor.may_close(window, cx))
                .unwrap_or(true)
        });
        let handle = window.window_handle();
        let doc = cx.new(|_| Document::empty());
        let canvas = cx.new(|cx| Canvas::new(doc.clone(), cx));
        let toaster = cx.new(|_| Toaster::default());
        let path_input = cx.new(|cx| {
            TextInput::new(window, cx).placeholder_key("welcome.path_placeholder")
        });
        let template = cx.new(|cx| {
            let mut input = TextInput::new(window, cx);
            input.set_text(DEFAULT_TEMPLATE, cx);
            input
        });
        let name_input = cx.new(|cx| {
            TextInput::new(window, cx).placeholder_key("props.name_placeholder")
        });
        let frame_name = cx.new(|cx| {
            TextInput::new(window, cx).placeholder_key("frame.name_placeholder")
        });
        let animation_name = cx.new(|cx| {
            TextInput::new(window, cx).placeholder_key("anim.name_placeholder")
        });
        let list = cx.new(|cx| SliceList::new(doc.clone(), cx));
        let editor = cx.weak_entity();
        let frames = cx.new(|cx| FrameList::new(doc.clone(), editor.clone(), cx));
        let animations = cx.new(|cx| AnimationList::new(doc.clone(), editor.clone(), cx));
        let timeline = cx.new(|cx| Timeline::new(doc.clone(), editor, cx));
        let subscriptions = vec![
            // Follow the system's light and dark. A desktop may also hand the title bar over
            // while the window is up, so the shell is laid out again.
            cx.observe_window_appearance(window, |_, window, cx| {
                Theme::set_mode(window.appearance().into(), cx);
                cx.notify();
            }),
            // The window's size is kept, to open as large the next time.
            cx.observe_window_bounds(window, |this, window, cx| this.resized(window, cx)),
            cx.subscribe(&canvas, |this, _, event: &CanvasEvent, cx| {
                // While the parts view stands over the canvas, the pointer is the view's, a tool
                // key is a tool of the region, and a step is the view's document's.
                if this.parts_open {
                    if let Some(parts) = &this.parts {
                        parts.update(cx, |parts, cx| parts.canvas_event(event, cx));
                    }
                    return;
                }
                // While the generating view stands over the canvas, what the canvas says of the document is
                // of a picture that is only looked at.
                if this.studio_open {
                    return;
                }
                match event {
                    CanvasEvent::Hover(_) => cx.notify(),
                    CanvasEvent::Pick { bgra, key } => this.picked(Colour(*bgra), *key, cx),
                    CanvasEvent::Menu { at, sheet } => {
                        this.menu_at = Some(*sheet);
                        let number = this.menu.map_or(0, |(number, _)| number) + 1;
                        this.menu = Some((number, *at));
                        cx.notify();
                    }
                    CanvasEvent::Tool(tool) => {
                        // A tool goes in hand only where the pointer can use it.
                        let works = if this.frame.is_some() {
                            tool.on_frame()
                        } else {
                            tool.on_sheet()
                        };
                        if works {
                            this.set_tool(*tool, cx);
                        }
                    }
                    CanvasEvent::LeaveFrame => this.show_sheet(cx),
                    CanvasEvent::FrameGone => this.show_stands(cx),
                    CanvasEvent::StepFrame(forward) => this.step_frame(*forward, cx),
                    CanvasEvent::TogglePlay => this.toggle_play(cx),
                    CanvasEvent::LeaveBatch => this.cancel_preview(cx),
                    CanvasEvent::Carry(dx, dy) => this.nudge_moment(*dx, *dy, cx),
                    CanvasEvent::Draw(_) | CanvasEvent::Step(_) => {}
                }
            }),
            cx.subscribe(&path_input, |this, _, event: &InputEvent, cx| {
                if *event == InputEvent::Submit {
                    let typed = this.path_input.read(cx).text().to_string();
                    this.open_typed(typed, cx);
                }
            }),
            // The slices changed, or which of them is selected: every panel shows them, and what is on show
            // has to still be there.
            cx.observe(&doc, |this, _, cx| this.show_stands(cx)),
            cx.subscribe(&template, |this, _, event: &InputEvent, cx| {
                if *event == InputEvent::Changed {
                    this.template_changed(cx);
                }
            }),
            cx.subscribe_in(&name_input, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Submit) {
                    let _ = window;
                    this.name_committed(cx);
                }
            }),
            cx.subscribe_in(&frame_name, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Submit) {
                    let _ = window;
                    this.frame_name_committed(cx);
                }
            }),
            cx.subscribe_in(&animation_name, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Blur | InputEvent::Submit) {
                    let _ = window;
                    this.animation_name_committed(cx);
                }
            }),
        ];
        let (left, right) = (settings.left, settings.right);
        // What the configuration folder says is read once; an editor that keeps nothing in files reads none.
        let source = match &settings_path {
            Some(path) => path
                .parent()
                .filter(|folder| !folder.as_os_str().is_empty())
                .map_or_else(ConfigSource::default, ConfigSource::load_from),
            None => ConfigSource::default(),
        };
        let mut editor = Self {
            root,
            canvas,
            toaster,
            path_input,
            template,
            name_input,
            frame_name,
            animation_name,
            list,
            frames,
            animations,
            timeline,
            listing: List::Slices,
            settings,
            opened: None,
            sheet: (String::new(), String::new()),
            recent: Vec::new(),
            opening: None,
            start_scale: start.scale,
            generation: 0,
            loading: None,
            settings_path,
            source,
            doc,
            cutting: None,
            sliced: false,
            export_size: FrameSize::Keep,
            export_dir: None,
            choosing: None,
            exporting: None,
            left_open: left.open,
            left_width: column_width(left.width),
            right_open: right.open,
            right_width: column_width(right.width),
            column_press: None,
            bare: start.verify,
            preview: false,
            show_ignored: false,
            tool: Tool::Select,
            frame: None,
            animation: None,
            moment: 0,
            skin_on: false,
            skin: Skin::default(),
            playing: None,
            since: Instant::now(),
            stays: Vec::new(),
            colour: Colour([0, 0, 0, 255]),
            filled: false,
            fill_tolerance: 0,
            writing: None,
            menu_at: None,
            menu: None,
            cut_serial: 0,
            template_ok: true,
            template_problem: None,
            atlas_width: ATLAS_WIDTH,
            palette_limit: palette::MOST as u16,
            extracting: None,
            operation: Operation::Replace,
            replace_from: Colour([0, 0, 0, 255]),
            tolerance: 0,
            speck: SPECK,
            corners: false,
            scope: Scope::Frame,
            previewing: false,
            batch_preview: None,
            preview_serial: 0,
            preview_task: None,
            picking: None,
            before_picking: None,
            asking: None,
            leaving: None,
            window: handle,
            title: SharedString::default(),
            studio: None,
            studio_open: false,
            parts: None,
            parts_open: false,
            picker: None,
            pick_thumbs: Thumbs::default(),
            generating: None,
            settling: None,
            _subscriptions: subscriptions,
        };
        editor.recent = editor.settings.recent.clone();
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

    /// The open sheet's slices.
    pub fn doc(&self) -> &Entity<Document> {
        &self.doc
    }

    /// The list of the slices.
    pub fn list(&self) -> &Entity<SliceList> {
        &self.list
    }

    /// The field a selected slice's name is typed into.
    pub fn name_input(&self) -> &Entity<TextInput> {
        &self.name_input
    }

    /// The field the file names are written by.
    pub fn template(&self) -> &Entity<TextInput> {
        &self.template
    }

    /// The field the frame on show's name is typed into.
    pub fn frame_name(&self) -> &Entity<TextInput> {
        &self.frame_name
    }

    /// The list of the frames.
    pub fn frames(&self) -> &Entity<FrameList> {
        &self.frames
    }

    /// The list of the animations.
    pub fn animations(&self) -> &Entity<AnimationList> {
        &self.animations
    }

    /// The timeline of the animation on show.
    pub fn timeline(&self) -> &Entity<Timeline> {
        &self.timeline
    }

    /// The field the animation on show's name is typed into.
    pub fn animation_name(&self) -> &Entity<TextInput> {
        &self.animation_name
    }

    /// Whether the animation on show is playing.
    pub fn playing(&self) -> bool {
        self.playing.is_some()
    }

    /// The frame on show in place of the sheet, by its place among the document's frames. While an animation is
    /// on show, the frame of its moment.
    pub fn frame(&self) -> Option<usize> {
        self.frame
    }

    /// The frame on show as a picture of its own, showing every layer as they stand together: its
    /// name and its pixels. `None` while an animation is on show or no frame is.
    pub fn shown_frame_picture(&self, cx: &App) -> Option<(String, Arc<SheetImage>)> {
        let index = self.frame.filter(|_| self.animation.is_none())?;
        let doc = self.doc.read(cx);
        let name = doc.frames.get(index)?.name.clone();
        let shown = doc.frame_picture(index)?;
        let image = SheetImage::from_bgra(shown.w, shown.h, shown.bgra).ok()?;
        Some((name, Arc::new(image)))
    }

    /// The animation on show in place of the sheet, by its place among the document's animations.
    pub fn animation(&self) -> Option<usize> {
        self.animation
    }

    /// Which moment of the animation on show is on show.
    pub fn moment(&self) -> usize {
        self.moment
    }

    /// Whether the onion skin shows under the frame on show.
    pub fn skin_on(&self) -> bool {
        self.skin_on
    }

    /// How the onion skin shows.
    pub fn skin(&self) -> Skin {
        self.skin
    }

    /// The colour the pencil, the fill and the shapes draw in.
    pub fn colour(&self) -> Colour {
        self.colour
    }

    /// Whether the rectangle and the ellipse are drawn filled.
    pub fn filled(&self) -> bool {
        self.filled
    }

    /// How far a pixel may be from the colour the fill starts at, each channel from its own, and be filled with it.
    pub fn fill_tolerance(&self) -> u8 {
        self.fill_tolerance
    }

    /// How far a pixel may be from the colour the fill starts at, from nothing to the whole range of a channel.
    pub fn set_fill_tolerance(&mut self, value: f64, cx: &mut Context<Self>) {
        self.fill_tolerance = value.round().clamp(0.0, 255.0) as u8;
        cx.notify();
    }

    /// Shows the slices or the frames in the column right of the canvas.
    pub fn show_list(&mut self, list: List, cx: &mut Context<Self>) {
        if self.listing == list {
            return;
        }
        // The preview is of the palette's panel, which asks for it: leaving that, it goes.
        if self.listing == List::Palette {
            self.leave_preview(cx);
        }
        self.listing = list;
        // A frame put on show stays on show in the list of the frames, as it did in the list of the slices
        // before it. An animation is shown in its own list alone, and the list of the slices is of the sheet.
        if self.animation.is_some() || list == List::Slices {
            self.show_sheet(cx);
        }
        cx.notify();
    }

    /// Which list the column right of the canvas shows.
    pub fn listing(&self) -> List {
        self.listing
    }

    /// What is open: the sheet by its file, or the project holding it; `None` until one is.
    pub fn opened(&self) -> Option<&Opened> {
        self.opened.as_ref()
    }

    /// The sheet's file name, and the same without its extension, as what is open records them.
    pub fn sheet(&self) -> &(String, String) {
        &self.sheet
    }

    /// The files opened last, the most recent first.
    pub fn recent(&self) -> &[PathBuf] {
        &self.recent
    }

    /// Forgets the files opened last.
    pub fn forget_recent(&mut self, cx: &mut Context<Self>) {
        self.settings.recent.clear();
        self.recent.clear();
        self.save_settings();
        cx.notify();
    }

    /// Whether something is being written, which keeps anything else from being.
    pub fn writing(&self) -> bool {
        self.exporting.is_some()
    }

    /// Whether there is something to write out and it can be written.
    pub fn can_export(&self, cx: &App) -> bool {
        self.export_shown(cx).ready
    }

    /// Whether the pointer has asked for a slice's menu since the editor was made.
    pub fn menu_asked(&self) -> bool {
        self.menu.is_some()
    }

    /// The settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// The window's title: the file's name, marked with an asterisk while anything in it stands otherwise than
    /// saved, and the app's name; the app's name alone with nothing open.
    pub fn title(&self, cx: &App) -> SharedString {
        let Some(opened) = &self.opened else {
            return i18n::text(cx, "app.title");
        };
        let marked = match opened.path().file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => opened.path().display().to_string(),
        };
        let marked = if self.doc.read(cx).unsaved() {
            format!("{marked}*")
        } else {
            marked
        };
        i18n::text_with(cx, "app.title_file", &[("file", &marked)])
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

    pub fn readout(&self, cx: &App) -> Readout {
        let canvas = self.canvas.read(cx);
        let doc = self.doc.read(cx);
        // With a frame on show the status bar names it and its size rather than the sheet's; over a
        // view that lays the canvas aside the canvas shows a picture that is neither, sized as it
        // is.
        let frame = self
            .frame
            .filter(|_| !self.studio_open && !self.parts_open)
            .and_then(|index| doc.frames.get(index))
            .map(|frame| (frame.name.clone(), (frame.w, frame.h)));
        Readout {
            file: frame
                .clone()
                .map(|(name, _)| name.into())
                .or_else(|| {
                    self.opened
                        .as_ref()
                        .and_then(|opened| opened.path().file_name())
                        .map(|name| name.to_string_lossy().into_owned().into())
                }),
            size: frame
                .map(|(_, size)| size)
                .or_else(|| canvas.image().map(|image| (image.w, image.h))),
            cursor: canvas.hover(),
            percent: canvas.percent(),
            moment: self.animation.map(|animation| {
                let count = doc.animations.get(animation).map_or(0, |animation| animation.moments.len());
                (self.moment.min(count.saturating_sub(1)), count)
            }),
            slices: self
                .opened
                .as_ref()
                .filter(|_| self.frame.is_none())
                .map(|_| doc.slices.len()),
            selected: doc.selection.len(),
            indexed: doc
                .indexed
                .then(|| doc.palette.as_ref().map_or(0, |palette| palette.len())),
            unsaved: doc.unsaved(),
            generating: self.generating,
        }
    }

    /// What the toolbar shows. While the parts view is open, the steps are its document's.
    fn bar(&self, cx: &App) -> Bar {
        let doc = self.doc.read(cx);
        // A view that lays the canvas aside stands in the sheet's place, sheet or no sheet.
        let sheet = self.has_image(cx) || self.studio_open || self.parts_open;
        let (undo, redo) = match if self.parts_open { self.parts.as_ref() } else { None } {
            Some(parts) => {
                let parts = parts.read(cx);
                (parts.can_undo(cx), parts.can_redo(cx))
            }
            None => (doc.can_undo(), doc.can_redo()),
        };
        Bar {
            sheet,
            sliced: self.sliced && !doc.slices.is_empty(),
            undo,
            redo,
            project: matches!(self.opened, Some(Opened::Project(_))),
            unsaved: doc.unsaved(),
            // Each recent file by its name, with its folder behind it to tell two of one name apart.
            recent: self.recent.clone(),
            left: self.left_open,
            right: self.right_open,
            studio: self.studio_open,
            parts: self.parts_open,
            zoom: self.zoom_percent(cx),
        }
    }

    /// Whether what was opened last is on screen whole, with its slices in or, for a project, read whole: not
    /// while another file is being read, though what was open before it still stands settled. With nothing
    /// opened and nothing being read, the welcome page stands settled from the first.
    pub fn is_settled(&self, cx: &App) -> bool {
        self.loading.is_none()
            && (self.opened.is_none() || (self.sliced && self.canvas.read(cx).is_settled(cx)))
    }

    /// The canvas's size in device pixels.
    pub fn canvas_size(&self, cx: &App) -> (f32, f32) {
        self.canvas.read(cx).view_size()
    }

    pub fn start_perf(&mut self, seconds: f32, cx: &mut Context<Self>) {
        self.canvas
            .update(cx, |canvas, cx| canvas.start_perf(seconds, cx));
    }

    /// Measures the frame times for `seconds` while the canvas stays where it is, as while an animation
    /// plays on it.
    pub fn start_timing(&mut self, seconds: f32, cx: &mut Context<Self>) {
        self.canvas
            .update(cx, |canvas, cx| canvas.start_still(seconds, cx));
    }

    pub fn perf_report(&self, cx: &App) -> Option<PerfReport> {
        self.canvas.read(cx).perf_report().cloned()
    }

    pub fn verify(&self, shot: &[u8], width: i32, height: i32, cx: &App) -> Option<Verify> {
        self.canvas.read(cx).verify(shot, width, height)
    }

    /// Compares a capture of the window with `picture` pixel for pixel where it is opaque; see
    /// [`Canvas::verify_against`].
    pub fn verify_against(
        &self,
        picture: &SheetImage,
        shot: &[u8],
        width: i32,
        height: i32,
        cx: &App,
    ) -> Option<Verify> {
        self.canvas
            .read(cx)
            .verify_against(picture, shot, width, height)
    }

    /// For the screenshot check: makes a frame of the first slice, paints on it with every tool the way the
    /// canvas calls them, writes it to `png` when one is given, and shows it.
    pub fn paint_check(&mut self, png: Option<&Path>, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let name = self.frame_name_of(0, cx)?;
        let painted: anyhow::Result<usize> = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let frame = doc.frame_from_slice(0, name)?;
            let index = doc.add_frame(frame);
            // The painting is a step of its own.
            doc.checkpoint();
            let (w, h) = (doc.frames[index].w, doc.frames[index].h);
            let red = Colour::rgb(0xFF, 0x00, 0x00);
            let blue = Colour::rgb(0x00, 0x00, 0xFF);
            let gold = Colour::rgb(0xFF, 0xD7, 0x00);
            let lime = Colour::rgb(0x00, 0xE0, 0x50);
            // A line along the top with a stretch erased out of it, and the corner above it filled.
            doc.line(index, (w / 12, 3), (w - 1 - w / 12, 3), red, None);
            doc.erase(index, (w / 3, 3), (w / 3 + w / 12, 3), None);
            doc.fill(index, (0, 0), blue, None);
            // A rectangle's sides, and a filled ellipse beside it.
            doc.rectangle(index, Rect::new(w / 8, h / 4, w / 4, h / 3), gold, false, None);
            doc.ellipse(index, Rect::new(w / 2, h / 4, w / 4, h / 3), gold, true, None);
            // A diagonal, and a line kept to a selection.
            doc.line(index, (w / 10, h - 1 - h / 10), (w / 2, h / 2), lime, None);
            let inside = Rect::new(w / 2 + w / 8, h / 2, w / 4, h / 4);
            doc.line(index, (w / 2, h - 1 - h / 8), (w - 1, h - 1 - h / 8), red, Some(inside));
            // A square carried aside, another turned over, and a quarter turn there and back.
            let square = Rect::new(w / 4, h / 2, w / 12, w / 12);
            if let Some(carried) = doc.cut(index, square) {
                doc.paste(index, &carried, (w / 4 + w / 6, h / 2 + h / 12));
            }
            doc.flip(index, true, Some(Rect::new(w * 3 / 4, h / 2, w / 12, w / 12)));
            doc.rotate(index, 1);
            doc.rotate(index, -1);
            cx.notify();
            Ok(index)
        });
        let index = painted?;
        if let Some(png) = png {
            self.doc.read(cx).frames[index].save(png)?;
        }
        self.show_frame(index, cx);
        Ok(())
    }

    pub fn toggle_language(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        i18n::toggle(cx);
        self.settings.locale = Some(i18n::locale(cx).to_string());
        self.save_settings();
        window.set_window_title(&i18n::text(cx, "app.title"));
        cx.notify();
    }

    /// Shows or hides the column on `side`.
    pub fn toggle_column(&mut self, side: Side, cx: &mut Context<Self>) {
        match side {
            Side::Left => self.left_open = !self.left_open,
            Side::Right => self.right_open = !self.right_open,
        }
        self.kept_columns(cx);
        cx.notify();
    }

    /// The columns as they stand go into the settings, to open as they were left; the file waits for them to
    /// stop changing.
    fn kept_columns(&mut self, cx: &mut Context<Self>) {
        self.settings.left = Column {
            open: self.left_open,
            width: column_kept(self.left_width),
        };
        self.settings.right = Column {
            open: self.right_open,
            width: column_kept(self.right_width),
        };
        self.save_settings_soon(cx);
    }

    /// The window was moved or resized. How large it is goes into the settings while it is an ordinary window,
    /// and the file waits for it to stop changing.
    fn resized(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kept = kept_size(window.window_bounds(), self.settings.window);
        if kept != self.settings.window {
            self.settings.window = kept;
            self.save_settings_soon(cx);
        }
    }

    /// Writes the settings once they have gone [`SETTLE`] without changing: a column's handle or the window's
    /// edge brings a change with every movement of the pointer.
    fn save_settings_soon(&mut self, cx: &mut Context<Self>) {
        if self.settings_path.is_none() {
            return;
        }
        self.settling = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SETTLE).await;
            let _ = this.update(cx, |editor, _| editor.save_settings());
        }));
    }

    /// A press on the handle of the column on `side`.
    pub(crate) fn press_column(&mut self, side: Side, event: &gpui::MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let width = match side {
            Side::Left => self.left_width,
            Side::Right => self.right_width,
        };
        self.column_press = Some(ColumnPress {
            at: event.position.x,
            width,
        });
        cx.notify();
    }

    /// The handle of the column on `side` being dragged: the column follows the pointer, within its limits.
    pub(crate) fn drag_column(
        &mut self,
        side: Side,
        event: &gpui::DragMoveEvent<ColumnDrag>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(press) = self.column_press else {
            return;
        };
        let moved = event.event.position.x - press.at;
        let width = match side {
            Side::Left => press.width + moved,
            Side::Right => press.width - moved,
        }
        .clamp(px(COLUMN_LEAST), px(COLUMN_MOST));
        let current = match side {
            Side::Left => &mut self.left_width,
            Side::Right => &mut self.right_width,
        };
        if width != *current {
            *current = width;
            self.kept_columns(cx);
            cx.notify();
        }
    }

    /// Shows the frames the way export writes them, transparent where they are key colour, or stops.
    pub fn set_preview(&mut self, on: bool, cx: &mut Context<Self>) {
        self.preview = on;
        cx.notify();
    }

    /// Marks the regions the slicer left out as too small, or stops.
    pub fn set_show_ignored(&mut self, on: bool, cx: &mut Context<Self>) {
        self.show_ignored = on;
        cx.notify();
    }

    /// Makes `tool` the one the pointer uses on the canvas.
    pub fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        cx.notify();
    }

    /// The colour the tools draw in, as the colour picker gives it. A preview follows it: a replace and an
    /// outline put the brush's colour in the frame.
    pub fn set_colour(&mut self, colour: Hsla, cx: &mut Context<Self>) {
        self.colour = stored(colour);
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Whether the rectangle and the ellipse are drawn filled.
    pub fn set_filled(&mut self, filled: bool, cx: &mut Context<Self>) {
        self.filled = filled;
        cx.notify();
    }

    /// How a frame made now is named: by the template as it stands while it can name files, and by the sheet's
    /// own name.
    fn naming(&self, cx: &App) -> (String, String) {
        let stem = self.sheet.1.clone();
        let template = self.template.read(cx).text().to_string();
        let template = if self.template_ok {
            template
        } else {
            DEFAULT_TEMPLATE.to_string()
        };
        (template, stem)
    }

    /// What a frame made of the slice at `index` is called: what export would name the slice.
    fn frame_name_of(&self, index: usize, cx: &App) -> anyhow::Result<String> {
        let (template, stem) = self.naming(cx);
        export::name_of(&self.doc.read(cx).slices, index, &template, &stem)
    }

    /// Makes a frame of the one selected slice, showing what export shows of it, and shows it in place of the
    /// sheet. One step.
    pub fn make_frame(&mut self, cx: &mut Context<Self>) {
        let Some(only) = self.doc.read(cx).selection.first().copied() else {
            return;
        };
        let name = self.frame_name_of(only, cx);
        let made: anyhow::Result<usize> = self.doc.update(cx, |doc, cx| {
            let name = name?;
            doc.checkpoint();
            let frame = doc.frame_from_slice(only, name)?;
            let at = doc.add_frame(frame);
            cx.notify();
            Ok(at)
        });
        match made {
            Ok(at) => self.show_frame(at, cx),
            Err(error) => {
                log::error!("frame: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.frame_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Makes a frame of the whole sheet as it is, named after the sheet, and shows it. One step.
    pub fn make_frame_of_sheet(&mut self, cx: &mut Context<Self>) {
        let stem = self.sheet.1.clone();
        let made: anyhow::Result<usize> = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let frame = doc.frame_from_sheet(stem)?;
            let at = doc.add_frame(frame);
            cx.notify();
            Ok(at)
        });
        match made {
            Ok(at) => self.show_frame(at, cx),
            Err(error) => {
                log::error!("frame: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.frame_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// An animation's name that none of the document's has: the sheet's own name, with a number after it as far
    /// as it takes.
    fn free_animation_name(&self, cx: &App) -> String {
        let stem = self.sheet.1.clone();
        let taken: Vec<&str> = self
            .doc
            .read(cx)
            .animations
            .iter()
            .map(|animation| animation.name.as_str())
            .collect();
        (1..)
            .map(|n| if n == 1 { stem.clone() } else { format!("{stem}_{n}") })
            .find(|name| !taken.contains(&name.as_str()))
            .expect("the names run out before the numbers do")
    }

    /// Makes a frame of each slice at `slices`, named as export would name it, and an animation of the frames in
    /// that order, each moment for the usual time. One step. The animation's place.
    fn animate_slices(&mut self, slices: Vec<usize>, cx: &mut Context<Self>) -> anyhow::Result<usize> {
        if slices.is_empty() {
            anyhow::bail!("there are no slices to make an animation of");
        }
        let name = self.free_animation_name(cx);
        let (template, stem) = self.naming(cx);
        let made: anyhow::Result<usize> = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let mut frames = Vec::with_capacity(slices.len());
            for index in slices {
                let named = export::name_of(&doc.slices, index, &template, &stem)?;
                let frame = doc.frame_from_slice(index, named)?;
                frames.push(doc.add_frame(frame));
            }
            let at = doc.add_animation(Animation::new(name, frames, DEFAULT_MS)?)?;
            cx.notify();
            Ok(at)
        });
        let made = made?;
        self.show_animation(made, cx);
        Ok(made)
    }

    /// Makes an animation of a frame of each selected slice, and shows it. One step.
    pub fn make_animation_of_selection(&mut self, cx: &mut Context<Self>) {
        let selected = self.doc.read(cx).selection.clone();
        let made = self.animate_slices(selected, cx);
        let _ = self.animated(made, cx);
    }

    /// Makes an animation of a frame of every slice, in reading order, and shows it. One step.
    pub fn make_animation_of_all(&mut self, cx: &mut Context<Self>) {
        let every: Vec<usize> = (0..self.doc.read(cx).slices.len()).collect();
        let made = self.animate_slices(every, cx);
        let _ = self.animated(made, cx);
    }

    /// Makes an animation of the frames the document holds, in their order, and shows it. One step.
    pub fn make_animation_of_frames(&mut self, cx: &mut Context<Self>) {
        let name = self.free_animation_name(cx);
        let made: anyhow::Result<usize> = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let frames: Vec<usize> = (0..doc.frames.len()).collect();
            let at = doc.add_animation(Animation::new(name, frames, DEFAULT_MS)?)?;
            cx.notify();
            Ok(at)
        });
        let _ = self.animated(made, cx);
    }

    /// Shows the animation that was made, or says why none was. Its place, when there is one.
    fn animated(&mut self, made: anyhow::Result<usize>, cx: &mut Context<Self>) -> anyhow::Result<usize> {
        match made {
            Ok(at) => {
                self.show_animation(at, cx);
                Ok(at)
            }
            Err(error) => {
                log::error!("animation: {error:#}");
                self.toast(
                    i18n::text_with(
                        cx,
                        "error.animation_failed",
                        &[("message", &format!("{error:#}"))],
                    ),
                    cx,
                );
                Err(error)
            }
        }
    }

    /// For the checks on a palette: takes the sheet's palette, makes a frame of the first slice and shows it,
    /// keeps the palette to `colours` colours and turns the indexed mode on, so that the frame shows the
    /// palette's colours alone; the palette's tab is on show. How many colours the sheet has, and how many are
    /// kept.
    pub fn palette_check(&mut self, colours: u16, cx: &mut Context<Self>) -> anyhow::Result<(usize, usize)> {
        let name = self.frame_name_of(0, cx)?;
        self.palette_limit = colours;
        let made = self.doc.update(cx, |doc, cx| -> anyhow::Result<(usize, usize, usize)> {
            doc.checkpoint();
            let frame = doc.frame_from_slice(0, name)?;
            let index = doc.add_frame(frame);
            // The palette of the whole sheet first, to say how many colours there are to keep from; then kept to
            // the limit, and the frame taken to it as the indexed mode comes on.
            doc.checkpoint();
            let found = doc.extract_palette(Source::Sheet, palette::MOST);
            let kept = doc.extract_palette(Source::Sheet, usize::from(colours));
            doc.checkpoint();
            doc.set_indexed(true);
            cx.notify();
            Ok((index, found, kept))
        });
        let (index, found, kept) = made?;
        self.show_frame(index, cx);
        self.show_list(List::Palette, cx);
        Ok((found, kept))
    }

    /// For the checks on a project: makes an animation of the first slices and shows it, paints on the frame of
    /// its first moment with the tools the canvas calls, carries the third moment from where it stands, keeps
    /// the palette to `colours` colours and turns the indexed mode on; then keeps the document as a project to
    /// `path`. What was kept, to hold what is opened against.
    pub fn project_check(
        &mut self,
        colours: u16,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<project::Plan> {
        self.animate_check(false, cx)?;
        self.palette_limit = colours;
        let painted = self.doc.update(cx, |doc, cx| -> anyhow::Result<()> {
            // A stroke, a filled square, the third moment carried and the indexed mode: a step each, as each is
            // from the canvas.
            let index = 0;
            let (w, h) = (doc.frames[index].w, doc.frames[index].h);
            doc.checkpoint();
            doc.line(
                index,
                (w / 12, 3),
                (w - 1 - w / 12, 3),
                Colour::rgb(0xFF, 0x00, 0x00),
                None,
            );
            doc.checkpoint();
            doc.rectangle(
                index,
                Rect::new(w / 3, h / 3, w / 4, h / 4),
                Colour::rgb(0x00, 0xE0, 0x50),
                true,
                None,
            );
            doc.checkpoint();
            doc.set_moment_offset(0, 2, 8, -4)?;
            doc.checkpoint();
            doc.extract_palette(Source::Frames, palette::MOST);
            doc.checkpoint();
            doc.extract_palette(Source::Frames, usize::from(colours));
            doc.checkpoint();
            doc.set_indexed(true);
            cx.notify();
            Ok(())
        });
        painted?;
        // The third moment on show with the skin on: what is opened again has to come back to it by itself.
        self.show_moment(2, cx);
        self.set_skin(true, cx);
        // As the toolbar's saving does: the step under way ends where the copy is taken, and the document stands
        // saved there, so that opening the file again is not a leaving of anything unsaved.
        self.doc.update(cx, |doc, _| doc.settle());
        let plan = self.kept(cx);
        let bytes = project::write(&plan, path)?;
        self.doc.update(cx, |doc, cx| {
            doc.saved();
            cx.notify();
        });
        log::info!("project: {bytes} bytes kept to {}", path.display());
        Ok(plan)
    }

    /// For the checks on a project: what was opened again has to be showing, by itself, what was kept showing:
    /// the animation at the moment that was carried, with the skin on. It shows anything else, that is said and
    /// nothing is held. What the document holds, to hold against what was kept.
    pub fn project_opened(&mut self, cx: &mut Context<Self>) -> anyhow::Result<project::Plan> {
        let shown = (self.animation(), self.moment(), self.skin_on(), self.listing());
        anyhow::ensure!(
            shown == (Some(0), 2, true, List::Animations),
            "opened again, the window shows {shown:?}: not the animation at its third moment with the skin on, as it was kept showing"
        );
        Ok(self.kept(cx))
    }

    /// For the checks on packing: packs the frames into `dir` as the button would, reads the atlas and the file
    /// beside it back, cuts the frames apart, and counts those that show what the document's frames show. How
    /// many frames there are, how many came back, how large the atlas is, and how full it is.
    pub fn pack_check(
        &mut self,
        dir: &Path,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<(usize, usize, (i32, i32), u32)> {
        let doc = self.doc.read(cx);
        let plan = pack::Plan::of(doc, &self.sheet.1, self.atlas_width, self.export_size)?;
        let (size, full) = (plan.size(), plan.full());
        let written = pack::write(&plan, dir)?;
        let atlas = SheetImage::load(&written.png)?;
        let index = pack::read(&std::fs::read(&written.json)?)?;
        let frames = doc.frames.len();
        let alike = pack::cut(&atlas, &index)?
            .iter()
            .zip(&doc.frames)
            .filter(|(back, frame)| shows_the_same(back, &frame.picture()))
            .count();
        Ok((frames, alike, size, full))
    }

    /// For the checks: writes the frame on show as an indexed PNG of the document's palette to `path`, as the
    /// indexed mode writes frames out. How many colours the palette holds, and the frame as it stands.
    pub fn write_indexed(&mut self, path: &Path, cx: &mut App) -> anyhow::Result<(usize, SheetImage)> {
        let doc = self.doc.read(cx);
        let frame = self
            .frame
            .and_then(|index| doc.frames.get(index))
            .context("no frame is on show")?;
        let palette = doc
            .palette
            .as_ref()
            .filter(|_| doc.indexed)
            .context("the document shows no palette's colours")?;
        let picture = frame.picture();
        let stood = SheetImage::from_bgra(picture.w, picture.h, picture.bgra.clone())
            .expect("a frame's picture is the size of the frame");
        export::write_indexed_png(path, &picture, palette)?;
        Ok((palette.len(), stood))
    }

    /// For the checks: the frame on show as it stands in the document.
    pub fn stood_frame(&self, cx: &App) -> Option<SheetImage> {
        let doc = self.doc.read(cx);
        let picture = doc.frame_picture(self.frame.filter(|_| self.animation.is_none())?)?;
        Some(
            SheetImage::from_bgra(picture.w, picture.h, picture.bgra)
                .expect("a frame's picture is the size of the frame"),
        )
    }

    /// For the checks on a batch operation: an outline in the last of the palette's colours, at the corners too,
    /// previewed over the frame on show. What the document says the preview shows.
    pub fn outline_check(&mut self, cx: &mut Context<Self>) -> Option<SheetImage> {
        let last = self
            .doc
            .read(cx)
            .palette
            .as_ref()
            .and_then(|palette| palette.colours.last().copied())
            .unwrap_or(Colour::rgb(0xFF, 0x00, 0x00));
        self.operation = Operation::Outline;
        self.corners = true;
        self.set_colour(shown(last), cx);
        self.preview_batch(true, cx);
        let doc = self.doc.read(cx);
        let (picture, _) = doc.previewed(self.frame?, &self.batch(), self.canvas.read(cx).marquee())?;
        Some(
            SheetImage::from_bgra(picture.w, picture.h, picture.bgra)
                .expect("a preview is the size of the frame"),
        )
    }

    /// Whether the canvas shows what the editor asks of it, as the document has it: the preview of a batch
    /// operation over the frame on show, a frame, an animation's stage, or the sheet laid out whole.
    pub fn shows_asked(&self, cx: &App) -> bool {
        let Some(shown) = self.canvas.read(cx).image() else {
            return false;
        };
        let doc = self.doc.read(cx);
        let alike = |w: i32, h: i32, bgra: &[u8]| (shown.w, shown.h) == (w, h) && shown.bgra == bgra;
        if let Some(preview) = &self.batch_preview {
            return alike(preview.picture.w, preview.picture.h, &preview.picture.bgra);
        }
        if let Some(animation) = self.animation {
            let skin = (self.skin_on && self.playing.is_none()).then_some(self.skin);
            return doc
                .stage(animation, self.moment, skin)
                .is_ok_and(|asked| alike(asked.w, asked.h, &asked.bgra));
        }
        if let Some(frame) = self.frame {
            return doc
                .frame_picture(frame)
                .is_some_and(|asked| alike(asked.w, asked.h, &asked.bgra));
        }
        self.is_settled(cx)
    }

    /// For the checks on an animation: makes one of the first slices, each moment for the usual time, and shows
    /// it. With `onion` the skin shows, two moments each way at half, and the third moment is on show.
    pub fn animate_check(&mut self, onion: bool, cx: &mut Context<Self>) -> anyhow::Result<usize> {
        let count = self.doc.read(cx).slices.len().min(ANIMATED);
        let made = self.animate_slices((0..count).collect(), cx);
        let at = self.animated(made, cx)?;
        if onion {
            self.skin_on = true;
            self.skin = Skin {
                before: 2,
                after: 2,
                opacity: 50,
            };
            self.show_moment(2, cx);
        }
        Ok(at)
    }

    /// How many moments the animation on show has.
    pub fn moment_count(&self, cx: &App) -> usize {
        self.shown_animation(cx).map_or(0, |animation| animation.moments.len())
    }

    /// What the document says the canvas shows of the animation on show, skin and all: for the checks, which
    /// hold the window against it.
    pub fn shown_stage(&self, cx: &App) -> Option<SheetImage> {
        let picture = self.doc.read(cx).stage(
            self.animation?,
            self.moment,
            self.skin_on.then_some(self.skin),
        ).ok()?;
        SheetImage::from_bgra(picture.w, picture.h, picture.bgra).ok()
    }

    /// Where the canvas lies and how it shows what is on show: its viewport, its size in device pixels, its
    /// corner in the window in device pixels, and the device pixels in a point. For the checks, which read
    /// the window.
    pub fn placement(&self, cx: &App) -> Option<(Viewport, (f32, f32), (f32, f32), f32)> {
        let canvas = self.canvas.read(cx);
        if canvas.image().is_none() {
            return None;
        }
        let origin = canvas.origin_points();
        let by = canvas.scale_factor();
        Some((
            canvas.viewport(),
            canvas.view_size(),
            (f32::from(origin.x) * by, f32::from(origin.y) * by),
            by,
        ))
    }

    /// How many frames the canvas has painted; see [`Canvas::painted`].
    pub fn paints(&self, cx: &App) -> u64 {
        self.canvas.read(cx).paints()
    }

    /// Whether the canvas shows the animation on show as the document has it now: once the frame that drew
    /// the moment on show has been laid out. For the checks, which read the window.
    pub fn shows_stage(&self, cx: &App) -> bool {
        let Some(shown) = self.canvas.read(cx).image() else {
            return false;
        };
        let Some(stage) = self.shown_stage(cx) else {
            return false;
        };
        (shown.w, shown.h) == (stage.w, stage.h) && shown.bgra == stage.bgra
    }

    /// How the animation on show stands: its stage, whether it repeats, and how long each moment shows.
    pub fn animation_times(&self, cx: &App) -> Option<(Rect, bool, Vec<u32>)> {
        let doc = self.doc.read(cx);
        let animation = doc.animations.get(self.animation?)?;
        let (w, h) = animation.stage_size(&doc.frames)?;
        Some((
            Rect::new(0, 0, w, h),
            animation.repeat,
            animation.moments.iter().map(|moment| moment.ms).collect(),
        ))
    }

    /// Shows the frame at `index` in place of the sheet, with the tools that work on it and its list.
    pub fn show_frame(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.doc.read(cx).frames.get(index).is_none() {
            return;
        }
        self.leave_preview(cx);
        self.leave_animation();
        self.frame = Some(index);
        self.listing = List::Frames;
        if !self.tool.on_frame() {
            self.tool = self.tool.elsewhere();
        }
        let start = self.frame_start();
        self.canvas.update(cx, |canvas, cx| canvas.show_frame(start, cx));
        cx.notify();
    }

    /// Shows the sheet again, with the tools that work on it.
    pub fn show_sheet(&mut self, cx: &mut Context<Self>) {
        self.leave_preview(cx);
        self.leave_animation();
        if self.frame.take().is_some() && !self.tool.on_sheet() {
            self.tool = self.tool.elsewhere();
        }
        cx.notify();
    }

    /// No frame is on show from now on, and the tools are the sheet's.
    fn leave_frame(&mut self) {
        self.leave_animation();
        self.frame = None;
        if !self.tool.on_sheet() {
            self.tool = self.tool.elsewhere();
        }
    }

    /// No animation is on show from now on, and none is playing.
    fn leave_animation(&mut self) {
        self.animation = None;
        self.moment = 0;
        self.playing = None;
    }

    /// Shows the frame after the one on show, round the list, or the one before it. Nothing with no frames.
    ///
    /// With an animation on show it is the moment after the one on show, round the animation, or the one before.
    pub fn step_frame(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(count) = self.shown_animation(cx).map(|animation| animation.moments.len())
            && count > 0
        {
            let next = match forward {
                true => (self.moment + 1) % count,
                false => (self.moment + count - 1) % count,
            };
            self.show_moment(next, cx);
            return;
        }
        let count = self.doc.read(cx).frames.len();
        if count == 0 {
            return;
        }
        let next = match self.frame {
            None => 0,
            Some(now) if forward => (now + 1) % count,
            Some(now) => (now + count - 1) % count,
        };
        self.show_frame(next, cx);
    }

    /// How a frame is first placed on the canvas: at the scale the command line asks for, else as large as the
    /// zoom steps go and still whole.
    fn frame_start(&self) -> Start {
        self.start_scale.map_or(Start::Crisp, Start::Scale)
    }

    /// The animation on show, when it is still there.
    fn shown_animation<'a>(&self, cx: &'a App) -> Option<&'a sprite_core::Animation> {
        self.doc.read(cx).animations.get(self.animation?)
    }

    /// Shows the animation at `index` in place of the sheet, from its first moment, on its stage, with the tools
    /// that work on a frame.
    pub fn show_animation(&mut self, index: usize, cx: &mut Context<Self>) {
        self.leave_preview(cx);
        let first = self
            .doc
            .read(cx)
            .animations
            .get(index)
            .and_then(|animation| animation.moments.first())
            .map(|moment| moment.frame);
        let Some(first) = first else {
            return;
        };
        self.playing = None;
        self.animation = Some(index);
        self.moment = 0;
        self.frame = Some(first);
        self.listing = List::Animations;
        if !self.tool.on_frame() {
            self.tool = self.tool.elsewhere();
        }
        let start = self.frame_start();
        self.canvas.update(cx, |canvas, cx| canvas.show_frame(start, cx));
        cx.notify();
    }

    /// Leaves the animation on show for the list of all of them, and shows the sheet.
    pub fn show_animation_list(&mut self, cx: &mut Context<Self>) {
        self.listing = List::Animations;
        self.show_sheet(cx);
    }

    /// Shows the moment at `at` of the animation on show, as far along as the animation goes.
    pub fn show_moment(&mut self, at: usize, cx: &mut Context<Self>) {
        let Some(animation) = self.shown_animation(cx) else {
            return;
        };
        let at = at.min(animation.moments.len().saturating_sub(1));
        let frame = animation.moments[at].frame;
        if at == self.moment && self.frame == Some(frame) {
            return;
        }
        self.moment = at;
        self.frame = Some(frame);
        cx.notify();
    }

    /// What the window shows now, as a project keeps it: which list, what in the sheet's place, and the skin.
    fn view(&self) -> project::View {
        let show = match (self.animation, self.frame) {
            (Some(animation), _) => project::Shown::Animation {
                animation,
                moment: self.moment,
            },
            (None, Some(frame)) => project::Shown::Frame { frame },
            (None, None) => project::Shown::Sheet,
        };
        project::View {
            show,
            list: self.listing.into(),
            skin_on: self.skin_on,
            skin: self.skin,
        }
    }

    /// Shows what a project was kept showing, each way the pointer would have shown it.
    fn show_again(&mut self, view: project::View, cx: &mut Context<Self>) {
        self.skin_on = view.skin_on;
        self.skin = view.skin;
        match view.show {
            project::Shown::Animation {
                animation,
                moment,
            } => {
                self.show_animation(animation, cx);
                self.show_moment(moment, cx);
            }
            // A frame stays on show in the palette's tab, as it did when the tab was chosen.
            project::Shown::Frame { frame } => {
                self.show_frame(frame, cx);
                if view.list == project::Listing::Palette {
                    self.show_list(List::Palette, cx);
                }
            }
            project::Shown::Sheet => self.show_list(view.list.into(), cx),
        }
    }

    /// The document changed under what is on show: an animation may be gone, its moments moved or taken, or the
    /// frame on show gone. What can no longer stand gives way, to the rest of its animation or to the sheet.
    fn show_stands(&mut self, cx: &mut Context<Self>) {
        match self.shown_animation(cx) {
            Some(animation) => {
                let at = self.moment.min(animation.moments.len().saturating_sub(1));
                self.moment = at;
                self.frame = animation.moments.get(at).map(|moment| moment.frame);
            }
            None if self.animation.is_some() => self.leave_frame(),
            None if self.frame.is_some_and(|frame| self.doc.read(cx).frames.get(frame).is_none()) => {
                self.leave_frame();
            }
            None => {}
        }
        // The preview was of the document as it stood, and it stands otherwise now.
        self.leave_preview(cx);
        cx.notify();
    }

    /// Shows the frames around the one on show through it, or stops.
    pub fn set_skin(&mut self, on: bool, cx: &mut Context<Self>) {
        self.skin_on = on;
        cx.notify();
    }

    /// How many moments before the one on show the skin shows, at most five.
    pub fn set_skin_before(&mut self, value: f64, cx: &mut Context<Self>) {
        self.skin.before = value.round().clamp(0.0, f64::from(SKIN_MOST)) as u8;
        cx.notify();
    }

    /// How many moments after the one on show the skin shows, at most five.
    pub fn set_skin_after(&mut self, value: f64, cx: &mut Context<Self>) {
        self.skin.after = value.round().clamp(0.0, f64::from(SKIN_MOST)) as u8;
        cx.notify();
    }

    /// How much of the frames around shows, in per cent.
    pub fn set_skin_opacity(&mut self, value: f64, cx: &mut Context<Self>) {
        self.skin.opacity = value.round().clamp(0.0, 100.0) as u8;
        cx.notify();
    }

    /// The first moment of the animation on show.
    pub fn first_moment(&mut self, cx: &mut Context<Self>) {
        self.show_moment(0, cx);
    }

    /// The last moment of the animation on show.
    pub fn last_moment(&mut self, cx: &mut Context<Self>) {
        let last = self
            .shown_animation(cx)
            .map_or(0, |animation| animation.moments.len().saturating_sub(1));
        self.show_moment(last, cx);
    }

    /// The moment before the one on show, round the animation.
    pub fn previous_moment(&mut self, cx: &mut Context<Self>) {
        self.step_frame(false, cx);
    }

    /// The moment after the one on show, round the animation.
    pub fn next_moment(&mut self, cx: &mut Context<Self>) {
        self.step_frame(true, cx);
    }

    /// Changes the moment on show of the animation on show as one step.
    fn change_moment(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Document, usize, usize)) {
        let Some(animation) = self.animation else {
            return;
        };
        let at = self.moment;
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            change(doc, animation, at);
            cx.notify();
        });
    }

    /// Lets the moment on show show for `ms`. One step, and none when that is how long it shows already.
    pub fn set_moment_ms(&mut self, value: f64, cx: &mut Context<Self>) {
        let ms = value.round().clamp(f64::from(LEAST_MS), f64::from(MOST_MS)) as u32;
        let now = self
            .shown_animation(cx)
            .and_then(|animation| animation.moments.get(self.moment))
            .map(|moment| moment.ms);
        if now == Some(ms) {
            return;
        }
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.set_moment_ms(animation, at, ms) {
                log::debug!("moment time: {error}");
            }
        });
    }

    /// Takes the moment on show out and puts it back one place sooner. One step.
    pub fn earlier_moment(&mut self, cx: &mut Context<Self>) {
        if self.moment == 0 {
            return;
        }
        let to = self.moment - 1;
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.move_moment(animation, at, to) {
                log::debug!("moment moved: {error}");
            }
        });
        // The moment on show went with it.
        self.moment = to;
        cx.notify();
    }

    /// Takes the moment on show out and puts it back one place later. One step.
    pub fn later_moment(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self
            .shown_animation(cx)
            .map(|animation| animation.moments.len().saturating_sub(1))
        else {
            return;
        };
        if self.moment >= last {
            return;
        }
        let to = self.moment + 1;
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.move_moment(animation, at, to) {
                log::debug!("moment moved: {error}");
            }
        });
        self.moment = to;
        cx.notify();
    }

    /// Puts another moment after the one on show, showing the same frame for as long. One step.
    pub fn duplicate_moment(&mut self, cx: &mut Context<Self>) {
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.duplicate_moment(animation, at) {
                log::debug!("moment copied: {error}");
            }
        });
    }

    /// Takes the moment on show out of the animation. One step.
    pub fn remove_moment(&mut self, cx: &mut Context<Self>) {
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.remove_moment(animation, at) {
                log::debug!("moment removed: {error}");
            }
        });
    }

    /// How far the frame of the moment on show is carried from where it would stand with no offset of its own.
    pub fn offset(&self, cx: &App) -> (i32, i32) {
        self.animation
            .and_then(|animation| self.doc.read(cx).moment_offset(animation, self.moment))
            .unwrap_or((0, 0))
    }

    /// Carries the frame of the moment on show to `x` from where it would stand. One step, and none when that is
    /// where it stands.
    pub fn set_offset_x(&mut self, value: f64, cx: &mut Context<Self>) {
        let x = value.round().clamp(-f64::from(FARTHEST), f64::from(FARTHEST)) as i32;
        self.place_moment(Some(x), None, cx);
    }

    /// Carries the frame of the moment on show to `y` from where it would stand. One step, and none when that is
    /// where it stands.
    pub fn set_offset_y(&mut self, value: f64, cx: &mut Context<Self>) {
        let y = value.round().clamp(-f64::from(FARTHEST), f64::from(FARTHEST)) as i32;
        self.place_moment(None, Some(y), cx);
    }

    /// Carries the frame of the moment on show `dx` right and `dy` down from where it stands, as far as a frame
    /// is carried. One step, and none when that is as far as it goes already.
    pub fn nudge_moment(&mut self, dx: i32, dy: i32, cx: &mut Context<Self>) {
        let (x, y) = self.offset(cx);
        self.place_moment(Some(x.saturating_add(dx)), Some(y.saturating_add(dy)), cx);
    }

    /// Carries the frame of the moment on show to (`x`, `y`), either being where it stands when `None`; at most
    /// [`FARTHEST`] each way.
    fn place_moment(&mut self, x: Option<i32>, y: Option<i32>, cx: &mut Context<Self>) {
        let (was, now) = (self.offset(cx), (x, y));
        let (x, y) = (
            now.0.unwrap_or(was.0).clamp(-FARTHEST, FARTHEST),
            now.1.unwrap_or(was.1).clamp(-FARTHEST, FARTHEST),
        );
        if (x, y) == was {
            return;
        }
        self.change_moment(cx, |doc, animation, at| {
            if let Err(error) = doc.set_moment_offset(animation, at, x, y) {
                log::debug!("moment carried: {error}");
            }
        });
    }

    /// Puts a moment showing the frame at `frame` after the moment on show, for as long as that one shows, and
    /// shows the new moment. One step.
    pub fn add_frame_to_animation(&mut self, frame: usize, cx: &mut Context<Self>) {
        let Some(animation) = self.animation else {
            return;
        };
        let at = self.moment;
        let added = self.doc.update(cx, |doc, cx| {
            let Some(ms) = doc
                .animations
                .get(animation)
                .and_then(|animation| animation.moments.get(at))
                .map(|moment| moment.ms)
            else {
                return false;
            };
            doc.checkpoint();
            let added = doc
                .insert_moment(animation, at + 1, Moment { frame, ms, offset: (0, 0) })
                .is_ok();
            if added {
                cx.notify();
            }
            added
        });
        if added {
            self.show_moment(at + 1, cx);
        }
    }

    /// Takes the moment at `from` out of the animation and puts it back in the place of the one at `to`, which
    /// moves aside with those between. One step, and the moment on show goes with the one that moved.
    pub fn drop_moment(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(animation) = self.animation else {
            return;
        };
        let shown = self.moment;
        let moved = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let moved = doc.move_moment(animation, from, to).is_ok();
            if moved {
                cx.notify();
            }
            moved
        });
        if moved {
            // Where the moment on show stands now that one was taken out before or after it and put back.
            self.moment = match shown {
                at if at == from => to,
                at if from < to && at > from && at <= to => at - 1,
                at if from > to && at >= to && at < from => at + 1,
                at => at,
            };
            cx.notify();
        }
    }

    /// Whether, the last moment shown, the animation on show starts again. One step when that changes.
    pub fn set_repeating(&mut self, repeat: bool, cx: &mut Context<Self>) {
        self.change_moment(cx, |doc, animation, _| {
            if let Err(error) = doc.set_repeating(animation, repeat) {
                log::debug!("animation repeat: {error}");
            }
        });
    }

    /// Plays the animation on show: each moment for its time, round again where it repeats, and stopped at its
    /// end otherwise. The onion skin is not drawn while it plays.
    pub fn play(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() || self.shown_animation(cx).is_none() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            // Each moment ends when it is due to, counted from the one before it rather than from when this
            // woke, so that no time is lost to waking; a moment found overdue is not waited for. The time is
            // the executor's, which keeps the clock a test turns.
            let mut due = cx.background_executor().now();
            while let Some(ms) = this
                .update(cx, |editor, cx| editor.moment_ms(cx))
                .ok()
                .flatten()
            {
                due += Duration::from_millis(u64::from(ms));
                let now = cx.background_executor().now();
                if due > now {
                    cx.background_executor().timer(due - now).await;
                }
                if this.update(cx, |editor, cx| editor.advance(cx)).is_err() {
                    break;
                }
            }
        });
        self.playing = Some(task);
        self.since = cx.background_executor().now();
        self.stays.clear();
        cx.notify();
    }

    /// Stops the animation playing, where it stands.
    pub fn pause(&mut self, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            cx.notify();
        }
    }

    /// Plays the animation on show, or pauses it.
    pub fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.playing.is_some() {
            self.pause(cx);
        } else {
            self.play(cx);
        }
    }

    /// How long the moment on show is to show, while the animation plays.
    fn moment_ms(&self, cx: &App) -> Option<u32> {
        if self.playing.is_none() {
            return None;
        }
        self.shown_animation(cx)?
            .moments
            .get(self.moment)
            .map(|moment| moment.ms)
    }

    /// The moment on show's time is up: on to the next, round again where the animation repeats, and stopped
    /// at its end otherwise. Called by the playback.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let (last, repeats) = match self.shown_animation(cx) {
            Some(animation) => (animation.moments.len().saturating_sub(1), animation.repeat),
            None => {
                self.pause(cx);
                return;
            }
        };
        let ms = self.moment_ms(cx);
        if self.playing.is_some() && let Some(ms) = ms {
            let since = std::mem::replace(&mut self.since, now);
            self.stays.push((now.duration_since(since), ms));
        }
        if self.moment < last {
            self.show_moment(self.moment + 1, cx);
        } else if repeats {
            self.show_moment(0, cx);
        } else {
            self.pause(cx);
        }
    }

    /// How the animation's playing went: how many moments had their time, how long they stayed on screen in
    /// all, and how far each stayed from its own time. `None` before a moment's time has run out.
    pub fn play_report(&self) -> Option<PlayReport> {
        let seconds = |stay: &Duration| stay.as_secs_f64();
        let offs: Vec<f64> = self
            .stays
            .iter()
            .map(|(stay, ms)| (seconds(stay) * 1000.0 - f64::from(*ms)).abs())
            .collect();
        (!self.stays.is_empty()).then(|| PlayReport {
            moments: offs.len(),
            seconds: self.stays.iter().map(|(stay, _)| seconds(stay)).sum(),
            mean_off_ms: offs.iter().sum::<f64>() / offs.len() as f64,
            most_off_ms: offs.iter().cloned().fold(0.0, f64::max),
        })
    }

    /// The animation on show's name field was left or submitted: what it says is its name, if it is a name.
    pub fn animation_name_committed(&mut self, cx: &mut Context<Self>) {
        let typed = self.animation_name.read(cx).text().trim().to_string();
        let Some(only) = self.animation else {
            return;
        };
        if self
            .doc
            .read(cx)
            .animations
            .get(only)
            .is_some_and(|animation| animation.name == typed)
        {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if let Err(error) = doc.rename_animation(only, &typed) {
                log::debug!("animation name: {error}");
            }
            cx.notify();
        });
    }

    /// Puts the animation on show's name in its field, unless the field is being typed in.
    fn show_animation_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (typed, typing) = {
            let input = self.animation_name.read(cx);
            (input.text().to_string(), input.focus().is_focused(window))
        };
        if typing {
            return;
        }
        let shown = self
            .animation
            .and_then(|index| self.doc.read(cx).animations.get(index))
            .map_or_default(|animation| animation.name.clone());
        if typed != shown {
            self.animation_name
                .update(cx, |input, cx| input.set_text(shown, cx));
        }
    }

    /// The frame on show's name field was left or submitted: what it says is the frame's name, if it is a name.
    pub fn frame_name_committed(&mut self, cx: &mut Context<Self>) {
        let typed = self.frame_name.read(cx).text().trim().to_string();
        let Some(only) = self.frame else {
            return;
        };
        if self
            .doc
            .read(cx)
            .frames
            .get(only)
            .is_some_and(|frame| frame.name == typed)
        {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if let Err(error) = doc.rename_frame(only, &typed) {
                log::debug!("frame name: {error}");
            }
            cx.notify();
        });
    }

    /// Puts the frame on show's name in its field, unless the field is being typed in.
    fn show_frame_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (typed, typing) = {
            let input = self.frame_name.read(cx);
            (input.text().to_string(), input.focus().is_focused(window))
        };
        if typing {
            return;
        }
        let shown = self
            .frame
            .and_then(|index| self.doc.read(cx).frames.get(index))
            .map_or_default(|frame| frame.name.clone());
        if typed != shown {
            self.frame_name
                .update(cx, |input, cx| input.set_text(shown, cx));
        }
    }

    /// Turns the frame on show over, left from right or top from bottom: only the selection where there is one.
    pub fn flip_frame(&mut self, horizontal: bool, cx: &mut Context<Self>) {
        let Some(frame) = self.frame else {
            return;
        };
        let within = self.canvas.read(cx).marquee();
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.flip(frame, horizontal, within);
            cx.notify();
        });
    }

    /// Turns the frame on show by `turns` quarter turns clockwise; negative the other way.
    pub fn turn_frame(&mut self, turns: i32, cx: &mut Context<Self>) {
        let Some(frame) = self.frame else {
            return;
        };
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.rotate(frame, turns);
            cx.notify();
        });
    }

    /// Takes the frame on show away, and shows the sheet. One step.
    pub fn remove_frame(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.frame else {
            return;
        };
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.remove_frame(frame);
            cx.notify();
        });
        self.show_sheet(cx);
    }

    // The palette and the batch operations.

    /// How many colours the palette is kept to when one is extracted.
    pub fn palette_limit(&self) -> u16 {
        self.palette_limit
    }

    /// How many colours to keep the palette to, from two to [`palette::MOST`].
    pub fn set_palette_limit(&mut self, value: f64, cx: &mut Context<Self>) {
        let limit = value.round().clamp(2.0, palette::MOST as f64) as u16;
        if limit != self.palette_limit {
            self.palette_limit = limit;
            cx.notify();
        }
    }

    /// Looks for the palette of `source` on a background thread and makes it the document's. In the indexed
    /// mode the frames are taken to it, as a step.
    pub fn extract(&mut self, source: Source, cx: &mut Context<Self>) {
        if self.extracting.is_some() {
            return;
        }
        let limit = usize::from(self.palette_limit);
        let generation = self.generation;
        // A copy of what the looking needs, for the thread to work on its own.
        let (sheet, frames) = {
            let doc = self.doc.read(cx);
            match source {
                Source::Sheet => (Some(export::Plan::of(doc)), None),
                Source::Frames => (None, Some(FramePlan::of(doc))),
            }
        };
        let looked = cx.background_spawn(async move {
            match (sheet, frames) {
                (Some(plan), None) => plan.palette(limit),
                (None, Some(plan)) => plan.palette(limit),
                _ => unreachable!("one source or the other"),
            }
        });
        self.extracting = Some(cx.spawn(async move |this, cx| {
            let palette = looked.await;
            let _ = this.update(cx, |editor, cx| editor.palette_found(palette, generation, cx));
        }));
        cx.notify();
    }

    fn palette_found(&mut self, palette: Palette, generation: u64, cx: &mut Context<Self>) {
        self.extracting = None;
        // Another sheet came while this one's palette was being looked for.
        if generation != self.generation {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.set_palette(palette);
            cx.notify();
        });
    }

    /// Whether the frames show the palette's colours alone from now on; a step when that changes.
    pub fn set_indexed(&mut self, on: bool, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            if doc.indexed != on {
                doc.checkpoint();
                doc.set_indexed(on);
            }
            cx.notify();
        });
    }

    /// The batch operation as the panel has it set. What a replace and an outline put in the frame is the
    /// brush's colour.
    pub fn batch(&self) -> batch::Batch {
        match self.operation {
            Operation::Replace => batch::Batch::Replace {
                from: self.replace_from,
                to: self.colour,
                tolerance: self.tolerance,
            },
            Operation::Despeckle => batch::Batch::Despeckle { min: self.speck },
            Operation::Outline => batch::Batch::Outline {
                colour: self.colour,
                corners: self.corners,
            },
        }
    }

    /// Which batch operation the panel has chosen.
    pub fn operation(&self) -> Operation {
        self.operation
    }

    pub fn set_operation(&mut self, operation: Operation, cx: &mut Context<Self>) {
        self.operation = operation;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// The colour a replace takes from a frame.
    pub fn replace_from(&self) -> Colour {
        self.replace_from
    }

    /// How far a pixel may be from the colour a replace takes, each channel from its own, and still be of it.
    pub fn set_replace_tolerance(&mut self, value: f64, cx: &mut Context<Self>) {
        self.tolerance = value.round().clamp(0.0, 255.0) as u8;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Under how many pixels a blob is a speck.
    pub fn set_speck(&mut self, value: f64, cx: &mut Context<Self>) {
        self.speck = value.round().clamp(2.0, 1000.0) as u32;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Whether the outline takes the pixels a sprite touches only at a corner too.
    pub fn set_corners(&mut self, corners: bool, cx: &mut Context<Self>) {
        self.corners = corners;
        self.refresh_preview(cx);
        cx.notify();
    }

    /// Which frames a batch operation is done to. Every frame is no choice while there is one.
    pub fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        self.scope = match scope {
            Scope::All if self.doc.read(cx).frames.len() < 2 => Scope::Frame,
            scope => scope,
        };
        cx.notify();
    }

    /// Which frames a batch operation is done to.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// Puts the eyedropper in hand to read, the once, the colour a replace takes from a frame; the tool that was
    /// in hand comes back after.
    pub fn pick_replace_from(&mut self, cx: &mut Context<Self>) {
        if self.frame.is_none() {
            return;
        }
        // The tools wait while a preview is on show, the eyedropper among them.
        self.leave_preview(cx);
        self.picking = Some(Picking::ReplaceFrom);
        self.before_picking = Some(self.tool);
        self.set_tool(Tool::Eyedropper, cx);
    }

    /// Whether the frame on show is shown as the batch operation would leave it.
    pub fn previewing(&self) -> bool {
        self.previewing
    }

    /// The preview as it last came back.
    pub fn preview(&self) -> Option<&Preview> {
        self.batch_preview.as_ref()
    }

    /// Whether the canvas shows the preview as it last came back.
    pub fn shows_preview(&self, cx: &App) -> bool {
        let Some(picture) = self
            .batch_preview
            .as_ref()
            .map(|preview| &preview.picture)
        else {
            return false;
        };
        self.canvas
            .read(cx)
            .image()
            .is_some_and(|image| Arc::ptr_eq(image, picture))
    }

    /// Shows the frame on show as the batch operation would leave it, or the frame as it stands again. Nothing
    /// comes of asking with no frame on show, nor with an animation.
    pub fn preview_batch(&mut self, on: bool, cx: &mut Context<Self>) {
        if on {
            if self.frame.is_none() || self.animation.is_some() {
                return;
            }
            self.previewing = true;
            self.refresh_preview(cx);
        } else {
            self.leave_preview(cx);
        }
        cx.notify();
    }

    /// Shows the frame on show as the batch operation would leave it, or as it stands again.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        let on = !self.previewing;
        self.preview_batch(on, cx);
    }

    /// Takes the preview away, where it is on show or on its way.
    pub fn cancel_preview(&mut self, cx: &mut Context<Self>) {
        self.leave_preview(cx);
        cx.notify();
    }

    fn leave_preview(&mut self, cx: &mut Context<Self>) {
        self.previewing = false;
        self.preview_task = None;
        if self.batch_preview.take().is_some() {
            self.canvas.update(cx, |canvas, cx| canvas.preview(None, cx));
        }
    }

    /// Asks for the preview as the operation, the brush and the selection stand now. It is worked out on a
    /// background thread, and shown over the frame when it comes back.
    fn refresh_preview(&mut self, cx: &mut Context<Self>) {
        if !self.previewing {
            return;
        }
        let Some(index) = self.frame.filter(|_| self.animation.is_none()) else {
            return;
        };
        let Some(frame) = self.doc.read(cx).frames.get(index).cloned() else {
            return;
        };
        let (batch, clip, palette) = {
            let doc = self.doc.read(cx);
            (
                self.batch(),
                self.canvas.read(cx).marquee(),
                doc.palette.clone().filter(|_| doc.indexed),
            )
        };
        self.preview_serial += 1;
        let serial = self.preview_serial;
        let worked = cx.background_spawn(async move {
            batch::previewed(&frame, &batch, clip, palette.as_ref())
        });
        self.preview_task = Some(cx.spawn(async move |this, cx| {
            let (picture, set) = worked.await;
            let _ = this.update(cx, |editor, cx| {
                editor.preview_came(serial, picture, set, clip, cx)
            });
        }));
    }

    fn preview_came(
        &mut self,
        serial: u64,
        picture: export::Picture,
        set: usize,
        clip: Option<Rect>,
        cx: &mut Context<Self>,
    ) {
        // A later ask was made, or the preview was let go: this one stands for nothing.
        if serial != self.preview_serial || !self.previewing {
            return;
        }
        // The selection moved while it was worked out: it is asked for again as the selection stands.
        if clip != self.canvas.read(cx).marquee() {
            self.refresh_preview(cx);
            return;
        }
        let picture = Arc::new(
            SheetImage::from_bgra(picture.w, picture.h, picture.bgra)
                .expect("a picture is the size it says"),
        );
        self.canvas
            .update(cx, |canvas, cx| canvas.preview(Some(picture.clone()), cx));
        self.batch_preview = Some(Preview { picture, set, clip });
        cx.notify();
    }

    /// Carries the batch operation out on the frames of its scope, kept to the selection, as one step. The
    /// frame on show is left as its preview showed it.
    pub fn apply_batch(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.frame.filter(|_| self.animation.is_none()) else {
            return;
        };
        let frames: Vec<usize> = match self.scope {
            Scope::Frame => vec![frame],
            Scope::All => (0..self.doc.read(cx).frames.len()).collect(),
        };
        let (batch, clip) = (self.batch(), self.canvas.read(cx).marquee());
        // From now on the canvas shows what the document has, and the document has the operation in it.
        self.leave_preview(cx);
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.batch(&frames, &batch, clip);
            cx.notify();
        });
    }

    /// The name field was left or submitted: what it says is the selected slice's name.
    pub fn name_committed(&mut self, cx: &mut Context<Self>) {
        let typed = self.name_input.read(cx).text().trim().to_string();
        self.doc.update(cx, |doc, cx| {
            let Some(only) = doc.selection.first().copied() else {
                return;
            };
            let now = doc.slices[only].name.as_deref().map(str::trim);
            if now == Some(typed.as_str()) || (typed.is_empty() && now.is_none()) {
                return;
            }
            doc.checkpoint();
            let _ = doc.rename(only, Some(typed));
            cx.notify();
        });
    }

    /// Puts the selected slice's name in its field, unless the field is being typed in.
    fn show_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (typed, typing) = {
            let input = self.name_input.read(cx);
            (input.text().to_string(), input.focus().is_focused(window))
        };
        if typing {
            return;
        }
        let selected = self.doc.read(cx).selection.clone();
        let shown = match selected.as_slice() {
            [only] => self.doc.read(cx).slices[*only].name.clone().unwrap_or_default(),
            _ => String::new(),
        };
        if typed != shown {
            self.name_input.update(cx, |input, cx| input.set_text(shown, cx));
        }
    }

    /// The template field changed: whether it can name files follows.
    fn template_changed(&mut self, cx: &mut Context<Self>) {
        let typed = self.template.read(cx).text().to_string();
        match export::check_template(&typed) {
            Ok(()) => {
                self.template_ok = true;
                self.template_problem = None;
            }
            Err(_) => {
                self.template_ok = false;
                self.template_problem = Some(
                    format!("{}{DEFAULT_TEMPLATE}", i18n::text(cx, "export.template_problem")).into(),
                );
            }
        }
        cx.notify();
    }

    /// Changes how the sheet is read or cut as one step, and cuts it again if that changed anything.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Document)) {
        let changed = self.doc.update(cx, |doc, cx| {
            let before = (doc.background, doc.params, doc.ignored.clone());
            doc.checkpoint();
            change(doc);
            let changed = before != (doc.background, doc.params, doc.ignored.clone());
            cx.notify();
            changed
        });
        if changed {
            self.cut_again(cx);
        }
    }

    /// Puts the eyedropper in hand, to read a colour off the sheet.
    pub fn pick_colours(&mut self, cx: &mut Context<Self>) {
        self.set_tool(Tool::Eyedropper, cx);
    }

    /// Reads the sheet as having no key colour.
    pub fn clear_key(&mut self, cx: &mut Context<Self>) {
        self.change(cx, |doc| doc.background.key = None);
    }

    pub fn set_tolerance(&mut self, value: f64, cx: &mut Context<Self>) {
        let tolerance = value.round().clamp(0.0, 255.0) as u8;
        self.change(cx, |doc| doc.background.tolerance = tolerance);
    }

    pub fn set_min_area(&mut self, value: f64, cx: &mut Context<Self>) {
        let area = value.round().clamp(0.0, 1_000_000.0) as u32;
        self.change(cx, |doc| doc.params.min_area = area);
    }

    /// Cuts by regions or by a grid; the grid starts as one of eight frames across and down.
    pub fn set_grid_mode(&mut self, grid: bool, cx: &mut Context<Self>) {
        self.change(cx, |doc| {
            let mode = match doc.params.mode {
                SliceMode::Grid { cols, rows, cell, gap, origin } if grid => {
                    SliceMode::Grid { cols, rows, cell, gap, origin }
                }
                _ if grid => SliceMode::Grid {
                    cols: 8,
                    rows: 8,
                    cell: (16, 16),
                    gap: (0, 0),
                    origin: (0, 0),
                },
                _ => SliceMode::Connected,
            };
            doc.params.mode = mode;
        });
    }

    /// Cuts the sheet again as asked, without changing anything: one step if that changes anything.
    pub fn cut_again_by_hand(&mut self, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, _| doc.checkpoint());
        self.cut_again(cx);
    }

    /// Whether the frames are written whole or cut down to the sprite.
    pub fn set_trim(&mut self, trim: bool, cx: &mut Context<Self>) {
        self.export_size = if trim { FrameSize::Trim } else { FrameSize::Keep };
        cx.notify();
    }

    /// Opens the folder dialog for the export, and exports to what it picks.
    pub(crate) fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_export_dir(window, cx);
    }

    /// Cuts the one selected slice in two down from its top, at its middle.
    pub fn split_selected_down(&mut self, cx: &mut Context<Self>) {
        self.split_selected(true, cx);
    }

    /// Cuts the one selected slice in two across, at its middle.
    pub fn split_selected_across(&mut self, cx: &mut Context<Self>) {
        self.split_selected(false, cx);
    }

    fn split_selected(&mut self, vertical: bool, cx: &mut Context<Self>) {
        let found = self.doc.read(cx).selection.first().copied().and_then(|index| {
            let rect = self.doc.read(cx).slices.get(index)?.rect;
            Some((index, if vertical { rect.x + rect.w / 2 } else { rect.y + rect.h / 2 }))
        });
        let Some((index, line)) = found else {
            return;
        };
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if let Err(error) = doc.split(index, vertical, line) {
                log::debug!("split: {error}");
            }
            cx.notify();
        });
    }

    /// Gives the one selected slice another rectangle as typed.
    fn change_rect(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Rect, (i32, i32))) {
        self.doc.update(cx, |doc, cx| {
            // The numbers are one slice's: with none selected, or several, there is nobody to change.
            let [only] = doc.selection.as_slice() else {
                return;
            };
            let only = *only;
            let was = doc.slices[only].rect;
            let mut rect = was;
            change(&mut rect, (doc.source.w, doc.source.h));
            if rect == was {
                return;
            }
            doc.checkpoint();
            let _ = doc.set_rect(only, rect);
            cx.notify();
        });
    }

    pub fn set_slice_x(&mut self, value: f64, cx: &mut Context<Self>) {
        let x = value.round() as i32;
        self.change_rect(cx, |rect, (w, _)| rect.x = x.clamp(0, w - 1));
    }

    pub fn set_slice_y(&mut self, value: f64, cx: &mut Context<Self>) {
        let y = value.round() as i32;
        self.change_rect(cx, |rect, (_, h)| rect.y = y.clamp(0, h - 1));
    }

    pub fn set_slice_width(&mut self, value: f64, cx: &mut Context<Self>) {
        let width = value.round() as i32;
        self.change_rect(cx, |rect, (w, _)| rect.w = width.clamp(1, w));
    }

    pub fn set_slice_height(&mut self, value: f64, cx: &mut Context<Self>) {
        let height = value.round() as i32;
        self.change_rect(cx, |rect, (_, h)| rect.h = height.clamp(1, h));
    }

    fn grid_part(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut (i32, i32, (i32, i32), (i32, i32), (i32, i32)))) {
        self.change(cx, |doc| {
            if let SliceMode::Grid { cols, rows, cell, gap, origin } = doc.params.mode {
                let mut grid = (cols, rows, cell, gap, origin);
                change(&mut grid);
                let (cols, rows, cell, gap, origin) = grid;
                doc.params.mode = SliceMode::Grid { cols, rows, cell, gap, origin };
            }
        });
    }

    pub fn set_cols(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.0 = value.round().clamp(1.0, 4096.0) as i32);
    }

    pub fn set_rows(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.1 = value.round().clamp(1.0, 4096.0) as i32);
    }

    pub fn set_cell_width(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.2 .0 = value.round().clamp(1.0, 8192.0) as i32);
    }

    pub fn set_cell_height(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.2 .1 = value.round().clamp(1.0, 8192.0) as i32);
    }

    pub fn set_gap_x(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.3 .0 = value.round().clamp(0.0, 8192.0) as i32);
    }

    pub fn set_gap_y(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.3 .1 = value.round().clamp(0.0, 8192.0) as i32);
    }

    pub fn set_origin_x(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.4 .0 = value.round().clamp(-32768.0, 32767.0) as i32);
    }

    pub fn set_origin_y(&mut self, value: f64, cx: &mut Context<Self>) {
        self.grid_part(cx, |grid| grid.4 .1 = value.round().clamp(-32768.0, 32767.0) as i32);
    }

    /// What the background panel shows.
    fn background_read(&self, cx: &App) -> panels::background::Read {
        let doc = self.doc.read(cx);
        panels::background::Read {
            sheet: doc.background.sheet,
            key: doc.background.key,
            tolerance: doc.background.tolerance,
            params: doc.params,
            preview: self.preview,
            show_ignored: self.show_ignored,
            left_out: doc.ignored.len(),
        }
    }

    /// What the brush panel shows.
    fn brush(&self) -> panels::brush::Brush {
        panels::brush::Brush {
            colour: self.colour,
            filled: self.filled,
            tolerance: self.fill_tolerance,
        }
    }

    /// What the palette tab shows.
    fn palette_shown(&self, cx: &App) -> panels::palette::Shown {
        let doc = self.doc.read(cx);
        panels::palette::Shown {
            palette: doc.palette.clone(),
            limit: self.palette_limit,
            indexed: doc.indexed,
            extracting: self.extracting.is_some(),
            brush: self.colour,
        }
    }

    /// What the panel of the batch operations shows.
    fn batch_shown<'a>(&'a self, cx: &App) -> panels::batch::Shown<'a> {
        panels::batch::Shown {
            operation: self.operation,
            from: self.replace_from,
            brush: self.colour,
            tolerance: self.tolerance,
            speck: self.speck,
            corners: self.corners,
            scope: self.scope,
            frames: self.doc.read(cx).frames.len(),
            previewing: self.previewing,
            preview: self.batch_preview.as_ref(),
            // An animation on show is no frame to do an operation to.
            frame: self.frame.is_some() && self.animation.is_none(),
        }
    }

    /// What the export panel shows.
    fn export_shown(&self, cx: &App) -> panels::export_panel::Shown {
        panels::export_panel::Shown {
            size: self.export_size,
            slices: self.doc.read(cx).slices.len(),
            frames: self.doc.read(cx).frames.len(),
            frame: self.frame.is_some(),
            busy: self.exporting.is_some(),
            problem: self.template_problem.clone(),
            dir: self.export_dir.as_ref().map(|dir| dir.display().to_string().into()),
            ready: self.sliced
                && self.exporting.is_none()
                && self.template_ok
                && !self.doc.read(cx).slices.is_empty(),
            atlas: self.atlas_width,
            pack: !self.doc.read(cx).frames.is_empty() && self.exporting.is_none(),
        }
    }

    /// The eyedropper read a colour. On a frame it is the colour the tools draw in from now on. On the sheet the
    /// paper or the key colour is read by it from now on, and the sheet is cut again.
    fn picked(&mut self, colour: Colour, key: bool, cx: &mut Context<Self>) {
        if let Some(Picking::ReplaceFrom) = self.picking.take() {
            // Read for the replace, and the tool in hand before the eyedropper was taken up is back.
            self.replace_from = colour;
            if let Some(tool) = self.before_picking.take() {
                self.tool = tool;
            }
            self.refresh_preview(cx);
            cx.notify();
            return;
        }
        if self.frame.is_some() {
            self.set_colour(shown(colour), cx);
            return;
        }
        self.doc.update(cx, |doc, cx| {
            // One step with the slices it leads to, which arrive later.
            doc.checkpoint();
            let read = doc.background;
            let read = if key {
                Background {
                    key: Some(colour),
                    ..read
                }
            } else {
                Background {
                    sheet: colour,
                    ..read
                }
            };
            doc.set_background(read);
            cx.notify();
        });
        self.cut_again(cx);
    }

    /// Cuts the sheet again by what it is read with now, on a background thread.
    fn cut_again(&mut self, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.cut_serial += 1;
        let serial = self.cut_serial;
        self.sliced = false;
        let (source, background, params) = self.doc.read(cx).settings();
        let cutter = cx.background_spawn(async move {
            slicer::run(&source, &background, &params)
        });
        self.cutting = Some(cx.spawn(async move |this, cx| {
            let cut = cutter.await;
            let _ = this.update(cx, |editor, cx| editor.cut_again_done(cut, generation, serial, cx));
        }));
    }

    fn cut_again_done(
        &mut self,
        cut: anyhow::Result<SliceRun>,
        generation: u64,
        serial: u64,
        cx: &mut Context<Self>,
    ) {
        self.cutting = None;
        if generation != self.generation || serial != self.cut_serial {
            return;
        }
        self.sliced = true;
        match cut {
            Ok(run) => self.doc.update(cx, |doc, cx| {
                // No step begins here: these slices belong to the step that changed the settings.
                doc.replace(run);
                cx.notify();
            }),
            Err(error) => {
                log::error!("slice: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.slice_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// The menu of the slice the pointer asked it for.
    fn slice_menu(&self, cx: &mut Context<Self>) -> Menu {
        let editor = cx.weak_entity();
        let doc = self.doc.read(cx);
        let selected = doc.selection.len();
        let under = self.menu_at.and_then(|at| doc.slice_at(at.x, at.y));
        let run = |what: fn(&mut Editor, &mut Context<Editor>)| {
            let editor = editor.clone();
            move |_: &mut Window, cx: &mut App| {
                let _ = editor.update(cx, what);
            }
        };
        Menu::new()
            .item(
                MenuItem::new(i18n::text(cx, "menu.make_frame"))
                    .disabled(selected != 1)
                    .on_click(run(Editor::make_frame)),
            )
            .separator()
            .item(
                MenuItem::new(i18n::text(cx, "menu.split_vertical"))
                    .disabled(under.is_none())
                    .on_click(run(Editor::split_down)),
            )
            .item(
                MenuItem::new(i18n::text(cx, "menu.split_horizontal"))
                    .disabled(under.is_none())
                    .on_click(run(Editor::split_across)),
            )
            .separator()
            .item(
                MenuItem::new(i18n::text(cx, "menu.merge"))
                    .disabled(selected < 2)
                    .on_click(run(Editor::merge_selection)),
            )
            .item(
                MenuItem::new(i18n::text(cx, "menu.split_by_sprite"))
                    .disabled(selected != 1)
                    .on_click(run(Editor::split_by_sprite)),
            )
            .separator()
            .item(
                MenuItem::new(i18n::text(cx, "menu.delete"))
                    .disabled(selected == 0)
                    .on_click(run(Editor::delete_selected)),
            )
    }

    /// Cuts the slice under the pointer in two down from its top, at the pointer.
    pub fn split_down(&mut self, cx: &mut Context<Self>) {
        self.split_where(true, cx);
    }

    /// Cuts the slice under the pointer in two across, at the pointer.
    pub fn split_across(&mut self, cx: &mut Context<Self>) {
        self.split_where(false, cx);
    }

    fn split_where(&mut self, vertical: bool, cx: &mut Context<Self>) {
        let Some(at) = self.menu_at else {
            return;
        };
        let Some(index) = self.doc.read(cx).slice_at(at.x, at.y) else {
            return;
        };
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let line = if vertical { at.x } else { at.y };
            let cut = doc.split(index, vertical, line);
            if let Err(error) = cut {
                log::debug!("split: {error}");
            }
            cx.notify();
        });
    }

    /// Takes the selected slices away.
    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.delete_selection();
            cx.notify();
        });
    }

    /// Makes the selected slices one, around them all.
    pub fn merge_selection(&mut self, cx: &mut Context<Self>) {
        let indices = self.doc.read(cx).selection.clone();
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if let Err(error) = doc.merge(&indices) {
                log::debug!("merge: {error}");
            }
            cx.notify();
        });
    }

    /// Splits the selected slice where its sprites part.
    pub fn split_by_sprite(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.doc.read(cx).selection.first().copied() else {
            return;
        };
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            match doc.split_by_sprite(index) {
                Ok(true) => {}
                Ok(false) => log::debug!("split by sprite: one sprite in the slice"),
                Err(error) => log::debug!("split by sprite: {error}"),
            }
            cx.notify();
        });
    }

    /// Takes back the last step: of the parts view's document while that view is open, else of the
    /// open sheet's.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(parts) = self.parts.as_ref().filter(|_| self.parts_open) {
            parts.update(cx, |parts, cx| parts.undo(cx));
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.undo();
            cx.notify();
        });
    }

    /// Brings back a step that was taken back: of the parts view's document while that view is
    /// open, else of the open sheet's.
    pub fn redo(&mut self, cx: &mut Context<Self>) {
        if let Some(parts) = self.parts.as_ref().filter(|_| self.parts_open) {
            parts.update(cx, |parts, cx| parts.redo(cx));
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.redo();
            cx.notify();
        });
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

    /// Reads `path` on a background thread and shows it: a sheet, or a project file with its sheet in it. What
    /// is open goes, and is asked about first while anything in it is not saved.
    pub fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.ask_before(Going::Open(path.clone()), cx) {
            return;
        }
        self.open_to(path, cx);
    }

    /// Reads `path` on a background thread and shows it, whatever stands open going unsaved.
    fn open_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let started = Instant::now();
        log::info!("open: reading {}", path.display());
        self.opening = Some(path.clone());
        let loader = cx.background_spawn(async move { load(&path) });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let loaded = loader.await;
            let _ = this.update(cx, |editor, cx| editor.shown(loaded, generation, started, cx));
        }));
    }

    fn shown(
        &mut self,
        loaded: anyhow::Result<Loaded>,
        generation: u64,
        started: Instant,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        self.loading = None;
        let opening = self.opening.take().unwrap_or_default();
        match loaded {
            Ok(loaded) => {
                log::info!(
                    "open: {} read in {} ms",
                    opening.display(),
                    started.elapsed().as_millis()
                );
                self.settings.last_dir = opening.parent().map(Path::to_path_buf);
                self.settings.remember(&opening);
                self.recent = self.settings.recent.clone();
                self.save_settings();
                // Both views are laid aside again: what they laid aside was of the sheet that goes.
                // What each keeps of its own stays with it.
                self.close_studio(cx);
                self.close_parts(cx);
                // A frame of the sheet that was on show goes with the sheet.
                self.leave_frame();
                let start = self.start_scale.map_or(Start::Fit, Start::Scale);
                match loaded {
                    Loaded::Sheet(source) => {
                        self.sheet = sheet_names(&opening);
                        self.opened = Some(Opened::Sheet(opening));
                        // The zoom keys are the canvas's, so it takes the keyboard.
                        self.canvas.update(cx, |canvas, cx| {
                            canvas.show(source.clone(), start, cx);
                            canvas.ask_for_focus();
                        });
                        // The sheet is on screen; its slices follow once a background thread has cut them.
                        self.cut_sheet(source, cx);
                    }
                    Loaded::Project(opened) => self.project_shown(*opened, opening, start, cx),
                }
            }
            Err(error) => {
                log::error!("open: {}: {error:#}", opening.display());
                let gone = error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound);
                let said = if gone {
                    // As the welcome page's field says of a path that is no file.
                    i18n::text_with(
                        cx,
                        "error.not_found",
                        &[("path", &opening.display().to_string())],
                    )
                } else if error.is::<NotProject>() {
                    i18n::text_with(
                        cx,
                        "error.project_open_failed",
                        &[("message", &format!("{error:#}"))],
                    )
                } else {
                    i18n::text_with(
                        cx,
                        "error.open_failed",
                        &[("message", &format!("{error:#}"))],
                    )
                };
                self.toast(said, cx);
            }
        }
        cx.notify();
    }

    /// A project was read: its document is the open one and its sheet is on screen, with nothing left to cut;
    /// then what the project was kept showing is shown again.
    fn project_shown(
        &mut self,
        opened: project::Opened,
        path: PathBuf,
        start: Start,
        cx: &mut Context<Self>,
    ) {
        let project::Opened {
            sheet,
            source,
            document,
            export,
            view,
        } = opened;
        log::info!(
            "project: {} slices, {} frames, {} animations",
            document.slices.len(),
            document.frames.len(),
            document.animations.len()
        );
        self.opened = Some(Opened::Project(path));
        self.sheet = sheet;
        self.export_size = export.size;
        self.template
            .update(cx, |input, cx| input.set_text(export.template, cx));
        self.template_changed(cx);
        self.doc.update(cx, |doc, cx| {
            *doc = document;
            cx.notify();
        });
        self.sliced = true;
        // A cut still on its way belongs to the sheet that stood open.
        self.cut_serial += 1;
        self.cutting = None;
        self.canvas.update(cx, |canvas, cx| {
            canvas.show(source, start, cx);
            canvas.ask_for_focus();
        });
        self.show_again(view, cx);
    }

    /// Whether the window may close now. It may, unless anything in what is open stands otherwise than saved:
    /// then whether to save it first is asked, and the window stays for the answer.
    pub(crate) fn may_close(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        let may = !self.ask_before(Going::Close, cx);
        if may {
            // Whatever was waiting to be written of the settings is written now: the window is going.
            self.save_settings();
        }
        may
    }

    /// Asks whether what is open is to be saved before `going`, when anything in it stands otherwise than
    /// saved; whether it asked. While a question is up, or its answer is being written, nothing more is asked:
    /// what is open stays as it is until that is done with.
    fn ask_before(&mut self, going: Going, cx: &mut Context<Self>) -> bool {
        if self.asking.is_some() || self.leaving.is_some() {
            return true;
        }
        if !self.doc.read(cx).unsaved() {
            return false;
        }
        log::info!("leaving: asked whether to save before {going:?}");
        self.asking = Some(going);
        cx.notify();
        true
    }

    /// Whether to save first is being asked, and what waits on the answer.
    pub fn asking(&self) -> Option<&Going> {
        self.asking.as_ref()
    }

    /// What waits on what is being written, having been answered that it is to be saved first.
    pub fn leaving(&self) -> Option<&Going> {
        self.leaving.as_ref()
    }

    /// The question is put away without an answer: nothing goes anywhere.
    fn unasked(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        cx.notify();
    }

    /// For the checks on leaving what is not saved: moves the first slice, and asks to close the window as the
    /// system's close and the drawn close button do. Something has to be unsaved, the window has to be asked
    /// whether to save first, and it has to stay; the question is left up for a picture of the window.
    pub fn ask_check(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if !doc.slices.is_empty() {
                let _ = doc.move_slice(0, 1, 0);
            }
            doc.checkpoint();
            cx.notify();
        });
        anyhow::ensure!(self.doc.read(cx).unsaved(), "a slice was moved, and the document stands as saved");
        let may = self.may_close(window, cx);
        anyhow::ensure!(
            !may && self.asking.as_ref() == Some(&Going::Close),
            "asked to close with something not saved, the window {}",
            if may { "went" } else { "stayed without asking" }
        );
        Ok(())
    }

    /// For the checks on leaving: the question is put away without an answer, and the window has to be as it
    /// was, with what is open still open and still not saved.
    pub fn put_away(&mut self, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.unasked(cx);
        anyhow::ensure!(self.asking.is_none() && self.leaving.is_none(), "the question is gone");
        anyhow::ensure!(self.opened.is_some() && self.doc.read(cx).unsaved(), "what was open is open still, not saved");
        Ok(())
    }

    /// The question `going`, answered. A dialog's button closes the dialog before it runs, and closing the
    /// dialog is putting the question away, so what was asked is handed over rather than read back.
    ///
    /// Answered that nothing is to be saved (`save_first` false), the window closes or the other file opens,
    /// what is not saved going as it is. Answered that it is to be saved first, a project is kept where it is;
    /// a sheet that never was kept is asked where, and the window stays if that is cancelled. Once written,
    /// the window closes or the other file opens; if nothing is written, it stays.
    pub fn answered(
        &mut self,
        going: Option<Going>,
        save_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.asking = None;
        let Some(going) = going else {
            return;
        };
        if !save_first {
            log::info!("leaving: not saved, {going:?}");
            self.go(going, cx);
            return;
        }
        if self.exporting.is_some() {
            // Nothing can be written now; the question stays until something can.
            log::info!("leaving: something is being written, and the question stays");
            self.asking = Some(going);
            cx.notify();
            return;
        }
        self.leaving = Some(going);
        match self.opened.clone() {
            Some(Opened::Project(path)) => self.save_to(path, cx),
            _ => self.save_as(window, cx),
        }
    }

    /// Does what waited on the answer: closes the window, or opens the other file.
    fn go(&mut self, going: Going, cx: &mut Context<Self>) {
        match going {
            Going::Close => {
                self.save_settings();
                // Once this update is over: the window is not closed from within its own root's update.
                let window = self.window;
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, window, _| window.remove_window());
                });
            }
            Going::Open(path) => self.open_to(path, cx),
        }
    }

    /// The question, drawn over the window: what is to happen, what is not saved, and the three answers.
    fn asked(&self, going: &Going, cx: &mut Context<Self>) -> AnyElement {
        let name: SharedString = self
            .opened
            .as_ref()
            .and_then(|opened| opened.path().file_name())
            .map_or_else(|| self.sheet.1.clone(), |name| name.to_string_lossy().into_owned())
            .into();
        let title = i18n::text(
            cx,
            match going {
                Going::Close => "leave.title_close",
                Going::Open(_) => "leave.title_open",
            },
        );
        let detail = i18n::text_with(cx, "leave.detail", &[("name", &name)]);
        let (cancel, discard, keep) = (
            i18n::text(cx, "leave.cancel"),
            i18n::text(cx, "leave.discard"),
            i18n::text(cx, "leave.save"),
        );
        let writing = self.exporting.is_some();
        let (put_away, let_go, keeper) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        Dialog::new("leave", title, move |_, cx| {
            let _ = put_away.update(cx, |editor, cx| editor.unasked(cx));
        })
        .detail(detail)
        .action(move |close| {
            let shut = close.clone();
            answer(
                "leave-cancel",
                Button::new("leave-cancel-button", cancel)
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, window, cx| shut(window, cx)),
            )
        })
        .action(move |close| {
            let (shut, let_go) = (close.clone(), let_go);
            answer(
                "leave-discard",
                Button::new("leave-discard-button", discard).on_click(move |_, window, cx| {
                    let going = asked_of(&let_go, cx);
                    shut(window, cx);
                    let _ = let_go.update(cx, |editor, cx| editor.answered(going, false, window, cx));
                }),
            )
        })
        .action(move |close| {
            let (shut, keeper) = (close.clone(), keeper);
            // Nothing can be written while something else is being written.
            answer(
                "leave-save",
                Button::new("leave-save-button", keep)
                    .primary()
                    .disabled(writing)
                    .on_click(move |_, window, cx| {
                        let going = asked_of(&keeper, cx);
                        shut(window, cx);
                        let _ = keeper.update(cx, |editor, cx| editor.answered(going, true, window, cx));
                    }),
            )
        })
        .into_any_element()
    }

    /// Saves what is open as a project: where it was saved last time, or to a place chosen now when it never was.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.opened.clone() {
            Some(Opened::Project(path)) => self.save_to(path, cx),
            _ => self.save_as(window, cx),
        }
    }

    /// Asks where to keep the project, and writes it there.
    pub fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.opened.is_none() || self.exporting.is_some() {
            return;
        }
        let folder = self
            .opened
            .as_ref()
            .and_then(|opened| opened.path().parent().map(Path::to_path_buf))
            .or_else(|| self.settings.last_dir.clone())
            .unwrap_or_else(std::env::temp_dir);
        let suggested = format!("{}.{}", self.sheet.1, project::EXTENSION);
        let prompt = cx.prompt_for_new_path(&folder, Some(&suggested));
        self.choosing = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(mut path))) => {
                    // A name with no extension gets the project's own.
                    if path.extension().is_none() {
                        path.set_extension(project::EXTENSION);
                    }
                    Some(path)
                }
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    log::error!("save: the file dialog failed: {error:#}");
                    let _ = this.update(cx, |editor, cx| {
                        editor.toast(
                            i18n::text_with(cx, "error.dialog_failed", &[("message", &format!("{error:#}"))]),
                            cx,
                        )
                    });
                    None
                }
                Err(error) => {
                    log::error!("save: the file dialog was dropped: {error}");
                    None
                }
            };
            let _ = this.update(cx, |editor, cx| {
                if let Some(path) = picked {
                    editor.save_to(path, cx);
                } else {
                    // Nowhere was chosen: nothing is kept, and whatever waited on the keeping waits no longer.
                    editor.leaving = None;
                }
            });
        }));
    }

    /// Writes what is open as a project to `path` without asking, on a background thread. When it is written
    /// the document stands as saved, and the project is the one open.
    pub fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.opened.is_none() || self.exporting.is_some() {
            return;
        }
        // Where the document stands in its steps as the copy is taken, the step under way ended: that is the place
        // it is saved at, whatever is done to it while the file is written.
        let (place, plan) = {
            self.doc.update(cx, |doc, _| doc.settle());
            (self.doc.read(cx).standing(), self.kept(cx))
        };
        let generation = self.generation;
        let written = path.clone();
        let writer = cx.background_spawn(async move { project::write(&plan, &written) });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let written = writer.await;
            let _ = this.update(cx, |editor, cx| editor.saved(written, place, path, generation, cx));
        }));
        cx.notify();
    }

    /// What is open as a project file's writer takes it: the document, its sheet's name, how its pictures are
    /// written, and what the window shows of it.
    fn kept(&self, cx: &App) -> project::Plan {
        project::Plan::of(
            self.doc.read(cx),
            export::SheetName {
                file: &self.sheet.0,
                stem: &self.sheet.1,
            },
            &ExportOptions {
                size: self.export_size,
                template: self.template.read(cx).text().to_string(),
            },
        )
        .showing(self.view())
    }

    fn saved(
        &mut self,
        written: anyhow::Result<usize>,
        place: u64,
        path: PathBuf,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        self.exporting = None;
        match written {
            Ok(bytes) => {
                log::info!("project: {bytes} bytes written to {}", path.display());
                // Another file came while this one was being written: it is saved all the same, and is not the
                // one open.
                self.settings.remember(&path);
                self.recent = self.settings.recent.clone();
                self.save_settings();
                if generation == self.generation {
                    self.opened = Some(Opened::Project(path.clone()));
                    self.doc.update(cx, |doc, cx| {
                        doc.saved_at(place);
                        cx.notify();
                    });
                }
                let path = path.display().to_string();
                self.toaster.update(cx, |toaster, cx| {
                    toaster.push(
                        Toast::new(i18n::text_with(cx, "project.saved", &[("path", &path)]))
                            .severity(Severity::Success),
                        cx,
                    );
                });
                // The window was to close or another file to open once this was written. Something changed in
                // the document while it was being written, though, and that is not in the file: it is asked of
                // again rather than gone.
                if let Some(going) = self.leaving.take() {
                    if self.doc.read(cx).unsaved() {
                        self.asking = Some(going);
                    } else {
                        self.go(going, cx);
                    }
                }
            }
            Err(error) => {
                log::error!("project: {error:#}");
                self.leaving = None;
                self.toast(
                    i18n::text_with(cx, "error.project_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Packs the frames into the folder they were last written to, or to one chosen now.
    pub fn pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.export_dir.clone() {
            Some(dir) => self.pack_to(dir, cx),
            None => {
                if let Some(plan) = self.pack_plan(cx) {
                    self.choose_folder_for(Some(Writing::Atlas(plan)), window, cx);
                }
            }
        }
    }

    /// Packs the frames into `dir` without asking. For the checks, which have no one to answer a dialog.
    pub fn pack_to(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if let Some(plan) = self.pack_plan(cx) {
            self.export_dir = Some(dir.clone());
            self.write_atlas(plan, dir, cx);
        }
    }

    /// The frames as they would be packed, or says why they cannot be.
    fn pack_plan(&mut self, cx: &mut Context<Self>) -> Option<pack::Plan> {
        if self.doc.read(cx).frames.is_empty() || self.exporting.is_some() {
            return None;
        }
        let plan = pack::Plan::of(
            self.doc.read(cx),
            &self.sheet.1,
            self.atlas_width,
            self.export_size,
        );
        match plan {
            Ok(plan) => Some(plan),
            Err(error) => {
                log::error!("pack: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.pack_failed", &[("message", &error.to_string())]),
                    cx,
                );
                None
            }
        }
    }

    /// How wide an atlas is packed, from 64 to 16384 pixels.
    pub fn set_atlas_width(&mut self, value: f64, cx: &mut Context<Self>) {
        let width = value.round().clamp(64.0, 16_384.0) as i32;
        if width != self.atlas_width {
            self.atlas_width = width;
            cx.notify();
        }
    }

    /// Writes `plan`'s atlas into `dir` on a background thread, and says so when it is written.
    fn write_atlas(&mut self, plan: pack::Plan, dir: PathBuf, cx: &mut Context<Self>) {
        if self.exporting.is_some() {
            return;
        }
        let (size, full, count) = (plan.size(), plan.full(), plan.len());
        let writer = cx.background_spawn(async move {
            pack::write(&plan, &dir).map(|packed| (packed.png, size, full, count))
        });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let written = writer.await;
            let _ = this.update(cx, |editor, cx| editor.packed(written, cx));
        }));
    }

    fn packed(
        &mut self,
        written: anyhow::Result<(PathBuf, (i32, i32), u32, usize)>,
        cx: &mut Context<Self>,
    ) {
        self.exporting = None;
        match written {
            Ok((png, (w, h), full, count)) => {
                let dir = png
                    .parent()
                    .map_or_else(String::new, |dir| dir.display().to_string());
                log::info!(
                    "pack: {count} frames into {w} x {h}, {full}% full, at {}",
                    png.display()
                );
                let said = i18n::text_with(
                    cx,
                    "pack.done",
                    &[
                        ("n", &count.to_string()),
                        ("w", &w.to_string()),
                        ("h", &h.to_string()),
                        ("dir", &dir),
                    ],
                );
                self.toaster.update(cx, |toaster, cx| {
                    toaster.push(Toast::new(said).severity(Severity::Success), cx);
                });
            }
            Err(error) => {
                log::error!("pack: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.pack_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Cuts `source` on a background thread and shows the slices when they are in.
    fn cut_sheet(&mut self, source: Arc<SheetImage>, cx: &mut Context<Self>) {
        let generation = self.generation;
        self.sliced = false;
        let cutter = cx.background_spawn(async move {
            let found = Background::detect(&source)?;
            let mut document = Document::sliced(source, found, SliceParams::default())?;
            // The palette comes with the slices, on the same thread: what export shows of them.
            document.extract_palette(Source::Sheet, palette::MOST);
            Ok::<_, anyhow::Error>(document)
        });
        self.cutting = Some(cx.spawn(async move |this, cx| {
            let cut = cutter.await;
            let _ = this.update(cx, |editor, cx| editor.cut(cut, generation, cx));
        }));
    }

    fn cut(&mut self, cut: anyhow::Result<Document>, generation: u64, cx: &mut Context<Self>) {
        self.cutting = None;
        if generation != self.generation {
            return;
        }
        self.sliced = true;
        match cut {
            Ok(document) => {
                log::info!(
                    "slice: {} slices, {} regions too small",
                    document.slices.len(),
                    document.ignored.len()
                );
                self.doc.update(cx, |doc, cx| {
                    *doc = document;
                    cx.notify();
                });
            }
            Err(error) => {
                log::error!("slice: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.slice_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Exports the slices to the folder they went to last time, or to one chosen now.
    pub(crate) fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.export_dir.clone() {
            Some(dir) => self.export_to(dir, cx),
            None => self.choose_export_dir(window, cx),
        }
    }

    fn export_action(&mut self, _: &Export, window: &mut Window, cx: &mut Context<Self>) {
        self.export(window, cx);
    }

    fn save_action(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        self.save(window, cx);
    }

    fn save_as_action(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.save_as(window, cx);
    }

    /// Opens the folder dialog, and exports to what it picks.
    fn choose_export_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(i18n::text(cx, "toolbar.export")),
        });
        self.choosing = Some(cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    log::error!("export: the folder dialog failed: {error:#}");
                    let _ = this.update(cx, |editor, cx| {
                        editor.toast(
                            i18n::text_with(cx, "error.dialog_failed", &[("message", &format!("{error:#}"))]),
                            cx,
                        )
                    });
                    None
                }
                Err(error) => {
                    log::error!("export: the folder dialog was dropped: {error}");
                    None
                }
            };
            if let Some(dir) = picked {
                let _ = cx.update(|window, cx| this.update(cx, |editor, cx| editor.export_picked(dir, window, cx)));
            }
        }));
    }

    fn export_picked(&mut self, dir: PathBuf, _: &mut Window, cx: &mut Context<Self>) {
        self.export_dir = Some(dir.clone());
        // The folder was chosen for whatever asked for it.
        match self.writing.take() {
            Some(Writing::Frame(plan)) => self.write_frames(plan, dir, true, cx),
            Some(Writing::Frames(plan)) => self.write_frames(plan, dir, false, cx),
            Some(Writing::Reel(reel, form)) => self.write_reel(reel, form, dir, cx),
            Some(Writing::Atlas(plan)) => self.write_atlas(plan, dir, cx),
            _ => self.export_to(dir, cx),
        }
    }

    /// Opens the folder dialog for what is to be written to the folder it picks.
    fn choose_folder_for(
        &mut self,
        for_what: Option<Writing>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.writing = for_what;
        self.choose_export_dir(window, cx);
    }

    /// Writes every frame into `dir`, without asking.
    pub fn save_frames_to(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let plan = FramePlan::of(self.doc.read(cx));
        if plan.len() == 0 {
            return;
        }
        self.export_dir = Some(dir.clone());
        self.write_frames(plan, dir, false, cx);
    }

    /// Writes the frame on show into the folder the slices were last exported to, or to one chosen now.
    pub fn save_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plan = self
            .frame
            .and_then(|index| FramePlan::one(self.doc.read(cx), index));
        let Some(plan) = plan else {
            return;
        };
        match self.export_dir.clone() {
            Some(dir) => self.write_frames(plan, dir, true, cx),
            None => self.choose_folder_for(Some(Writing::Frame(plan)), window, cx),
        }
    }

    /// Writes every frame into the folder the slices were last exported to, or to one chosen now.
    pub fn save_frames(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plan = FramePlan::of(self.doc.read(cx));
        if plan.len() == 0 || self.exporting.is_some() {
            return;
        }
        match self.export_dir.clone() {
            Some(dir) => self.write_frames(plan, dir, false, cx),
            None => self.choose_folder_for(Some(Writing::Frames(plan)), window, cx),
        }
    }

    /// Writes the frames of `plan` into `dir` on a background thread, and says so when they are written. `one`
    /// says whether it is the frame on show.
    fn write_frames(&mut self, plan: FramePlan, dir: PathBuf, one: bool, cx: &mut Context<Self>) {
        if self.exporting.is_some() {
            return;
        }
        let size = self.export_size;
        let to = dir.clone();
        let writer = cx.background_spawn(async move { export::write_frames(&plan, &dir, size) });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let written = writer.await;
            let _ = this.update(cx, |editor, cx| editor.frames_written(written, to, one, cx));
        }));
    }

    fn frames_written(
        &mut self,
        written: anyhow::Result<FramesReport>,
        dir: PathBuf,
        one: bool,
        cx: &mut Context<Self>,
    ) {
        self.exporting = None;
        match written {
            Ok(report) => {
                let written: Vec<&PathBuf> = report.frames.iter().flatten().collect();
                let dir = dir.display().to_string();
                log::info!("frames: {} written to {dir}", written.len());
                let message = if let [only] = written.as_slice()
                    && one
                {
                    let name = only
                        .file_stem()
                        .map_or_else(|| "frame".into(), |stem| stem.to_string_lossy().into_owned());
                    i18n::text_with(cx, "frame.saved_one", &[("name", &name), ("dir", &dir)])
                } else {
                    i18n::text_with(
                        cx,
                        "frames.saved",
                        &[("n", &written.len().to_string()), ("dir", &dir)],
                    )
                };
                self.toaster.update(cx, |toaster, cx| {
                    toaster.push(Toast::new(message).severity(Severity::Success), cx);
                });
            }
            Err(error) => {
                log::error!("frames: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.export_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Writes the slices into `dir` on a background thread, and says so when they are written.
    pub fn export_to(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if self.opened.is_none()
            || self.doc.read(cx).slices.is_empty()
            || self.exporting.is_some()
        {
            return;
        }
        let (file, stem) = self.sheet.clone();
        let template = self.template.read(cx).text().to_string();
        if let Err(error) = export::check_template(&template) {
            self.toast(
                i18n::text_with(cx, "error.export_failed", &[("message", &error.to_string())]),
                cx,
            );
            return;
        }
        let plan = export::Plan::of(self.doc.read(cx));
        let options = ExportOptions {
            size: self.export_size,
            template,
        };
        let writer = cx.background_spawn(async move {
            export::write(
                &plan,
                &dir,
                &options,
                export::SheetName {
                    file: &file,
                    stem: &stem,
                },
            )
        });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let written = writer.await;
            let _ = this.update(cx, |editor, cx| editor.exported(written, cx));
        }));
    }

    fn exported(&mut self, written: anyhow::Result<export::ExportReport>, cx: &mut Context<Self>) {
        self.exporting = None;
        match written {
            Ok(report) => {
                let frames = report.frames.iter().flatten().count();
                let dir = report.dir.display().to_string();
                log::info!("export: {frames} frames to {dir}");
                let toast = Toast::new(i18n::text_with(
                    cx,
                    "export.done",
                    &[("n", &frames.to_string()), ("dir", &dir)],
                ));
                self.toaster.update(cx, |toaster, cx| {
                    toaster.push(toast.severity(Severity::Success), cx);
                });
            }
            Err(error) => {
                log::error!("export: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.export_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// Writes the animation on show as a GIF into the folder the slices were last exported to, or to one chosen
    /// now.
    pub fn save_gif(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_reel(ReelForm::Gif, window, cx);
    }

    /// The same as a strip: one picture with its moments in a row, and a file beside it.
    pub fn save_strip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_reel(ReelForm::Strip, window, cx);
    }

    fn save_reel(&mut self, form: ReelForm, window: &mut Window, cx: &mut Context<Self>) {
        if self.exporting.is_some() {
            return;
        }
        let Some(reel) = self.reel(cx) else {
            return;
        };
        match self.export_dir.clone() {
            Some(dir) => self.write_reel(reel, form, dir, cx),
            None => self.choose_folder_for(Some(Writing::Reel(reel, form)), window, cx),
        }
    }

    /// Writes the animation on show as `form` into `dir` without asking. For the checks, which have no one to
    /// answer a dialog.
    pub fn save_reel_to(&mut self, form: ReelForm, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(reel) = self.reel(cx) else {
            return;
        };
        self.export_dir = Some(dir.clone());
        self.write_reel(reel, form, dir, cx);
    }

    /// Whether the animation on show can be written just now: none is being written.
    pub fn can_save_animation(&self) -> bool {
        self.exporting.is_none()
    }

    /// Writes the animation on show as a GIF to `path`, whatever the file is called there. For the checks,
    /// which say where a file goes.
    pub fn write_gif_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(reel) = self.reel(cx) else {
            return;
        };
        if self.exporting.is_some() {
            return;
        }
        let name = path
            .file_name()
            .map_or_else(|| "gif".into(), |name| name.to_string_lossy().into_owned());
        let to = path.parent().map_or_else(std::env::temp_dir, Path::to_path_buf);
        let writer = cx.background_spawn(async move { reel::write_gif(&reel, &path) });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let result = writer.await;
            let _ = this.update(cx, |editor, cx| editor.reel_written(result, name, to, cx));
        }));
    }

    /// The animation on show as its writers take it.
    fn reel(&self, cx: &App) -> Option<Reel> {
        match Reel::of(self.doc.read(cx), self.animation?) {
            Ok(reel) => Some(reel),
            Err(error) => {
                log::error!("animation: {error:#}");
                None
            }
        }
    }

    /// Writes `reel` as `form` into `dir` on a background thread, and says so when it is written.
    fn write_reel(&mut self, reel: Reel, form: ReelForm, dir: PathBuf, cx: &mut Context<Self>) {
        if self.exporting.is_some() {
            return;
        }
        let written = format!("{}.{}", reel.name, if form == ReelForm::Gif { "gif" } else { "png" });
        let to = dir.clone();
        let writer = cx.background_spawn(async move {
            match form {
                ReelForm::Gif => reel::write_gif(&reel, &dir.join(format!("{}.gif", reel.name))),
                ReelForm::Strip => reel::write_strip(&reel, &dir).map(|_| ()),
            }
        });
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let result = writer.await;
            let _ = this.update(cx, |editor, cx| editor.reel_written(result, written, to, cx));
        }));
    }

    fn reel_written(
        &mut self,
        written: anyhow::Result<()>,
        name: String,
        dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.exporting = None;
        match written {
            Ok(()) => {
                let dir = dir.display().to_string();
                log::info!("animation: {name} written to {dir}");
                let message =
                    i18n::text_with(cx, "anim.written", &[("name", &name), ("dir", &dir)]);
                self.toaster.update(cx, |toaster, cx| {
                    toaster.push(Toast::new(message).severity(Severity::Success), cx);
                });
            }
            Err(error) => {
                log::error!("animation: {error:#}");
                self.toast(
                    i18n::text_with(cx, "error.export_failed", &[("message", &format!("{error:#}"))]),
                    cx,
                );
            }
        }
    }

    /// What the animation panel shows of the animation on show.
    fn animation_shown(&self, cx: &App) -> Option<panels::animation::Shown<'_>> {
        let doc = self.doc.read(cx);
        let animation = doc.animations.get(self.animation?)?;
        Some(panels::animation::Shown {
            name: &self.animation_name,
            at: self.moment.min(animation.moments.len().saturating_sub(1)),
            count: animation.moments.len(),
            total_ms: animation.total_ms(),
            ms: animation
                .moments
                .get(self.moment)
                .map_or(DEFAULT_MS, |moment| moment.ms),
            offset: self.offset(cx),
            repeat: animation.repeat,
            playing: self.playing.is_some(),
            can_save: self.exporting.is_none(),
        })
    }

    pub(crate) fn toast(&mut self, message: SharedString, cx: &mut Context<Self>) {
        self.toaster.update(cx, |toaster, cx| {
            toaster.push(Toast::new(message).severity(Severity::Danger), cx);
        });
    }

    /// Tells the canvas how the editor wants the sheet shown.
    fn show_canvas_as_asked(&self, cx: &mut Context<Self>) {
        let asked = if self.parts_open {
            // Over the parts view the canvas shows a picture the view draws on: no frame, no stage, no slices,
            // the pointer handed to the view, and the keys of the zoom and the steps still the canvas's.
            Options {
                tool: self.tool,
                frame: None,
                stage: None,
                colour: self.colour,
                filled: self.filled,
                fill_tolerance: self.fill_tolerance,
                preview: false,
                show_ignored: false,
                overlay: false,
                locked: false,
                drawn: true,
            }
        } else if self.studio_open {
            // Over the generating view the canvas shows a picture that is only looked at: no frame, no stage,
            // no slices, and nothing for the pointer to change.
            Options {
                tool: self.tool,
                frame: None,
                stage: None,
                colour: self.colour,
                filled: self.filled,
                fill_tolerance: self.fill_tolerance,
                preview: false,
                show_ignored: false,
                overlay: false,
                locked: true,
                drawn: false,
            }
        } else {
            Options {
                tool: self.tool,
                frame: self.frame,
                stage: self.animation.map(|animation| Stage {
                    animation,
                    moment: self.moment,
                    // The skin is for stepping through an animation, not for watching it play.
                    skin: (self.skin_on && self.playing.is_none()).then_some(self.skin),
                }),
                colour: self.colour,
                filled: self.filled,
                fill_tolerance: self.fill_tolerance,
                preview: self.preview,
                show_ignored: self.show_ignored,
                overlay: !self.bare,
                locked: false,
                drawn: false,
            }
        };
        self.canvas.update(cx, |canvas, cx| canvas.set_options(asked, cx));
    }

    /// The generating view in place of the sheet and the columns: its two columns about the canvas, which shows
    /// what the view holds over what it showed before.
    fn studio_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.show_canvas_as_asked(cx);
        let mut body = div().flex().h_full().min_w_0();
        let studio = self.studio.clone();
        if let (true, Some(studio)) = (self.left_open, studio.clone()) {
            let left = studio.update(cx, |studio, cx| studio.left(window, cx));
            body = body.child(column(Side::Left, self.left_width, cx).child(left));
        }
        let canvas = self.canvas.clone();
        let held = studio.and_then(|studio| studio.read(cx).over().cloned());
        // With nothing over the canvas yet, the view says what it is for, where the canvas is.
        let said = held.is_none().then(|| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    ely_core::typography::Label::new(i18n::text(cx, "gen.start"))
                        .text_color(cx.theme().colors.fg_muted),
                )
        });
        body = body.child(
            div()
                .flex_1()
                .min_w_0()
                .relative()
                .child(canvas)
                .children(said),
        );
        if let (true, Some(studio)) = (self.right_open, self.studio.clone()) {
            let right = studio.update(cx, |studio, cx| studio.right(window, cx));
            body = body.child(column(Side::Right, self.right_width, cx).child(right));
        }
        body.into_any_element()
    }

    /// Whether the generating view stands in place of the sheet and the columns.
    pub fn studio_open(&self) -> bool {
        self.studio_open
    }

    /// The generating view, once it has been opened.
    pub fn studio(&self) -> Option<&Entity<Studio>> {
        self.studio.as_ref()
    }

    /// Opens the generating view, or closes it. A generation under way goes on either way.
    pub fn toggle_studio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.studio_open {
            self.close_studio(cx);
        } else {
            self.open_studio(window, cx);
        }
    }

    /// The generating view in place of what the window shows, sheet or no sheet. A parts view open
    /// goes first: the canvas is laid aside for one view at a time. What the canvas showed is laid
    /// aside for, to go back where it stood when the view closes.
    pub fn open_studio(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.studio_open {
            return;
        }
        self.close_parts(cx);
        if self.studio.is_none() {
            let doc = self.doc.clone();
            let editor = cx.weak_entity();
            let generator = self.settings.generator.clone();
            let source = self.source.clone();
            self.studio = Some(cx.new(|cx| Studio::new(doc, editor, generator, source, window, cx)));
        }
        // The frame on show now is the view's to follow and to take a picture from; the view keeps
        // it rather than reading the editor back while the window is drawn.
        let frame = self
            .frame
            .filter(|_| self.animation.is_none())
            .and_then(|index| {
                let frame = self.doc.read(cx).frames.get(index)?;
                Some((index, (frame.w, frame.h)))
            });
        if let Some(studio) = &self.studio {
            studio.update(cx, |studio, cx| studio.entered(frame, cx));
        }
        self.leave_preview(cx);
        self.canvas.update(cx, |canvas, cx| canvas.aside(None, cx));
        self.studio_open = true;
        self.show_canvas_as_asked(cx);
        // What the view held over the canvas the last time goes back over it.
        if let Some(held) = self.studio.as_ref().and_then(|studio| studio.read(cx).over().cloned()) {
            self.studio_hold(held, cx);
        }
        cx.notify();
    }

    /// The sheet and the columns back in the window, the canvas back as it stood.
    pub fn close_studio(&mut self, cx: &mut Context<Self>) {
        if !self.studio_open {
            return;
        }
        self.studio_open = false;
        self.canvas.update(cx, |canvas, cx| canvas.back(cx));
        self.show_canvas_as_asked(cx);
        cx.notify();
    }

    // The dialog that picks slices of the open sheet for a view.

    /// The dialog picking slices, while it is open.
    pub fn picker(&self) -> Option<&pick::Pick> {
        self.picker.as_ref()
    }

    /// The small pictures the dialog shows of the slices, to cut and keep.
    pub(crate) fn pick_thumbs_mut(&mut self) -> &mut Thumbs {
        &mut self.pick_thumbs
    }

    /// Opens the dialog that picks slices of the open sheet for `for_view`, each as it stands now:
    /// what is picked is asked of still, however the slice changes after. Nothing when nothing is
    /// sliced.
    pub fn pick_slices(&mut self, for_view: Picker, cx: &mut Context<Self>) {
        let names: Vec<String> = {
            let doc = self.doc.read(cx);
            doc.slices
                .iter()
                .enumerate()
                .map(|(at, slice)| {
                    slice.name.clone().unwrap_or_else(|| {
                        i18n::text_with(cx, "pick.slice_n", &[("n", &(at + 1).to_string())])
                            .to_string()
                    })
                })
                .collect()
        };
        let slices: Vec<(SharedString, Arc<SheetImage>)> = {
            let doc = self.doc.read(cx);
            names
                .into_iter()
                .enumerate()
                .filter_map(|(at, name)| {
                    let shown = doc.slice_picture(at)?;
                    let image = SheetImage::from_bgra(shown.w, shown.h, shown.bgra).ok()?;
                    Some((name.into(), Arc::new(image)))
                })
                .collect()
        };
        if slices.is_empty() {
            return;
        }
        self.pick_thumbs = Thumbs::default();
        self.picker = Some(pick::Pick::new(for_view, slices));
        cx.notify();
    }

    /// Ticks the slice at `at` of the dialog on or off.
    pub fn ticked(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        if let Some(pick) = &mut self.picker {
            pick.ticked(at, on);
        }
        cx.notify();
    }

    /// Puts the dialog away with nothing picked.
    pub fn unpicked(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        self.pick_thumbs = Thumbs::default();
        cx.notify();
    }

    /// Gives what the dialog had ticked to the view that waited for it.
    pub fn give_picked(&mut self, for_view: Picker, picked: Vec<Picked>, cx: &mut Context<Self>) {
        if picked.is_empty() {
            return;
        }
        match for_view {
            Picker::References => {
                if let Some(studio) = &self.studio {
                    studio.update(cx, |studio, cx| studio.add_slices(picked, cx));
                }
            }
            Picker::Pictures => {
                if let Some(parts) = &self.parts {
                    parts.update(cx, |parts, cx| parts.add_slices(picked, cx));
                }
            }
        }
        cx.notify();
    }

    /// Shows `picture` on the canvas over what it showed before the generating view: fitted the first time, and
    /// where the one before it stood after, when it is as large. Nothing comes of it with the view closed.
    pub fn studio_hold(&mut self, picture: Arc<SheetImage>, cx: &mut Context<Self>) {
        if !self.studio_open {
            return;
        }
        self.canvas.update(cx, |canvas, cx| {
            if canvas.laid_aside() {
                canvas.hold(picture, Start::Fit, cx);
            } else {
                canvas.aside(Some(picture), cx);
            }
        });
    }

    /// How far the generation under way is, for the status bar; `None` once it has ended.
    pub fn generating(&mut self, steps: Option<(u32, u32)>, cx: &mut Context<Self>) {
        if self.generating != steps {
            self.generating = steps;
            cx.notify();
        }
    }

    /// Takes what the generating view keeps of `sd-cli` and the models as the settings.
    pub fn generator_kept(&mut self, generator: Generator, cx: &mut Context<Self>) {
        if self.settings.generator != generator {
            self.settings.generator = generator;
            self.save_settings_soon(cx);
        }
    }

    /// What the configuration folder says to the generating view.
    pub fn source(&self) -> &ConfigSource {
        &self.source
    }

    /// Takes the key said in the generating view for the service `provider`: the key itself, or the name of an
    /// environment variable that holds it; `None` takes what was said away. It is kept in the configuration
    /// folder, for its owner alone to read, when the editor keeps one; and said at once, for it is not left to a
    /// moment when the settings are written.
    pub fn key_kept(&mut self, provider: &str, key: Option<&str>, _cx: &mut Context<Self>) {
        let key = key.map(str::trim).filter(|key| !key.is_empty()).map(str::to_owned);
        match &key {
            Some(key) => {
                self.source.keys.insert(provider.to_owned(), key.clone());
            }
            None => {
                self.source.keys.remove(provider);
            }
        }
        let folder = self
            .settings_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .filter(|folder| !folder.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf);
        if let Some(folder) = folder
            && let Err(error) = ConfigSource::keep_key_in(&folder, provider, key.as_deref())
        {
            log::warn!("keys: could not be kept in {}: {error:#}", folder.display());
        }
    }

    /// For the checks: the models file as if the configuration folder held `text`; `None` as if it held none.
    /// The generating view, when open, takes it at once.
    pub fn set_models_text(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        self.source.models = text;
        if let Some(studio) = &self.studio {
            let source = self.source.clone();
            studio.update(cx, |studio, cx| studio.source(source, cx));
        }
        if let Some(parts) = &self.parts {
            let source = self.source.clone();
            parts.update(cx, |parts, cx| parts.source_of_models(source, cx));
        }
        cx.notify();
    }

    /// The folder a file is saved to by default: the open one's, or the last one opened from.
    pub fn last_dir(&self) -> Option<&Path> {
        self.opened
            .as_ref()
            .and_then(|opened| opened.path().parent())
            .or(self.settings.last_dir.as_deref())
    }

    /// For the screenshot check: opens the generating view over what is on show, the sheet with no
    /// frame made for it. The view, to be set up and asked in an update of its own.
    pub fn studio_check(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<Entity<Studio>> {
        self.open_studio(window, cx);
        self.studio
            .clone()
            .context("the generating view did not open")
    }

    /// The same with the parts view, given a picture: the file `picture` names, as its 「加文件…」
    /// gives one, else the first slice as it stands.
    pub fn parts_check(
        &mut self,
        picture: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<Entity<Parts>> {
        self.open_parts_given(picture, window, cx)?;
        let parts = self.parts.clone().context("the parts view did not open")?;
        if parts.read(cx).has_picture(cx) {
            return Ok(parts);
        }
        let name = self.frame_name_of(0, cx)?;
        let shown = self
            .doc
            .read(cx)
            .slice_picture(0)
            .context("the sheet has no slice to cut parts from")?;
        let picture = Arc::new(SheetImage::from_bgra(shown.w, shown.h, shown.bgra)?);
        let picked = vec![Picked { index: 0, name: name.into(), picture }];
        parts.update(cx, |parts, cx| parts.add_slices(picked, cx));
        Ok(parts)
    }

    /// The same with where `sd-cli` is to be asked beside the view: `cli` when given, else the stand-in beside
    /// the editor.
    pub fn generate_check(
        &mut self,
        cli: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<(Entity<Studio>, PathBuf)> {
        let studio = self.studio_check(window, cx)?;
        let cli = match cli {
            Some(cli) => cli,
            None => std::env::current_exe()?
                .parent()
                .context("the editor runs from nowhere")
                .map(|folder| folder.join("sd-cli-fake"))?,
        };
        Ok((studio, cli))
    }

    fn generate_action(&mut self, _: &Generate, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_studio(window, cx);
    }

    /// The parts view in place of the sheet and the columns: its two columns about the canvas, which shows
    /// what the view composes over what it showed before.
    fn parts_body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.show_canvas_as_asked(cx);
        let mut body = div().flex().h_full().min_w_0();
        let parts = self.parts.clone();
        if let (true, Some(parts)) = (self.left_open, parts.clone()) {
            let left = parts.update(cx, |parts, cx| parts.left(window, cx));
            body = body.child(column(Side::Left, self.left_width, cx).child(left));
        }
        let canvas = self.canvas.clone();
        body = body.child(div().flex_1().min_w_0().relative().child(canvas));
        if let (true, Some(parts)) = (self.right_open, self.parts.clone()) {
            let right = parts.update(cx, |parts, cx| parts.right(window, cx));
            body = body.child(column(Side::Right, self.right_width, cx).child(right));
        }
        body.into_any_element()
    }

    /// Whether the parts view stands in place of the sheet and the columns.
    pub fn parts_open(&self) -> bool {
        self.parts_open
    }

    /// The parts view, once it has been opened.
    pub fn parts(&self) -> Option<&Entity<Parts>> {
        self.parts.as_ref()
    }

    /// Opens the parts view, or closes it. An asking under way goes on either way.
    pub fn toggle_parts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.parts_open {
            self.close_parts(cx);
        } else if let Err(error) = self.open_parts(window, cx) {
            self.toast(format!("{error:#}").into(), cx);
        }
    }

    /// The parts view in place of what the window shows, sheet or no sheet: a document of its own,
    /// with the pictures it is given, and nothing of the open sheet's but what it is asked for. A
    /// generating view open goes first: the canvas is laid aside for one view at a time. What the
    /// canvas showed is laid aside for, to go back where it stood when the view closes. With no
    /// sheet open and no picture in the view, the file dialog is asked for a picture at once;
    /// cancelled, the view stays open with nothing in hand.
    pub fn open_parts(&mut self, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        self.open_parts_given(None, window, cx)
    }

    /// The same, giving the view the picture in `given` first, as its 「加文件…」 does: then there is
    /// something in hand, and no file dialog is asked for.
    pub fn open_parts_given(
        &mut self,
        given: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        if self.parts_open {
            return Ok(());
        }
        self.close_studio(cx);
        self.leave_preview(cx);
        if self.parts.is_none() {
            let editor = cx.weak_entity();
            let generator = self.settings.generator.clone();
            let source = self.source.clone();
            self.parts = Some(cx.new(|cx| Parts::new(editor, generator, source, window, cx)));
        }
        if let (Some(parts), Some(path)) = (&self.parts, given) {
            parts.update(cx, |parts, cx| parts.add_file(path, cx));
        }
        self.canvas.update(cx, |canvas, cx| canvas.aside(None, cx));
        self.parts_open = true;
        self.show_canvas_as_asked(cx);
        // What the view composed goes over the canvas.
        if let Some(parts) = &self.parts
            && let Some(held) = parts.read(cx).over()
        {
            self.parts_hold(Some(held), cx);
        }
        // No sheet open and nothing in the view: a picture is asked for at once.
        if self.opened.is_none()
            && let Some(parts) = &self.parts
            && !parts.read(cx).has_picture(cx)
        {
            parts.update(cx, |parts, cx| parts.pick_file(window, cx));
        }
        cx.notify();
        Ok(())
    }

    /// The sheet and the columns back in the window, the canvas back as it stood. The view is kept,
    /// with its pictures, until the window goes.
    pub fn close_parts(&mut self, cx: &mut Context<Self>) {
        if !self.parts_open {
            return;
        }
        self.parts_open = false;
        self.canvas.update(cx, |canvas, cx| canvas.back(cx));
        self.show_canvas_as_asked(cx);
        cx.notify();
    }

    /// Shows `picture` on the canvas over what it showed before the parts view, or nothing more
    /// when it is `None`: a picture of another size goes on crisp, as large as the zoom steps
    /// take it whole, as a frame taking the sheet's place does. Nothing comes of it with the view
    /// closed.
    pub fn parts_hold(&mut self, picture: Option<Arc<SheetImage>>, cx: &mut Context<Self>) {
        if !self.parts_open {
            return;
        }
        self.canvas.update(cx, |canvas, cx| match picture {
            Some(picture) if canvas.laid_aside() => {
                canvas.hold(picture, Start::Crisp, cx);
            }
            Some(picture) => {
                canvas.aside(Some(picture), cx);
            }
            None => {
                canvas.unhold(cx);
            }
        });
    }

    fn split_action(&mut self, _: &Split, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_parts(window, cx);
    }

    /// The columns between the toolbar and the status bar.
    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.studio_open {
            return self.studio_body(window, cx);
        }
        if self.parts_open {
            return self.parts_body(window, cx);
        }
        // The selection is what a preview is kept to: another selection, another preview.
        if self.previewing
            && self
                .batch_preview
                .as_ref()
                .is_some_and(|preview| preview.clip != self.canvas.read(cx).marquee())
        {
            self.refresh_preview(cx);
        }
        self.show_canvas_as_asked(cx);
        // The lists mark what is on show, and bring it into view.
        let (animation, moment) = (self.animation, self.moment);
        let frame = self.frame.filter(|_| animation.is_none());
        self.frames.update(cx, |frames, cx| frames.show(frame, cx));
        self.animations
            .update(cx, |animations, cx| animations.show(animation, cx));
        self.timeline.update(cx, |timeline, cx| {
            timeline.show(animation, animation.map(|_| moment), cx)
        });
        let tool = self.tool;
        let read = self.background_read(cx);
        let shown = self.export_shown(cx);
        let brush = self.brush();
        let animated = self.animation_shown(cx);
        let skin = animated.as_ref().map(|_| panels::onion::Shown {
            on: self.skin_on,
            skin: self.skin,
        });
        let (list, name, frame_name, frames, animations, timeline, doc, template) = (
            self.list.clone(),
            self.name_input.clone(),
            self.frame_name.clone(),
            self.frames.clone(),
            self.animations.clone(),
            self.timeline.clone(),
            self.doc.clone(),
            self.template.clone(),
        );
        let mut body = div().flex().h_full().min_w_0();
        if self.left_open {
            body = body.child(
                column(Side::Left, self.left_width, cx).child(panels::sides::left(
                    self.frame.is_some(),
                    animated.is_some(),
                    tool,
                    &brush,
                    &read,
                    cx,
                )),
            );
        }
        // The menu's host is a plain box: it has to be told to fill the room, or the canvas in it is nothing wide.
        let menu = ContextMenu::new("canvas-menu", self.slice_menu(cx))
            .manual(self.menu)
            .size_full()
            .child(self.canvas.clone());
        body = body.child(div().flex_1().min_w_0().relative().child(menu));
        if self.right_open {
            let swatches = self.palette_shown(cx);
            let batching = self.batch_shown(cx);
            let given = panels::sides::Right {
                slices: &list,
                frames: &frames,
                animations: &animations,
                timeline: &timeline,
                list: self.listing,
                name: &name,
                frame_name: &frame_name,
                doc: &doc,
                frame: self.frame,
                animation: animated,
                skin,
                palette: &swatches,
                batch: &batching,
                export: &shown,
                template: &template,
            };
            body = body.child(
                column(Side::Right, self.right_width, cx).child(panels::sides::right(given, window, cx)),
            );
        }
        body.into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.root.clone();
        let toaster = self.toaster.clone();
        // A view that lays the canvas aside stands over what is open, sheet or no sheet, before
        // anything is held.
        let has_image = self.has_image(cx) || self.studio_open || self.parts_open;
        let bar = self.bar(cx);
        let readout = self.readout(cx);
        let path_input = self.path_input().clone();
        if has_image {
            self.show_name(window, cx);
            self.show_frame_name(window, cx);
            self.show_animation_name(window, cx);
        }
        let body: AnyElement = if has_image {
            self.body(window, cx)
        } else {
            panels::welcome::view(&path_input, &self.recent, cx).into_any_element()
        };
        let theme = cx.theme();
        // GNOME's desktop, among others, draws no title bar and leaves it to the app: it brings
        // the window's buttons, and its empty space drags the window. Where the system draws its
        // own there is nothing to add.
        // The title is the platform's to draw, or the app's own where the desktop leaves it to the app.
        let title = self.title(cx);
        if title != self.title {
            window.set_window_title(&title);
            self.title = title.clone();
        }
        let title_bar = matches!(window.window_decorations(), Decorations::Client { .. })
            .then(|| TitleBar::new("title-bar").title(title));
        let asking = self.asking.clone();

        div()
            .size_full()
            .on_action(cx.listener(Self::open_action))
            .on_action(cx.listener(Self::export_action))
            .on_action(cx.listener(Self::save_action))
            .on_action(cx.listener(Self::save_as_action))
            .on_action(cx.listener(Self::generate_action))
            .on_action(cx.listener(Self::split_action))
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
                        .child(panels::toolbar::view(&bar, window, cx))
                        .child(div().flex_1().min_h_0().child(body))
                        .child(panels::status_bar::view(&readout, cx)),
                ),
            )
            .child(ToastViewport::new("toasts", &toaster))
            .children(asking.as_ref().map(|going| self.asked(going, cx)))
            .children(self.picker.as_ref().map(|pick| pick::view(pick, cx)))
    }
}

/// What the editor is asking, read before a dialog's button closes the dialog, and so puts the question away.
fn asked_of(editor: &gpui::WeakEntity<Editor>, cx: &mut App) -> Option<Going> {
    editor
        .update(cx, |editor, _| editor.asking().cloned())
        .ok()
        .flatten()
}

/// One of the question's answers, by its name for the checks, which find it in the window.
fn answer(name: &'static str, button: Button) -> AnyElement {
    div()
        .debug_selector(|| name.into())
        .child(button)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Bounds, Hsla, Rgba, WindowBounds, point, px, rgb, size};

    use super::{column_kept, column_width, kept_size, shown, stored};
    use sprite_core::Colour;
    use crate::settings::COLUMN;

    #[test]
    fn a_colour_is_alike_in_the_document_and_the_colour_picker() {
        // Every corner of the cube, greys, and one of each channel at its middle: each comes back as it went.
        let mut colours = Vec::new();
        for r in [0, 128, 255] {
            for g in [0, 128, 255] {
                for b in [0, 128, 255] {
                    colours.push(Colour::rgb(r, g, b));
                }
            }
        }
        colours.extend((0..=255).map(|shade| Colour::rgb(shade, shade, shade)));
        for colour in colours {
            assert_eq!(stored(shown(colour)), colour, "{colour:?}");
        }
        // What the picker gives is taken as the nearest whole share of each channel.
        let half = Hsla::from(Rgba {
            r: 0.5,
            g: 0.25,
            b: 0.75,
            a: 1.0,
        });
        assert_eq!(stored(half), Colour::rgb(128, 64, 191));
        // Red as the picker has it from a packed colour.
        assert_eq!(stored(Hsla::from(rgb(0xFF0000))), Colour::rgb(0xFF, 0x00, 0x00));
    }

    #[test]
    fn a_column_s_width_is_kept_and_read_within_its_limits() {
        assert_eq!(column_width(COLUMN), px(COLUMN));
        assert_eq!(column_kept(px(360.0)), 360.0, "within the limits, as it is");
        assert_eq!(column_kept(px(19.0)), 200.0, "no narrower than it can be dragged");
        assert_eq!(column_kept(px(9000.0)), 520.0, "no wider");
        // A file that says nothing sensible, which is to say no number: as wide as a column opens.
        assert_eq!(column_width(f32::NAN), px(COLUMN));
        assert_eq!(column_width(f32::INFINITY), px(COLUMN));
        // A number past the limits: at the limit.
        assert_eq!(column_width(-1.0), px(200.0));
        assert_eq!(column_width(9000.0), px(520.0));
    }

    #[test]
    fn a_window_that_is_not_ordinary_keeps_the_size_it_kept() {
        let bounds = |w: f32, h: f32| Bounds::new(point(px(0.0), px(0.0)), size(px(w), px(h)));
        assert_eq!(
            kept_size(WindowBounds::Windowed(bounds(1100.0, 700.0)), Some((1280.0, 800.0))),
            Some((1100.0, 700.0)),
            "an ordinary window keeps how large it is"
        );
        for not_ordinary in [
            WindowBounds::Maximized(bounds(1920.0, 1080.0)),
            WindowBounds::Fullscreen(bounds(1920.0, 1080.0)),
        ] {
            assert_eq!(kept_size(not_ordinary, Some((1280.0, 800.0))), Some((1280.0, 800.0)));
            assert_eq!(kept_size(not_ordinary, None), None, "and nothing, when it kept nothing");
        }
    }
}
