//! The parts view: pictures of its own, each a frame of a document of its own, cut into parts that
//! move on their own, each a layer over the picture it was cut from. Nothing goes into the editor's
//! document: a picture is given from a file, from a slice of the open sheet or from the frame on
//! show there, and stays here. The editor only says whether the view is open and hands the canvas
//! what is to show; the region is drawn here from what the canvas tells of the pointer, the stack
//! is the picture in hand's layers, and what is asked of a model is asked through the model layer,
//! one move at a time. The pictures and their parts are kept in a project file, the editor's own
//! format, and read back from one.

pub mod left;
pub mod right;
pub(crate) mod thumbs;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use ely_core::{feedback::Toast, forms::{InputEvent, TextInput}, primitives::Severity};
use anyhow::Context as _;
use gpui::{AnyElement, App, AppContext, ClickEvent, Context, Entity, SharedString, Task, WeakEntity, Window};
use sprite_core::{
    Document, ExportOptions, SheetImage,
    export,
    frame::{Frame, Layer},
    mask,
    paint,
    parts,
    project,
    rect::Rect,
};
use sprite_ai::{
    Cancel, Event, Input, Job, Kind as Blame, LayerPiece, Outcome, Stage,
    job::{Task as Doing, param},
};

use crate::{
    app::Editor,
    canvas::{CanvasEvent, Draw, Tool},
    i18n,
    panels::pick::{Picked, Picker},
    settings::{Generator, Source},
    slice::sheet_names,
    studio,
};

/// How long the model layer is given to say something before it is looked at again.
const FOLLOWED: Duration = Duration::from_millis(40);

/// The colour a region is laid over the picture in: red, under a third of the way.
const TINT: [u8; 4] = [0, 0, 255, 80];

/// How far apart what shows and the source are taken to be far apart, a channel at a time.
const OFF: u8 = 40;

/// Under what alpha a pixel of a part shows nothing.
const CLEAR_UNDER: u8 = 8;

/// How wide the ring about a region is, in pixels of the picture sent, at most.
const RING: i32 = 6;

/// The seed asked of a model that takes one: the same each time, so that asking again makes the same.
const SEED: i64 = 7;


/// The moves, each a way of getting a part out of the picture with a model, or without one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Move {
    /// Keep a thing and take everything else away.
    #[default]
    Keep,
    /// The body alone, in the least of clothing, for a base under the rest.
    Body,
    /// Keep what is inside the region, which is shown to the model as a red ring.
    Circle,
    /// Take a thing away and draw what lies behind it: the picture to cut from next.
    Erase,
    /// Fill a hole in the layer in hand, the hole shown to the model in red.
    Fill,
    /// Cut the layer in hand along the region: the part of it inside, over the rest.
    Split,
    /// Ask the service for every layer of the picture at once.
    Decompose,
    /// Keep a thing, once for each line of names.
    Batch,
}

impl Move {
    /// Its key in the lists, as the words of the view know it.
    pub const fn key(self) -> &'static str {
        match self {
            Move::Keep => "keep",
            Move::Body => "body",
            Move::Circle => "circle",
            Move::Erase => "erase",
            Move::Fill => "fill",
            Move::Split => "split",
            Move::Decompose => "decompose",
            Move::Batch => "batch",
        }
    }

    /// The move of a key; the first when the key is none of them.
    pub fn of(key: &str) -> Self {
        match key {
            "body" => Move::Body,
            "circle" => Move::Circle,
            "erase" => Move::Erase,
            "fill" => Move::Fill,
            "split" => Move::Split,
            "decompose" => Move::Decompose,
            "batch" => Move::Batch,
            _ => Move::Keep,
        }
    }

    /// What is asked of the model, when anything is.
    pub const fn task(self) -> Option<Doing> {
        match self {
            Move::Keep | Move::Body | Move::Circle | Move::Batch => Some(Doing::Edit),
            Move::Erase | Move::Fill => Some(Doing::Inpaint),
            Move::Decompose => Some(Doing::Decompose),
            Move::Split => None,
        }
    }

    /// Whether the region is what the move works on.
    pub const fn wants_region(self) -> bool {
        matches!(self, Move::Circle | Move::Erase | Move::Fill | Move::Split)
    }

    /// Whether the move works on the layer in hand.
    pub const fn wants_layer(self) -> bool {
        matches!(self, Move::Fill | Move::Split)
    }

    /// Whether the thing's name is what the move says.
    pub const fn wants_thing(self) -> bool {
        matches!(self, Move::Keep | Move::Body | Move::Circle | Move::Erase)
    }

    /// All the moves, in the order the list has them.
    pub const ALL: [Move; 8] = [
        Move::Keep,
        Move::Body,
        Move::Circle,
        Move::Erase,
        Move::Fill,
        Move::Split,
        Move::Decompose,
        Move::Batch,
    ];
}

/// What the least of clothing is, for the body layer: a close-fitting bikini or briefs. The sentence says so
/// whichever is chosen, and the view offers no way to leave it out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wear {
    #[default]
    Bikini,
    Briefs,
}

impl Wear {
    /// The words the sentence says of it.
    pub const fn said(self) -> &'static str {
        match self {
            Wear::Bikini => "skimpy bikini, a triangle top and briefs that cover the chest and hips",
            Wear::Briefs => "pair of briefs that cover the hips",
        }
    }
}

/// The tools that draw the region on the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegionTool {
    /// A line a pixel wide along the drag.
    #[default]
    Brush,
    /// The same, taking away.
    Eraser,
    /// The rectangle from where the drag began to where it is.
    Box,
    /// The ellipse that fills that rectangle.
    Ellipse,
    /// The polygon the drag went round.
    Lasso,
    /// The polygon of the clicks so far, closed by a click on its first corner.
    Polygon,
    /// The pixels alike, joined to the one clicked.
    Wand,
}

impl RegionTool {
    /// Its key in the lists.
    pub const fn key(self) -> &'static str {
        match self {
            RegionTool::Brush => "brush",
            RegionTool::Eraser => "eraser",
            RegionTool::Box => "box",
            RegionTool::Ellipse => "ellipse",
            RegionTool::Lasso => "lasso",
            RegionTool::Polygon => "polygon",
            RegionTool::Wand => "wand",
        }
    }

    /// The tool of a key; the brush when the key is none of them.
    pub fn of(key: &str) -> Self {
        match key {
            "eraser" => RegionTool::Eraser,
            "box" => RegionTool::Box,
            "ellipse" => RegionTool::Ellipse,
            "lasso" => RegionTool::Lasso,
            "polygon" => RegionTool::Polygon,
            "wand" => RegionTool::Wand,
            _ => RegionTool::Brush,
        }
    }

    /// The tool of the canvas whose key was pressed, where it stands for one: the pencil is the brush, the
    /// rectangle the box, the fill the wand.
    pub fn of_canvas(tool: Tool) -> Option<Self> {
        match tool {
            Tool::Pencil => Some(RegionTool::Brush),
            Tool::Eraser => Some(RegionTool::Eraser),
            Tool::Rectangle => Some(RegionTool::Box),
            Tool::Ellipse => Some(RegionTool::Ellipse),
            Tool::Fill => Some(RegionTool::Wand),
            _ => None,
        }
    }

    /// All the tools, in the order the list has them.
    pub const ALL: [RegionTool; 7] = [
        RegionTool::Brush,
        RegionTool::Eraser,
        RegionTool::Box,
        RegionTool::Ellipse,
        RegionTool::Lasso,
        RegionTool::Polygon,
        RegionTool::Wand,
    ];
}

/// A drag under way on the canvas: where it began, where it has got to, and the way it went.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Drawing {
    tool: RegionTool,
    erase: bool,
    from: (i32, i32),
    last: (i32, i32),
    /// The corners of the lasso's polygon.
    points: Vec<(i32, i32)>,
}

/// What a candidate is once taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accept {
    /// Layers over the picture, the lowest first; called as their pieces are.
    Layers,
    /// In place of the layer at `at`, keeping its name.
    InPlaceOf { at: usize },
    /// Nothing in the document: the picture to cut the next part from.
    Working,
}

/// One thing that came of a move, and what it is to be called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub name: Option<String>,
    pub image: Arc<SheetImage>,
}

/// What came back of a move, before it is taken into the document.
pub struct Candidate {
    /// What it is to be once taken.
    pub accept: Accept,
    /// What came, one picture for each thing asked for.
    pub pieces: Vec<Piece>,
}

/// How far a move has come.
pub struct Progress {
    pub stage: Stage,
    /// Which asking of several this is, and how many there are.
    pub asking: Option<(usize, usize)>,
    pub since: Instant,
}

/// A model as the list of them shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offered {
    pub id: String,
    pub name: SharedString,
    /// What keeps it from being asked now; `None` when nothing does.
    pub lacking: Option<SharedString>,
    /// Whether it can do the move in hand.
    pub can: bool,
}

/// The parts view. The editor opens and closes it; it shows the stack on the editor's canvas, keeps
/// a document of its own, and asks the editor to take what came into it.
pub struct Parts {
    /// The view's own document: its frames are the pictures, the lowest layer of each the picture
    /// itself and the layers above it the parts.
    doc: Entity<Document>,
    /// The editor, which shows the canvas and keeps the settings and the keys; held weakly.
    editor: WeakEntity<Editor>,
    /// The picture in hand, by its place in the document's frames.
    frame: usize,
    /// The frame's number when the picture was last made: another one now, and it is made again.
    version: u64,
    /// The picture the parts were cut from, as it stands.
    source: Arc<SheetImage>,
    /// The picture to cut from now: the source, or what an erasing left.
    working: Option<Arc<SheetImage>>,
    /// The stack as it shows, without the region over it; made again when the frame or what is shown changes.
    base: Option<Arc<SheetImage>>,
    /// What the canvas is to show: the base with the region, and what is being drawn, over it.
    over: Option<Arc<SheetImage>>,
    reading: parts::Reading,
    /// The region, and what draws it.
    region: mask::Mask,
    pub(super) tool: RegionTool,
    /// Whether the shapes add to the region; the right button and the eraser take away.
    pub(super) adding: bool,
    pub(super) width: i32,
    pub(super) tolerance: u8,
    drawing: Option<Drawing>,
    /// The corners clicked so far for the polygon tool.
    polygon: Vec<(i32, i32)>,
    /// The layers not showing, by their place among the frame's layers.
    hidden: Vec<usize>,
    pub(super) shadow: bool,
    pub(super) difference: bool,
    /// The layer in hand, by its place among the frame's layers; `None` is the source.
    hand: Option<usize>,
    pub(super) thumbs: thumbs::Thumbs,
    // The move and what it is said with.
    pub(super) moving: Move,
    pub(super) thing: Entity<TextInput>,
    pub(super) remove: Entity<TextInput>,
    pub(super) behind: Entity<TextInput>,
    pub(super) into: Entity<TextInput>,
    pub(super) names: Entity<TextInput>,
    pub(super) prompt: Entity<TextInput>,
    pub(super) name: Entity<TextInput>,
    /// The prompt as the sentence last made it: changed from that by hand, it is not made again until asked.
    sentence_made: String,
    pub(super) prompt_edited: bool,
    pub(super) wear: Wear,
    pub(super) turned: bool,
    // The models there are.
    pub(super) generator: Generator,
    pub(super) catalog: sprite_ai::Catalog,
    source_of_models: Source,
    pub(super) model_id: String,
    key: Entity<TextInput>,
    values: serde_json::Map<String, serde_json::Value>,
    faults: Vec<String>,
    // Asking.
    asking: Option<Task<()>>,
    stopping: Option<Cancel>,
    /// Which asking of a batch is under way, as the one asking counts them, while one is.
    which: Option<Arc<AtomicUsize>>,
    pub(super) progress: Option<Progress>,
    /// How many askings the move in hand was said to take, for the number to be said again before it goes.
    said_askings: Option<usize>,
    candidates: Vec<Candidate>,
    pub(super) shown: Option<usize>,
    pub(super) problem: Option<SharedString>,
    pub(super) note: Option<SharedString>,
    pub(super) notes: Vec<String>,
    failed: Option<PathBuf>,
    /// The file the pictures were last kept in, or opened from; `None` until either.
    file: Option<PathBuf>,
    /// The writing of a file under way; nothing more is written while one is.
    writing: Option<Task<()>>,
    root: PathBuf,
    // What the editor has to give, as it stood when it last said it changed: the editor cannot be
    // read back while the window is drawn, which is when the view asks.
    /// The editor's document, to pick slices of the open sheet from.
    sheet: Option<Entity<Document>>,
    /// The frame on show in the editor, to take as a picture; `None` while an animation is on show
    /// or no frame is.
    frame_on_show: Option<usize>,
}

/// A colour that shows whole, as the brush draws with on the region.
const SOLID_DRAW: [u8; 4] = [0, 0, 0, 255];

impl Parts {
    /// A view over a document of its own, empty until a picture is given, asking the models the
    /// settings and `source` have. `window` is for the text fields.
    pub fn new(
        editor: WeakEntity<Editor>,
        generator: Generator,
        source_of_models: Source,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut field = |lines: usize, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| TextInput::new(window, cx).multi_line(lines, 10).placeholder_key(placeholder))
        };
        let thing = field(1, "parts.thing_placeholder", cx);
        let remove = field(2, "parts.remove_placeholder", cx);
        let behind = field(1, "parts.behind_placeholder", cx);
        let into = field(1, "parts.into_placeholder", cx);
        let names = field(4, "parts.names_placeholder", cx);
        let prompt = field(5, "parts.prompt_placeholder", cx);
        let name = field(1, "parts.name_placeholder", cx);
        let key = cx.new(|cx| TextInput::new(window, cx).masked().placeholder_key("ai.key_placeholder"));
        // What is typed into the move's fields makes the prompt, unless the prompt was changed by hand.
        for input in [&thing, &remove, &behind, &into] {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if *event == InputEvent::Changed && !this.prompt_edited {
                    this.prompt_from_sentence(cx);
                }
            })
            .detach();
        }
        // Ctrl+Enter in the prompt does the move; a change by hand is kept, and the sentence no longer makes it.
        let made = cx.subscribe_in(&prompt, window, |this, _, event: &InputEvent, _window, cx| match event {
            InputEvent::Submit => this.go(cx),
            InputEvent::Changed => {
                let typed = this.prompt.read(cx).text().to_owned();
                this.prompt_edited = typed != this.sentence_made;
                cx.notify();
            }
            _ => {}
        });
        made.detach();
        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::Submit | InputEvent::Blur) {
                this.rename(cx);
            }
        })
        .detach();
        // The key is typed where it is not shown, and taken as soon as it is said.
        cx.subscribe_in(&key, window, |this, _, event: &InputEvent, _window, cx| {
            if matches!(event, InputEvent::Submit | InputEvent::Blur) {
                this.key_said(cx);
            }
        })
        .detach();
        // The document changed: the stack is the picture in hand's layers as they stand now.
        let doc = cx.new(|_| Document::empty());
        cx.observe(&doc, |this, _, cx| this.changed(cx)).detach();
        // What the editor has to give is read whenever it says it changed, and kept: at a draw it
        // cannot be read.
        if let Some(editor) = editor.upgrade() {
            cx.observe(&editor, |this, editor, cx| this.editor_changed(&editor, cx)).detach();
        }
        let mut parts = Self {
            doc,
            editor,
            frame: 0,
            version: 0,
            source: Arc::new(SheetImage::new(0, 0)),
            working: None,
            base: None,
            over: None,
            reading: parts::Reading::default(),
            region: mask::Mask::new(0, 0),
            tool: RegionTool::Brush,
            adding: true,
            width: 4,
            tolerance: 0,
            drawing: None,
            polygon: Vec::new(),
            hidden: Vec::new(),
            shadow: false,
            difference: false,
            hand: None,
            thumbs: thumbs::Thumbs::default(),
            moving: Move::Keep,
            thing,
            remove,
            behind,
            into,
            names,
            prompt,
            name,
            sentence_made: String::new(),
            prompt_edited: false,
            wear: Wear::Bikini,
            turned: false,
            generator,
            catalog: sprite_ai::Catalog::new(sprite_ai::built_in(), None, Vec::new(), BTreeMap::new()).0,
            source_of_models,
            model_id: String::new(),
            key,
            values: serde_json::Map::new(),
            faults: Vec::new(),
            asking: None,
            stopping: None,
            which: None,
            progress: None,
            said_askings: None,
            candidates: Vec::new(),
            shown: None,
            problem: None,
            note: None,
            notes: Vec::new(),
            failed: None,
            file: None,
            writing: None,
            root: std::env::temp_dir().join("sprite-editor"),
            sheet: None,
            frame_on_show: None,
        };
        parts.catalogue_again();
        parts.changed(cx);
        parts.prompt_from_sentence(cx);
        parts
    }

    /// The left column: the model, the move and what it is said with, the way to ask, and what is done with no model.
    pub fn left(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        left::view(self, window, cx)
    }

    /// The right column: the stack, the reading, the region's tools, and what came.
    pub fn right(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        right::view(self, window, cx)
    }

    // The pictures.

    /// The picture in hand, by its place among the view's pictures: the frames of its document.
    pub fn frame(&self) -> usize {
        self.frame
    }

    /// The view's own document: each of its frames is a picture, its lowest layer the picture and
    /// the layers above it the parts.
    pub fn document(&self) -> &Entity<Document> {
        &self.doc
    }

    /// How many pictures the view holds.
    pub fn pictures_len(&self, cx: &App) -> usize {
        self.doc.read(cx).frames.len()
    }

    /// Whether a picture is in hand.
    pub fn has_picture(&self, cx: &App) -> bool {
        self.doc.read(cx).frames.get(self.frame).is_some()
    }

    /// What the picture at `at` is called; `None` when there is no such picture.
    pub fn picture_name(&self, at: usize, cx: &App) -> Option<SharedString> {
        self.doc.read(cx).frames.get(at).map(|frame| frame.name.clone().into())
    }

    /// Whether the view's document stands otherwise than when its file was last written or read;
    /// the caption of the picture in hand says so.
    pub fn unsaved(&self, cx: &App) -> bool {
        self.doc.read(cx).unsaved()
    }

    /// The file the pictures were last kept in, or opened from; `None` until either.
    pub fn file(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    /// Adds `pictures`, each called as it is given, as pictures of their own: the batch is one
    /// step. The first ever added is the document's source, for a project file needs a valid sheet.
    /// The last added is taken in hand, and its place is given back. A picture that cannot be a
    /// frame is refused whole: nothing is added.
    pub fn add_pictures(
        &mut self,
        pictures: Vec<(String, Arc<SheetImage>)>,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<usize> {
        anyhow::ensure!(
            self.asking.is_none(),
            "a model is being asked: the picture in hand stays until it has answered"
        );
        let made = pictures
            .into_iter()
            .map(|(name, image)| Ok((Frame::from_image(&image, name)?, image)))
            .collect::<anyhow::Result<Vec<_>>>()?;
        if made.is_empty() {
            return Ok(self.frame);
        }
        let in_hand = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            if doc.source.w == 0 && let Some((_, image)) = made.first() {
                doc.source = image.clone();
            }
            let mut at = self.frame;
            for (frame, _) in made {
                at = doc.add_frame(frame);
            }
            doc.checkpoint();
            cx.notify();
            at
        });
        self.take_picture(in_hand, cx);
        Ok(in_hand)
    }

    /// Takes the picture at `at` away, one step. The picture in hand is the one that took its
    /// place, the last one when it was the last, or none. Nothing while a model is being asked.
    pub fn remove_picture(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.asking.is_some() || at >= self.pictures_len(cx) {
            return;
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.remove_frame(at);
            doc.checkpoint();
            cx.notify();
        });
        let left = self.pictures_len(cx);
        self.take_picture(at.min(left.saturating_sub(1)), cx);
    }

    /// The picture in hand becomes the one at `at`: its region is new, no layer is in hand and none
    /// is hidden, and what an erasing left is forgotten, as is what came of a move, cut as it was
    /// from the picture before. Nothing while a model is being asked of the picture in hand.
    pub fn take_picture(&mut self, at: usize, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        self.frame = at;
        self.forget();
        self.changed(cx);
    }

    /// Everything of the picture that was in hand goes, and the picture is made again whatever its
    /// number.
    fn forget(&mut self) {
        self.version = 0;
        self.working = None;
        self.drawing = None;
        self.polygon.clear();
        self.hand = None;
        self.hidden.clear();
        self.candidates.clear();
        self.shown = None;
        self.region = mask::Mask::new(0, 0);
    }

    // The steps back and forth again.

    /// Takes back the last step of the view's document.
    pub fn undo(&mut self, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            doc.undo();
            cx.notify();
        });
        self.changed(cx);
    }

    /// Brings back a step of the view's document that was taken back.
    pub fn redo(&mut self, cx: &mut Context<Self>) {
        self.doc.update(cx, |doc, cx| {
            doc.redo();
            cx.notify();
        });
        self.changed(cx);
    }

    /// Whether a step of the view's document is there to take back.
    pub fn can_undo(&self, cx: &App) -> bool {
        self.doc.read(cx).can_undo()
    }

    /// Whether a step of the view's document is there to bring back.
    pub fn can_redo(&self, cx: &App) -> bool {
        self.doc.read(cx).can_redo()
    }

    // The ways a picture comes.

    /// Takes the picture in `path`, called after its file's name. A file that cannot be read is
    /// said of.
    pub fn add_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.add_files(vec![path], cx);
    }

    /// Takes each picture in `paths` as [`Self::add_file`] takes one: the batch is one step.
    fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let loaded = paths.into_iter().map(loaded).collect::<anyhow::Result<Vec<_>>>();
        match loaded.and_then(|pictures| self.add_pictures(pictures, cx)) {
            Ok(_) => self.problem = None,
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    /// Opens the file dialog for pictures, several at a time, and takes what it picks; cancelled,
    /// nothing.
    pub fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(i18n::text(cx, "parts.add_file")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths,
                _ => Vec::new(),
            };
            if !picked.is_empty() {
                let _ = this.update(cx, |parts, cx| parts.add_files(picked, cx));
            }
        })
        .detach();
    }

    /// Whether a frame is on show in the editor, to take as a picture.
    pub fn can_add_frame(&self, cx: &App) -> bool {
        let Some((sheet, at)) = self.sheet.as_ref().zip(self.frame_on_show) else {
            return false;
        };
        sheet.read(cx).frames.get(at).is_some()
    }

    /// Takes the frame on show in the editor as a picture, as it stands now; with none on show, the
    /// view says so.
    pub fn add_frame(&mut self, cx: &mut Context<Self>) {
        match self.editor.upgrade().and_then(|editor| editor.read(cx).shown_frame_picture(cx)) {
            Some((name, picture)) => self.given(vec![(name, picture)], cx),
            None => {
                self.problem = Some(i18n::text(cx, "gen.no_frame"));
                cx.notify();
            }
        }
    }

    /// Whether the open sheet has a slice to pick.
    pub fn can_pick_slices(&self, cx: &App) -> bool {
        self.sheet.as_ref().is_some_and(|sheet| !sheet.read(cx).slices.is_empty())
    }

    /// Opens the dialog that picks slices of the open sheet as pictures.
    pub fn pick_slices(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.pick_slices(Picker::Pictures, cx));
        }
    }

    /// Takes each slice picked in the dialog as a picture, as it stood when picked: the batch is
    /// one step.
    pub fn add_slices(&mut self, picked: Vec<Picked>, cx: &mut Context<Self>) {
        let pictures = picked.into_iter().map(|one| (one.name.to_string(), one.picture)).collect();
        self.given(pictures, cx);
    }

    /// Adds `pictures` as [`Self::add_pictures`] does, and says of one that cannot be a picture.
    fn given(&mut self, pictures: Vec<(String, Arc<SheetImage>)>, cx: &mut Context<Self>) {
        match self.add_pictures(pictures, cx) {
            Ok(_) => self.problem = None,
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    // The file.

    /// Saves the pictures and their parts where they were last kept, or opened from; where a
    /// place is chosen now, when never.
    pub fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.file.clone() {
            Some(path) => self.saved_to(path, cx),
            None => self.save_as(window, cx),
        }
    }

    /// Asks where to keep the pictures and their parts, and writes them there.
    pub fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.has_picture(cx) {
            return;
        }
        let kept = self.file.clone();
        let folder = kept
            .as_ref()
            .and_then(|file| file.parent().map(Path::to_path_buf))
            .or_else(|| {
                self.editor
                    .upgrade()
                    .and_then(|editor| editor.read(cx).last_dir().map(Path::to_path_buf))
            })
            .unwrap_or_else(std::env::temp_dir);
        // Kept before, under the same name as then; never, under the first picture's name, as the
        // editor keeps a sheet under its own.
        let suggested = match kept.as_ref().and_then(|file| file.file_name()) {
            Some(name) => name.to_string_lossy().into_owned(),
            None => {
                let stem = self
                    .picture_name(0, cx)
                    .filter(|name| !name.is_empty())
                    .map_or_else(|| "parts".to_owned(), |name| name.to_string());
                format!("{stem}.{}", project::EXTENSION)
            }
        };
        let prompt = cx.prompt_for_new_path(&folder, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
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
                    log::error!("parts: the file dialog failed: {error:#}");
                    None
                }
                Err(error) => {
                    log::error!("parts: the file dialog was dropped: {error}");
                    None
                }
            };
            if let Some(path) = picked {
                let _ = this.update(cx, |parts, cx| parts.saved_to(path, cx));
            }
        })
        .detach();
    }

    /// Writes the pictures and their parts to `path` as a project file, on a thread of its own:
    /// each picture a frame of the view's document, the picture its lowest layer and the parts
    /// the layers over it, and the picture in hand what the file says was on show. When it is
    /// written the document stands as saved, the file is the one to save to again, and it is
    /// said of; a writing that fails is said of in the view. Why nothing could be written, when
    /// no picture is in hand.
    pub fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) -> anyhow::Result<()> {
        anyhow::ensure!(self.has_picture(cx), "there is no picture in hand to keep in a file");
        // Nothing is written while something else is being written.
        if self.writing.is_some() {
            return Ok(());
        }
        // Where the document stands in its steps as the copy is taken is the place it is saved
        // at, whatever is done to it while the file is written.
        let (place, plan) = {
            self.doc.update(cx, |doc, _| doc.settle());
            let doc = self.doc.read(cx);
            (doc.standing(), self.plan(doc, &path))
        };
        let written = path.clone();
        let writer = cx.background_spawn(async move { project::write(&plan, &written) });
        self.writing = Some(cx.spawn(async move |this, cx| {
            let written = writer.await;
            let _ = this.update(cx, |parts, cx| parts.saved(written, place, path, cx));
        }));
        cx.notify();
        Ok(())
    }

    /// The view's document as a project file's writer takes it, called after `path` as a sheet
    /// is after its own file, with the picture in hand as what was on show.
    fn plan(&self, doc: &Document, path: &Path) -> project::Plan {
        let (file, stem) = sheet_names(path);
        let name = export::SheetName { file: &file, stem: &stem };
        project::Plan::of(doc, name, &ExportOptions::default())
            .showing(project::View {
                show: project::Shown::Frame { frame: self.frame },
                list: project::Listing::Frames,
                ..project::View::default()
            })
    }

    /// Writes to `path` as [`Self::save_to`] does; why nothing was, when nothing was, is said
    /// in the view.
    fn saved_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Err(error) = self.save_to(path, cx) {
            self.problem = Some(format!("{error:#}").into());
            cx.notify();
        }
    }

    /// A writing came to its end: the document stands as saved where it stood when the copy was
    /// taken, the file is the one to save to again, and the keeping is said of in a toast.
    fn saved(
        &mut self,
        written: anyhow::Result<usize>,
        place: u64,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.writing = None;
        match written {
            Ok(bytes) => {
                log::info!("parts: {bytes} bytes written to {}", path.display());
                self.file = Some(path.clone());
                self.doc.update(cx, |doc, cx| {
                    doc.saved_at(place);
                    cx.notify();
                });
                self.problem = None;
                let path = path.display().to_string();
                let said = i18n::text_with(cx, "parts.saved_to", &[("path", &path)]);
                self.toast(said, Severity::Success, cx);
            }
            Err(error) => {
                log::error!("parts: {error:#}");
                let why = format!("{error:#}");
                self.problem = Some(i18n::text_with(cx, "parts.not_written", &[("message", &why)]));
            }
        }
        cx.notify();
    }

    /// Opens the file dialog for a project file, and opens what it picks; cancelled, nothing.
    pub fn prompt_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(i18n::text(cx, "parts.open")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths,
                _ => Vec::new(),
            };
            if let Some(path) = picked.into_iter().find(|path| path.is_file()) {
                let _ = this.update(cx, |parts, cx| parts.open_file(path, cx));
            }
        })
        .detach();
    }

    /// Reads the project file at `path` on a thread of its own, and its pictures and their
    /// parts become the view's whole, the picture it says was in hand in hand. Nothing of what
    /// stood is left to step back to: opening a file is no step, as the editor's is none. A file
    /// that is no project file, or that cannot be read, is said of, and nothing changes. Nothing
    /// while a model is being asked.
    pub fn open_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        let reading = cx.background_spawn({
            let path = path.clone();
            async move { project_in(&path) }
        });
        cx.spawn(async move |this, cx| {
            let read = reading.await;
            let _ = this.update(cx, |parts, cx| parts.opened(read, path, cx));
        })
        .detach();
    }

    /// A file was read: its project is the view's document now, as it stood when it was
    /// written, with the picture it says was on show in hand and the rest as
    /// [`Self::take_picture`] leaves it; or why it is none, said in the view.
    fn opened(
        &mut self,
        read: anyhow::Result<Option<project::Opened>>,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        match read {
            Ok(Some(opened)) => {
                log::info!("parts: opened {}", path.display());
                let in_hand = match opened.view.show {
                    project::Shown::Frame { frame } => frame,
                    _ => 0,
                };
                self.doc.update(cx, |doc, cx| {
                    *doc = opened.document;
                    cx.notify();
                });
                self.file = Some(path);
                self.problem = None;
                self.take_picture(in_hand, cx);
            }
            Ok(None) => {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                self.problem = Some(i18n::text_with(cx, "parts.not_a_file", &[("name", &name)]));
            }
            Err(error) => {
                log::error!("parts: open: {error:#}");
                self.problem = Some(format!("{error:#}").into());
            }
        }
        cx.notify();
    }

    /// Says `said` of the view in a toast of the editor's, as the editor says of a keeping of
    /// its own.
    fn toast(&mut self, said: SharedString, severity: Severity, cx: &mut Context<Self>) {
        let toaster = self.editor.upgrade().map(|editor| editor.read(cx).toaster().clone());
        if let Some(toaster) = toaster {
            toaster.update(cx, |toaster, cx| toaster.push(Toast::new(said).severity(severity), cx));
        }
    }

    /// The editor changed: what it has to give is kept as it stands, its document and the frame on
    /// show.
    fn editor_changed(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let editor = editor.read(cx);
        let sheet = editor.doc().clone();
        let frame_on_show = editor.frame().filter(|_| editor.animation().is_none());
        if self.sheet.as_ref() != Some(&sheet) || self.frame_on_show != frame_on_show {
            self.sheet = Some(sheet);
            self.frame_on_show = frame_on_show;
            cx.notify();
        }
    }

    /// What keeps the model asked of from being asked now; `None` when nothing does.
    pub fn catalog_missing(&self, model: &sprite_ai::Model) -> Option<sprite_ai::Missing> {
        self.catalog.missing(model)
    }

    /// How many askings the move in hand was said to take, for the number to be said again before it goes.
    pub fn said_askings(&self) -> Option<usize> {
        self.said_askings
    }

    /// The tool in hand.
    pub fn tool(&self) -> RegionTool {
        self.tool
    }

    /// Whether the shapes add to the region.
    pub fn adding(&self) -> bool {
        self.adding
    }

    /// How wide the brush is.
    pub fn width(&self) -> i32 {
        self.width
    }

    /// How far the wand's pixels may be from the one clicked.
    pub fn tolerance(&self) -> u8 {
        self.tolerance
    }

    /// Asks the move in hand again.
    pub fn again(&mut self, cx: &mut Context<Self>) {
        self.go(cx);
    }

    /// Says where `sd-cli` is; the models of this machine can be asked from now on. Kept as the settings have it.
    pub fn set_cli(&mut self, cli: PathBuf, cx: &mut Context<Self>) {
        self.generator.cli = Some(cli);
        if self.generator.profiles.is_empty() {
            // Nothing was ever said: one profile to say it in, as the generating view has it.
            self.generator.profiles.push(crate::settings::Profile {
                name: i18n::text(cx, "gen.profile_first").to_string(),
                ..Default::default()
            });
        }
        self.catalogue_again();
        self.kept(cx);
        cx.notify();
    }

    /// Asks with `profile` from now on, a model of this machine: it stands among the settings' models in place of
    /// one of its name, or is added, and the editor keeps the settings so.
    pub fn set_profile(&mut self, profile: crate::settings::Profile, cx: &mut Context<Self>) {
        let name = profile.name.clone();
        match self.generator.profiles.iter_mut().find(|mine| mine.name == name) {
            Some(mine) => *mine = profile,
            None => self.generator.profiles.push(profile),
        }
        self.catalogue_again();
        // Asked of from now on, by its name in the catalogue.
        self.model_id = name;
        self.values.clear();
        self.prompt_edited = false;
        self.prompt_from_sentence(cx);
        self.kept(cx);
        cx.notify();
    }

    /// For the screenshot check: the view set to keep `thing` of the picture in hand, with `remove`
    /// named as what goes, and asked for it. `cli` is where `sd-cli` is; with `model` a model of
    /// this machine is asked as the settings say it, else the first profile the settings have. The
    /// size of the picture the parts are cut from.
    pub fn check_setup(
        &mut self,
        cli: PathBuf,
        model: Option<crate::settings::Profile>,
        thing: &str,
        remove: &str,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<(i32, i32)> {
        self.set_cli(cli, cx);
        if let Some(model) = model {
            self.set_profile(model, cx);
        }
        anyhow::ensure!(self.model().is_some(), "no model is there to be asked");
        let thing_input = self.thing.clone();
        thing_input.update(cx, |input, cx| input.set_text(thing.to_owned(), cx));
        let remove_input = self.remove.clone();
        remove_input.update(cx, |input, cx| input.set_text(remove.to_owned(), cx));
        // What was typed into the fields reaches the prompt when the view is told of it, after this update: the
        // prompt is made from the sentence here and now, for it is asked at once.
        self.prompt_from_sentence(cx);
        let size = (self.source.w, self.source.h);
        self.go(cx);
        Ok(size)
    }

    /// The settings' models as the view has them now, kept by the editor.
    fn kept(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.upgrade() {
            let generator = self.generator.clone();
            editor.update(cx, |editor, cx| editor.generator_kept(generator, cx));
        }
    }

    /// What the parts are written as, one a part: the size of the pictures, and each part's file name and
    /// pixels. Nothing when no picture is in hand or it has no part.
    pub fn export_plan(&self, cx: &App) -> Option<((i32, i32), Vec<(String, Vec<u8>)>)> {
        let doc = self.doc.read(cx);
        let shown = doc.frames.get(self.frame)?;
        let plan: Vec<(String, Vec<u8>)> = shown
            .layers
            .iter()
            .enumerate()
            .skip(1)
            .map(|(at, layer)| (parts::export_name(at - 1, layer.name.as_deref()), layer.bgra.clone()))
            .collect();
        (!plan.is_empty()).then_some(((shown.w, shown.h), plan))
    }

    /// Opens the dialog for a folder, and writes every part there as its own picture, on a thread of its own:
    /// the parts are the frame's layers over the source, each as large as the source, called by its number in
    /// the stack and its name.
    pub fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(((w, h), plan)) = self.export_plan(cx) else {
            return;
        };
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(i18n::text(cx, "parts.export")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => None,
                Ok(Err(error)) => {
                    log::error!("parts: the folder dialog failed: {error:#}");
                    None
                }
                Err(error) => {
                    log::error!("parts: the folder dialog was dropped: {error}");
                    None
                }
            };
            let Some(dir) = picked else {
                return;
            };
            let written = cx
                .background_spawn({
                    let dir = dir.clone();
                    async move { parts::written(&dir, w, h, &plan) }
                })
                .await;
            let _ = this.update(cx, |parts, cx| {
                let said = match written {
                    Ok(written) => i18n::text_with(
                        cx,
                        "parts.exported",
                        &[("n", &written.len().to_string()), ("dir", &dir.display().to_string())],
                    ),
                    Err(error) => i18n::text_with(cx, "error.export_failed", &[("message", &format!("{error:#}"))]),
                };
                if let Some(editor) = parts.editor.upgrade() {
                    editor.update(cx, |editor, cx| editor.toast(said, cx));
                }
            });
        })
        .detach();
    }

    /// The document changed: with the picture in hand gone, the last picture is taken in hand, if
    /// any; with none, nothing is held, on the canvas or in the columns. The source, the stack and
    /// the reading are the picture's as it stands now.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let len = self.doc.read(cx).frames.len();
        if self.frame >= len {
            self.frame = len.saturating_sub(1);
            self.forget();
        }
        let Some(frame) = self.doc.read(cx).frames.get(self.frame) else {
            self.source = Arc::new(SheetImage::new(0, 0));
            self.region = mask::Mask::new(0, 0);
            self.hand = None;
            self.hidden.clear();
            self.base = None;
            self.over = None;
            self.working = None;
            self.reading = parts::Reading::default();
            self.hold(cx);
            cx.notify();
            return;
        };
        if frame.version != self.version {
            self.version = frame.version;
            let (w, h) = (frame.w, frame.h);
            let source = frame
                .layers
                .first()
                .map_or_else(|| SheetImage::new(w, h), |layer| {
                    SheetImage::from_bgra(w, h, layer.bgra.clone()).expect("a layer is its frame's size")
                });
            self.source = Arc::new(source);
            if self.region.rect() != Rect::new(0, 0, w, h) {
                self.region = mask::Mask::new(w, h);
            }
            self.hand = self.hand.filter(|at| *at < frame.layers.len());
            self.hidden.retain(|at| *at > 0 && *at < frame.layers.len());
            self.base = None;
            self.compose(cx);
            self.reading = self.read(cx);
        }
        cx.notify();
    }

    /// How many layers the picture in hand has, the source among them.
    pub fn layers_len(&self, cx: &App) -> usize {
        self.doc.read(cx).layers(self.frame).len()
    }

    /// The layer at `at` of the picture in hand; `None` when there is no such layer.
    pub fn layer(&self, cx: &App, at: usize) -> Option<Layer> {
        self.doc.read(cx).layer(self.frame, at).cloned()
    }

    /// The picture to cut from now: the source, or what an erasing left.
    pub fn cutting_from(&self) -> Arc<SheetImage> {
        self.working.clone().unwrap_or_else(|| self.source.clone())
    }

    /// Whether a move's answer is what is cut from now, and not the source.
    pub fn cutting_from_answer(&self) -> bool {
        self.working.is_some()
    }

    /// The layer in hand, by its place among the frame's layers; `None` is the source, or none chosen.
    pub fn hand(&self) -> Option<usize> {
        self.hand
    }

    /// Takes the layer at `at` in hand, and its name into the field; `None` takes the source.
    pub fn take_in_hand(&mut self, at: Option<usize>, cx: &mut Context<Self>) {
        self.hand = at.filter(|at| *at > 0);
        let name = self
            .hand
            .and_then(|at| self.doc.read(cx).layer(self.frame, at))
            .and_then(|layer| layer.name.clone())
            .unwrap_or_default();
        self.name.update(cx, |input, cx| input.set_text(name, cx));
        cx.notify();
    }

    /// Calls the layer in hand what the field says. One step.
    pub fn rename(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.hand else {
            return;
        };
        let said = self.name.read(cx).text().to_string();
        let frame = self.frame;
        let named = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let named = doc.rename_layer(frame, at, Some(&said));
            doc.checkpoint();
            cx.notify();
            named
        });
        match named {
            Ok(()) => self.problem = None,
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    /// The name input of the layer in hand.
    pub fn name_input(&self) -> &Entity<TextInput> {
        &self.name
    }

    /// Whether the layer at `at` is showing.
    pub fn shows(&self, at: usize) -> bool {
        !self.hidden.contains(&at)
    }

    /// Shows the layer at `at`, or hides it; a hidden one is not in what the canvas shows, nor in the reading.
    pub fn show_layer(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        if on {
            self.hidden.retain(|hidden| *hidden != at);
        } else if !self.hidden.contains(&at) {
            self.hidden.push(at);
        }
        self.made_again(cx);
    }

    /// Carries the layer in hand one place up, or down. One step.
    pub fn carry(&mut self, up: bool, cx: &mut Context<Self>) {
        let Some(at) = self.hand else {
            return;
        };
        let count = self.layers_len(cx);
        let to = if up { at + 1 } else { at.saturating_sub(1) };
        if to == 0 || to >= count {
            return;
        }
        let frame = self.frame;
        let moved = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let moved = doc.move_layer(frame, at, to);
            doc.checkpoint();
            cx.notify();
            moved
        });
        if moved {
            self.hand = Some(to);
            // The one carried and the one it passed change places among the hidden too: a hidden one stays
            // hidden where it is put, and shows nowhere else.
            for hidden in &mut self.hidden {
                *hidden = match *hidden {
                    place if place == at => to,
                    place if place == to => at,
                    place => place,
                };
            }
            self.made_again(cx);
        }
    }

    /// Takes the layer in hand away. One step.
    pub fn delete_in_hand(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.hand else {
            return;
        };
        let frame = self.frame;
        let gone = self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            let gone = doc.remove_layer(frame, at);
            doc.checkpoint();
            cx.notify();
            gone
        });
        if gone {
            self.hand = None;
            self.made_again(cx);
        }
    }

    /// The layers showing, the source apart, each as large as the frame.
    fn shown_layers(&self, cx: &App) -> Vec<SheetImage> {
        let doc = self.doc.read(cx);
        let Some(frame) = doc.frames.get(self.frame) else {
            return Vec::new();
        };
        frame
            .layers
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(at, _)| !self.hidden.contains(at))
            .map(|(_, layer)| {
                SheetImage::from_bgra(frame.w, frame.h, layer.bgra.clone()).expect("a layer is its frame's size")
            })
            .collect()
    }

    /// The stack, the difference or what came is made again, and the reading with it.
    fn made_again(&mut self, cx: &mut Context<Self>) {
        self.base = None;
        self.compose(cx);
        self.reading = self.read(cx);
        cx.notify();
    }

    /// Makes the picture the canvas shows: the stack, with the source's shadow under it or the difference
    /// marked in it; or what came, when something did; and the region over it.
    fn compose(&mut self, cx: &mut Context<Self>) {
        if self.base.is_none() {
            let (w, h) = (self.source.w, self.source.h);
            let shown = self.shown.and_then(|at| self.candidates.get(at));
            let base = match shown {
                Some(candidate) => {
                    let rows: Vec<&[u8]> = candidate.pieces.iter().map(|piece| piece.image.bgra.as_slice()).collect();
                    parts::stacked_rows(&rows, w, h)
                }
                None => {
                    // The parts over the source, as the frame shows them with the hidden ones left out; with the
                    // shadow on, the source under them is a shadow, and what the parts leave shows less.
                    let layers = self.shown_layers(cx);
                    let rows: Vec<&SheetImage> = layers.iter().collect();
                    if self.difference {
                        parts::difference(&rows, &self.source, OFF)
                    } else {
                        let ground = if self.shadow { parts::faded(&self.source, 128) } else { (*self.source).clone() };
                        let mut all: Vec<&[u8]> = vec![ground.bgra.as_slice()];
                        all.extend(layers.iter().map(|layer| layer.bgra.as_slice()));
                        parts::stacked_rows(&all, w, h)
                    }
                }
            };
            self.base = Some(Arc::new(base));
        }
        let base = self.base.clone().expect("made just above");
        // What is being drawn shows as it would stand, over the region as it stands.
        let preview = self.preview();
        self.over = Some(Arc::new(parts::shaded(&base, &preview, TINT)));
        self.hold(cx);
    }

    /// What the stack comes to against the source, as it stands.
    fn read(&self, cx: &App) -> parts::Reading {
        let layers = self.shown_layers(cx);
        let rows: Vec<&SheetImage> = layers.iter().collect();
        parts::read(&rows, &self.source, OFF)
    }

    /// The reading of the stack against the source, as it was last made.
    pub fn reading(&self) -> &parts::Reading {
        &self.reading
    }

    /// The picture the source is, as it stands.
    pub fn source(&self) -> Arc<SheetImage> {
        self.source.clone()
    }

    // The region.

    /// The region as it stands.
    pub fn region(&self) -> &mask::Mask {
        &self.region
    }

    /// What the canvas said: the pointer's doings draw the region, a tool's key takes a tool, a
    /// step's key steps the view's document, and where the pointer is the status bar shows. With no
    /// picture in hand the pointer does nothing.
    pub fn canvas_event(&mut self, event: &CanvasEvent, cx: &mut Context<Self>) {
        match event {
            CanvasEvent::Draw(draw) => {
                if self.has_picture(cx) {
                    self.drawn(*draw, cx);
                }
            }
            CanvasEvent::Step(back) => {
                if *back {
                    self.undo(cx);
                } else {
                    self.redo(cx);
                }
            }
            CanvasEvent::Tool(tool) => {
                if let Some(tool) = RegionTool::of_canvas(*tool) {
                    self.set_tool(tool, cx);
                }
            }
            CanvasEvent::Hover(_) => cx.notify(),
            _ => {}
        }
    }

    /// What the canvas shows over what it showed before the view was opened, when a picture is in
    /// hand.
    pub fn over(&self) -> Option<Arc<SheetImage>> {
        self.over.clone()
    }

    /// Hands the canvas what is to show, or nothing when no picture is in hand. Deferred: the view
    /// is made inside the editor's own update, and the editor is not updated again from within it.
    fn hold(&mut self, cx: &mut Context<Self>) {
        let (over, editor) = (self.over.clone(), self.editor.clone());
        cx.defer(move |cx| {
            if let Some(editor) = editor.upgrade() {
                editor.update(cx, |editor, cx| editor.parts_hold(over, cx));
            }
        });
    }

    /// Takes the tool in hand.
    pub fn set_tool(&mut self, tool: RegionTool, cx: &mut Context<Self>) {
        if self.tool != tool {
            self.tool = tool;
            self.polygon.clear();
            self.compose(cx);
            cx.notify();
        }
    }

    /// The canvas told of the pointer: the region is drawn from it.
    pub fn drawn(&mut self, what: Draw, cx: &mut Context<Self>) {
        let erase = match what {
            Draw::Down { erase, .. } | Draw::Move { erase, .. } | Draw::Up { erase, .. } => erase,
        };
        // The eraser takes away where the brush adds; the right button turns whichever way round.
        let add = (self.adding != (self.tool == RegionTool::Eraser)) != erase;
        match what {
            Draw::Down { at, .. } => match self.tool {
                RegionTool::Wand => {
                    // The pixels of the layer in hand, else of the stack as it shows: a hole is clear in the layer.
                    let picture = self
                        .hand
                        .and_then(|at| self.doc.read(cx).layer(self.frame, at))
                        .map(|layer| {
                            SheetImage::from_bgra(self.source.w, self.source.h, layer.bgra.clone())
                                .expect("a layer is its frame's size")
                        })
                        .or_else(|| self.base.as_ref().map(|base| (**base).clone()))
                        .unwrap_or_else(|| (*self.source).clone());
                    self.take_in(mask::alike(&picture, at, self.tolerance), add, cx)
                }
                RegionTool::Polygon => {
                    // A click on the first corner closes the polygon; any other adds a corner.
                    if self.polygon.len() >= 3
                        && self.polygon[0].0.abs_diff(at.0) <= 1
                        && self.polygon[0].1.abs_diff(at.1) <= 1
                    {
                        let points = std::mem::take(&mut self.polygon);
                        self.take_in(polygon_of(points, self.region.rect()), add, cx);
                    } else {
                        self.polygon.push(at);
                        self.compose(cx);
                    }
                }
                _ => {
                    self.drawing = Some(Drawing { tool: self.tool, erase: !add, from: at, last: at, points: vec![at] });
                    if matches!(self.tool, RegionTool::Brush | RegionTool::Eraser) {
                        self.stroke(at, at, add);
                        self.compose(cx);
                    }
                }
            },
            Draw::Move { at, .. } => {
                let Some(drawing) = &mut self.drawing else {
                    return;
                };
                if drawing.last == at {
                    return;
                }
                let add = !drawing.erase;
                match drawing.tool {
                    RegionTool::Brush | RegionTool::Eraser => {
                        let last = drawing.last;
                        drawing.last = at;
                        self.stroke(last, at, add);
                        self.compose(cx);
                    }
                    RegionTool::Box | RegionTool::Ellipse => {
                        drawing.last = at;
                        self.compose(cx);
                    }
                    RegionTool::Lasso => {
                        drawing.last = at;
                        drawing.points.push(at);
                        self.compose(cx);
                    }
                    _ => {}
                }
            }
            Draw::Up { at, .. } => {
                let Some(drawing) = self.drawing.take() else {
                    return;
                };
                let add = !drawing.erase;
                let whole = self.region.rect();
                let shape = match drawing.tool {
                    RegionTool::Box => {
                        let rect = Rect::spanning(drawing.from.0, drawing.from.1, at.0, at.1).clip_to(whole);
                        let mut mask = mask::Mask::new(whole.w, whole.h);
                        paint::rectangle(&mut mask, rect, SOLID_DRAW, true, None);
                        Some(mask)
                    }
                    RegionTool::Ellipse => {
                        let rect = Rect::spanning(drawing.from.0, drawing.from.1, at.0, at.1).clip_to(whole);
                        let mut mask = mask::Mask::new(whole.w, whole.h);
                        paint::ellipse(&mut mask, rect, SOLID_DRAW, true, None);
                        Some(mask)
                    }
                    RegionTool::Lasso => Some(polygon_of(drawing.points, whole)),
                    _ => None,
                };
                if let Some(shape) = shape {
                    self.take_in(shape, add, cx);
                }
                self.compose(cx);
            }
        }
        cx.notify();
    }

    /// The shape under way, over the region, as the canvas is to show it while a drag lasts.
    fn preview(&self) -> mask::Mask {
        let mut shown = self.region.clone();
        let Some(drawing) = &self.drawing else {
            if self.polygon.len() >= 3 {
                shown.union_with(&polygon_of(self.polygon.clone(), self.region.rect()));
            }
            return shown;
        };
        let whole = self.region.rect();
        let add = !drawing.erase;
        let shape = match drawing.tool {
            RegionTool::Box => {
                let rect = Rect::spanning(drawing.from.0, drawing.from.1, drawing.last.0, drawing.last.1).clip_to(whole);
                let mut mask = mask::Mask::new(whole.w, whole.h);
                paint::rectangle(&mut mask, rect, SOLID_DRAW, true, None);
                mask
            }
            RegionTool::Ellipse => {
                let rect = Rect::spanning(drawing.from.0, drawing.from.1, drawing.last.0, drawing.last.1).clip_to(whole);
                let mut mask = mask::Mask::new(whole.w, whole.h);
                paint::ellipse(&mut mask, rect, SOLID_DRAW, true, None);
                mask
            }
            RegionTool::Lasso if drawing.points.len() >= 3 => polygon_of(drawing.points.clone(), whole),
            _ => return shown,
        };
        if add {
            shown.union_with(&shape);
        } else {
            shown.except_with(&shape);
        }
        shown
    }

    /// Draws a line of the brush's width from `from` to `to` into the region, or takes it out.
    fn stroke(&mut self, from: (i32, i32), to: (i32, i32), add: bool) {
        let whole = self.region.rect();
        let mut stroke = mask::Mask::new(whole.w, whole.h);
        let width = self.width.max(1);
        // A line this wide: one a step out from the middle on either side, as a square brush has it.
        let half = width / 2;
        for dy in -half..width - half {
            for dx in -half..width - half {
                paint::line(&mut stroke, (from.0 + dx, from.1 + dy), (to.0 + dx, to.1 + dy), SOLID_DRAW, None);
            }
        }
        if add {
            self.region.union_with(&stroke);
        } else {
            self.region.except_with(&stroke);
        }
    }

    /// Takes `shape` into the region, or takes it out.
    fn take_in(&mut self, shape: mask::Mask, add: bool, cx: &mut Context<Self>) {
        if add {
            self.region.union_with(&shape);
        } else {
            self.region.except_with(&shape);
        }
        self.compose(cx);
    }

    /// Says whether the shapes add to the region.
    pub fn set_adding(&mut self, adding: bool, cx: &mut Context<Self>) {
        self.adding = adding;
        cx.notify();
    }

    /// How wide the brush is.
    pub fn set_width(&mut self, width: f64, cx: &mut Context<Self>) {
        self.width = (width.round() as i32).clamp(1, 256);
        cx.notify();
    }

    /// How far the wand's pixels may be from the one clicked.
    pub fn set_tolerance(&mut self, tolerance: f64, cx: &mut Context<Self>) {
        self.tolerance = tolerance.round().clamp(0.0, 255.0) as u8;
        cx.notify();
    }

    /// The region apart from this one.
    pub fn invert(&mut self, cx: &mut Context<Self>) {
        self.region = self.region.inverted();
        self.compose(cx);
        cx.notify();
    }

    /// The region grown or taken in by `by` pixels.
    pub fn resize(&mut self, by: i32, cx: &mut Context<Self>) {
        self.region = if by >= 0 { self.region.dilated(by) } else { self.region.eroded(-by) };
        self.compose(cx);
        cx.notify();
    }

    /// The region's edge softened over `by` pixels.
    pub fn feather(&mut self, by: i32, cx: &mut Context<Self>) {
        self.region = self.region.feathered(by);
        self.compose(cx);
        cx.notify();
    }

    /// Nothing in the region.
    pub fn clear_region(&mut self, cx: &mut Context<Self>) {
        self.region = mask::Mask::new(self.source.w, self.source.h);
        self.polygon.clear();
        self.compose(cx);
        cx.notify();
    }

    /// The region is the outline of what the layer in hand shows; the source, when none is in hand.
    pub fn from_outline(&mut self, cx: &mut Context<Self>) {
        let picture = self
            .hand
            .and_then(|at| self.doc.read(cx).layer(self.frame, at))
            .map(|layer| SheetImage::from_bgra(self.source.w, self.source.h, layer.bgra.clone()).expect("a layer is its frame's size"))
            .unwrap_or_else(|| (*self.source).clone());
        self.region = mask::Mask::of_alpha(&picture);
        self.compose(cx);
        cx.notify();
    }

    // What is shown.

    /// Whether the source's shadow shows under the stack.
    pub fn shadow(&self) -> bool {
        self.shadow
    }

    pub fn set_shadow(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shadow = on;
        self.difference = false;
        self.made_again(cx);
    }

    /// Whether the difference from the source is marked.
    pub fn difference(&self) -> bool {
        self.difference
    }

    pub fn set_difference(&mut self, on: bool, cx: &mut Context<Self>) {
        self.difference = on;
        self.shadow = false;
        self.made_again(cx);
    }

    // What is done with no model.

    /// The layers showing take the source's colours where each is the topmost one showing. One step.
    pub fn recolour(&mut self, cx: &mut Context<Self>) {
        let layers = self.shown_layers(cx);
        if layers.is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_parts"));
            cx.notify();
            return;
        }
        let coloured = parts::recoloured(&layers, &self.source);
        let showing: Vec<usize> = (1..self.layers_len(cx)).filter(|at| !self.hidden.contains(at)).collect();
        let frame = self.frame;
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            for (at, layer) in showing.into_iter().zip(coloured) {
                let name = doc.layer(frame, at).and_then(|layer| layer.name.clone());
                doc.replace_layer(frame, at, Layer { bgra: layer.bgra, name });
            }
            doc.checkpoint();
            cx.notify();
        });
        self.problem = None;
        self.made_again(cx);
    }

    /// The layer in hand shows nothing where it shows but faintly. One step.
    pub fn one_bit(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.hand else {
            self.problem = Some(i18n::text(cx, "parts.needs_layer"));
            cx.notify();
            return;
        };
        let Some(layer) = self.doc.read(cx).layer(self.frame, at).cloned() else {
            return;
        };
        let whole = SheetImage::from_bgra(self.source.w, self.source.h, layer.bgra).expect("a layer is its frame's size");
        let floored = parts::floored(&whole, CLEAR_UNDER);
        let frame = self.frame;
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.replace_layer(frame, at, Layer { bgra: floored.bgra, name: layer.name.clone() });
            doc.checkpoint();
            cx.notify();
        });
        self.problem = None;
        self.made_again(cx);
    }

    /// The layer in hand goes into the one under it, the two as they show together. One step.
    pub fn merge_down(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.hand.filter(|at| *at > 1) else {
            self.problem = Some(i18n::text(cx, "parts.needs_layer"));
            cx.notify();
            return;
        };
        let (w, h) = (self.source.w, self.source.h);
        let picture = |cx: &App, at: usize| {
            self.doc
                .read(cx)
                .layer(self.frame, at)
                .map(|layer| SheetImage::from_bgra(w, h, layer.bgra.clone()).expect("a layer is its frame's size"))
        };
        let (Some(under), Some(over)) = (picture(cx, at - 1), picture(cx, at)) else {
            return;
        };
        let name = self.doc.read(cx).layer(self.frame, at - 1).and_then(|layer| layer.name.clone());
        let shown = parts::stacked(&[&under, &over]);
        let frame = self.frame;
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.replace_layer(frame, at - 1, Layer { bgra: shown.bgra, name });
            doc.remove_layer(frame, at);
            doc.checkpoint();
            cx.notify();
        });
        self.hand = Some(at - 1);
        self.hidden.retain(|hidden| *hidden != at);
        self.problem = None;
        self.made_again(cx);
    }

    /// Cuts the layer in hand along the region: the part of it inside is a layer over the rest. The two are
    /// called as the one in hand is, with "front" and "back" after. One step.
    pub fn split(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.hand else {
            self.problem = Some(i18n::text(cx, "parts.needs_layer"));
            cx.notify();
            return;
        };
        if self.region.is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_region"));
            cx.notify();
            return;
        }
        let Some(layer) = self.doc.read(cx).layer(self.frame, at).cloned() else {
            return;
        };
        let whole = SheetImage::from_bgra(self.source.w, self.source.h, layer.bgra).expect("a layer is its frame's size");
        let front = parts::keep(&whole, &self.region);
        let back = parts::without(&whole, &self.region);
        let name = layer.name.unwrap_or_default();
        let (front_name, back_name) = (Some(format!("{name}·front")), Some(format!("{name}·back")));
        let frame = self.frame;
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            doc.replace_layer(frame, at, Layer { bgra: back.bgra, name: back_name });
            doc.add_layer(frame, at + 1, Layer { bgra: front.bgra, name: front_name });
            doc.checkpoint();
            cx.notify();
        });
        self.hand = Some(at + 1);
        self.region = mask::Mask::new(self.source.w, self.source.h);
        self.problem = None;
        self.made_again(cx);
    }

    // The models there are.

    /// What the configuration folder says, as it stands now.
    pub fn source_of_models(&mut self, source: Source, cx: &mut Context<Self>) {
        self.source_of_models = source;
        self.catalogue_again();
        cx.notify();
    }

    /// What was wrong in the folder's models file, a line each.
    pub fn faults(&self) -> &[String] {
        &self.faults
    }

    /// The models there are, over the settings' models, the folder's file and the keys said. A model asked of
    /// that is gone gives way to the first there is.
    fn catalogue_again(&mut self) {
        let locals = self
            .generator
            .profiles
            .iter()
            .map(|profile| sprite_ai::Local {
                profile: profile.name.clone(),
                cli: self.generator.cli.clone(),
                models: studio::Studio::models_of(profile),
            })
            .collect();
        let (catalog, faults) = sprite_ai::Catalog::new(
            sprite_ai::built_in(),
            self.source_of_models.models.as_deref(),
            locals,
            self.source_of_models.keys.clone(),
        );
        self.catalog = catalog;
        self.faults = faults;
        // A model asked of that is gone gives way to the first that can be asked now, else to the first there is;
        // and so does one that cannot be asked now, while another can.
        let askable = |model: &&sprite_ai::Model| self.asks_of(model) && self.catalog.missing(model).is_none();
        let model = self.catalog.model(&self.model_id);
        let gone = model.is_none_or(|model| !self.asks_of(model) || self.catalog.missing(model).is_some());
        if gone {
            self.model_id = self
                .catalog
                .models()
                .find(|model| askable(&model))
                .or_else(|| self.catalog.models().next())
                .map_or_else(String::new, |model| model.id.clone());
            self.values.clear();
        }
    }

    /// Whether the view asks of a model at all: only those that keep the place of what they draw and can change
    /// a picture from one shown.
    fn asks_of(&self, model: &sprite_ai::Model) -> bool {
        model.keeps_place && model.does(Doing::Edit)
    }

    /// The models the view asks of for the move in hand, as the list has them: those of the settings by their
    /// names, then those online, each with what keeps it from being asked now, when something does.
    pub fn offered_all(&self, cx: &App) -> Vec<Offered> {
        let task = self.moving.task();
        self.catalog
            .models()
            .filter(|model| self.asks_of(model))
            .map(|model| {
                let name: SharedString = match model.provider.as_deref() {
                    Some(provider) => i18n::text_with(
                        cx,
                        "ai.online_model",
                        &[
                            ("name", model.name.as_str()),
                            ("provider", &studio::provider_shown(provider, cx)),
                        ],
                    ),
                    None if model.is_local() => {
                        i18n::text_with(cx, "ai.local_model", &[("name", model.name.as_str())])
                    }
                    None => model.name.clone().into(),
                };
                Offered {
                    id: model.id.clone(),
                    name,
                    lacking: self.catalog.missing(model).map(|missing| studio::lacking_of(&missing, cx)),
                    can: task.is_none_or(|task| model.does(task)),
                }
            })
            .collect()
    }

    /// The model asked of, when it is there to be asked.
    pub fn model(&self) -> Option<&sprite_ai::Model> {
        self.catalog.model(&self.model_id)
    }

    /// The model asked of, by its id in the catalogue.
    pub fn model_id(&self) -> &str {
        &self.model_id
    }

    /// Whether the model asked of is answered by a service, and not by `sd-cli` on this machine.
    pub fn is_online(&self) -> bool {
        self.model().is_some_and(|model| !model.is_local())
    }

    /// Asks with the model called `id` from now on.
    pub fn choose_model(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.model_id != id && self.catalog.model(id).is_some() {
            self.model_id = id.to_owned();
            self.values.clear();
            self.prompt_edited = false;
            self.prompt_from_sentence(cx);
            cx.notify();
        }
    }

    /// Where the key of the model's service is typed.
    pub fn key_input(&self) -> &Entity<TextInput> {
        &self.key
    }

    /// What is said of the key of the model's service, as a line; `None` for a model of this machine, which
    /// needs none.
    pub fn key_state(&self, cx: &App) -> Option<SharedString> {
        let model = self.model()?;
        let provider = model.provider.as_deref()?;
        let said = studio::provider_shown(provider, cx);
        Some(
            match (self.source_of_models.keys.contains_key(provider), self.catalog.key(provider).is_some()) {
                (true, _) => i18n::text_with(cx, "ai.key_from_view", &[("provider", &said)]),
                (false, true) => match self.catalog.variable_of(provider) {
                    Some(name) => i18n::text_with(cx, "ai.key_from_env", &[("name", name)]),
                    None => i18n::text_with(cx, "ai.key_from_file", &[("provider", &said)]),
                },
                (false, false) => studio::lacking_of(
                    &sprite_ai::Missing::Key {
                        provider: provider.to_owned(),
                        variable: self.catalog.variable_of(provider).map(str::to_owned),
                    },
                    cx,
                ),
            },
        )
    }

    /// Takes the key as it was typed: the key itself, or the name of an environment variable that holds it;
    /// nothing typed takes what was said away. The editor keeps it, and the field is cleared as soon as it is.
    pub fn key_said(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.model().and_then(|model| model.provider.clone()) else {
            return;
        };
        let typed = self.key.read(cx).text().trim().to_owned();
        if typed.is_empty() {
            self.source_of_models.keys.remove(&provider);
        } else {
            self.source_of_models.keys.insert(provider.clone(), typed.clone());
        }
        // Not left on show, masked or not.
        self.key.update(cx, |input, cx| input.set_text("", cx));
        let said = (!typed.is_empty()).then_some(typed);
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.key_kept(&provider, said.as_deref(), cx));
        }
        self.catalogue_again();
        self.problem = None;
        cx.notify();
    }

    /// The key said for the model's service, as [`Self::key_said`] takes it from the field.
    pub fn set_key(&mut self, said: &str, cx: &mut Context<Self>) {
        self.key.update(cx, |input, cx| input.set_text(said.to_owned(), cx));
        self.key_said(cx);
    }

    // The move.

    /// The move in hand.
    pub fn moving(&self) -> Move {
        self.moving
    }

    /// Takes the move in hand; the prompt is made from its sentence again.
    pub fn set_moving(&mut self, moving: Move, cx: &mut Context<Self>) {
        if self.moving != moving {
            self.moving = moving;
            self.said_askings = None;
            self.prompt_edited = false;
            self.prompt_from_sentence(cx);
        }
        cx.notify();
    }

    /// Says the least of clothing the body layer wears.
    pub fn set_wear(&mut self, wear: Wear, cx: &mut Context<Self>) {
        if self.wear != wear {
            self.wear = wear;
            self.prompt_edited = false;
            self.prompt_from_sentence(cx);
        }
        cx.notify();
    }

    /// Whether the hole is turned 180 degrees before it is filled.
    pub fn turned(&self) -> bool {
        self.turned
    }

    pub fn set_turned(&mut self, turned: bool, cx: &mut Context<Self>) {
        self.turned = turned;
        cx.notify();
    }

    /// The prompt input.
    pub fn prompt(&self) -> &Entity<TextInput> {
        &self.prompt
    }

    /// The part's name input.
    pub fn thing(&self) -> &Entity<TextInput> {
        &self.thing
    }

    /// What to remove, named one by one.
    pub fn remove(&self) -> &Entity<TextInput> {
        &self.remove
    }

    /// What lies behind what is taken away.
    pub fn behind(&self) -> &Entity<TextInput> {
        &self.behind
    }

    /// What the hole is filled with.
    pub fn fill_with(&self) -> &Entity<TextInput> {
        &self.into
    }

    /// The names, one a line, for the batch.
    pub fn names(&self) -> &Entity<TextInput> {
        &self.names
    }

    /// Whether the prompt was changed by hand, and so is not made from the sentence.
    pub fn prompt_edited(&self) -> bool {
        self.prompt_edited
    }

    /// The sentence of the move in hand with its places still in it: in the model's words when the model's file
    /// has some for it, else in the view's own. The body's sentence is the view's alone: the model's file may
    /// not leave the clothing out of it. What asks for a clear background is the model layer's to say, and is
    /// said there, once, in the way the model takes.
    fn sentence(&self) -> String {
        let words = |key: &str, own: &str| {
            self.model()
                .and_then(|model| model.prompts.get(key))
                .cloned()
                .unwrap_or_else(|| own.to_owned())
        };
        let painted = self.is_online();
        match self.moving {
            Move::Keep | Move::Batch => words(
                "keep",
                "Keep only {thing}. Keep it exactly as it is, in the same position and size. Remove {remove}.",
            ),
            Move::Body => {
                "Keep only the body as a simple base body with flat shading and no explicit detail, as on a character-design sheet: the neck, shoulders, back, torso, hips, both legs and the feet. The character wears only a close-fitting plain black {wear}, and nothing else of the clothing. Keep it exactly as it is, in the same position and size. Remove {remove}.".to_owned()
            }
            Move::Circle => words(
                "circle",
                "Keep only {thing} inside the red circle. Remove the red circle itself and everything outside it. Keep it exactly as it is, in the same position and size.",
            ),
            Move::Erase if painted => words(
                "erase_painted",
                "Replace the flat red patch completely with {behind}, the same as what lies around it, so that nothing of the patch is left. Keep everything else exactly the same.",
            ),
            Move::Erase => words(
                "erase",
                "Remove {thing} completely, and draw what lies behind it where it was. Keep everything else exactly as it is, in the same position and size.",
            ),
            Move::Fill if painted => words(
                "fill_painted",
                "Replace the flat red patch completely with {into}, the same as what lies around it. Keep everything else exactly the same.",
            ),
            Move::Fill => words("fill", "In the masked area {into}. Keep everything else unchanged."),
            Move::Decompose => words(
                "decompose",
                "把画面里的角色拆成能各自独立活动的部件，每件一个图层。每层保留原来的位置、大小和画法，被别的部件挡住的部分自然补全。没有拆出去的留在底图里。",
            ),
            Move::Split => String::new(),
        }
    }

    /// The sentence with its places filled from the fields, `thing` where the sentence says the part's name.
    fn filled(&self, sentence: &str, thing: &str, cx: &App) -> String {
        let said = |input: &Entity<TextInput>| input.read(cx).text().trim().to_owned();
        let (remove, behind, into) = (said(&self.remove), said(&self.behind), said(&self.into));
        // A sentence that asks for a thing not said is left out whole: "Remove ." says nothing. The thing is
        // never left out: it is what the move is about, and the view says so when it is not said.
        let said = |part: &str| {
            !(remove.is_empty() && part.contains("{remove}")) && !(behind.is_empty() && part.contains("{behind}"))
        };
        sentence
            .split_inclusive(". ")
            .filter(|part| said(part))
            .collect::<String>()
            .replace("{thing}", thing)
            .replace("{remove}", &remove)
            .replace("{behind}", &behind)
            .replace("{into}", &into)
            .replace("{wear}", self.wear.said())
    }

    /// Makes the prompt from the sentence, with the part's name as typed. The batch's prompt keeps the thing's
    /// place: each of its lines is put there when it is asked.
    pub fn prompt_from_sentence(&mut self, cx: &mut Context<Self>) {
        let made = match self.moving {
            Move::Batch => self.sentence(),
            _ => self.filled(&self.sentence(), &self.thing_said(cx), cx),
        };
        self.sentence_made = made.clone();
        self.prompt_edited = false;
        self.prompt.update(cx, |input, cx| input.set_text(made, cx));
        cx.notify();
    }

    /// The thing's name as typed, trimmed.
    fn thing_said(&self, cx: &App) -> String {
        self.thing.read(cx).text().trim().to_owned()
    }

    /// The names of the batch, one a line, blank lines left out.
    pub fn batch(&self, cx: &App) -> Vec<String> {
        self.names
            .read(cx)
            .text()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// How wide the ring about a region is drawn, in pixels of the picture: six, and a quarter of the picture's
    /// short side at most, so that a small picture keeps an inside to take.
    pub fn ring(&self) -> i32 {
        RING.min((self.source.w.min(self.source.h) / 4).max(1))
    }

    /// How many askings the move in hand takes.
    pub fn askings(&self, cx: &App) -> usize {
        match self.moving {
            Move::Split => 0,
            Move::Batch => self.batch(cx).len(),
            _ => 1,
        }
    }

    /// What is asked of the model for the thing called `thing`, as the view stands; what keeps it from being
    /// asked, as a line for the view.
    fn job(&self, thing: &str, cx: &App) -> Result<Job, SharedString> {
        let Some(model) = self.model() else {
            return Err(i18n::text(cx, "ai.no_model"));
        };
        // The prompt as typed, with the thing where its place is: the batch keeps the place, and each of its
        // lines is put there. A prompt changed by hand is asked as it stands.
        let prompt = self.prompt.read(cx).text().trim().to_owned().replace("{thing}", thing);
        let size = (self.source.w, self.source.h);
        let mut params = serde_json::Map::new();
        if model.is_local() {
            let profile = self
                .generator
                .profiles
                .iter()
                .find(|profile| profile.name == model.id)
                .cloned()
                .unwrap_or_default();
            params.insert(param::STEPS.to_owned(), serde_json::json!(profile.steps));
            params.insert(param::CFG.to_owned(), serde_json::json!(profile.cfg));
            params.insert(param::METHOD.to_owned(), serde_json::json!(profile.method));
            if let Some(sigmas) = profile.sigmas.as_deref().and_then(studio::parse_sigmas) {
                params.insert(param::SIGMAS.to_owned(), serde_json::json!(sigmas));
            }
            if let Some(preset) = profile
                .sigmas
                .as_deref()
                .filter(|sigmas| studio::parse_sigmas(sigmas).is_none())
            {
                params.insert(param::SIGMAS_PRESET.to_owned(), serde_json::json!(preset));
            }
            if self.generator.reserve > 0.0 {
                params.insert(param::RESERVE.to_owned(), serde_json::json!(self.generator.reserve));
            }
            // Always with the decoding in tiles, whatever the settings say for generating: every move shows the
            // model a picture, and the tiles change how it reads one. Measured on the picture of the experience
            // record with Qwen 2.1 Turbo, asked for the hair alone: with the tiles 43,628 pixels came back, the
            // hair; without them 110,260, a deal more than the hair.
            params.insert(param::TILING.to_owned(), serde_json::json!(true));
            params.insert(
                param::LORAS.to_owned(),
                serde_json::Value::Array(
                    profile
                        .loras
                        .iter()
                        .map(|(path, strength)| serde_json::json!([path.to_string_lossy(), strength]))
                        .collect(),
                ),
            );
        }
        // The model's own parameters, as the view has them or as their defaults have them.
        for parameter in &model.params {
            let value = self.values.get(&parameter.name).cloned().unwrap_or_else(|| parameter.default.clone());
            params.insert(parameter.name.clone(), value);
        }
        // The model is shown the picture as it stood on its sheet, its clear made solid in the colour under it:
        // asked for a part of it with a clear background instead, the model gave most of the figure cleaned up
        // rather than the part (`parts::solid` says the numbers).
        let from = parts::solid(&self.cutting_from());
        let region = self.region.clone();
        let painted = !model.is_local();
        let (images, region, transparent) = match self.moving {
            Move::Keep | Move::Body | Move::Batch => (vec![Input::Reference(from.clone())], None, true),
            // The ring is shown, whatever the model takes: a model does not see its own mask.
            Move::Circle => {
                params.insert(param::REGION_WAY.to_owned(), "paint".into());
                params.insert(param::CUE_STYLE.to_owned(), "outline".into());
                params.insert(param::CUE_WIDTH.to_owned(), serde_json::json!(self.ring()));
                (vec![Input::Base(from.clone())], Some(region), true)
            }
            Move::Erase => {
                if painted {
                    params.insert(param::REGION_WAY.to_owned(), "paint".into());
                }
                (vec![Input::Base(from.clone())], Some(region), true)
            }
            Move::Fill => {
                // The layer in hand over white, so that what is drawn into the hole is drawn, and not cleared.
                let Some(at) = self.hand.filter(|at| *at > 0) else {
                    return Err(i18n::text(cx, "parts.needs_layer"));
                };
                let Some(layer) = self.doc.read(cx).layer(self.frame, at) else {
                    return Err(i18n::text(cx, "parts.needs_layer"));
                };
                let over = SheetImage::from_bgra(size.0, size.1, layer.bgra.clone()).expect("a layer is its frame's size");
                let over = parts::over_white(&over);
                let (over, region) = if self.turned { (turned(&over), turned_mask(&region)) } else { (over, region) };
                if painted {
                    params.insert(param::REGION_WAY.to_owned(), "paint".into());
                }
                (vec![Input::Base(over)], Some(region), false)
            }
            Move::Decompose => (vec![Input::Base(from.clone())], None, false),
            Move::Split => return Err(i18n::text(cx, "parts.needs_layer")),
        };
        Ok(Job {
            model: self.model_id.clone(),
            task: self.moving.task().unwrap_or(Doing::Edit),
            prompt: self.filled(&prompt, thing, cx),
            // What the model takes not is not sent, whatever the field holds.
            negative: model.negative.then(|| String::new()),
            images,
            region,
            size: Some(size),
            count: 1,
            seed: model.seed.then_some(SEED),
            transparent,
            params,
        })
    }

    /// Does the move in hand: what needs no model is done at once, and what does is asked, after the number
    /// of askings was said and said again when there are several.
    pub fn go(&mut self, cx: &mut Context<Self>) {
        if self.asking.is_some() {
            return;
        }
        self.problem = None;
        self.note = None;
        self.notes.clear();
        if let Some(dir) = self.failed.take() {
            studio::take_away(&dir);
        }
        if self.moving == Move::Split {
            self.split(cx);
            return;
        }
        if self.moving.wants_region() && self.region.is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_region"));
            cx.notify();
            return;
        }
        if self.moving.wants_layer() && self.hand.is_none() {
            self.problem = Some(i18n::text(cx, "parts.needs_layer"));
            cx.notify();
            return;
        }
        if self.moving.wants_thing() && self.thing_said(cx).is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_thing"));
            cx.notify();
            return;
        }
        if self.moving == Move::Erase && self.is_online() && self.behind.read(cx).text().trim().is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_behind"));
            cx.notify();
            return;
        }
        if self.moving == Move::Fill && self.into.read(cx).text().trim().is_empty() {
            self.problem = Some(i18n::text(cx, "parts.needs_into"));
            cx.notify();
            return;
        }
        // Each line of the batch is asked in the thing's place; a prompt with no such place asks them all alike.
        if self.moving == Move::Batch && !self.prompt.read(cx).text().contains("{thing}") {
            self.problem = Some(i18n::text_with(cx, "parts.needs_thing_place", &[("place", "{thing}")]));
            cx.notify();
            return;
        }
        let askings = self.askings(cx);
        if askings == 0 {
            self.problem = Some(i18n::text(cx, "parts.needs_names"));
            cx.notify();
            return;
        }
        // What costs money is said to cost it first: the number of askings stands, and the next press goes.
        if askings > 1 && self.said_askings != Some(askings) {
            self.said_askings = Some(askings);
            cx.notify();
            return;
        }
        self.said_askings = None;
        if let Some(missing) = self.model().and_then(|model| self.catalog.missing(model)) {
            self.problem = Some(studio::lacking_of(&missing, cx));
            cx.notify();
            return;
        }
        let first = match self.moving {
            Move::Batch => self.batch(cx).first().cloned().unwrap_or_default(),
            _ => self.thing_said(cx),
        };
        let probe = match self.job(&first, cx) {
            Ok(job) => job,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        // What does not hold together is refused here, before anything is sent.
        if let Err(error) = self.catalog.check(&probe) {
            self.problem = Some(format!("{error:#}").into());
            cx.notify();
            return;
        }
        let jobs = match self.moving {
            Move::Batch => {
                let typed = self.prompt.read(cx).text().trim().to_owned();
                self.batch(cx)
                    .into_iter()
                    .map(|name| {
                        let mut job = probe.clone();
                        // Each asking has its own sentence: its line in the thing's place.
                        job.prompt = self.filled(&typed.replace("{thing}", &name), &name, cx);
                        job
                    })
                    .collect()
            }
            _ => vec![probe],
        };
        self.ask(jobs, cx);
    }

    /// Asks the model for each of `jobs`, one after the other, and follows them to their end.
    fn ask(&mut self, jobs: Vec<Job>, cx: &mut Context<Self>) {
        let total = jobs.len();
        let cancel = Cancel::default();
        let stopping = cancel.clone();
        let events = studio::Shared::new(Vec::new());
        let ended = Arc::new(AtomicBool::new(false));
        let which = Arc::new(AtomicUsize::new(1));
        let worked = cx.background_spawn({
            let (root, cancel, events, ended, catalog) =
                (self.root.clone(), cancel.clone(), events.clone(), ended.clone(), self.catalog.clone());
            let which = Arc::clone(&which);
            async move {
                let mut sink = |event: Event| events.lock().push(event);
                let mut came = Vec::with_capacity(jobs.len());
                for (at, job) in jobs.iter().enumerate() {
                    which.store(at + 1, Ordering::Release);
                    came.push(sprite_ai::run(job, &catalog, &root, &mut sink, cancel.clone()));
                    // What did not come ends the batch: the rest would go the same way.
                    if !matches!(came.last(), Some(Ok(Outcome::Done { .. }))) {
                        break;
                    }
                }
                ended.store(true, Ordering::Release);
                came
            }
        });
        let followed = cx.spawn(async move |this, cx| {
            loop {
                let taken = std::mem::take(&mut *events.lock());
                let again = this.update(cx, |parts, cx| parts.said(taken, cx));
                if !matches!(again, Ok(true)) {
                    // The view is gone: the asking is not left to run on for nobody.
                    if again.is_err() {
                        stopping.ask();
                    }
                    break;
                }
                if ended.load(Ordering::Acquire) {
                    break;
                }
                cx.background_executor().timer(FOLLOWED).await;
            }
            let came = worked.await;
            let _ = this.update(cx, |parts, cx| parts.ended(came, cx));
        });
        self.progress = Some(Progress {
            stage: Stage::Loading,
            asking: (total > 1).then_some((1, total)),
            since: cx.background_executor().now(),
        });
        self.asking = Some(followed);
        self.stopping = Some(cancel);
        self.which = Some(which);
        self.tell(cx);
        cx.notify();
    }

    /// Stops the asking under way.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stopping) = &self.stopping {
            stopping.ask();
        }
        let _ = cx;
    }

    /// What the model layer said since last time; whether it is still to be followed.
    fn said(&mut self, events: Vec<Event>, cx: &mut Context<Self>) -> bool {
        for event in events {
            self.event(event, cx);
        }
        // Which asking of a batch is under way, as the one asking counts them; a new one starts its own time.
        if let (Some(progress), Some(which)) = (&mut self.progress, &self.which) {
            let at = which.load(Ordering::Acquire);
            if progress.asking.is_some_and(|(so_far, _)| so_far != at) {
                let total = progress.asking.map_or(at, |(_, total)| total);
                progress.asking = Some((at, total));
                progress.since = cx.background_executor().now();
            }
        }
        self.asking.is_some()
    }

    /// One thing the model layer said.
    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Stage(stage) => {
                if let Some(progress) = &mut self.progress {
                    progress.stage = stage;
                }
            }
            Event::Note(said) => self.notes.push(said),
            Event::Again => self.note = Some(i18n::text(cx, "gen.again_tiled")),
            Event::Picture { .. } | Event::Piece { .. } | Event::Family(_) | Event::Step { .. } | Event::Preview(_) => {}
        }
        cx.notify();
    }

    /// The end of the askings: what came is a candidate to be taken, or why nothing did. Each asking of a batch
    /// is a candidate of its own.
    fn ended(&mut self, came: Vec<anyhow::Result<Outcome>>, cx: &mut Context<Self>) {
        self.asking = None;
        self.stopping = None;
        self.progress = None;
        self.which = None;
        self.note = None;
        let online = self.is_online();
        let mut pieces: Vec<Piece> = Vec::new();
        let mut notes = Vec::new();
        let mut failure: Option<anyhow::Result<Outcome>> = None;
        for (asking, one) in came.into_iter().enumerate() {
            match one {
                Ok(Outcome::Done { pictures, layers, notes: said, .. }) => {
                    let came = self.came_of(pictures, layers);
                    if self.moving == Move::Batch {
                        self.take_came(came, said, asking, cx);
                    } else {
                        pieces.extend(came);
                        notes.extend(said);
                    }
                }
                other => {
                    failure = Some(other);
                    break;
                }
            }
        }
        if !pieces.is_empty() {
            self.take_came(pieces, notes, 0, cx);
        }
        if let Some(came) = failure {
            match came {
                Ok(Outcome::Stopped) => {
                    self.problem = Some(i18n::text(cx, if online { "ai.stopped_online" } else { "gen.stopped" }));
                }
                Ok(Outcome::Failed(failure)) => {
                    // A run of `sd-cli` that failed left its folder for looking into.
                    self.failed = failure.dir.clone();
                    self.problem = Some(if failure.kind == Blame::OutOfMemory {
                        // The view always asks with the decoding in tiles: there is nothing left to turn on.
                        i18n::text_with(cx, "gen.card_full_tiled", &[("message", &failure.message)])
                            .to_string()
                            .into()
                    } else if online {
                        studio::said_of(&failure, cx)
                    } else {
                        failure.message.clone().into()
                    });
                }
                Err(error) => self.problem = Some(format!("{error:#}").into()),
                Ok(Outcome::Done { .. }) => {}
            }
        } else if self.candidates.is_empty() {
            self.problem = Some(i18n::text(cx, if online { "ai.nothing_came" } else { "gen.came_nothing" }));
        }
        cx.notify();
    }

    /// What came of one asking, as parts of the stack: the layers a service split the picture into, only what is
    /// inside the ring's inside for a ring, and the picture turned back for a hole that was turned to be filled.
    fn came_of(&self, pictures: Vec<sprite_ai::Picture>, layers: Vec<LayerPiece>) -> Vec<Piece> {
        match self.moving {
            Move::Decompose => laid_lowest(layers),
            // Only what is inside the ring's inside is the part: the rest is the picture shown.
            Move::Circle => {
                let kept = self.region.eroded(self.ring() / 2 + 1);
                pictures
                    .into_iter()
                    .map(|picture| Piece {
                        name: None,
                        image: Arc::new(parts::keep(&picture.image, &kept)),
                    })
                    .collect()
            }
            Move::Fill if self.turned => pictures
                .into_iter()
                .map(|picture| Piece {
                    name: None,
                    image: Arc::new(turned(&picture.image)),
                })
                .collect(),
            _ => pictures
                .into_iter()
                .map(|picture| Piece {
                    name: None,
                    image: Arc::new(picture.image),
                })
                .collect(),
        }
    }

    /// Puts what came of the asking at `asking` among the candidates and shows it. What came is of
    /// the picture that was in hand when it was asked for: with another in hand now, it is let go,
    /// for it would not fit.
    fn take_came(&mut self, mut pieces: Vec<Piece>, notes: Vec<String>, asking: usize, cx: &mut Context<Self>) {
        let fits = pieces
            .iter()
            .all(|piece| (piece.image.w, piece.image.h) == (self.source.w, self.source.h));
        if !fits {
            return;
        }
        // The batch names what came of each asking by the line it was asked from; the keep and the body by the
        // thing said.
        match self.moving {
            Move::Batch => {
                if let Some(name) = self.batch(cx).get(asking).cloned() {
                    for piece in &mut pieces {
                        piece.name = Some(name.clone());
                    }
                }
            }
            Move::Keep | Move::Body | Move::Circle => {
                let name = self.thing_said(cx);
                for piece in &mut pieces {
                    piece.name = Some(name.clone());
                }
            }
            _ => {}
        }
        let accept = match self.moving {
            Move::Fill => Accept::InPlaceOf { at: self.hand.unwrap_or(1) },
            Move::Erase => Accept::Working,
            _ => Accept::Layers,
        };
        self.notes = notes;
        self.candidates.push(Candidate { accept, pieces });
        self.show_candidate(self.candidates.len() - 1, cx);
    }

    /// Tells the editor that a model is being asked, for the status bar.
    fn tell(&self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.generating(None, cx));
        }
    }

    // What came.

    /// Whether a model is being asked.
    pub fn asking_now(&self) -> bool {
        self.asking.is_some()
    }

    /// How far the asking has come: its stage, and which asking of several.
    pub fn progress(&self) -> Option<(Stage, Option<(usize, usize)>, Instant)> {
        self.progress.as_ref().map(|progress| (progress.stage, progress.asking, progress.since))
    }

    /// Why the last move did not come, or the last thing asked of the view could not be done.
    pub fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    /// Something said of the asking that is no failure.
    pub fn note(&self) -> Option<SharedString> {
        self.note.clone()
    }

    /// What the run said of what came, in its own words.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The folder of the asking that failed last, kept for looking into.
    pub fn failed(&self) -> Option<&PathBuf> {
        self.failed.as_ref()
    }

    /// How many candidates wait to be taken.
    pub fn candidates_len(&self) -> usize {
        self.candidates.len()
    }

    /// The candidate on show, by its place among them.
    pub fn shown(&self) -> Option<usize> {
        self.shown
    }

    /// The pieces of the candidate on show.
    pub fn pieces(&self) -> &[Piece] {
        self.shown.and_then(|at| self.candidates.get(at)).map_or(&[], |candidate| &candidate.pieces)
    }

    /// What the candidate on show is to be once taken.
    pub fn accept(&self) -> Option<&Accept> {
        self.shown.and_then(|at| self.candidates.get(at)).map(|candidate| &candidate.accept)
    }

    /// Shows the candidate at `at`.
    pub fn show_candidate(&mut self, at: usize, cx: &mut Context<Self>) {
        if at < self.candidates.len() {
            self.shown = Some(at);
            self.base = None;
            self.compose(cx);
            cx.notify();
        }
    }

    /// Takes the candidate on show into the document as its kind says: layers over the picture, in place of a
    /// layer, or the picture to cut from next. The layers are one step.
    pub fn take(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.shown.filter(|at| *at < self.candidates.len()) else {
            return;
        };
        let candidate = self.candidates.remove(at);
        let pieces = candidate.pieces;
        let frame = self.frame;
        match candidate.accept {
            Accept::Layers => {
                self.doc.update(cx, |doc, cx| {
                    doc.checkpoint();
                    for piece in &pieces {
                        doc.add_layer(frame, usize::MAX, Layer { bgra: piece.image.bgra.clone(), name: piece.name.clone() });
                    }
                    doc.checkpoint();
                    cx.notify();
                });
                self.hand = Some(self.layers_len(cx) - 1);
                self.problem = None;
            }
            Accept::InPlaceOf { at: layer } => {
                // Only the hole is the model's: the rest of the layer is as it was, alpha and all.
                let Some(piece) = pieces.first() else {
                    return;
                };
                let Some(was) = self.doc.read(cx).layer(self.frame, layer).cloned() else {
                    self.problem = Some(i18n::text(cx, "parts.needs_layer"));
                    cx.notify();
                    return;
                };
                let size = (self.source.w, self.source.h);
                let was = SheetImage::from_bgra(size.0, size.1, was.bgra).expect("a layer is its frame's size");
                let filled = self.region.kept(&piece.image, &was).expect("the sizes agree");
                self.doc.update(cx, |doc, cx| {
                    doc.checkpoint();
                    doc.replace_layer(frame, layer, Layer { bgra: filled.bgra, name: was_name(&doc, frame, layer) });
                    doc.checkpoint();
                    cx.notify();
                });
                self.hand = Some(layer);
                self.region = mask::Mask::new(size.0, size.1);
                self.problem = None;
            }
            Accept::Working => {
                let Some(piece) = pieces.first() else {
                    return;
                };
                self.working = Some(piece.image.clone());
                self.region = mask::Mask::new(self.source.w, self.source.h);
                self.problem = None;
            }
        }
        self.after_taken(at, cx);
    }

    /// Takes every candidate as layers, one step.
    pub fn take_all(&mut self, cx: &mut Context<Self>) {
        if self.candidates.is_empty() || self.candidates.iter().any(|candidate| candidate.accept != Accept::Layers) {
            return;
        }
        let frame = self.frame;
        let mut named = Vec::new();
        for candidate in self.candidates.drain(..) {
            named.extend(candidate.pieces.iter().map(|piece| Layer { bgra: piece.image.bgra.clone(), name: piece.name.clone() }));
        }
        self.doc.update(cx, |doc, cx| {
            doc.checkpoint();
            for layer in named {
                doc.add_layer(frame, usize::MAX, layer);
            }
            doc.checkpoint();
            cx.notify();
        });
        self.hand = Some(self.layers_len(cx) - 1);
        self.problem = None;
        self.after_taken(0, cx);
    }

    /// Throws the candidate on show away.
    pub fn drop(&mut self, cx: &mut Context<Self>) {
        if let Some(at) = self.shown.filter(|at| *at < self.candidates.len()) {
            self.candidates.remove(at);
            self.after_taken(at, cx);
        }
    }

    /// What stands after a candidate was taken or thrown away: the next one is shown, or the stack is.
    fn after_taken(&mut self, at: usize, cx: &mut Context<Self>) {
        self.shown = (!self.candidates.is_empty()).then(|| at.min(self.candidates.len() - 1));
        self.made_again(cx);
    }

    /// The picture the model cut the last part from is let go: the source is cut from again.
    pub fn back_to_source(&mut self, cx: &mut Context<Self>) {
        self.working = None;
        self.region = mask::Mask::new(self.source.w, self.source.h);
        self.made_again(cx);
    }
}

impl Drop for Parts {
    /// An asking under way is asked to stop: the view is gone, and nobody waits for its answer. What a failed
    /// one left for looking into goes with the view.
    fn drop(&mut self) {
        if let Some(stopping) = &self.stopping {
            stopping.ask();
        }
        if let Some(dir) = &self.failed {
            studio::take_away(dir);
        }
    }
}

/// The layers a service split a picture into, as the stack has them: the ones named as a base lowest, the rest
/// as the service laid them, the bottom first.
fn laid_lowest(layers: Vec<LayerPiece>) -> Vec<Piece> {
    let mut laid: Vec<LayerPiece> = layers;
    laid.sort_by_key(|piece| piece.z);
    let is_base = |piece: &LayerPiece| {
        piece.name.as_deref().is_some_and(|name| name.contains("底") || name.to_lowercase().contains("base"))
    };
    let (low, rest): (Vec<LayerPiece>, Vec<LayerPiece>) = laid.into_iter().partition(|piece| piece.z == 0 || is_base(piece));
    low.into_iter()
        .chain(rest)
        .map(|piece| Piece { name: piece.name, image: Arc::new(piece.picture.image) })
        .collect()
}

/// What the layer at `at` of the frame is called, before it is changed.
fn was_name(doc: &Document, frame: usize, at: usize) -> Option<String> {
    doc.layer(frame, at).and_then(|layer| layer.name.clone())
}

/// The picture in `path`, called after its file's name without what follows the last dot.
fn loaded(path: PathBuf) -> anyhow::Result<(String, Arc<SheetImage>)> {
    let name = path
        .file_stem()
        .map_or_else(|| path.display().to_string(), |stem| stem.to_string_lossy().into_owned());
    Ok((name, Arc::new(SheetImage::load(&path)?)))
}

/// The project in the file at `path`: `None` when the file is no project file at all, told by
/// its first bytes as the editor tells one; and why it could not be read, when it could not.
fn project_in(path: &Path) -> anyhow::Result<Option<project::Opened>> {
    let bytes = std::fs::read(path).with_context(|| format!("could not read {}", path.display()))?;
    if !project::is_project(&bytes) {
        return Ok(None);
    }
    project::read(&bytes).map(Some)
}

/// The region of the polygon whose corners are `points`, over the picture `whole`.
fn polygon_of(points: Vec<(i32, i32)>, whole: Rect) -> mask::Mask {
    let mut shape = mask::Mask::new(whole.w, whole.h);
    mask::polygon(&mut shape, &points);
    shape
}

/// The picture turned 180 degrees.
pub(crate) fn turned(image: &SheetImage) -> SheetImage {
    let mut out = SheetImage::new(image.w, image.h);
    for y in 0..image.h {
        for x in 0..image.w {
            let from = ((y * image.w + x) * 4) as usize;
            let to = (((image.h - 1 - y) * image.w + (image.w - 1 - x)) * 4) as usize;
            out.bgra[to..to + 4].copy_from_slice(&image.bgra[from..from + 4]);
        }
    }
    out
}

/// The region turned 180 degrees.
fn turned_mask(region: &mask::Mask) -> mask::Mask {
    let mut out = mask::Mask::new(region.w, region.h);
    for (at, cover) in region.cover.iter().enumerate() {
        let (x, y) = ((at as i32) % region.w, (at as i32) / region.w);
        let to = ((region.h - 1 - y) * region.w + (region.w - 1 - x)) as usize;
        out.cover[to] = *cover;
    }
    out
}

/// A handler for a control that hands over a value and nothing but the window and the app. It reaches the view
/// through a weak handle, so a control never keeps the view alive.
pub(super) fn to_parts<T: Copy + 'static, F: Fn(&mut Parts, T, &mut Context<Parts>) + 'static>(
    cx: &mut Context<Parts>,
    what: F,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let parts = cx.weak_entity();
    move |value, _, cx| {
        let _ = parts.update(cx, |parts, cx| what(parts, value, cx));
    }
}

/// The same for a control that reports a choice by its value.
pub(super) fn chosen<F: Fn(&mut Parts, &str, &mut Context<Parts>) + 'static>(
    cx: &mut Context<Parts>,
    what: F,
) -> impl Fn(&SharedString, &mut Window, &mut App) + 'static {
    let parts = cx.weak_entity();
    move |value, _, cx| {
        let _ = parts.update(cx, |parts, cx| what(parts, value.as_ref(), cx));
    }
}

/// The same for a control that reports a click.
pub(super) fn clicked<F: Fn(&mut Parts, &mut Context<Parts>) + 'static>(
    cx: &mut Context<Parts>,
    what: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let parts = cx.weak_entity();
    move |_, _, cx| {
        let _ = parts.update(cx, |parts, cx| what(parts, cx));
    }
}

/// The same for a control that reports a click and carries a value.
pub(super) fn clicked_value<T: Copy + 'static, F: Fn(&mut Parts, T, &mut Context<Parts>) + 'static>(
    cx: &mut Context<Parts>,
    what: F,
) -> impl Fn(T, &ClickEvent, &mut Window, &mut App) + 'static {
    let parts = cx.weak_entity();
    move |value, _, _, cx| {
        let _ = parts.update(cx, |parts, cx| what(parts, value, cx));
    }
}
