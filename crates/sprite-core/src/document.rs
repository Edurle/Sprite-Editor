//! The open sheet as the editor changes it: its slices, the frames made of it, the animations made of them, which
//! slices are selected, the palette its colours are kept to, and the way back.

use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use anyhow::{Context as _, Result, bail};

use crate::{
    SheetImage,
    animation::{self, Animation, Moment, Skin},
    background::Background,
    colour::Colour,
    export,
    frame::{Frame, Layer},
    paint::{self, Surface},
    palette::{self, Palette, Source},
    rect::Rect,
    slicer::{self, Slice, SliceParams, SliceRun},
    batch::{self, Batch},
};

/// Steps kept to go back through.
const UNDO_STEPS: usize = 200;

/// Pixels kept to go back through, over all the steps. The oldest step goes until they fit; the newest stays.
const UNDO_BYTES: usize = 256 << 20;

/// Undo keeps a layer's pixels in blocks this large, on each side.
const BLOCK: i32 = 32;

/// The last number given to a frame anywhere in one run of the editor. No two frames in it share a number,
/// whichever document each stands in: a cache that knows a frame by its place and its number, as the lists'
/// thumbnails do, never mistakes a frame of one sheet for a frame of another at the same place.
static VERSIONS: AtomicU64 = AtomicU64::new(0);

/// The slices of one sheet as they stand, the frames made of it, and the steps back to how they stood before.
pub struct Document {
    pub source: Arc<SheetImage>,
    /// How the sheet's paper and key colour are read.
    pub background: Background,
    /// What the slicer was last told.
    pub params: SliceParams,
    /// In reading order when sliced. An edit leaves every slice at its place in the list.
    pub slices: Vec<Slice>,
    /// The regions the slicer left out as too small to be frames.
    pub ignored: Vec<Rect>,
    /// The selected slices by their place in `slices`, smallest first.
    pub selection: Vec<usize>,
    /// The part of the sheet, or of the frame shown in its place, whose pixels the last edit changed and so must
    /// be drawn again; empty when the edit changed no pixel.
    pub dirty: Rect,
    /// The frames made of the sheet, in the order they were made. A frame has pixels of its own: what becomes
    /// of the slice it was made from is no concern of its.
    pub frames: Vec<Frame>,
    /// The animations made of the frames, in the order they were made. Each moment of one shows a frame by its
    /// place among them: a frame taken away takes its moments with it.
    pub animations: Vec<Animation>,
    /// The colours of the sheet, or of the frames, kept to a number, once they were extracted.
    pub palette: Option<Palette>,
    /// Whether the frames show the palette's colours alone: whatever is written in a frame shows whole, in the
    /// colour of the palette nearest to the one written.
    pub indexed: bool,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// How many pixels the steps to undo keep.
    undo_bytes: usize,
    /// How many pixels the steps to undo may keep at most.
    undo_budget: usize,
    /// The step under way: how everything stood when it began, until it turns out whether the step changed
    /// anything.
    pending: Option<Pending>,
    /// Where the document stood in its steps when it was last noted as saved; see [`Self::unsaved`].
    saved: u64,
    /// The number of the last step let go from under those to undo; none, while none was let go. The steps still
    /// there run on from it without a gap.
    below: u64,
    /// How many steps have been made: the next takes the number after, and no two steps share one.
    made: u64,
    /// The box of key colour of each slice, counted from the slice's corner, once asked for.
    key_boxes: RefCell<Vec<Option<Option<Rect>>>>,
}

/// How the slices stood at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    background: Background,
    params: SliceParams,
    slices: Vec<Slice>,
    ignored: Vec<Rect>,
    selection: Vec<usize>,
    /// Whether the frames showed the palette's colours alone.
    indexed: bool,
}

/// What one step changed, to be put back when the step is undone and taken again when it is redone.
#[derive(Debug)]
enum Change {
    /// How the slices stood and how the sheet was read.
    Table(Snapshot),
    /// Blocks of a layer of a frame, and what stood in each.
    Pixels {
        frame: usize,
        layer: usize,
        blocks: Vec<Block>,
    },
    /// A frame the step made, changed or took away: what stood at `index` before it and what stands after,
    /// one of them nothing. The same change read the other way round takes the step again.
    Frame {
        index: usize,
        before: Option<Box<Frame>>,
        after: Option<Box<Frame>>,
    },
    /// What a frame was called.
    Name {
        frame: usize,
        before: String,
    },
    /// Layers put in at one place of a frame, taken out of it or changed there: what stood at `at` before and
    /// what stands after, one of them nothing. The layers after them move a place each way. The same change read
    /// the other way round takes the step again. Only the layers that moved are kept, never the whole frame.
    Layers {
        frame: usize,
        at: usize,
        before: Vec<Layer>,
        after: Vec<Layer>,
    },
    /// What a layer of a frame was called.
    LayerName {
        frame: usize,
        layer: usize,
        before: Option<String>,
    },
    /// How the animations stood. Only names, places and times, so the whole of them is kept.
    Animations(Vec<Animation>),
}

impl Change {
    /// Whether it is of the pixels or the layers of the frame at `frame`, whose place among the frames it does
    /// not move.
    fn is_of_frame(&self, frame: usize) -> bool {
        match self {
            Change::Pixels { frame: at, .. }
            | Change::Layers { frame: at, .. }
            | Change::LayerName { frame: at, .. }
            | Change::Name { frame: at, .. } => *at == frame,
            Change::Frame { .. } | Change::Table(_) | Change::Animations(_) => false,
        }
    }
}

/// A block of a layer's pixels as they stood: BGRA, a row at a time, at (`x`, `y`) of the frame.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Block {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    before: Vec<u8>,
}

impl Block {
    fn rect(&self) -> Rect {
        Rect::new(self.x, self.y, self.w, self.h)
    }

    fn bytes(&self) -> usize {
        self.before.len()
    }
}

/// One step: everything it changed.
#[derive(Debug)]
struct Step {
    /// A number no other step has. It stays with the step from one stack to the other, so that a document can
    /// tell whether the step on top is the one it had when it was saved.
    number: u64,
    changes: Vec<Change>,
}

impl Step {
    /// The pixels it keeps.
    fn bytes(&self) -> usize {
        self.changes
            .iter()
            .map(|change| match change {
                Change::Table(_) | Change::Name { .. } | Change::LayerName { .. } | Change::Animations(_) => 0,
                Change::Pixels { blocks, .. } => blocks.iter().map(Block::bytes).sum(),
                Change::Layers { before, after, .. } => [before.as_slice(), after.as_slice()]
                    .into_iter()
                    .flatten()
                    .map(|layer| layer.bgra.len())
                    .sum(),
                Change::Frame { before, after, .. } => [before.as_deref(), after.as_deref()]
                    .into_iter()
                    .flatten()
                    .map(|frame| frame.layers.iter().map(|layer| layer.bgra.len()).sum::<usize>())
                    .sum(),
            })
            .sum()
    }
}

/// The step under way: how the slices stood when it began, and what it has changed since.
struct Pending {
    table: Snapshot,
    /// Each frame it made, changed or took away as a whole: where, what stood there, and whether it went.
    frames: Vec<FrameChange>,
    /// Each frame whose name it changed, and what it was called.
    names: Vec<(usize, String)>,
    /// Each layer it wrote pixels in and has not noted among `ordered` yet.
    touches: Vec<Touch>,
    /// The pixels it wrote, the layers it put in, took out, changed or moved, and what it called them, each as it
    /// happened: the pixels of a frame are noted here before anything else is done to the frame's layers, so that
    /// every place in here is a place that stood when it was noted, and the step is undone from the end.
    ordered: Vec<Change>,
    /// How the animations stood when it began.
    animations: Vec<Animation>,
}

impl Pending {
    /// The note of the layer `layer` of the frame `frame`, a `w x h` frame, kept for the step; made when there is
    /// none. `None` when the step keeps the frame whole, which needs no blocks of it.
    fn touch(&mut self, frame: usize, layer: usize, w: i32, h: i32) -> Option<&mut Touch> {
        if self.frames.iter().any(|kept: &FrameChange| kept.index == frame) {
            return None;
        }
        if let Some(at) = self
            .touches
            .iter()
            .position(|touch| touch.frame == frame && touch.layer == layer)
        {
            return Some(&mut self.touches[at]);
        }
        self.touches.push(Touch::new(frame, layer, w, h));
        Some(self.touches.last_mut().expect("pushed just above"))
    }

    /// Whether anything the step touched no longer stands as it did.
    fn changed(&self, document: &Document) -> bool {
        self.table.no_longer_stands(document)
            || !self.frames.is_empty()
            || self.names.iter().any(|&(frame, ref before)| {
                document
                    .frames
                    .get(frame)
                    .is_none_or(|frame| frame.name != *before)
            })
            || self.touches.iter().any(|touch| {
                document
                    .frames
                    .get(touch.frame)
                    .and_then(|frame| frame.layers.get(touch.layer))
                    .is_some_and(|layer| {
                        touch.kept().any(|block| {
                            read(&layer.bgra, touch.w, block.rect()) != block.before
                        })
                    })
            })
            || self.ordered.iter().any(|change| match change {
                Change::Pixels { frame, layer, blocks } => document
                    .frames
                    .get(*frame)
                    .is_some_and(|frame| {
                        frame
                            .layers
                            .get(*layer)
                            .is_some_and(|layer| blocks.iter().any(|block| read(&layer.bgra, frame.w, block.rect()) != block.before))
                    }),
                // The layers the step left there are still the ones it left, and not what stood before.
                Change::Layers { frame, at, before, after } => before != after
                    && document
                        .frames
                        .get(*frame)
                        .is_some_and(|frame| frame.layers.get(*at..).is_some_and(|stand| stand.len() >= after.len() && &stand[..after.len()] == after.as_slice())),
                Change::LayerName { frame, layer, before } => document
                    .frames
                    .get(*frame)
                    .and_then(|frame| frame.layers.get(*layer))
                    .is_some_and(|layer| layer.name != *before),
                _ => false,
            })
            || self.animations != document.animations
    }
}

/// A frame the step under way made, changed or took away as a whole: what stood there, and whether it went.
struct FrameChange {
    index: usize,
    before: Option<Box<Frame>>,
    removed: bool,
}

/// A layer the step under way wrote pixels in: what stood in each block of it that it wrote in.
struct Touch {
    frame: usize,
    layer: usize,
    /// How large the layer is.
    w: i32,
    h: i32,
    /// Blocks across.
    cols: i32,
    /// What stood in a block, by its place: the row of blocks times `cols`, and the column.
    blocks: Vec<Option<Vec<u8>>>,
}

impl Touch {
    fn new(frame: usize, layer: usize, w: i32, h: i32) -> Self {
        let cols = (w + BLOCK - 1) / BLOCK;
        Self {
            frame,
            layer,
            w,
            h,
            cols,
            blocks: vec![None; (cols * ((h + BLOCK - 1) / BLOCK)) as usize],
        }
    }

    /// The block holding (`x`, `y`), cut to the layer at its right and lower edges.
    fn block(&self, x: i32, y: i32) -> Rect {
        Rect::new(
            x.div_euclid(BLOCK) * BLOCK,
            y.div_euclid(BLOCK) * BLOCK,
            BLOCK,
            BLOCK,
        )
        .clip_to(Rect::new(0, 0, self.w, self.h))
    }

    /// Keeps what stands in the block holding (`x`, `y`) of the `w`-pixel-wide `pixels`, unless it is kept.
    fn keep(&mut self, x: i32, y: i32, pixels: &[u8]) {
        let column = x.div_euclid(BLOCK);
        let at = (y.div_euclid(BLOCK) * self.cols + column) as usize;
        if self.blocks[at].is_none() {
            self.blocks[at] = Some(read(pixels, self.w, self.block(x, y)));
        }
    }

    /// Where the block at `at` of the kept blocks lies.
    fn place(&self, at: usize) -> Rect {
        let at = at as i32;
        Rect::new(
            (at % self.cols) * BLOCK,
            (at / self.cols) * BLOCK,
            BLOCK,
            BLOCK,
        )
        .clip_to(Rect::new(0, 0, self.w, self.h))
    }

    /// The blocks kept, with what stood in each.
    fn kept(&self) -> impl Iterator<Item = Block> + '_ {
        self.blocks.iter().enumerate().filter_map(|(at, before)| {
            before.as_ref().map(|before| {
                let rect = self.place(at);
                Block {
                    x: rect.x,
                    y: rect.y,
                    w: rect.w,
                    h: rect.h,
                    before: before.clone(),
                }
            })
        })
    }

    /// Where each block kept lies.
    fn kept_at(&self) -> impl Iterator<Item = Rect> + '_ {
        (0..self.blocks.len()).filter_map(|at| self.blocks[at].is_some().then(|| self.place(at)))
    }

    /// The box around the blocks kept; empty when there are none.
    fn covered(&self) -> Rect {
        (0..self.blocks.len())
            .filter_map(|at| self.blocks[at].is_some().then(|| self.place(at)))
            .reduce(|around, rect| around.union(rect))
            .unwrap_or_default()
    }

    /// What the step keeps of the pixels written in this layer, over what the layer of `frame` stands now; `None`
    /// when nothing written in it is different from before.
    fn noted(&self, frame: &Frame) -> Option<Change> {
        let layer = frame.layers.get(self.layer)?;
        let blocks: Vec<Block> = self
            .kept()
            .filter(|block| read(&layer.bgra, self.w, block.rect()) != block.before)
            .collect();
        (!blocks.is_empty()).then_some(Change::Pixels {
            frame: self.frame,
            layer: self.layer,
            blocks,
        })
    }
}

/// A number no frame has had, for one whose pixels or size changed.
fn fresh_version() -> u64 {
    VERSIONS.fetch_add(1, Ordering::Relaxed) + 1
}

/// The pixels of `rect` of a `w`-pixel-wide image: BGRA, a row at a time.
fn read(pixels: &[u8], w: i32, rect: Rect) -> Vec<u8> {
    let mut out = Vec::with_capacity((rect.area() * 4) as usize);
    for y in rect.y..rect.bottom() {
        let from = ((y * w + rect.x) * 4) as usize;
        out.extend_from_slice(&pixels[from..from + (rect.w * 4) as usize]);
    }
    out
}

/// Puts `what`, the pixels of `rect` of a `w`-pixel-wide image, back over it.
fn write(pixels: &mut [u8], w: i32, rect: Rect, what: &[u8]) {
    for (y, row) in (rect.y..rect.bottom()).zip(what.chunks_exact((rect.w * 4) as usize)) {
        let to = ((y * w + rect.x) * 4) as usize;
        pixels[to..to + row.len()].copy_from_slice(row);
    }
}

/// A layer's pixels as an edit of them sees: what it sets is kept for the step under way, block by block.
pub struct Edit<'a> {
    w: i32,
    h: i32,
    bgra: &'a mut [u8],
    touch: Option<&'a mut Touch>,
}

impl Surface for Edit<'_> {
    fn size(&self) -> (i32, i32) {
        (self.w, self.h)
    }

    fn get(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if !Rect::new(0, 0, self.w, self.h).contains(x, y) {
            return None;
        }
        let at = ((y * self.w + x) * 4) as usize;
        Some([
            self.bgra[at],
            self.bgra[at + 1],
            self.bgra[at + 2],
            self.bgra[at + 3],
        ])
    }

    fn set(&mut self, x: i32, y: i32, bgra: [u8; 4]) {
        if !Rect::new(0, 0, self.w, self.h).contains(x, y) {
            return;
        }
        if let Some(touch) = self.touch.as_deref_mut() {
            touch.keep(x, y, self.bgra);
        }
        let at = ((y * self.w + x) * 4) as usize;
        self.bgra[at..at + 4].copy_from_slice(&bgra);
    }
}

impl Document {
    /// A document with no sheet, no slices and no frames, until a sheet is opened.
    pub fn empty() -> Self {
        Self::new(
            Arc::new(SheetImage::new(0, 0)),
            Background {
                sheet: Colour([0; 4]),
                key: None,
                tolerance: 0,
            },
            SliceParams::default(),
            SliceRun::default(),
        )
    }

    /// The document of a sheet that was sliced into `run` by `background` and `params`.
    pub fn new(
        source: Arc<SheetImage>,
        background: Background,
        params: SliceParams,
        run: SliceRun,
    ) -> Self {
        let dirty = source.rect();
        Self {
            source,
            background,
            params,
            slices: run.slices,
            ignored: run.ignored,
            selection: Vec::new(),
            dirty,
            frames: Vec::new(),
            animations: Vec::new(),
            palette: None,
            indexed: false,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_bytes: 0,
            undo_budget: UNDO_BYTES,
            pending: None,
            saved: 0,
            below: 0,
            made: 0,
            key_boxes: RefCell::new(Vec::new()),
        }
    }

    /// The document of a sheet cut by `background` and `params`.
    pub fn sliced(
        source: Arc<SheetImage>,
        background: Background,
        params: SliceParams,
    ) -> Result<Self> {
        let run = slicer::run(&source, &background, &params)?;
        Ok(Self::new(source, background, params, run))
    }

    /// The document a project file holds, as it stood when the file was written: the sheet, how it is read and
    /// cut, its slices and which are selected, the frames with their layers, the animations, the palette and
    /// the indexed mode. Nothing to undo, and nothing unsaved.
    pub(crate) fn restored(
        source: Arc<SheetImage>,
        background: Background,
        params: SliceParams,
        run: SliceRun,
        selection: Vec<usize>,
        frames: Vec<Frame>,
        animations: Vec<Animation>,
        palette: Option<Palette>,
        indexed: bool,
    ) -> Self {
        let mut document = Self::new(source, background, params, run);
        document.selection = selection;
        for mut frame in frames {
            frame.version = fresh_version();
            document.frames.push(frame);
        }
        document.animations = animations;
        document.palette = palette;
        document.indexed = indexed;
        document
    }

    /// Ends the step under way, keeping it among those to undo when it changed anything. A step goes on until
    /// the next begins, so that many edits are one step; this makes what stands now one step's work, as a file
    /// written of it would hold, and nothing more.
    pub fn settle(&mut self) {
        self.close();
    }

    /// Notes that the document stands as its file holds it. A document stands so when it is made, and again
    /// when every step made since is undone.
    pub fn saved(&mut self) {
        let standing = self.standing();
        self.saved_at(standing);
    }

    /// Notes that the document stood as its file holds it at `standing`, a place [`Self::standing`] gave: for
    /// a file written of it since, while other steps were made.
    pub fn saved_at(&mut self, standing: u64) {
        self.saved = standing;
    }

    /// Whether anything stands otherwise than when the document was last noted as saved: the steps come to
    /// another place than they did, or one is under way and has changed something.
    pub fn unsaved(&self) -> bool {
        self.standing() != self.saved
            || self
                .pending
                .as_ref()
                .is_some_and(|pending| pending.changed(self))
    }

    /// Where the document stands in its steps: the number of the last one still to undo, or of the last one let
    /// go when none is left, or of none at all. Another place is another state of the document, unless a step is
    /// under way; see [`Self::unsaved`].
    pub fn standing(&self) -> u64 {
        self.undo.last().map_or(self.below, |step| step.number)
    }

    /// Starts a step: whatever changes until the next step begins is undone together, back to how everything is now.
    pub fn checkpoint(&mut self) {
        self.close();
        self.pending = Some(Pending {
            table: Snapshot::of(self),
            frames: Vec::new(),
            names: Vec::new(),
            touches: Vec::new(),
            ordered: Vec::new(),
            animations: self.animations.clone(),
        });
    }

    /// Puts the step under way among those to undo, if it changed anything, and leaves nothing to bring back.
    fn close(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Pending {
            table,
            frames,
            names,
            touches,
            mut ordered,
            animations,
        } = pending;
        let mut changes = Vec::new();
        if table.no_longer_stands(self) {
            changes.push(Change::Table(table));
        }
        // A frame the step kept whole counts as changed: what stands there now is the other side of it.
        for FrameChange {
            index,
            before,
            removed,
        } in frames
        {
            let after = if removed {
                None
            } else {
                self.frames.get(index).cloned().map(Box::new)
            };
            changes.push(Change::Frame {
                index,
                before,
                after,
            });
        }
        for (frame, before) in names {
            changes.push(Change::Name { frame, before });
        }
        if animations != self.animations {
            changes.push(Change::Animations(animations));
        }
        // Of the blocks the step wrote in last, only those it left different from before are a change, and they
        // come after everything it noted as it went.
        for touch in touches {
            if let Some(frame) = self.frames.get(touch.frame)
                && let Some(change) = touch.noted(frame)
            {
                ordered.push(change);
            }
        }
        changes.extend(ordered);
        // A step that changed nothing leaves what there is to bring back.
        if changes.is_empty() {
            return;
        }
        self.made += 1;
        if self.keep(Step {
            number: self.made,
            changes,
        }) {
            self.redo.clear();
        }
    }

    /// Puts `step` among those to undo, letting the oldest go while there are too many or they keep too much.
    /// Whether it was one, a step that changed nothing being none.
    fn keep(&mut self, step: Step) -> bool {
        if step.changes.is_empty() {
            return false;
        }
        self.undo_bytes += step.bytes();
        self.undo.push(step);
        while self.undo.len() > 1
            && (self.undo.len() > UNDO_STEPS || self.undo_bytes > self.undo_budget)
        {
            self.undo_bytes -= self.undo[0].bytes();
            self.below = self.undo.remove(0).number;
        }
        true
    }

    /// Takes back the last step that changed something. Whether there was one.
    pub fn undo(&mut self) -> bool {
        self.close();
        let Some(step) = self.undo.pop() else {
            return false;
        };
        self.undo_bytes -= step.bytes();
        let back = self.apply(step, true);
        self.redo.push(back);
        true
    }

    /// Brings back a step that was taken back. Whether there was one.
    pub fn redo(&mut self) -> bool {
        self.close();
        let Some(step) = self.redo.pop() else {
            return false;
        };
        let forth = self.apply(step, false);
        self.keep(forth);
        true
    }

    /// Carries out `step`, backwards to undo it or forwards to take it again, and says what that changed: the
    /// step the other way.
    ///
    /// The changes are carried out by kind, each in the order it was noted: first the pixels of the layers, the
    /// layers put in and taken and their names, whose places are where they stand now, from the last noted when the
    /// step is undone, since each of them moves the place of those after it; then the frames made and taken, in
    /// their order when the step is taken again and backwards when it is undone; then the slices and the
    /// animations, which stand apart from the places of the frames. The way back is noted in the same order, so
    /// that it reads the same.
    fn apply(&mut self, step: Step, backwards: bool) -> Step {
        let Step { number, changes } = step;
        let (mut back, mut back_frames, mut back_apart) = (Vec::new(), Vec::new(), Vec::new());
        let mut dirty = Rect::default();
        let mut whole = false;
        let (mut pixels, mut frames, mut apart) = (Vec::new(), Vec::new(), Vec::new());
        for change in changes {
            match change {
                Change::Pixels { .. }
                | Change::Name { .. }
                | Change::Layers { .. }
                | Change::LayerName { .. } => pixels.push(change),
                Change::Frame { .. } => frames.push(change),
                Change::Table(_) | Change::Animations(_) => apart.push(change),
            }
        }
        if backwards {
            frames.reverse();
            pixels.reverse();
        }
        for change in pixels.into_iter().chain(frames).chain(apart) {
            match change {
                Change::Table(before) => {
                    back_apart.push(Change::Table(Snapshot::of(self)));
                    self.restore(before);
                    whole = true;
                }
                Change::Pixels { frame, layer, blocks } => {
                    let Some(frame_now) = self.frames.get_mut(frame) else {
                        continue;
                    };
                    let w = frame_now.w;
                    let Some(pixels) = frame_now.layers.get_mut(layer) else {
                        continue;
                    };
                    // The same blocks, with what stands now: the way back is the way forward seen from there.
                    let mut now = Vec::with_capacity(blocks.len());
                    for block in blocks {
                        let rect = block.rect();
                        now.push(Block {
                            x: block.x,
                            y: block.y,
                            w: block.w,
                            h: block.h,
                            before: read(&pixels.bgra, w, rect),
                        });
                        write(&mut pixels.bgra, w, rect, &block.before);
                        dirty = dirty.union(rect);
                    }
                    self.frames[frame].version = fresh_version();
                    back.push(Change::Pixels {
                        frame,
                        layer,
                        blocks: now,
                    });
                }
                Change::Layers {
                    frame,
                    at,
                    before,
                    after,
                } => {
                    let Some(frame_now) = self.frames.get_mut(frame) else {
                        continue;
                    };
                    // The step turned `before` into `after`; this takes it the other way: what stands there is
                    // the one it left, and the other goes in its place. The layers after them move a place each
                    // way, as they did for the step.
                    let (put, stood) = if backwards {
                        (before, after.len())
                    } else {
                        (after, before.len())
                    };
                    let end = at + stood;
                    if at > frame_now.layers.len() || end > frame_now.layers.len() {
                        continue;
                    }
                    let now = put.clone();
                    let was: Vec<Layer> = frame_now.layers.splice(at..end, put).collect();
                    frame_now.version = fresh_version();
                    dirty = dirty.union(frame_now.rect());
                    // What stood and what stands: the step the other way round.
                    let (before, after) = if backwards { (now, was) } else { (was, now) };
                    back.push(Change::Layers {
                        frame,
                        at,
                        before,
                        after,
                    });
                }
                Change::LayerName {
                    frame,
                    layer,
                    before,
                } => {
                    if let Some(named) = self
                        .frames
                        .get_mut(frame)
                        .and_then(|frame| frame.layers.get_mut(layer))
                    {
                        back.push(Change::LayerName {
                            frame,
                            layer,
                            before: std::mem::replace(&mut named.name, before),
                        });
                    }
                }
                Change::Frame {
                    index,
                    before,
                    after,
                } => {
                    // The step took the frame from `before` to `after`; this takes it the other way.
                    let (put, stood) = if backwards {
                        (before, after)
                    } else {
                        (after, before)
                    };
                    // What takes the place of what stood, and what stood: the step the other way round.
                    let (now, was) = match (put, stood) {
                        // The frame was made, or taken away: it goes, or comes back.
                        (None, Some(_)) if index < self.frames.len() => {
                            let gone = self.frames.remove(index);
                            dirty = dirty.union(gone.rect());
                            (None, Some(gone))
                        }
                        (Some(put), None) if index <= self.frames.len() => {
                            self.frames.insert(index, *put);
                            self.frames[index].version = fresh_version();
                            dirty = dirty.union(self.frames[index].rect());
                            (Some(self.frames[index].clone()), None)
                        }
                        // The frame was changed: what it was goes back over what it is.
                        (Some(put), Some(_)) if index < self.frames.len() => {
                            let was = std::mem::replace(&mut self.frames[index], *put);
                            self.frames[index].version = fresh_version();
                            // What stood and what stands: they may not be one size.
                            dirty = dirty.union(was.rect()).union(self.frames[index].rect());
                            (Some(self.frames[index].clone()), Some(was))
                        }
                        _ => continue,
                    };
                    // The step the other way round reads from what stood to what takes its place, or the
                    // reverse when the step was just taken again.
                    let (before, after) = if backwards {
                        (now, was)
                    } else {
                        (was, now)
                    };
                    back_frames.push(Change::Frame {
                        index,
                        before: before.map(Box::new),
                        after: after.map(Box::new),
                    });
                }
                Change::Name { frame, before } => {
                    if let Some(frame_now) = self.frames.get_mut(frame) {
                        back.push(Change::Name {
                            frame,
                            before: std::mem::replace(&mut frame_now.name, before),
                        });
                    }
                }
                // What stands now is the other side of it. The frames its moments name are put back by the step's
                // own list of them, in the same pass.
                Change::Animations(before) => {
                    back_apart.push(Change::Animations(std::mem::replace(
                        &mut self.animations, before,
                    )));
                }
            }
        }
        // Undone, the frames went from the last made to the first, and the pixels and the layers from the last
        // noted to the first. The way back is read from the first.
        if backwards {
            back.reverse();
            back_frames.reverse();
        }
        back.extend(back_frames);
        back.extend(back_apart);
        if whole {
            self.whole();
        } else {
            self.dirty = dirty;
        }
        // The way back is the same step, read the other way, and keeps its number.
        Step {
            number,
            changes: back,
        }
    }

    /// Whether a step is there to take back, counting the one under way.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() || self.pending.as_ref().is_some_and(|pending| pending.changed(self))
    }

    /// Whether a step is there to bring back.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn restore(&mut self, snapshot: Snapshot) {
        let Snapshot {
            background,
            params,
            slices,
            ignored,
            selection,
            indexed,
        } = snapshot;
        self.background = background;
        self.params = params;
        self.slices = slices;
        self.ignored = ignored;
        self.selection = selection;
        self.indexed = indexed;
        self.whole();
    }

    /// Notes that every pixel of the sheet may have changed.
    fn whole(&mut self) -> Rect {
        self.key_boxes.borrow_mut().clear();
        self.dirty = self.source.rect();
        self.dirty
    }

    /// Notes for the step under way that the frame at `index` is about to change as a whole or to go: what
    /// stands there is kept, whole. Pixels of it the step wrote, and the layers it put in, took or renamed, count
    /// as it stood before the step.
    fn frame_changing(&mut self, index: usize) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        if pending.frames.iter().any(|kept| kept.index == index) {
            return;
        }
        let mut before = self.frames.get(index).cloned();
        if let Some(before) = before.as_mut() {
            for touch in pending.touches.iter().filter(|touch| touch.frame == index) {
                let Some(layer) = before.layers.get_mut(touch.layer) else {
                    continue;
                };
                for block in touch.kept() {
                    write(&mut layer.bgra, before.w, block.rect(), &block.before);
                }
            }
            // What was noted of the frame's layers as the step went is taken back on the copy, from the last, so
            // that the copy is the frame as it stood when the step began.
            for change in pending.ordered.iter().rev() {
                match change {
                    Change::Pixels {
                        frame,
                        layer,
                        blocks,
                    } if *frame == index => {
                        if let Some(layer) = before.layers.get_mut(*layer) {
                            for block in blocks {
                                write(&mut layer.bgra, before.w, block.rect(), &block.before);
                            }
                        }
                    }
                    Change::Layers {
                        frame,
                        at,
                        before: stood,
                        after,
                    } if *frame == index => {
                        let end = (*at + after.len()).min(before.layers.len());
                        if *at <= end {
                            before.layers.splice(*at..end, stood.clone());
                        }
                    }
                    Change::LayerName {
                        frame,
                        layer,
                        before: name,
                    } if *frame == index => {
                        if let Some(layer) = before.layers.get_mut(*layer) {
                            layer.name = name.clone();
                        }
                    }
                    _ => {}
                }
            }
        }
        pending.touches.retain(|touch| touch.frame != index);
        pending
            .ordered
            .retain(|change| !change.is_of_frame(index));
        pending.frames.push(FrameChange {
            index,
            before: before.map(Box::new),
            removed: false,
        });
    }

    /// Notes for the step under way that the frame at `index` is about to be taken away. One the step made
    /// itself leaves nothing to undo.
    fn frame_leaving(&mut self, index: usize) {
        self.frame_changing(index);
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let at = pending
            .frames
            .iter()
            .position(|kept| kept.index == index)
            .expect("noted just above");
        if pending.frames[at].before.is_none() {
            pending.frames.swap_remove(at);
        } else {
            pending.frames[at].removed = true;
        }
    }

    /// Lends the top layer of the frame at `index` to `edit`. What it sets belongs to the step under way, the
    /// frame's number says it is not the frame it was, and `dirty` says where.
    ///
    /// The part of the frame it wrote in; empty when there is no such frame or it wrote nothing.
    fn edit(&mut self, index: usize, edit: impl FnOnce(&mut Edit<'_>)) -> Rect {
        let top = self.frames.get(index).map_or(0, |frame| frame.layers.len().saturating_sub(1));
        self.edit_layer(index, top, edit)
    }

    /// Lends the layer at `layer` of the frame at `index` to `edit`, as [`Self::edit`] lends the top one. In the
    /// indexed mode what was written shows the palette's colours, as there.
    pub fn edit_layer(&mut self, index: usize, layer: usize, edit: impl FnOnce(&mut Edit<'_>)) -> Rect {
        let Document {
            frames,
            pending,
            dirty,
            palette,
            indexed,
            ..
        } = self;
        let Some(frame) = frames.get_mut(index) else {
            *dirty = Rect::default();
            return Rect::default();
        };
        let (w, h) = (frame.w, frame.h);
        if frame.layers.get(layer).is_none() {
            *dirty = Rect::default();
            return Rect::default();
        }
        let touched = pending.as_mut().and_then(|pending| pending.touch(index, layer, w, h));
        let mut edit_of = Edit {
            w,
            h,
            bgra: &mut frame.layers[layer].bgra,
            touch: touched,
        };
        edit(&mut edit_of);
        // The layer is let go of here, for the frame's number to be set.
        let Edit { touch, .. } = edit_of;
        let touched = touch.as_ref().map_or(Rect::default(), |touch| touch.covered());
        // In the indexed mode what was written shows the palette's colours: the blocks the step keeps, since they
        // are what it can put back; where it keeps the frame whole, or there is no step, the whole frame.
        let kept: Option<Vec<Rect>> = touch.as_ref().map(|touch| touch.kept_at().collect());
        *dirty = touched;
        if !touched.is_empty() {
            frame.version = fresh_version();
        }
        if *indexed && let Some(palette) = palette.as_ref() {
            let mut edit_of = Edit {
                w,
                h,
                bgra: &mut frame.layers[layer].bgra,
                touch: None,
            };
            match kept {
                Some(rects) => {
                    for rect in rects {
                        palette::snap(&mut edit_of, rect, palette);
                    }
                }
                None => {
                    palette::snap(&mut edit_of, Rect::new(0, 0, w, h), palette);
                }
            }
        }
        touched
    }

    /// Notes among the step's changes, in their order, the pixels the step wrote so far in the frame at `index`:
    /// what is noted of the frame next stands after them. Nothing is noted while there is no step under way.
    fn flush(&mut self, index: usize) {
        let Document {
            frames,
            pending,
            ..
        } = self;
        let Some(pending) = pending.as_mut() else {
            return;
        };
        let (mine, rest): (Vec<Touch>, Vec<Touch>) =
            std::mem::take(&mut pending.touches).into_iter().partition(|touch| touch.frame == index);
        pending.touches = rest;
        let Some(frame) = frames.get(index) else {
            return;
        };
        for touch in mine {
            if let Some(change) = touch.noted(frame) {
                pending.ordered.push(change);
            }
        }
    }

    /// Puts `after` in place of the `before` layers at `at` of the frame at `index`, as one step's work: the
    /// layers that were there are said back. `None` when there is no such frame or no such layers there.
    fn splice(&mut self, index: usize, at: usize, before: usize, after: Vec<Layer>) -> Option<Vec<Layer>> {
        // The pixels the step wrote in the frame stand at places that move with this: they are noted first.
        self.flush(index);
        let Some(frame) = self.frames.get_mut(index) else {
            self.dirty = Rect::default();
            return None;
        };
        let end = at + before;
        if at > frame.layers.len() || end > frame.layers.len() {
            self.dirty = Rect::default();
            return None;
        }
        let rect = frame.rect();
        let was: Vec<Layer> = frame.layers.splice(at..end, after.clone()).collect();
        frame.version = fresh_version();
        self.dirty = rect;
        if let Some(pending) = self.pending.as_mut() {
            pending.ordered.push(Change::Layers {
                frame: index,
                at,
                before: was.clone(),
                after,
            });
        }
        Some(was)
    }

    /// The slice at `index`, if there is one.
    fn slice(&self, index: usize) -> Result<&Slice> {
        self.slices
            .get(index)
            .context("there is no slice at this place")
    }

    // Settings.

    /// Reads the sheet by `background` from now on. The slices stay until the sheet is cut again.
    pub fn set_background(&mut self, background: Background) -> Rect {
        self.background = background;
        self.whole()
    }

    pub fn set_params(&mut self, params: SliceParams) -> Rect {
        self.params = params;
        self.whole()
    }

    /// The sheet, how it is read and what the slicer was last told: what cutting it again needs, all of it able
    /// to go to another thread.
    pub fn settings(&self) -> (Arc<SheetImage>, Background, SliceParams) {
        (self.source.clone(), self.background, self.params)
    }

    /// Cuts the sheet again by what it is read with now, and forgets the selection.
    ///
    /// The step this belongs to is the one that changed the settings, so no step begins here.
    pub fn reslice(&mut self) -> Result<Rect> {
        let run = slicer::run(&self.source, &self.background, &self.params)?;
        Ok(self.replace(run))
    }

    /// Makes `run` the slices, cutting the sheet again as a background thread cut it, and forgets the selection.
    ///
    /// As with [`Self::reslice`], the step this belongs to is the one that changed the settings.
    pub fn replace(&mut self, run: SliceRun) -> Rect {
        self.slices = run.slices;
        self.ignored = run.ignored;
        self.selection.clear();
        self.whole()
    }

    /// The slice holding the sheet pixel (`x`, `y`), if any: of those holding it, the smallest, since a slice inside
    /// another is the one meant.
    pub fn slice_at(&self, x: i32, y: i32) -> Option<usize> {
        self.slices
            .iter()
            .enumerate()
            .filter(|(_, slice)| slice.rect.contains(x, y))
            .min_by_key(|(_, slice)| {
                (
                    slice.rect.area(),
                    std::cmp::Reverse(slice.rect.x + slice.rect.y),
                )
            })
            .map(|(index, _)| index)
    }

    // Selection.

    pub fn is_selected(&self, index: usize) -> bool {
        self.selection.contains(&index)
    }

    /// Makes the slices at `indices` the selection; a place past the end counts for nothing.
    pub fn select(&mut self, indices: impl IntoIterator<Item = usize>) {
        let mut selection: Vec<usize> = indices
            .into_iter()
            .filter(|&index| index < self.slices.len())
            .collect();
        selection.sort_unstable();
        selection.dedup();
        self.selection = selection;
        self.dirty = Rect::default();
    }

    /// Selects the slice at `index`, or unselects it when it is selected.
    pub fn toggle_selected(&mut self, index: usize) {
        if index >= self.slices.len() {
            return;
        }
        if self.is_selected(index) {
            self.selection.retain(|&selected| selected != index);
        } else {
            self.selection.push(index);
            self.selection.sort_unstable();
        }
        self.dirty = Rect::default();
    }

    /// Selects the slice after the last selected one, round the list, or the one before it. Whether there is any.
    pub fn step_selection(&mut self, forward: bool) -> bool {
        let count = self.slices.len();
        if count == 0 {
            return false;
        }
        let last = self.selection.last().copied();
        let next = match (last, forward) {
            (None, _) => 0,
            (Some(last), true) => (last + 1) % count,
            (Some(last), false) => (last + count - 1) % count,
        };
        self.select([next]);
        true
    }

    /// The rectangle around the selected slices; `None` when none is.
    pub fn selection_bounds(&self) -> Option<Rect> {
        self.selection
            .iter()
            .filter_map(|&index| self.slices.get(index))
            .map(|slice| slice.rect)
            .reduce(|around, rect| around.union(rect))
    }

    // Edits.

    /// Moves the selected slices by (`dx`, `dy`) sheet pixels, as far as the sheet lets them go.
    pub fn move_selection(&mut self, dx: i32, dy: i32) -> Rect {
        let mut dirty = Rect::default();
        for index in self.selection.clone() {
            dirty = dirty.union(self.move_slice(index, dx, dy));
        }
        self.dirty = dirty;
        dirty
    }

    /// Moves the selected slices so that each stands (`dx`, `dy`) from where it stood in `rects`, which are their
    /// rectangles in the order of the selection, as far as the sheet lets them go.
    ///
    /// A drag gives where the pointer is each time, not how far it went, so a slice held at the sheet's edge does
    /// not lag behind the pointer when it comes back.
    pub fn place_selection(&mut self, rects: &[Rect], dx: i32, dy: i32) -> Rect {
        let mut dirty = Rect::default();
        let inside = self.source.rect();
        for (index, from) in self.selection.iter().zip(rects) {
            let Some(slice) = self.slices.get_mut(*index) else {
                continue;
            };
            dirty = dirty.union(slice.rect);
            slice.rect = from.translated(dx, dy).moved_inside(inside);
            dirty = dirty.union(slice.rect);
            if let Some(frame) = self.key_boxes.borrow_mut().get_mut(*index) {
                *frame = None;
            }
        }
        self.dirty = dirty;
        dirty
    }

    /// Moves the slice at `index` by (`dx`, `dy`) sheet pixels, as far as the sheet lets it go.
    pub fn move_slice(&mut self, index: usize, dx: i32, dy: i32) -> Rect {
        let Some(slice) = self.slices.get_mut(index) else {
            self.dirty = Rect::default();
            return Rect::default();
        };
        let before = slice.rect;
        slice.rect = before.translated(dx, dy).moved_inside(self.source.rect());
        // A slice moves over other pixels, and so holds other things.
        if let Some(frame) = self.key_boxes.borrow_mut().get_mut(index) {
            *frame = None;
        }
        self.dirty = before.union(slice.rect);
        self.dirty
    }

    /// Gives the slice at `index` another rectangle; the part of it on the sheet is kept.
    pub fn set_rect(&mut self, index: usize, rect: Rect) -> Result<Rect> {
        let rect = rect.clip_to(self.source.rect());
        if rect.is_empty() {
            bail!("a slice needs a pixel of the sheet");
        }
        let slice = self.slice(index)?;
        let dirty = slice.rect.union(rect);
        self.slices[index].rect = rect;
        self.key_boxes.borrow_mut().clear();
        self.dirty = dirty;
        Ok(dirty)
    }

    /// Adds a slice and selects it; its place in the list.
    pub fn add(&mut self, rect: Rect) -> Result<usize> {
        let rect = rect.clip_to(self.source.rect());
        if rect.is_empty() {
            bail!("a slice needs a pixel of the sheet");
        }
        self.slices.push(Slice::new(rect));
        self.key_boxes.borrow_mut().clear();
        let index = self.slices.len() - 1;
        self.selection = vec![index];
        self.dirty = rect;
        Ok(index)
    }

    /// Takes the selected slices away.
    pub fn delete_selection(&mut self) -> Rect {
        let dirty = self.selection_bounds().unwrap_or_default();
        if !self.selection.is_empty() {
            let gone = self.selection.clone();
            self.remove(&gone);
        }
        self.dirty = dirty;
        dirty
    }

    /// Takes away the slices at `gone`, which must be smallest first.
    fn remove(&mut self, gone: &[usize]) {
        for &index in gone.iter().rev() {
            if index < self.slices.len() {
                self.slices.remove(index);
            }
        }
        let shift = |index: usize| index - gone.iter().filter(|&&gone| gone < index).count();
        self.selection.retain(|index| !gone.contains(index));
        self.selection = self.selection.iter().map(|&index| shift(index)).collect();
        self.key_boxes.borrow_mut().clear();
    }

    /// Cuts the slice at `index` in two along the sheet line `at`: left from right when `vertical`, else top from bottom.
    ///
    /// Both halves are selected afterwards, and a name stays with the first.
    pub fn split(&mut self, index: usize, vertical: bool, at: i32) -> Result<Rect> {
        let rect = self.slice(index)?.rect;
        let (near, far) = if vertical {
            (rect.x, rect.right())
        } else {
            (rect.y, rect.bottom())
        };
        if at <= near || at >= far {
            bail!("the cut does not cross the slice");
        }
        let (first, second) = if vertical {
            (
                Rect::new(rect.x, rect.y, at - rect.x, rect.h),
                Rect::new(at, rect.y, rect.right() - at, rect.h),
            )
        } else {
            (
                Rect::new(rect.x, rect.y, rect.w, at - rect.y),
                Rect::new(rect.x, at, rect.w, rect.bottom() - at),
            )
        };
        self.slices[index].rect = first;
        self.slices.insert(index + 1, Slice::new(second));
        self.key_boxes.borrow_mut().clear();
        self.select([index, index + 1]);
        self.dirty = rect;
        Ok(rect)
    }

    /// Makes the slices at `indices` one slice, around them all, at the first of their places, and selects it.
    pub fn merge(&mut self, indices: &[usize]) -> Result<Rect> {
        let mut indices = indices.to_vec();
        indices.sort_unstable();
        indices.dedup();
        if indices.len() < 2 {
            bail!("merging needs two slices at least");
        }
        let around = indices
            .iter()
            .filter_map(|&index| self.slices.get(index))
            .map(|slice| slice.rect)
            .reduce(|around, rect| around.union(rect))
            .context("there are no slices to merge")?;
        let first = indices[0];
        self.slices[first].rect = around;
        self.remove(&indices[1..]);
        self.select([first]);
        self.key_boxes.borrow_mut().clear();
        self.dirty = around;
        Ok(around)
    }

    /// Splits the slice at `index` where its sprites part, and selects the parts. Whether it came apart.
    pub fn split_by_sprite(&mut self, index: usize) -> Result<bool> {
        let rect = self.slice(index)?.rect;
        let parts = slicer::split_by_sprite(&self.source, &self.background, rect)?;
        if parts.len() < 2 {
            return Ok(false);
        }
        self.slices[index] = Slice::new(parts[0]);
        for (offset, &part) in parts.iter().enumerate().skip(1) {
            self.slices.insert(index + offset, Slice::new(part));
        }
        self.select((0..parts.len()).map(|part| index + part));
        self.key_boxes.borrow_mut().clear();
        self.dirty = rect;
        Ok(true)
    }

    /// Gives the slice at `index` a name of its own, or takes it away when `name` is `None` or blank.
    pub fn rename(&mut self, index: usize, name: Option<String>) -> Result<()> {
        let name = name.filter(|name| !name.trim().is_empty());
        self.slice(index)?;
        self.slices[index].name = name;
        self.dirty = Rect::default();
        Ok(())
    }


    // Frames.

    /// A frame showing what export shows of the slice at `index`, called `name`: a frame made of a slice.
    pub fn frame_from_slice(&self, index: usize, name: String) -> Result<Frame> {
        let rect = self.slice(index)?.rect;
        let picture = export::picture(&self.source, &self.background, rect, self.key_box(index));
        Ok(Frame::from_picture(picture, name)?)
    }

    /// What export shows of the slice at `index`, as a picture on its own: what a frame made of the
    /// slice shows, without making the frame. `None` when there is no such slice.
    pub fn slice_picture(&self, index: usize) -> Option<export::Picture> {
        let rect = self.slices.get(index).map(|slice| slice.rect)?;
        Some(export::picture(&self.source, &self.background, rect, self.key_box(index)))
    }

    /// A frame of the whole sheet as it is, called `name`.
    pub fn frame_from_sheet(&self, name: String) -> Result<Frame> {
        Ok(Frame::from_image(&self.source, name)?)
    }

    /// Adds `frame` after the other frames; its place among them. In the indexed mode the frame shows the
    /// palette's colours from the first.
    pub fn add_frame(&mut self, mut frame: Frame) -> usize {
        if self.indexed && let Some(palette) = self.palette.as_ref() {
            let (w, h, rect) = (frame.w, frame.h, frame.rect());
            if let Some(layer) = frame.layers.last_mut() {
                palette::snap(
                    &mut Edit {
                        w,
                        h,
                        bgra: &mut layer.bgra,
                        touch: None,
                    },
                    rect,
                    palette,
                );
            }
        }
        let index = self.frames.len();
        self.frame_changing(index);
        frame.version = fresh_version();
        self.dirty = Rect::new(0, 0, frame.w, frame.h);
        self.frames.push(frame);
        index
    }

    /// Takes the frame at `index` away. Whether there was one.
    pub fn remove_frame(&mut self, index: usize) -> bool {
        let Some(frame) = self.frames.get(index) else {
            return false;
        };
        let rect = frame.rect();
        self.frame_leaving(index);
        self.frames.remove(index);
        // The moments that showed it go with it, the frames after it come a place nearer, and an animation with
        // no moment left goes too.
        for animation in &mut self.animations {
            animation.moments.retain(|moment| moment.frame != index);
            for moment in &mut animation.moments {
                if moment.frame > index {
                    moment.frame -= 1;
                }
            }
        }
        self.animations.retain(|animation| !animation.moments.is_empty());
        self.dirty = rect;
        true
    }

    /// Calls the frame at `index` `name`, unless that is no name for a file.
    pub fn rename_frame(&mut self, index: usize, name: &str) -> Result<()> {
        let name = name.trim();
        if !export::is_file_name(name) {
            bail!("{name:?} is no name for a file");
        }
        let frame = self
            .frames
            .get_mut(index)
            .context("there is no frame at this place")?;
        if frame.name != name {
            if let Some(pending) = self.pending.as_mut()
                && !pending.names.iter().any(|&(at, _)| at == index)
            {
                pending.names.push((index, frame.name.clone()));
            }
            frame.name = name.to_string();
        }
        self.dirty = Rect::default();
        Ok(())
    }

    /// The frame at `index` as it shows over `region`, clipped to the frame and transparent outside it: what the
    /// canvas draws. Nothing when there is no such frame.
    pub fn composite(&self, index: usize, region: Rect) -> Vec<u8> {
        self.frames
            .get(index)
            .map_or_else(Vec::new, |frame| frame.composite(region))
    }

    /// The frame at `index` as it shows, whole; `None` when there is no such frame.
    pub fn frame_picture(&self, index: usize) -> Option<export::Picture> {
        self.frames.get(index).map(Frame::picture)
    }

    // Layers. The lowest layer of a frame is what the frame was made of; the ones above it are laid over it, a
    // part each. What is kept to undo is the layer that moved, never the whole frame.

    /// The layers of the frame at `index`, the lowest first; empty when there is no such frame.
    pub fn layers(&self, index: usize) -> &[Layer] {
        self.frames.get(index).map_or(&[], |frame| frame.layers.as_slice())
    }

    /// The layer at `at` of the frame at `index`; `None` when there is no such frame or layer.
    pub fn layer(&self, index: usize, at: usize) -> Option<&Layer> {
        self.frames.get(index).and_then(|frame| frame.layers.get(at))
    }

    /// Puts `layer` into the frame at `index` at `at`, the layers from there up moving a place up; `at` past the
    /// top puts it on top. In the indexed mode the layer shows the palette's colours from the first. The place it
    /// took; `None` when there is no such frame.
    pub fn add_layer(&mut self, index: usize, at: usize, mut layer: Layer) -> Option<usize> {
        let frame = self.frames.get(index)?;
        let at = at.min(frame.layers.len());
        if self.indexed && let Some(palette) = self.palette.as_ref() {
            let (w, h) = (frame.w, frame.h);
            palette::snap(
                &mut Edit {
                    w,
                    h,
                    bgra: &mut layer.bgra,
                    touch: None,
                },
                Rect::new(0, 0, w, h),
                palette,
            );
        }
        self.splice(index, at, 0, vec![layer]).map(|_| at)
    }

    /// Takes the layer at `at` out of the frame at `index`. The last layer stays: a frame has one at the least.
    /// Whether there was one to take.
    pub fn remove_layer(&mut self, index: usize, at: usize) -> bool {
        let there = self
            .frames
            .get(index)
            .is_some_and(|frame| frame.layers.len() > 1 && at < frame.layers.len());
        there && self.splice(index, at, 1, Vec::new()).is_some()
    }

    /// Puts `layer`, which must hold as many pixels as the frame, in place of the layer at `at` of the frame at
    /// `index`. In the indexed mode it shows the palette's colours from the first. Whether it did.
    pub fn replace_layer(&mut self, index: usize, at: usize, mut layer: Layer) -> bool {
        let Some(frame) = self.frames.get(index) else {
            self.dirty = Rect::default();
            return false;
        };
        if layer.bgra.len() != (frame.w * frame.h * 4) as usize || at >= frame.layers.len() {
            self.dirty = Rect::default();
            return false;
        }
        if self.indexed && let Some(palette) = self.palette.as_ref() {
            let (w, h) = (frame.w, frame.h);
            palette::snap(
                &mut Edit {
                    w,
                    h,
                    bgra: &mut layer.bgra,
                    touch: None,
                },
                Rect::new(0, 0, w, h),
                palette,
            );
        }
        self.splice(index, at, 1, vec![layer]).is_some()
    }

    /// Carries the layer at `from` of the frame at `index` to stand at `to` among the frame's layers, the layers
    /// between moving a place each way. Whether it moved.
    pub fn move_layer(&mut self, index: usize, from: usize, to: usize) -> bool {
        let Some(frame) = self.frames.get(index) else {
            self.dirty = Rect::default();
            return false;
        };
        if from >= frame.layers.len() {
            self.dirty = Rect::default();
            return false;
        }
        let to = to.min(frame.layers.len() - 1);
        if from == to {
            self.dirty = Rect::default();
            return false;
        }
        let Some(took) = self.splice(index, from, 1, Vec::new()) else {
            return false;
        };
        let [layer] = <Vec<Layer> as TryInto<[Layer; 1]>>::try_into(took).expect("one layer was taken");
        self.splice(index, to, 0, vec![layer]).is_some()
    }

    /// Calls the layer at `at` of the frame at `index` `name`, unless that is no name for a file; `None` calls it
    /// nothing.
    pub fn rename_layer(&mut self, index: usize, at: usize, name: Option<&str>) -> Result<()> {
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        if let Some(name) = name
            && !export::is_file_name(name)
        {
            bail!("{name:?} is no name for a file");
        }
        let layer = self
            .frames
            .get_mut(index)
            .and_then(|frame| frame.layers.get_mut(at))
            .context("there is no layer at this place in the frame")?;
        if layer.name.as_deref() != name {
            if let Some(pending) = self.pending.as_mut() {
                pending.ordered.push(Change::LayerName {
                    frame: index,
                    layer: at,
                    before: layer.name.clone(),
                });
            }
            layer.name = name.map(str::to_owned);
        }
        self.dirty = Rect::default();
        Ok(())
    }

    // Pixels. An edit belongs to the step under way however many times it is called in it, so a stroke is many
    // lines and one step. Off the frame nothing is painted, nor outside `clip` when there is one: the selection.
    // Each says back the part of the frame it wrote in.

    /// Draws a line of `colour` from one pixel of the frame to another, as the pencil and the line tool do.
    pub fn line(
        &mut self,
        frame: usize,
        from: (i32, i32),
        to: (i32, i32),
        colour: Colour,
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::line(edit, from, to, colour.0, clip);
        })
    }

    /// Draws a line of nothing, which shows the canvas through it: the eraser.
    pub fn erase(
        &mut self,
        frame: usize,
        from: (i32, i32),
        to: (i32, i32),
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::line(edit, from, to, paint::CLEAR, clip);
        })
    }

    /// Fills, with `colour`, the pixels of one colour that the pixel `at` of the frame is part of: those joined to
    /// it edge to edge.
    pub fn fill(
        &mut self,
        frame: usize,
        at: (i32, i32),
        colour: Colour,
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::fill(edit, at, colour.0, clip);
        })
    }

    /// Fills, with `colour`, the pixels within `tolerance` of the colour at `at`, each channel from its own,
    /// that are joined to it edge to edge, as the fill tool does with a tolerance.
    pub fn fill_near(
        &mut self,
        frame: usize,
        at: (i32, i32),
        colour: Colour,
        tolerance: u8,
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::fill_within(edit, at, colour.0, tolerance, clip);
        })
    }

    /// Draws a rectangle of `colour` from one corner of `rect` to the other: its four sides, or all of it when
    /// `filled`.
    pub fn rectangle(
        &mut self,
        frame: usize,
        rect: Rect,
        colour: Colour,
        filled: bool,
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::rectangle(edit, rect, colour.0, filled, clip);
        })
    }

    /// Draws the ellipse that fills `rect`: its ring one pixel thick, or all of it when `filled`.
    pub fn ellipse(
        &mut self,
        frame: usize,
        rect: Rect,
        colour: Colour,
        filled: bool,
        clip: Option<Rect>,
    ) -> Rect {
        self.edit(frame, |edit| {
            paint::ellipse(edit, rect, colour.0, filled, clip);
        })
    }

    /// Makes every pixel of `rect` show nothing.
    pub fn clear(&mut self, frame: usize, rect: Rect, clip: Option<Rect>) -> Rect {
        self.edit(frame, |edit| {
            paint::rectangle(edit, rect, paint::CLEAR, true, clip);
        })
    }

    /// Turns the frame over, left from right or top from bottom; only `rect` of it when that is given.
    pub fn flip(&mut self, frame: usize, horizontal: bool, rect: Option<Rect>) -> Rect {
        let Some(whole) = self.frames.get(frame).map(|frame| frame.rect()) else {
            self.dirty = Rect::default();
            return Rect::default();
        };
        let rect = rect.unwrap_or(whole);
        self.edit(frame, |edit| {
            paint::flip(edit, rect, horizontal);
        })
    }

    /// Takes the pixels of `rect` out of the top layer of the frame, leaving nothing there: what the move tool
    /// carries. `None` when no pixel of `rect` lies on the frame.
    pub fn cut(&mut self, frame: usize, rect: Rect) -> Option<Frame> {
        let rect = rect.clip_to(self.frames.get(frame)?.rect());
        if rect.is_empty() {
            return None;
        }
        let mut taken = Vec::with_capacity((rect.area() * 4) as usize);
        self.edit(frame, |edit| {
            for y in rect.y..rect.bottom() {
                for x in rect.x..rect.right() {
                    taken.extend_from_slice(&edit.get(x, y).expect("inside the frame"));
                    edit.set(x, y, paint::CLEAR);
                }
            }
        });
        Frame::from_bgra(rect.w, rect.h, taken, String::new()).ok()
    }

    /// Puts what [`Self::cut`] took, in `from`, into the top layer of the frame with its corner at `at`, over what
    /// stood there; off the frame it is lost.
    pub fn paste(&mut self, frame: usize, from: &Frame, at: (i32, i32)) -> Rect {
        let carried = from.composite(from.rect());
        self.edit(frame, |edit| {
            for y in 0..from.h {
                for x in 0..from.w {
                    let pixel = ((y * from.w + x) * 4) as usize;
                    let Some(bgra) = carried.get(pixel..pixel + 4) else {
                        continue;
                    };
                    edit.set(
                        at.0 + x,
                        at.1 + y,
                        [bgra[0], bgra[1], bgra[2], bgra[3]],
                    );
                }
            }
        })
    }

    /// Turns the frame by `turns` quarter turns clockwise; its sides trade places on an odd turn. The whole frame
    /// as it stands after; nothing when the turns come round whole.
    pub fn rotate(&mut self, frame: usize, turns: i32) -> Rect {
        if turns.rem_euclid(4) == 0 {
            self.dirty = Rect::default();
            return Rect::default();
        }
        let Some(before) = self.frames.get(frame) else {
            self.dirty = Rect::default();
            return Rect::default();
        };
        let mut after = before.rotated(turns);
        after.version = fresh_version();
        self.frame_changing(frame);
        self.dirty = after.rect();
        self.frames[frame] = after;
        self.dirty
    }

    // The palette. What is written in a frame shows the palette's colours while the document is indexed; the
    // palette itself changes no pixel until a frame is taken to it.

    /// The palette of `source`, kept to `limit` colours: what export shows of the slices, one at a time, or what
    /// each frame shows. Nothing in the document stands otherwise.
    pub fn palette_of(&self, source: Source, limit: usize) -> Palette {
        match source {
            // The boxes of key colour are looked for again: this is for a thread of its own, out of the document's reach.
            Source::Sheet => palette::of_sheet(&self.source, &self.background, &self.slices, limit),
            Source::Frames => {
                let shown: Vec<Vec<u8>> = self
                    .frames
                    .iter()
                    .map(|frame| frame.picture().bgra)
                    .collect();
                palette::of_shown(shown.iter().map(Vec::as_slice), limit)
            }
        }
    }

    /// Makes `palette` the palette from now on. In the indexed mode every frame is taken to its colours. How
    /// many pixels changed.
    pub fn set_palette(&mut self, palette: Palette) -> usize {
        self.palette = Some(palette);
        self.dirty = Rect::default();
        if self.indexed {
            self.snap_all()
        } else {
            0
        }
    }

    /// Extracts the palette of `source` and makes it the palette. How many colours it holds.
    pub fn extract_palette(&mut self, source: Source, limit: usize) -> usize {
        let palette = self.palette_of(source, limit);
        let kept = palette.len();
        self.set_palette(palette);
        kept
    }

    /// Whether the frames show the palette's colours alone from now on. Turning it on takes every frame to the
    /// nearest of them, and takes nothing to turn on to without a palette: then it stands as it stood. Whether
    /// it stands as asked.
    pub fn set_indexed(&mut self, on: bool) -> bool {
        if on && self.palette.as_ref().is_none_or(|palette| palette.is_empty()) {
            return false;
        }
        self.indexed = on;
        self.dirty = Rect::default();
        if on {
            self.snap_all();
        }
        true
    }

    /// Takes every frame to the palette's colours. How many pixels changed. The step under way keeps what stood.
    fn snap_all(&mut self) -> usize {
        let Some(palette) = self.palette.clone() else {
            return 0;
        };
        let mut changed = 0;
        let mut dirty = Rect::default();
        for index in 0..self.frames.len() {
            let rect = self.frames[index].rect();
            let touched = self.edit(index, |edit| changed += palette::snap(edit, rect, &palette));
            dirty = dirty.union(touched);
        }
        self.dirty = dirty;
        changed
    }

    // Batch operations. Each is carried out on the top layer of each frame asked for, as the tools draw on, and
    // the step under way keeps what stood.

    /// Carries `batch` out on each of the `frames`, as one step for the caller to have begun; see [`batch::apply`]
    /// for what it does, and for the `clip` it is kept to. How many pixels were set, over them all.
    pub fn batch(&mut self, frames: &[usize], batch: &Batch, clip: Option<Rect>) -> usize {
        let mut set = 0;
        let mut dirty = Rect::default();
        for &index in frames {
            if self.frames.get(index).is_none() {
                continue;
            }
            let touched = self.edit(index, |edit| {
                set += batch::apply(batch, edit, clip);
            });
            dirty = dirty.union(touched);
        }
        self.dirty = dirty;
        set
    }

    /// The frame at `index` as `batch` would leave it, and how many pixels it would set, the document standing as
    /// it does; see [`batch::previewed`]. `None` when there is no such frame.
    pub fn previewed(
        &self,
        index: usize,
        batch: &Batch,
        clip: Option<Rect>,
    ) -> Option<(export::Picture, usize)> {
        let frame = self.frames.get(index)?;
        Some(batch::previewed(
            frame,
            batch,
            clip,
            self.palette.as_ref().filter(|_| self.indexed),
        ))
    }

    // Animations. Each moment of one shows a frame by its place among the frames. An edit of them changes no
    // pixel; what the canvas shows of one follows from what it is asked to show.

    /// Adds `animation` after the other animations, if it is one: it has a moment, and each moment a frame. Its
    /// place among them.
    pub fn add_animation(&mut self, animation: Animation) -> Result<usize> {
        if animation.moments.is_empty() {
            bail!("an animation needs a moment");
        }
        for moment in &animation.moments {
            if self.frames.get(moment.frame).is_none() {
                bail!("there is no frame at place {} for a moment to show", moment.frame);
            }
        }
        self.animations.push(animation);
        self.dirty = Rect::default();
        Ok(self.animations.len() - 1)
    }

    /// Takes the animation at `index` away. Whether there was one.
    pub fn remove_animation(&mut self, index: usize) -> bool {
        if index >= self.animations.len() {
            return false;
        }
        self.animations.remove(index);
        self.dirty = Rect::default();
        true
    }

    /// Calls the animation at `index` `name`, unless that is no name for a file.
    pub fn rename_animation(&mut self, index: usize, name: &str) -> Result<()> {
        let name = name.trim();
        if !export::is_file_name(name) {
            bail!("{name:?} is no name for a file");
        }
        let animation = self.animation_mut(index)?;
        animation.name = name.to_string();
        self.dirty = Rect::default();
        Ok(())
    }

    /// Whether, the last moment of the animation at `index` shown, the first follows.
    pub fn set_repeating(&mut self, index: usize, repeat: bool) -> Result<()> {
        let animation = self.animation_mut(index)?;
        animation.repeat = repeat;
        self.dirty = Rect::default();
        Ok(())
    }

    /// Puts `moment` into the animation at `animation` at place `at`; the moments from there on come after it.
    pub fn insert_moment(
        &mut self,
        animation: usize,
        at: usize,
        moment: Moment,
    ) -> Result<()> {
        let moment = Moment {
            frame: moment.frame,
            ms: animation::checked(moment.ms)?,
            offset: animation::checked_offset(moment.offset.0, moment.offset.1)?,
        };
        if self.frames.get(moment.frame).is_none() {
            bail!("there is no frame at place {} for a moment to show", moment.frame);
        }
        let animation = self.animation_mut(animation)?;
        if at > animation.moments.len() {
            bail!("there is no place {at} in the animation");
        }
        animation.moments.insert(at, moment);
        self.dirty = Rect::default();
        Ok(())
    }

    /// Takes the moment at `at` out of the animation. The last moment of an animation stays: the animation goes
    /// as a whole instead.
    pub fn remove_moment(&mut self, animation: usize, at: usize) -> Result<()> {
        let animation = self.animation_mut(animation)?;
        if animation.moments.len() < 2 {
            bail!("the last moment of an animation stays");
        }
        if at >= animation.moments.len() {
            bail!("there is no moment at place {at}");
        }
        animation.moments.remove(at);
        self.dirty = Rect::default();
        Ok(())
    }

    /// Puts another moment after the one at `at`, showing the same frame for as long.
    pub fn duplicate_moment(&mut self, animation: usize, at: usize) -> Result<()> {
        let moment = *self.animation(animation)?.moments.get(at).context("there is no moment at this place")?;
        self.insert_moment(animation, at + 1, moment)
    }

    /// Takes the moment at `from` out of the animation and puts it back at `to`; the moments in between move one
    /// place to let it past.
    pub fn move_moment(&mut self, animation: usize, from: usize, to: usize) -> Result<()> {
        let animation = self.animation_mut(animation)?;
        if from >= animation.moments.len() || to >= animation.moments.len() {
            bail!("there is no moment at place {from} or at {to}");
        }
        if from != to {
            let moment = animation.moments.remove(from);
            animation.moments.insert(to, moment);
        }
        self.dirty = Rect::default();
        Ok(())
    }

    /// Lets the frame of the moment at `at` of the animation show for `ms`.
    pub fn set_moment_ms(&mut self, animation: usize, at: usize, ms: u32) -> Result<()> {
        let ms = animation::checked(ms)?;
        let moment = self
            .animation_mut(animation)?
            .moments
            .get_mut(at)
            .context("there is no moment at this place")?;
        moment.ms = ms;
        self.dirty = Rect::default();
        Ok(())
    }

    /// Carries the frame of the moment at `at` of the animation (`x`, `y`) from where it would stand with no
    /// offset of its own: right and down, at most [`animation::FARTHEST`] each way. The stage grows to hold it;
    /// no pixel of any frame changes.
    pub fn set_moment_offset(
        &mut self,
        animation: usize,
        at: usize,
        x: i32,
        y: i32,
    ) -> Result<()> {
        let offset = animation::checked_offset(x, y)?;
        let moment = self
            .animation_mut(animation)?
            .moments
            .get_mut(at)
            .context("there is no moment at this place")?;
        moment.offset = offset;
        self.dirty = Rect::default();
        Ok(())
    }

    /// How far the frame of the moment at `at` of the animation is carried from where it would stand with no
    /// offset; `None` when there is no such moment.
    pub fn moment_offset(&self, animation: usize, at: usize) -> Option<(i32, i32)> {
        Some(self.animation(animation).ok()?.moments.get(at)?.offset)
    }

    /// What the moment at `at` of the animation shows on its stage, the whole of it: the frame on show where its
    /// offset puts it, and under it the frames around it as `skin` shows them, each where its own puts it, when
    /// there is a skin.
    pub fn stage(&self, animation: usize, at: usize, skin: Option<Skin>) -> Result<export::Picture> {
        let animation = self.animation(animation)?;
        let stage = animation
            .stage(&self.frames)
            .context("a moment of the animation names a frame that is not there")?;
        let moment = animation
            .moments
            .get(at)
            .context("there is no moment at this place")?;
        // The frames are all there, as the stage was sized.
        let picture = |frame: usize| self.frames[frame].picture();
        let skins: Vec<(export::Picture, (i32, i32), u32)> = skin
            .map(|skin| {
                animation::around(animation.moments.len(), at, skin)
                    .into_iter()
                    .map(|(around, _)| {
                        (
                            picture(animation.moments[around].frame),
                            stage.at[around],
                            u32::from(skin.opacity),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let skins: Vec<(&export::Picture, (i32, i32), u32)> = skins
            .iter()
            .map(|(picture, at, share)| (picture, *at, *share))
            .collect();
        Ok(animation::curtain(
            stage.size,
            &picture(moment.frame),
            stage.at[at],
            &skins,
        ))
    }

    /// The animation at `index`.
    fn animation(&self, index: usize) -> Result<&Animation> {
        self.animations
            .get(index)
            .context("there is no animation at this place")
    }

    fn animation_mut(&mut self, index: usize) -> Result<&mut Animation> {
        self.animations
            .get_mut(index)
            .context("there is no animation at this place")
    }

    // Derived.

    /// The box of key colour inside the slice at `index`, counted from the slice's corner.
    ///
    /// `None` when the sheet has no key colour or the slice holds none of it. The answer is kept until an edit
    /// may have changed it.
    pub fn key_box(&self, index: usize) -> Option<Rect> {
        if self.background.key.is_none() {
            return None;
        }
        let rect = self.slice(index).ok()?.rect;
        let mut key_boxes = self.key_boxes.borrow_mut();
        if key_boxes.len() <= index {
            key_boxes.resize(index + 1, None);
        }
        if let Some(found) = key_boxes[index] {
            return found;
        }
        let found = export::key_box(&self.source, &self.background, rect);
        key_boxes[index] = Some(found);
        found
    }
}


impl Snapshot {
    fn of(document: &Document) -> Self {
        Self {
            background: document.background,
            params: document.params,
            slices: document.slices.clone(),
            ignored: document.ignored.clone(),
            selection: document.selection.clone(),
            indexed: document.indexed,
        }
    }

    /// Whether the document no longer stands as this snapshot, so a step changed something.
    fn no_longer_stands(&self, document: &Document) -> bool {
        self.background != document.background
            || self.params != document.params
            || self.slices != document.slices
            || self.ignored != document.ignored
            || self.selection != document.selection
            || self.indexed != document.indexed
    }
}


#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Change, Document, Layer, Step};
    use crate::{
        SheetImage,
        animation::{Animation, Moment, Skin},
        background::Background,
        colour::Colour,
        export,
        batch::Batch,
        frame::Frame,
        paint,
        palette::{self, Palette, Source},
        rect::Rect,
        slicer::{SliceParams, SliceRun},
        testkit::{self, INK, KEY, PAPER},
    };

    /// The frames of `sheet()`: three in a row and one below the first.
    const FRAMES: [Rect; 4] = [
        Rect::new(3, 3, 10, 8),
        Rect::new(16, 3, 10, 8),
        Rect::new(29, 3, 10, 8),
        Rect::new(3, 14, 10, 8),
    ];

    /// A sheet of paper with a frame of key colour at each of `FRAMES`, a blob of ink in each.
    fn sheet() -> SheetImage {
        let mut image = testkit::sheet(50, 26, PAPER);
        for at in FRAMES {
            testkit::fill(&mut image, at, KEY);
            testkit::fill(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
        }
        image
    }

    /// `sheet()` as a document.
    fn document() -> Document {
        let image = sheet();
        let background = Background::detect(&image).expect("a background");
        Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document")
    }

    /// Where the document's slices lie, in their order.
    fn rects(document: &Document) -> Vec<Rect> {
        document.slices.iter().map(|slice| slice.rect).collect()
    }

    #[test]
    fn a_sheet_starts_sliced_with_nothing_selected_and_nothing_to_undo() {
        let document = document();
        assert_eq!(rects(&document), FRAMES);
        assert!(document.selection.is_empty());
        assert!(document.ignored.is_empty());
        assert_eq!(document.dirty, Rect::new(0, 0, 50, 26), "all of it is new");
        assert!(!document.can_undo());
        assert!(!document.can_redo());
        assert!(!document.unsaved(), "as it stands when made");
    }

    /// A step in the document that moves the first slice one right, or one left when `back`.
    fn step(document: &mut Document, back: bool) {
        document.checkpoint();
        document.move_slice(0, if back { -1 } else { 1 }, 0);
        document.checkpoint();
    }

    #[test]
    fn a_document_is_unsaved_from_the_first_step_until_it_is_saved_or_undone_back() {
        let mut document = document();
        step(&mut document, false);
        assert!(document.unsaved());
        step(&mut document, true);
        assert!(document.unsaved());
        document.undo();
        assert!(document.unsaved(), "one step is still made");
        document.undo();
        assert!(!document.unsaved(), "undone back to how it stood when made");
        document.redo();
        assert!(document.unsaved());
        document.redo();
        document.saved();
        assert!(!document.unsaved(), "saved as it stands");
        // Away from the saved step and back to it, by undoing and bringing it again: saved as before.
        document.undo();
        assert!(document.unsaved());
        document.redo();
        assert!(!document.unsaved(), "back at the step it was saved at");
        // A step under way that has changed something counts, and one that has changed nothing does not.
        document.checkpoint();
        assert!(!document.unsaved());
        document.move_slice(1, 0, 1);
        assert!(document.unsaved(), "a step under way that changed something");
        document.undo();
        assert!(!document.unsaved(), "the step under way taken back");
        // Saved between two steps: only that step's place is the saved one.
        document.undo();
        document.undo();
        step(&mut document, false);
        document.saved();
        assert!(!document.unsaved());
        step(&mut document, false);
        assert!(document.unsaved());
        document.undo();
        assert!(!document.unsaved(), "undone to the step it was saved at, with one to bring back");
    }

    #[test]
    fn letting_the_oldest_steps_go_takes_nothing_from_what_is_saved() {
        // Saved with nothing made: the place it was made in. More steps follow than are kept, so the first
        // ones go; undone as far back as they go, the document stands past where it was saved, and says so.
        let mut document = document();
        document.saved();
        for n in 0..205 {
            step(&mut document, n % 2 == 1);
        }
        assert_eq!(document.undo.len(), 200, "the oldest five were let go");
        assert!(document.unsaved());
        for _ in 0..200 {
            assert!(document.undo());
        }
        assert!(!document.can_undo());
        assert!(document.unsaved(), "not back to where it was saved, though nothing is left to undo");
    }

    #[test]
    fn a_saved_step_let_go_from_under_the_stack_keeps_its_place() {
        // Saved at the top of a stack that is cut back under it afterwards: the saved step itself is let go,
        // and still the place it stood in is known. Undone past every kept step, the document stands where it
        // was saved and says so.
        let mut document = document();
        step(&mut document, false);
        document.saved();
        assert!(!document.unsaved());
        for n in 0..200 {
            step(&mut document, n % 2 == 1);
        }
        assert_eq!(document.undo.first().map(|step| step.number), Some(2), "the saved step is gone");
        for _ in 0..200 {
            document.undo();
        }
        assert!(!document.unsaved(), "undone as far as the kept steps go: where it was saved");
    }

    #[test]
    fn only_a_step_that_changed_something_is_undone() {
        let mut document = document();
        document.checkpoint();
        // Nothing changes in this step.
        document.checkpoint();
        assert!(!document.can_undo());

        document.move_slice(0, 2, 1);
        assert_eq!(document.slices[0].rect, Rect::new(5, 4, 10, 8));
        assert_eq!(document.dirty, FRAMES[0].union(Rect::new(5, 4, 10, 8)));
        assert!(document.can_undo(), "the step under way counts");

        assert!(document.undo());
        assert_eq!(rects(&document), FRAMES);
        assert_eq!(document.dirty, Rect::new(0, 0, 50, 26));
        assert!(document.can_redo());
        assert!(!document.undo(), "the empty step is no step");
        assert!(document.redo());
        assert_eq!(document.slices[0].rect, Rect::new(5, 4, 10, 8));
        assert!(!document.redo());
    }

    #[test]
    fn a_drag_is_one_step() {
        let mut document = document();
        document.select([1]);
        document.checkpoint();
        for _ in 0..10 {
            document.move_selection(1, 0);
        }
        document.checkpoint();
        assert_eq!(document.slices[1].rect, FRAMES[1].translated(10, 0));

        assert!(document.undo());
        assert_eq!(document.slices[1].rect, FRAMES[1]);
        assert_eq!(document.selection, [1]);
        document.checkpoint();
        assert!(!document.undo());
    }

    #[test]
    fn a_new_step_leaves_nothing_to_bring_back() {
        let mut document = document();
        document.checkpoint();
        document.move_slice(0, 1, 0);
        document.checkpoint();
        assert!(document.undo());
        assert!(document.can_redo());

        document.checkpoint();
        document.move_slice(1, 0, 1);
        document.checkpoint();
        assert!(!document.can_redo());
    }

    #[test]
    fn the_selection_travels_with_a_step() {
        let mut document = document();
        document.select([1]);
        document.checkpoint();
        document.select([2]);
        assert_eq!(
            document.dirty,
            Rect::default(),
            "selecting changes no pixel"
        );

        assert!(document.undo());
        assert_eq!(document.selection, [1]);
    }

    #[test]
    fn settings_and_the_slices_they_lead_to_are_one_step() {
        let mut document = document();
        document.checkpoint();
        document.set_background(Background {
            tolerance: 3,
            ..document.background
        });
        document.reslice().expect("sliced again");
        assert_eq!(document.dirty, Rect::new(0, 0, 50, 26));

        assert!(document.undo());
        assert_eq!(document.background.tolerance, 0);
        assert_eq!(rects(&document), FRAMES);
    }

    #[test]
    fn moving_stops_at_the_sheet_edge() {
        let mut document = document();
        document.move_slice(0, -10, 0);
        assert_eq!(document.slices[0].rect, Rect::new(0, 3, 10, 8));
        document.move_slice(0, 1000, 1000);
        assert_eq!(document.slices[0].rect, Rect::new(40, 18, 10, 8));
        assert_eq!(
            document.dirty,
            Rect::new(0, 3, 10, 8).union(Rect::new(40, 18, 10, 8))
        );
    }

    #[test]
    fn a_rectangle_stays_on_the_sheet() {
        let mut document = document();
        assert_eq!(
            document
                .set_rect(0, Rect::new(46, 3, 10, 8))
                .expect("a rectangle"),
            FRAMES[0].union(Rect::new(46, 3, 4, 8))
        );
        assert_eq!(
            document.slices[0].rect,
            Rect::new(46, 3, 4, 8),
            "cut at the sheet's edge"
        );
        assert!(
            document.set_rect(0, Rect::new(60, 3, 4, 8)).is_err(),
            "off the sheet"
        );
        assert!(
            document.set_rect(0, Rect::new(3, 3, 0, 8)).is_err(),
            "no width"
        );
        assert!(document.set_rect(9, FRAMES[0]).is_err(), "no such slice");
    }

    #[test]
    fn adding_naming_and_deleting() {
        let mut document = document();
        let added = document.add(Rect::new(20, 16, 8, 8)).expect("a slice");
        assert_eq!(added, 4);
        assert_eq!(document.selection, [4]);
        assert_eq!(document.dirty, Rect::new(20, 16, 8, 8));
        assert!(
            document.add(Rect::new(70, 70, 4, 4)).is_err(),
            "off the sheet"
        );

        document.rename(4, Some("victory".into())).expect("a slice");
        assert_eq!(document.slices[4].name.as_deref(), Some("victory"));
        assert_eq!(document.delete_selection(), Rect::new(20, 16, 8, 8));
        assert_eq!(rects(&document), FRAMES);
        assert!(document.selection.is_empty());
        assert!(document.delete_selection().is_empty());
    }

    #[test]
    fn splitting_cuts_at_the_line_and_selects_both_halves() {
        let mut document = document();
        assert_eq!(document.split(0, true, 7).expect("split"), FRAMES[0]);
        assert_eq!(
            &rects(&document)[..3],
            &[Rect::new(3, 3, 4, 8), Rect::new(7, 3, 6, 8), FRAMES[1]]
        );
        assert_eq!(rects(&document).len(), 5);
        assert_eq!(document.selection, [0, 1]);

        assert!(document.split(2, false, 3).is_err(), "along its top edge");
        assert!(
            document.split(2, false, 11).is_err(),
            "along its bottom edge"
        );
        document.split(2, false, 7).expect("split");
        assert_eq!(
            &rects(&document)[2..4],
            &[Rect::new(16, 3, 10, 4), Rect::new(16, 7, 10, 4)]
        );
    }

    #[test]
    fn merging_takes_the_first_place_and_selects_it() {
        let mut document = document();
        assert!(document.merge(&[1]).is_err(), "one slice is not two");
        assert_eq!(
            document.merge(&[2, 0]).expect("merged"),
            Rect::new(3, 3, 36, 8)
        );
        assert_eq!(
            rects(&document),
            [Rect::new(3, 3, 36, 8), FRAMES[1], FRAMES[3]]
        );
        assert_eq!(document.selection, [0]);
    }

    #[test]
    fn splitting_by_sprite_replaces_a_slice_with_its_parts() {
        let mut image = testkit::sheet(40, 20, PAPER);
        let at = Rect::new(3, 3, 30, 14);
        testkit::fill(&mut image, at, KEY);
        testkit::fill(&mut image, Rect::new(6, 6, 4, 8), INK);
        testkit::fill(
            &mut image,
            Rect::new(22, 6, 4, 8),
            Colour::rgb(0xC0, 0x30, 0x10),
        );
        let background = Background::detect(&image).expect("a background");
        let mut document = Document::sliced(Arc::new(image), background, SliceParams::default())
            .expect("a document");

        assert!(document.split_by_sprite(0).expect("split"));
        assert_eq!(
            rects(&document),
            [Rect::new(6, 6, 4, 8), Rect::new(22, 6, 4, 8)]
        );
        assert_eq!(document.selection, [0, 1]);
        assert!(
            !document.split_by_sprite(0).expect("split"),
            "one sprite now"
        );
    }

    #[test]
    fn key_boxes_follow_the_edits() {
        let mut document = document();
        assert_eq!(document.key_box(0), Some(Rect::new(0, 0, 10, 8)));

        // A slice does not take its pixels with it: moved down and right over the paper, it no
        // longer reaches the frame's top and left edges of key colour.
        document.move_slice(0, 1, 1);
        assert_eq!(document.key_box(0), Some(Rect::new(0, 0, 9, 7)));

        // Cut down to its ink alone, it holds no key colour.
        document
            .set_rect(0, Rect::new(5, 5, 4, 4))
            .expect("a rectangle");
        assert_eq!(document.key_box(0), None);

        document.set_background(Background {
            key: None,
            tolerance: 0,
            ..document.background
        });
        assert_eq!(document.key_box(1), None, "the sheet has no key colour");
    }

    #[test]
    fn the_selection_steps_round_the_slices() {
        // Without a slice there is nothing to step to.
        let mut bare = Document::new(
            document().source,
            document().background,
            document().params,
            SliceRun::default(),
        );
        assert!(!bare.step_selection(true));

        let mut document = document();
        assert!(document.step_selection(true));
        assert_eq!(document.selection, [0]);
        document.step_selection(true);
        assert_eq!(document.selection, [1]);
        document.step_selection(false);
        assert_eq!(document.selection, [0]);
        document.step_selection(false);
        assert_eq!(document.selection, [3], "round the end");

        document.select([1]);
        document.toggle_selected(2);
        assert_eq!(document.selection, [1, 2]);
        document.toggle_selected(1);
        assert_eq!(document.selection, [2]);
        document.toggle_selected(9);
        assert_eq!(document.selection, [2]);
        document.select([3, 3, 9]);
        assert_eq!(document.selection, [3]);
        assert_eq!(document.selection_bounds(), Some(FRAMES[3]));
        document.select([0, 1]);
        assert_eq!(document.selection_bounds(), Some(Rect::new(3, 3, 23, 8)));
        document.select(Vec::new());
        assert_eq!(document.selection_bounds(), None);
    }

    #[test]
    fn the_way_back_is_no_longer_than_the_steps_kept() {
        let mut document = document();
        for step in 0..205 {
            document.checkpoint();
            document.move_slice(0, if step % 2 == 0 { 1 } else { -1 }, 0);
        }
        let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
        assert_eq!(undone, 200);
        assert_eq!(document.slices[0].rect, FRAMES[0].translated(1, 0));
    }


    // Frames and pixels.

    /// A colour to draw with that the sheet does not hold.
    const RED: Colour = Colour::rgb(0xFF, 0x00, 0x00);

    /// `document()` with a frame made of its first slice, and no step left to undo.
    fn framed() -> Document {
        let mut document = document();
        document.checkpoint();
        let frame = document
            .frame_from_slice(0, "hero_0001".into())
            .expect("a frame");
        document.add_frame(frame);
        forgettable(document)
    }

    /// A document whose one frame is `w x h`, each of its pixels [x, y, x + y, 255], as a step.
    fn painted(w: i32, h: i32) -> Document {
        let mut document = document();
        let mut frame = Frame::new(w, h, "pattern").expect("a frame");
        frame.layers[0].bgra.clear();
        for y in 0..h {
            for x in 0..w {
                frame.layers[0].bgra.extend_from_slice(&[x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        document.checkpoint();
        document.add_frame(frame);
        forgettable(document)
    }

    /// `document` with nothing left to undo or to bring back, so that a test's steps are the only ones.
    fn forgettable(mut document: Document) -> Document {
        document.undo.clear();
        document.redo.clear();
        document.undo_bytes = 0;
        document.pending = None;
        document
    }

    /// The pixels of the top layer of the frame at `index`.
    fn top(document: &Document, index: usize) -> Vec<u8> {
        document.frames[index].top().expect("a layer").bgra.clone()
    }

    /// The pixel at (`x`, `y`) of the top layer of the first frame.
    fn at(document: &Document, x: i32, y: i32) -> [u8; 4] {
        let pixels = top(document, 0);
        let frame = &document.frames[0];
        let at = ((y * frame.w + x) * 4) as usize;
        pixels[at..at + 4].try_into().expect("a pixel")
    }

    /// The names of the frames.
    fn names(document: &Document) -> Vec<&str> {
        document.frames.iter().map(|frame| frame.name.as_str()).collect()
    }

    #[test]
    fn a_frame_of_a_slice_shows_what_export_shows_and_making_it_is_a_step() {
        let mut document = document();
        let frame = document
            .frame_from_slice(0, "hero_0001".into())
            .expect("a frame");
        assert_eq!((frame.w, frame.h), (10, 8));
        let shown = export::picture(
            &document.source,
            &document.background,
            FRAMES[0],
            document.key_box(0),
        );
        assert_eq!(frame.picture().bgra, shown.bgra, "the frame is the slice's picture");
        assert_eq!(document.frames.len(), 0, "made does not mean added");

        document.checkpoint();
        assert_eq!(document.add_frame(frame), 0);
        assert_eq!(document.dirty, Rect::new(0, 0, 10, 8));
        assert_eq!(names(&document), ["hero_0001"]);
        assert!(document.frames[0].version > 0);

        // What becomes of the slice is no concern of the frame's.
        document.checkpoint();
        document.move_slice(0, 5, 0);
        document.set_rect(0, Rect::new(8, 3, 2, 2)).expect("a rectangle");
        assert_eq!(top(&document, 0), shown.bgra);
        assert_eq!((document.frames[0].w, document.frames[0].h), (10, 8));

        // Making it is a step: undone, the frame is gone; taken again, it is back as it was.
        document.undo();
        assert_eq!(rects(&document), FRAMES, "the slice's step first");
        assert!(document.undo());
        assert!(document.frames.is_empty());
        assert_eq!(document.dirty, Rect::new(0, 0, 10, 8));
        assert!(!document.undo());
        assert!(document.redo());
        assert_eq!(names(&document), ["hero_0001"]);
        assert_eq!(top(&document, 0), shown.bgra);

        assert!(document.frame_from_slice(9, "none".into()).is_err());
    }

    #[test]
    fn a_slice_s_picture_is_what_a_frame_of_it_shows() {
        let document = document();
        for index in 0..document.slices.len() {
            let shown = document.slice_picture(index).expect("a picture");
            let frame = document
                .frame_from_slice(index, "made".into())
                .expect("a frame");
            assert_eq!((shown.w, shown.h), (frame.w, frame.h));
            assert_eq!(shown.bgra, frame.picture().bgra, "slice {index}");
        }
        assert!(document.frames.is_empty(), "nothing is made in the document");
        assert!(document.slice_picture(9).is_none());
    }

    #[test]
    fn the_whole_sheet_becomes_a_frame_as_it_is() {
        let document = document();
        let frame = document
            .frame_from_sheet("sheet".into())
            .expect("a frame");
        assert_eq!((frame.w, frame.h), (50, 26));
        assert_eq!(frame.picture().bgra, document.source.bgra, "no colour made transparent");
        assert_eq!(frame.content(), frame.rect(), "the paper shows");
    }

    #[test]
    fn a_stroke_is_one_step_that_keeps_the_blocks_it_wrote_in() {
        let mut document = framed();
        let before = top(&document, 0);
        document.checkpoint();
        for x in 0..9 {
            document.line(0, (x, 1), (x + 1, 1), RED, None);
        }
        assert_eq!(document.dirty, Rect::new(0, 0, 10, 8), "the one block the frame is");
        assert_eq!(at(&document, 4, 1), RED.0);
        let stroked = top(&document, 0);
        assert!(document.can_undo(), "the step under way counts");
        document.checkpoint();
        // A 10 x 8 frame is less than a block: the step keeps that one, 320 bytes.
        assert_eq!(document.undo_bytes, 10 * 8 * 4);
        assert!(document.undo());
        assert_eq!(top(&document, 0), before);
        assert!(!document.undo(), "nine lines, one step");
        assert!(document.redo());
        assert_eq!(top(&document, 0), stroked);

        // A diagonal across a 100 x 70 frame writes in six of its twelve blocks, and keeps those alone: four
        // whole, one cut at the bottom and one at the corner. Its box would be all of it.
        let mut document = painted(100, 70);
        document.checkpoint();
        let touched = document.line(0, (0, 0), (99, 69), RED, None);
        document.checkpoint();
        assert_eq!(
            touched,
            [
                Rect::new(0, 0, 32, 32),
                Rect::new(32, 0, 32, 32),
                Rect::new(32, 32, 32, 32),
                Rect::new(64, 32, 32, 32),
                Rect::new(64, 64, 32, 6),
                Rect::new(96, 64, 4, 6),
            ]
            .into_iter()
            .reduce(|around, rect| around.union(rect))
            .expect("blocks"),
            "the box of the blocks written in"
        );
        assert_eq!(document.undo_bytes, 4 * 32 * 32 * 4 + 32 * 6 * 4 + 4 * 6 * 4);
        assert!(document.undo());
        assert_eq!(at(&document, 50, 35), [50, 35, 85, 255]);
        assert_eq!(document.dirty, touched, "and undo says those blocks");
    }

    #[test]
    fn every_tool_is_undone_and_taken_again_whole() {
        let tools: [(&str, fn(&mut Document)); 12] = [
            ("line", |document| {
                document.line(0, (0, 0), (9, 7), RED, None);
            }),
            ("eraser", |document| {
                document.erase(0, (0, 0), (9, 7), None);
            }),
            ("fill", |document| {
                document.fill(0, (0, 0), RED, None);
            }),
            ("rectangle", |document| {
                document.rectangle(0, Rect::from_corners(1, 1, 6, 5), RED, false, None);
            }),
            ("filled rectangle", |document| {
                document.rectangle(0, Rect::from_corners(1, 1, 6, 5), RED, true, None);
            }),
            ("ellipse", |document| {
                document.ellipse(0, Rect::from_corners(1, 1, 9, 7), RED, false, None);
            }),
            ("filled ellipse", |document| {
                document.ellipse(0, Rect::from_corners(1, 1, 9, 7), RED, true, None);
            }),
            ("clear", |document| {
                document.clear(0, Rect::new(2, 2, 3, 3), None);
            }),
            ("flip", |document| {
                document.flip(0, true, None);
            }),
            ("flip a part", |document| {
                document.flip(0, false, Some(Rect::new(0, 0, 10, 2)));
            }),
            ("move", |document| {
                let carried = document.cut(0, Rect::new(0, 0, 4, 4)).expect("pixels");
                document.paste(0, &carried, (3, 2));
            }),
            ("turn", |document| {
                document.rotate(0, 1);
            }),
        ];
        for (name, tool) in tools {
            let mut document = painted(10, 8);
            let before = top(&document, 0);
            let size = document.frames[0].rect();
            let version = document.frames[0].version;
            document.checkpoint();
            tool(&mut document);
            let after = top(&document, 0);
            assert_ne!(after, before, "{name}: it changed pixels");
            assert!(!document.dirty.is_empty(), "{name}: it says where");
            assert_ne!(document.frames[0].version, version, "{name}: the frame is another one");
            let after_size = document.frames[0].rect();
            assert_eq!(after_size, if name == "turn" { Rect::new(0, 0, 8, 10) } else { size }, "{name}");

            document.checkpoint();
            assert!(document.undo(), "{name}");
            assert_eq!(top(&document, 0), before, "{name}: undone");
            assert_eq!(document.frames[0].rect(), size, "{name}: its size comes back");
            assert!(!document.undo(), "{name}: one step");
            assert!(document.redo(), "{name}");
            assert_eq!((top(&document, 0), document.frames[0].rect()), (after, after_size), "{name}: taken again");
        }
    }

    #[test]
    fn the_tools_draw_what_the_rasterizers_draw() {
        let mut document = painted(10, 8);
        // A line along the top row, in red.
        document.line(0, (0, 0), (9, 0), RED, None);
        for x in 0..10 {
            assert_eq!(at(&document, x as i32, 0), RED.0, "pixel {x}");
        }
        assert_eq!(at(&document, 5, 1), [5, 1, 6, 255], "and nowhere else");

        // The eraser leaves nothing: fully transparent.
        document.erase(0, (0, 2), (9, 2), None);
        assert_eq!(at(&document, 3, 2), [0, 0, 0, 0]);

        // A fill takes the pixels of one colour joined to the one pointed at: here the pixel (4, 4) alone.
        document.fill(0, (4, 4), RED, None);
        assert_eq!(at(&document, 4, 4), RED.0);
        assert_eq!(at(&document, 5, 4), [5, 4, 9, 255]);

        // A rectangle's sides, and nothing inside them.
        document.rectangle(0, Rect::new(1, 3, 6, 4), RED, false, None);
        assert_eq!((at(&document, 1, 3), at(&document, 3, 4)), (RED.0, [3, 4, 7, 255]));

        // Turned a quarter, the top-left pixel lies at the top-right.
        document.rotate(0, 1);
        assert_eq!(document.frames[0].rect(), Rect::new(0, 0, 8, 10));
        assert_eq!(at(&document, 7, 0), RED.0);
        assert_eq!(at(&document, 5, 4), [0, 0, 0, 0], "the erased row, now a column");
    }

    #[test]
    fn a_clip_keeps_the_tools_to_it() {
        let mut document = painted(10, 8);
        let clip = Some(Rect::new(2, 2, 4, 4));
        let before = top(&document, 0);
        document.checkpoint();
        // The line (0, 0) to (9, 7) passes (2, 2), (3, 2), (4, 3) and (5, 4) inside the clip, and nowhere
        // else inside it.
        document.line(0, (0, 0), (9, 7), RED, clip);
        let red: Vec<(i32, i32)> = (0..8)
            .flat_map(|y| (0..10).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&document, x, y) == RED.0)
            .collect();
        assert_eq!(red, [(2, 2), (3, 2), (4, 3), (5, 4)]);
        // What an edit says back is the box of the blocks it wrote in, not the box of what it painted.
        assert_eq!(
            document.rectangle(0, Rect::new(0, 0, 10, 8), RED, true, clip),
            document.frames[0].rect()
        );
        assert!(document.undo());
        assert_eq!(top(&document, 0), before);
    }

    #[test]
    fn what_is_done_to_a_frame_that_is_not_there_is_nothing() {
        let mut document = framed();
        let before = top(&document, 0);
        document.checkpoint();
        assert_eq!(document.line(5, (0, 0), (9, 7), RED, None), Rect::default());
        assert_eq!(document.fill(5, (0, 0), RED, None), Rect::default());
        assert_eq!(document.flip(5, true, None), Rect::default());
        assert_eq!(document.rotate(5, 1), Rect::default());
        assert!(document.cut(5, document.frames[0].rect()).is_none());
        assert!(!document.remove_frame(5));
        assert!(document.rename_frame(5, "none").is_err());
        assert!(document.composite(5, Rect::new(0, 0, 1, 1)).is_empty());
        assert!(document.frame_picture(5).is_none());
        assert_eq!(top(&document, 0), before);
        assert!(!document.can_undo(), "nothing changed");

        // Turning four quarter rounds is no turn.
        assert_eq!(document.rotate(0, 4), Rect::default());
        assert!(!document.can_undo());
        // A cut off the frame carries nothing.
        assert!(document.cut(0, Rect::new(20, 20, 4, 4)).is_none());
        assert!(!document.can_undo());
    }

    #[test]
    fn without_a_step_under_way_an_edit_has_no_way_back() {
        let mut document = framed();
        let before = top(&document, 0);
        document.line(0, (0, 0), (9, 7), RED, None);
        assert_eq!(at(&document, 3, 2), RED.0, "the pixels changed all the same");
        assert!(!document.can_undo());
        assert_ne!(top(&document, 0), before);
    }

    #[test]
    fn a_frame_taken_away_comes_back_at_its_place_and_a_name_is_a_step() {
        let mut document = framed();
        document.checkpoint();
        let second = document
            .frame_from_slice(1, "hero_0002".into())
            .expect("a frame");
        document.add_frame(second);
        let first = top(&document, 0);

        document.checkpoint();
        assert!(document.remove_frame(0));
        assert_eq!(names(&document), ["hero_0002"]);
        assert_eq!(document.dirty, Rect::new(0, 0, 10, 8));
        assert!(document.undo());
        assert_eq!(names(&document), ["hero_0001", "hero_0002"], "back at its place");
        assert_eq!(top(&document, 0), first);
        assert!(document.redo());
        assert_eq!(names(&document), ["hero_0002"]);
        // Under that step lies the one that made the second frame.
        assert!(document.undo());
        assert!(document.undo());
        assert_eq!(names(&document), ["hero_0001"]);
        assert!(!document.undo(), "nothing before the frames");
        assert!(document.redo());
        assert_eq!(names(&document), ["hero_0001", "hero_0002"]);

        document.checkpoint();
        assert_eq!(names(&document), ["hero_0001", "hero_0002"]);
        document.rename_frame(1, "  victory ").expect("a frame");
        assert_eq!(names(&document), ["hero_0001", "victory"], "trimmed");
        for bad in ["", "   ", "a/b", "..", "."] {
            assert!(document.rename_frame(1, bad).is_err(), "{bad:?}");
        }
        assert_eq!(names(&document), ["hero_0001", "victory"], "a refused name changes nothing");
        assert!(document.undo());
        assert_eq!(names(&document), ["hero_0001", "hero_0002"]);
        assert!(document.redo());
        assert_eq!(names(&document), ["hero_0001", "victory"]);
    }

    #[test]
    fn steps_are_kept_to_two_hundred_and_their_pixels_to_the_budget() {
        // Two hundred strokes of red and of ink by passes over the twenty columns, each pass undoing the one
        // before.
        let mut document = painted(20, 20);
        for step in 0..205 {
            document.checkpoint();
            let colour = if (step / 20) % 2 == 0 { RED } else { INK };
            document.line(0, (step % 20, 0), (step % 20, 5), colour, None);
        }
        document.checkpoint();
        let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
        assert_eq!(undone, 200);

        // Steps that keep more pixels than there is room for go from the oldest, the newest staying.
        let mut document = painted(70, 70);
        let flip = |document: &mut Document| {
            document.checkpoint();
            document.flip(0, true, None);
            document.checkpoint();
        };
        flip(&mut document);
        let a_step = document.undo_bytes;
        assert_eq!(
            a_step,
            4 * 32 * 32 * 4 + 4 * 6 * 32 * 4 + 6 * 6 * 4,
            "nine blocks, four of them whole"
        );
        document.undo_budget = a_step * 2;
        for _ in 0..3 {
            flip(&mut document);
        }
        let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
        assert_eq!(undone, 2, "two steps fit, and the older two are gone");
        assert_eq!(document.undo_bytes, 0);
    }

    #[test]
    fn a_frame_keeps_a_number_no_frame_has_had() {
        let mut document = framed();
        let made = document.frames[0].version;
        document.checkpoint();
        document.line(0, (0, 0), (9, 7), RED, None);
        let drawn = document.frames[0].version;
        assert!(drawn > made);
        assert!(document.undo());
        let undone = document.frames[0].version;
        assert!(undone > drawn, "the same pixels, but told by a number of their own");
        assert!(document.redo());
        assert!(document.frames[0].version > undone);

        // A frame put back whole wears a new number too.
        document.checkpoint();
        document.rotate(0, 1);
        let turned = document.frames[0].version;
        assert!(document.undo());
        assert!(document.frames[0].version > turned);
    }

    #[test]
    fn a_frame_that_changes_whole_after_the_step_wrote_in_it_is_kept_whole() {
        // The step writes in the frame, then turns it: what is kept is the frame before the step, writes undone.
        let mut document = painted(10, 8);
        let before = document.frames[0].clone();
        document.checkpoint();
        document.line(0, (0, 0), (9, 7), RED, None);
        document.rotate(0, 2);
        assert_eq!(document.frames[0].rect(), before.rect());
        assert!(document.undo());
        assert_eq!(document.frames[0].layers, before.layers, "the pixels before the step");
        assert!(document.redo());
        assert_ne!(document.frames[0].layers, before.layers);
    }

    #[test]
    fn cut_and_paste_carry_pixels_and_together_are_one_step() {
        let mut document = painted(10, 8);
        let before = top(&document, 0);
        document.checkpoint();
        let carried = document.cut(0, Rect::new(1, 1, 4, 3)).expect("pixels");
        assert_eq!((carried.w, carried.h), (4, 3));
        assert_eq!(carried.name, "");
        assert_eq!(at(&document, 2, 2), [0, 0, 0, 0], "nothing left where it stood");
        let moved = document.paste(0, &carried, (5, 4));
        document.checkpoint();
        assert_eq!(moved, document.frames[0].rect(), "both ends of the way are one block here");
        assert_eq!(at(&document, 6, 5), [2, 2, 4, 255], "what stood at (2, 2) stands at (6, 5)");
        assert_eq!(at(&document, 2, 2), [0, 0, 0, 0]);
        assert!(document.undo());
        assert_eq!(top(&document, 0), before, "one step");
        assert!(document.redo());
        assert_eq!(at(&document, 6, 5), [2, 2, 4, 255]);

        // Carried off the frame, the pixels that fall outside are lost and the rest land.
        document.undo();
        document.checkpoint();
        let carried = document.cut(0, Rect::new(0, 0, 4, 4)).expect("pixels");
        document.paste(0, &carried, (8, 6));
        assert_eq!(at(&document, 9, 7), [1, 1, 2, 255]);
        assert_eq!(at(&document, 0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn the_composite_of_a_part_is_what_the_frame_shows_there() {
        let mut document = framed();
        let shown = document.frame_picture(0).expect("a frame").bgra;
        let part = Rect::new(2, 1, 5, 4);
        let got = document.composite(0, part);
        for row in 0..part.h {
            let from = (((part.y + row) * 10 + part.x) * 4) as usize;
            assert_eq!(&got[(row * part.w * 4) as usize..((row + 1) * part.w * 4) as usize], &shown[from..from + part.w as usize * 4]);
        }
        document.line(0, (3, 3), (3, 3), RED, None);
        assert_eq!(&document.composite(0, Rect::new(3, 3, 1, 1))[..4], &RED.0);
        // Past the frame: transparent there, the frame's pixel where it is.
        let mut past = at(&document, 9, 7).to_vec();
        past.extend_from_slice(&[0; 12]);
        assert_eq!(document.composite(0, Rect::new(9, 7, 2, 2)), past);
    }

    // Animations.

    /// Where the moments of the animation at `index` point, in time order.
    fn frames_of(document: &Document, index: usize) -> Vec<usize> {
        document.animations[index]
            .moments
            .iter()
            .map(|moment| moment.frame)
            .collect()
    }

    /// A document with a frame of each of its four slices, and no step left to undo.
    fn four_frames() -> Document {
        let mut document = document();
        for index in 0..4 {
            document.checkpoint();
            let frame = document
                .frame_from_slice(index, format!("hero_000{}", index + 1))
                .expect("a frame");
            document.add_frame(frame);
        }
        forgettable(document)
    }

    #[test]
    fn an_animation_is_made_of_frames_and_its_edits_are_steps() {
        let mut document = four_frames();
        document.checkpoint();
        let walk = Animation::new("walk", [0, 1, 2, 3], 100).expect("an animation");
        assert_eq!(document.add_animation(walk).expect("an animation"), 0);
        assert_eq!(document.animations[0].total_ms(), 400);
        assert!(document.can_undo(), "the step under way counts");

        // Every way of changing it is one step, and undone it all comes back at once.
        document.checkpoint();
        document.move_moment(0, 3, 0).expect("moved");
        assert_eq!(frames_of(&document, 0), [3, 0, 1, 2]);
        document.set_moment_ms(0, 0, 250).expect("a time");
        document.duplicate_moment(0, 1).expect("copied");
        assert_eq!(frames_of(&document, 0), [3, 0, 0, 1, 2]);
        document.remove_moment(0, 4).expect("removed");
        document
            .insert_moment(0, 4, Moment {
                frame: 2,
                ms: 50,
                offset: (0, 0),
            })
            .expect("inserted");
        assert_eq!(frames_of(&document, 0), [3, 0, 0, 1, 2]);
        assert_eq!(document.animations[0].moments[0].ms, 250);
        assert_eq!(document.animations[0].moments[4].ms, 50);
        assert_eq!(document.animations[0].total_ms(), 250 + 100 + 100 + 100 + 50);
        document.set_repeating(0, false).expect("set");
        document.rename_animation(0, " run ").expect("a name");
        assert_eq!(document.animations[0].name, "run", "trimmed");
        assert_eq!(
            document.dirty,
            Rect::default(),
            "an edit of moments changes no pixel"
        );

        document.checkpoint();
        assert!(document.undo());
        assert_eq!(frames_of(&document, 0), [0, 1, 2, 3]);
        assert_eq!(document.animations[0].name, "walk");
        assert!(document.animations[0].repeat);
        assert_eq!(document.animations[0].total_ms(), 400);
        assert!(document.redo());
        assert_eq!(frames_of(&document, 0), [3, 0, 0, 1, 2]);
        assert_eq!(document.animations[0].name, "run");

        // What cannot be done is refused, and changes nothing.
        let before = document.animations.clone();
        assert!(
            document
                .add_animation(Animation {
                    name: "none".into(),
                    moments: Vec::new(),
                    repeat: true,
                })
                .is_err(),
            "an animation needs a moment"
        );
        assert!(
            document
                .add_animation(Animation::new("gone", [9], 100).expect("an animation"))
                .is_err(),
            "there is no ninth frame"
        );
        for refused in [
            document.set_moment_ms(0, 0, 5).is_err(),
            document.set_moment_ms(0, 9, 100).is_err(),
            document.set_moment_ms(9, 0, 100).is_err(),
            document
                .insert_moment(0, 0, Moment {
                    frame: 9,
                    ms: 100,
                    offset: (0, 0),
                })
                .is_err(),
            document.move_moment(0, 0, 9).is_err(),
            document.remove_moment(9, 0).is_err(),
            document.rename_animation(0, "a/b").is_err(),
            document.set_repeating(9, true).is_err(),
            document.stage(9, 0, None).is_err(),
            document.stage(0, 9, None).is_err(),
        ] {
            assert!(refused);
        }
        assert_eq!(document.animations, before);
        assert!(!document.remove_animation(9));
        assert!(document.remove_animation(0));
        assert!(document.animations.is_empty());
    }

    #[test]
    fn the_last_moment_of_an_animation_stays() {
        let mut document = four_frames();
        document.checkpoint();
        document
            .add_animation(Animation::new("idle", [2], 100).expect("an animation"))
            .expect("an animation");
        document.checkpoint();
        assert!(document.remove_moment(0, 0).is_err());
        assert_eq!(frames_of(&document, 0), [2]);
        // The animation goes as a whole instead.
        assert!(document.remove_animation(0));
        assert!(document.undo());
        assert_eq!(frames_of(&document, 0), [2]);
    }

    #[test]
    fn a_frame_taken_away_takes_its_moments_with_it() {
        let mut document = four_frames();
        document.checkpoint();
        document
            .add_animation(Animation::new("walk", [0, 1, 2, 1], 100).expect("an animation"))
            .expect("an animation");
        document
            .add_animation(Animation::new("idle", [2], 100).expect("an animation"))
            .expect("an animation");

        // The second frame goes: its moments go, and the frames after it come a place nearer.
        document.checkpoint();
        assert!(document.remove_frame(1));
        assert_eq!(frames_of(&document, 0), [0, 1]);
        assert_eq!(frames_of(&document, 1), [1]);
        assert_eq!(names(&document), ["hero_0001", "hero_0003", "hero_0004"]);
        // One step: the frame and the moments come back together, each where it stood.
        assert!(document.undo());
        assert_eq!(frames_of(&document, 0), [0, 1, 2, 1]);
        assert_eq!(frames_of(&document, 1), [2]);
        assert_eq!(
            names(&document),
            ["hero_0001", "hero_0002", "hero_0003", "hero_0004"]
        );
        assert!(document.redo());
        assert_eq!(frames_of(&document, 0), [0, 1]);

        // An animation with no moment left goes with the last frame it showed.
        document.checkpoint();
        assert!(document.remove_frame(0));
        assert_eq!(frames_of(&document, 0), [0]);
        assert_eq!(frames_of(&document, 1), [0]);
        // The last frame both of them show goes, and with it both animations.
        document.checkpoint();
        assert!(document.remove_frame(0));
        assert!(document.animations.is_empty());
        assert!(document.undo());
        assert_eq!(frames_of(&document, 0), [0]);
        assert_eq!(frames_of(&document, 1), [0]);
        assert!(document.undo());
        assert_eq!(frames_of(&document, 0), [0, 1]);
        assert_eq!(frames_of(&document, 1), [1]);
    }

    #[test]
    fn frames_made_together_go_back_together_and_come_again_together() {
        let mut document = document();
        // Three frames in one step, as an animation of slices is made.
        document.checkpoint();
        for index in 0..3 {
            let frame = document
                .frame_from_slice(index, format!("hero_000{}", index + 1))
                .expect("a frame");
            document.add_frame(frame);
        }
        let all = ["hero_0001", "hero_0002", "hero_0003"];
        assert_eq!(names(&document), all);
        document.checkpoint();
        // Each made frame moves the place of the next: undone, they go from the last to the first, or
        // the last of them would be left standing where another had been.
        assert!(document.undo());
        assert!(document.frames.is_empty(), "all three go");
        assert!(!document.undo());
        assert!(document.redo());
        assert_eq!(names(&document), all);
        document.checkpoint();
        assert!(document.undo());
        assert!(document.frames.is_empty());
        assert!(document.redo());
        assert_eq!(names(&document), all);

        // Two taken away in one step, the second from where the first had moved it: both come back
        // where they stood, and go again in the same order.
        document.checkpoint();
        assert!(document.remove_frame(0));
        assert!(document.remove_frame(1));
        assert_eq!(names(&document), ["hero_0002"]);
        document.checkpoint();
        assert!(document.undo());
        assert_eq!(names(&document), all);
        assert!(document.redo());
        assert_eq!(names(&document), ["hero_0002"]);
        document.checkpoint();
        assert!(document.undo());
        assert_eq!(names(&document), all);
    }

    #[test]
    fn the_stage_stands_each_frame_on_its_feet_and_shows_the_skins_through_the_gaps() {
        let mut document = four_frames();
        // The third frame turned on its side: 8 x 10, where the others are 10 x 8.
        document.checkpoint();
        document.rotate(2, 1);
        document.checkpoint();
        document
            .add_animation(Animation::new("walk", [0, 1, 2], 100).expect("an animation"))
            .expect("an animation");

        // The stage is as large as the largest frame. A 10 x 8 frame stands two rows down, with its
        // bottom on the stage's.
        let frame = document.frame_picture(1).expect("a frame");
        let shown = document.stage(0, 1, None).expect("a stage");
        assert_eq!((shown.w, shown.h), (10, 10));
        assert_eq!(shown.pixel(5, 5), frame.pixel(5, 3));
        assert_eq!(shown.pixel(5, 0), Some([0; 4]), "nothing above it");
        // The turned frame stands a column in, the odd one left on the right.
        let turned = document.frame_picture(2).expect("a frame");
        let shown = document.stage(0, 2, None).expect("a stage");
        assert_eq!(shown.pixel(5, 5), turned.pixel(4, 5));
        assert_eq!(shown.pixel(0, 5), Some([0; 4]));
        assert_eq!(shown.pixel(9, 5), Some([0; 4]));

        // With a skin, the first frame half shows, then the turned one half, and the frame on show
        // whole over them.
        let skin = Skin {
            before: 1,
            after: 1,
            opacity: 50,
        };
        let shown = document.stage(0, 1, Some(skin)).expect("a stage");
        assert_eq!(shown.pixel(4, 4), frame.pixel(4, 2), "the frame on show covers the skins");
        // At (6, 4) the frame on show and the first frame show nothing: the turned one does, at
        // (5, 4) of itself, half of it.
        let half = [INK.0[0], INK.0[1], INK.0[2], 128];
        assert_eq!(turned.pixel(5, 4), Some(INK.0));
        assert_eq!(shown.pixel(6, 4), Some(half));
        // Nowhere that all of them show nothing. The colour such a pixel keeps is the last one laid
        // over it, as with the layers of a frame.
        assert_eq!(shown.pixel(5, 0).map(|pixel| pixel[3]), Some(0));
        assert_eq!(shown.pixel(9, 9).map(|pixel| pixel[3]), Some(0));

        // A skin that shows nothing shows nothing; one that reaches nowhere either.
        for none in [
            Skin {
                opacity: 0,
                ..skin
            },
            Skin {
                before: 0,
                after: 0,
                ..skin
            },
        ] {
            let shown = document.stage(0, 1, Some(none)).expect("a stage");
            assert_eq!(shown.pixel(6, 4).map(|pixel| pixel[3]), Some(0));
        }
        // At the first moment there is nothing before to show: only the second frame after it, which
        // the first covers wherever it shows anything.
        assert_eq!(
            document.stage(0, 0, Some(skin)).expect("a stage"),
            document.stage(0, 0, None).expect("a stage")
        );
        // At the last there is nothing after: the second frame before it, half, where the turned one on
        // show shows nothing, as at (3, 7); a skin reaching only forward shows nothing there.
        let shown = document.stage(0, 2, Some(skin)).expect("a stage");
        assert_eq!(shown.pixel(3, 7), Some(half));
        assert_eq!(shown.pixel(5, 5), turned.pixel(4, 5), "on show, whole");
        assert_eq!(
            document
                .stage(0, 2, Some(Skin {
                    before: 0,
                    after: 3,
                    ..skin
                }))
                .expect("a stage"),
            document.stage(0, 2, None).expect("a stage")
        );
    }

    #[test]
    fn a_moment_carried_from_its_place_shows_there_in_the_skins_and_the_reel_follows_the_stage() {
        let mut document = four_frames();
        document.checkpoint();
        document.rotate(2, 1);
        document.checkpoint();
        document
            .add_animation(Animation::new("walk", [0, 1, 2], 100).expect("an animation"))
            .expect("an animation");

        // No further than a frame is carried, and nothing changes for asking.
        for (x, y) in [(256, 0), (0, -256)] {
            assert!(document.set_moment_offset(0, 0, x, y).is_err());
        }
        assert_eq!(document.moment_offset(0, 0), Some((0, 0)));
        assert!(document.set_moment_offset(0, 9, 1, 0).is_err());
        assert_eq!(document.moment_offset(0, 9), None);

        // The first frame, 10 x 8, stands at (0, 2) of a 10 x 10 stage, its ink at (2, 4) to (6, 8).
        // Carried six right it reaches to the twelfth column, and the stage grows to be 16 wide. Every
        // moment shows on a stage that large, and the others stand where they did, since it grew only on
        // the right.
        document.checkpoint();
        document.set_moment_offset(0, 0, 6, 0).expect("carried");
        assert_eq!(document.moment_offset(0, 0), Some((6, 0)));
        for at in 0..3 {
            let shown = document.stage(0, at, None).expect("a stage");
            assert_eq!((shown.w, shown.h), (16, 10));
        }
        let frame = document.frame_picture(1).expect("a frame");
        assert_eq!(
            document.stage(0, 1, None).expect("a stage").pixel(3, 5),
            frame.pixel(3, 3),
            "the second frame where it stood"
        );
        // The carried moment on show: whole, where it was carried to, and nothing where it would have stood.
        let shown = document.stage(0, 0, None).expect("a stage");
        assert_eq!(shown.pixel(9, 5), Some(INK.0));
        assert_eq!(shown.pixel(3, 5).map(|pixel| pixel[3]), Some(0));

        // The second moment with the first as a skin before it: the first frame shows through where it
        // was carried to, at the ninth column, which the frame on show leaves empty. Had it not been
        // carried, its ink would lie under the frame on show's, at the third column.
        let skin = Skin {
            before: 1,
            after: 0,
            opacity: 50,
        };
        let shown = document.stage(0, 1, Some(skin)).expect("a stage");
        let half = [INK.0[0], INK.0[1], INK.0[2], 128];
        assert_eq!(shown.pixel(9, 5), Some(half));
        assert_eq!(shown.pixel(3, 5), frame.pixel(3, 3), "the frame on show covers the skin there");

        // The animation as it is written: every moment a picture as large as the stage.
        let reel = crate::reel::Reel::of(&document, 0).expect("a reel");
        assert!(reel.moments.iter().all(|shown| (shown.picture.w, shown.picture.h) == (16, 10)));

        // One step, taken back and brought again.
        document.checkpoint();
        assert!(document.undo());
        assert_eq!(document.moment_offset(0, 0), Some((0, 0)));
        assert_eq!(document.stage(0, 0, None).expect("a stage").w, 10);
        assert!(document.redo());
        assert_eq!(document.moment_offset(0, 0), Some((6, 0)));
        assert_eq!(document.stage(0, 0, None).expect("a stage").w, 16);
    }

    #[test]
    fn two_hundred_steps_go_back_and_come_again_in_a_hurry() {
        let mut document = painted(256, 256);
        for step in 0..200u32 {
            document.checkpoint();
            let x = (step * 7 % 200) as i32;
            let y = (step * 11 % 200) as i32;
            // A colour no stroke used before, so that every stroke changes what it touches.
            let own = Colour::rgb(step as u8 + 1, 0, 0);
            document.line(0, (x, y), (x + 40, y + 30), own, None);
            document.ellipse(0, Rect::new(x, y, 30, 20), INK, step % 2 == 0, None);
        }
        document.checkpoint();
        let before = top(&document, 0);
        let kept = document.undo_bytes;
        let started = std::time::Instant::now();
        let undone = std::iter::from_fn(|| document.undo().then_some(())).count();
        let redone = std::iter::from_fn(|| document.redo().then_some(())).count();
        let took = started.elapsed();
        println!("sample: 200 strokes undone and again in {took:?}, {} bytes kept at the most", kept);
        assert_eq!((undone, redone), (200, 200));
        assert_eq!(top(&document, 0), before);
        // The budget for undoing without a stutter. A debug build is not held to it.
        if !cfg!(debug_assertions) {
            assert!(took < std::time::Duration::from_secs(1), "{took:?}");
        }
    }

    // The palette.

    /// A blue no sample wears, to write in a frame.
    const BLUE: Colour = Colour::rgb(0x00, 0x00, 0xFF);

    /// `document()` with a pixel of the paper's colour walled into the first frame and one of red in the second:
    /// colours the sprites wear.
    fn wearing() -> Document {
        let mut image = sheet();
        testkit::fill(&mut image, Rect::new(4, 4, 1, 1), PAPER);
        testkit::fill(&mut image, Rect::new(FRAMES[1].x + 2, FRAMES[1].y + 2, 1, 1), RED);
        let background = Background::detect(&image).expect("a background");
        Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document")
    }

    /// `wearing()` with a frame of each of its first two slices.
    fn wearing_two() -> Document {
        let mut document = wearing();
        for (index, name) in [(0usize, "first"), (1, "second")] {
            document.checkpoint();
            let frame = document.frame_from_slice(index, name.into()).expect("a frame");
            document.add_frame(frame);
        }
        document
    }

    /// The colours of the document's palette.
    fn colours(document: &Document) -> Option<Vec<Colour>> {
        document.palette.as_ref().map(|palette| palette.colours.clone())
    }

    #[test]
    fn the_palette_of_the_sheet_is_what_export_shows_and_of_the_frames_what_they_show() {
        let mut document = wearing();
        assert!(document.palette.is_none() && !document.indexed, "nothing extracted, not indexed");

        // The sheet: the ink, the paper's colour where a sprite wears it inside its frame, and the red. Not the
        // key colour, nor the paper between the frames.
        let sheet = document.palette_of(Source::Sheet, palette::MOST);
        assert_eq!(sheet.colours, [INK, PAPER, RED]);
        assert_eq!(sheet.found, 3);
        assert_eq!(
            document.palette_of(Source::Sheet, 2).colours,
            [INK, PAPER],
            "kept to two"
        );
        assert!(document.palette.is_none(), "looking changes nothing");
        assert!(!document.can_undo());

        assert_eq!(document.extract_palette(Source::Sheet, palette::MOST), 3);
        assert_eq!(colours(&document), Some(vec![INK, PAPER, RED]));
        assert!(!document.can_undo(), "no pixel changed, so there is no step");
        assert_eq!(document.dirty, Rect::default());

        // With no frame there is no colour of the frames.
        assert!(document.palette_of(Source::Frames, palette::MOST).is_empty());

        // A frame of each of the first two slices: the first wears the paper's colour, the second the red.
        document.checkpoint();
        let first = document.frame_from_slice(0, "first".into()).expect("a frame");
        document.add_frame(first);
        document.checkpoint();
        let second = document.frame_from_slice(1, "second".into()).expect("a frame");
        document.add_frame(second);
        let frames = document.palette_of(Source::Frames, palette::MOST);
        assert_eq!(frames.colours, [INK, PAPER, RED], "the ink thirty times, and each other once");
        assert_eq!(frames.found, 3);
        assert_eq!(document.extract_palette(Source::Frames, palette::MOST), 3);

        // What is painted in a frame is a colour of the frames from then on.
        document.checkpoint();
        document.line(1, (0, 0), (9, 0), BLUE, None);
        assert_eq!(document.extract_palette(Source::Frames, palette::MOST), 4);
        assert_eq!(colours(&document), Some(vec![INK, BLUE, PAPER, RED]));
        assert_eq!(
            document.extract_palette(Source::Frames, 3),
            3,
            "kept to three: the colours are cut apart"
        );
        assert_eq!(document.palette.as_ref().map(|palette| palette.found), Some(4));
    }

    #[test]
    fn turning_on_the_indexed_mode_takes_every_frame_to_the_palette_and_is_one_step() {
        let mut document = wearing_two();
        // A colour no palette holds, four pixels of it over what showed nothing in the second frame.
        document.checkpoint();
        document.line(1, (0, 0), (3, 0), BLUE, None);
        document.checkpoint();
        let before: Vec<Vec<u8>> = (0..2).map(|index| top(&document, index)).collect();

        // With no palette to show the colours of, the mode does not come on.
        assert!(!document.set_indexed(true));
        assert!(!document.indexed);
        assert_eq!(top(&document, 1), before[1]);
        document.extract_palette(Source::Sheet, palette::MOST);
        assert_eq!(document.extract_palette(Source::Frames, 1), 1);
        assert_eq!(colours(&document), Some(vec![INK]), "one colour, the ink");
        assert!(!document.indexed, "extracting is not turning on");
        assert_eq!((0..2).map(|index| top(&document, index)).collect::<Vec<_>>(), before);

        assert!(document.set_indexed(true));
        assert!(document.indexed);
        assert!(document.can_undo(), "the taking of the frames is a step under way");
        assert_eq!(
            document.dirty,
            Rect::new(0, 0, 10, 8),
            "both frames were written in, each over its whole frame"
        );
        document.checkpoint();
        for index in 0..2 {
            assert!(
                top(&document, index)
                    .chunks_exact(4)
                    .all(|pixel| pixel[3] == 0 || pixel == INK.0),
                "frame {index} shows the ink alone"
            );
        }
        assert_eq!(at(&document, 2, 2), INK.0, "the paper's colour went with the rest");

        // One step back: the pixels as they stood, and the mode off with them.
        assert!(document.undo());
        assert!(!document.indexed);
        assert_eq!((0..2).map(|index| top(&document, index)).collect::<Vec<_>>(), before);
        assert!(document.redo());
        assert!(document.indexed);
        assert_ne!(top(&document, 1), before[1]);

        // Turning it off changes no pixel, and is a step.
        document.checkpoint();
        let snapped: Vec<Vec<u8>> = (0..2).map(|index| top(&document, index)).collect();
        assert!(document.set_indexed(false));
        assert!(!document.indexed);
        assert_eq!((0..2).map(|index| top(&document, index)).collect::<Vec<_>>(), snapped);
        assert!(document.undo());
        assert!(document.indexed, "on again with the step");

        // An empty palette is none to show the colours of.
        document.palette = Some(Palette::of([paint::CLEAR; 3].into_iter(), palette::MOST));
        assert!(document.set_indexed(false));
        assert!(!document.set_indexed(true));
    }

    #[test]
    fn in_the_indexed_mode_whatever_is_written_in_a_frame_shows_the_palette_s_colours() {
        let mut document = framed();
        document.set_palette(Palette::of([INK.0, RED.0].into_iter(), palette::MOST));
        assert_eq!(colours(&document), Some(vec![INK, RED]), "as many each, the lesser colour first");
        assert!(document.set_indexed(true));
        assert_eq!(document.dirty, Rect::default(), "the frame showed the ink already");
        document.checkpoint();
        let before = top(&document, 0);

        // A colour near the red, written with the pencil, shows the red.
        document.line(0, (0, 0), (9, 0), Colour::rgb(0xF0, 0x10, 0x10), None);
        assert_eq!(at(&document, 0, 0), RED.0);
        assert_eq!(at(&document, 5, 0), RED.0);
        // The fill writes a colour near the ink's over what showed nothing, and the ink shows.
        document.fill(0, (0, 7), Colour::rgb(0x21, 0x3F, 0x82), None);
        assert_eq!(at(&document, 0, 7), INK.0);
        assert_eq!(at(&document, 9, 7), INK.0);
        assert!(top(&document, 0)
            .chunks_exact(4)
            .all(|pixel| pixel == RED.0 || pixel == INK.0));
        // The eraser leaves nothing, and nothing is no colour to take.
        document.erase(0, (0, 0), (0, 0), None);
        assert_eq!(at(&document, 0, 0), paint::CLEAR);

        // What the step wrote goes back as it stood, and comes again as it was taken.
        assert!(document.undo());
        assert_eq!(top(&document, 0), before);
        assert!(document.redo());
        assert_eq!(at(&document, 0, 0), paint::CLEAR);
        assert_eq!(at(&document, 1, 0), RED.0);
        assert_eq!(at(&document, 0, 7), INK.0);
        document.checkpoint();

        // A frame that joins the document shows the palette's colours from the first.
        let mut stray = document.frame_from_slice(0, "stray".into()).expect("a frame");
        stray.layers[0].bgra[0..4].copy_from_slice(&Colour::rgb(0x30, 0x50, 0x90).0);
        let index = document.add_frame(stray);
        assert_eq!(top(&document, index)[0..4], INK.0[..]);
        // One that joins while the document is not indexed keeps what it came with.
        assert!(document.set_indexed(false));
        let free = document.add_frame(document.frame_from_slice(0, "free".into()).expect("a frame"));
        assert_eq!(top(&document, free)[0..4], [0xFF, 0x00, 0xFF, 0][..], "the key colour, showing nothing");

        // After the step has taken the frame whole, as turning it does, what is written is taken to the palette
        // still, and the whole frame may be.
        assert!(document.set_indexed(true));
        document.checkpoint();
        let stood = document.frames[0].clone();
        document.rotate(0, 1);
        document.line(0, (0, 0), (7, 0), Colour::rgb(0xF0, 0x10, 0x10), None);
        assert_eq!(at(&document, 0, 0), RED.0);
        assert!(document.undo());
        assert_eq!(document.frames[0].layers, stood.layers, "the pixels before the step");
        assert!(document.redo());
        assert_eq!(at(&document, 0, 0), RED.0);
    }

    #[test]
    fn a_palette_the_indexed_document_takes_up_takes_the_frames_with_it() {
        let mut document = framed();
        document.set_palette(Palette::of([INK.0, RED.0].into_iter(), palette::MOST));
        assert!(document.set_indexed(true));
        document.checkpoint();
        document.line(0, (0, 0), (9, 0), RED, None);
        document.checkpoint();
        let before = top(&document, 0);

        // The palette narrows to the ink: the red line goes with it, as a step.
        assert_eq!(document.extract_palette(Source::Sheet, 1), 1);
        assert!(document.can_undo());
        assert_eq!(at(&document, 0, 0), INK.0);
        assert_eq!(document.dirty, document.frames[0].rect());
        assert!(document.undo());
        assert_eq!(top(&document, 0), before);
        assert!(document.redo());
        assert_eq!(at(&document, 0, 0), INK.0);
        let redone = top(&document, 0);

        // Outside the indexed mode a new palette changes no pixel, and is no step.
        assert!(document.set_indexed(false));
        document.checkpoint();
        let steps = document.undo.len();
        assert_eq!(document.extract_palette(Source::Sheet, palette::MOST), 1);
        assert_eq!(colours(&document), Some(vec![INK]));
        document.checkpoint();
        assert_eq!(document.undo.len(), steps, "nothing to undo");
        assert_eq!(top(&document, 0), redone);
    }

    // Batch operations.

    /// `document()` with a frame of each of its first two slices: a blob of ink in each.
    fn inked_two() -> Document {
        let mut document = document();
        for (index, name) in [(0usize, "first"), (1, "second")] {
            document.checkpoint();
            let frame = document.frame_from_slice(index, name.into()).expect("a frame");
            document.add_frame(frame);
        }
        document
    }

    /// Whether the pixel at (`x`, `y`) of the frame at `index` shows nothing.
    fn shows_nothing(document: &Document, index: usize, x: i32, y: i32) -> bool {
        let frame = &document.frames[index];
        let at = ((y * frame.w + x) * 4) as usize;
        frame.top().expect("a layer").bgra[at + 3] == 0
    }

    #[test]
    fn a_batch_is_done_to_the_frames_asked_for_as_one_step_as_it_was_previewed() {
        let mut document = inked_two();
        let outline = Batch::Outline {
            colour: BLUE,
            corners: false,
        };
        // Around a four by four blob: the sixteen pixels that show nothing, edge to edge with it.
        let (first, set) = document.previewed(0, &outline, None).expect("a frame");
        let (second, set_again) = document.previewed(1, &outline, None).expect("a frame");
        assert_eq!((set, set_again), (16, 16));
        assert_eq!((first.w, first.h), (10, 8));
        assert_eq!(first.pixel(2, 1), Some(BLUE.0));
        assert_eq!(first.pixel(1, 1).map(|pixel| pixel[3]), Some(0), "not at a corner");
        assert!(document.previewed(7, &outline, None).is_none(), "no such frame");
        // Looking changes nothing.
        assert!(shows_nothing(&document, 0, 2, 1));

        document.checkpoint();
        assert_eq!(
            document.batch(&[0, 1, 7], &outline, None),
            32,
            "the frame that is not there is nothing"
        );
        assert_eq!(
            document.dirty,
            Rect::new(0, 0, 10, 8),
            "both frames, each over its whole frame"
        );
        assert_eq!(
            document.frame_picture(0),
            Some(first),
            "what was previewed is what was done"
        );
        assert_eq!(document.frame_picture(1), Some(second));

        // One step takes both back, and brings both again.
        let done: Vec<Vec<u8>> = (0..2).map(|index| top(&document, index)).collect();
        assert!(document.undo());
        assert!((0..2).all(|index| top(&document, index)
            .chunks_exact(4)
            .all(|pixel| pixel != BLUE.0)));
        assert!(document.redo());
        assert_eq!(
            (0..2).map(|index| top(&document, index)).collect::<Vec<_>>(),
            done
        );
        document.checkpoint();
        let steps = document.undo.len();

        // Kept to a selection; and in the indexed mode, what it sets takes the palette's colours, and the preview
        // says so beforehand.
        let inside = Rect::new(1, 1, 8, 6);
        let replace = Batch::Replace {
            from: INK,
            to: RED,
            tolerance: 0,
        };
        assert_eq!(document.batch(&[0], &replace, Some(inside)), 16);
        document.checkpoint();
        assert_eq!(document.undo.len(), steps + 1, "a step of its own");
        document.set_palette(Palette::of([INK.0].into_iter(), palette::MOST));
        assert!(document.set_indexed(true));
        document.checkpoint();
        // The outline drawn before is the ink's colour now too, so thirty-two pixels are the ink's.
        let (shown, set) = document.previewed(0, &replace, Some(inside)).expect("a frame");
        assert_eq!(set, 32);
        assert!(
            shown
                .bgra
                .chunks_exact(4)
                .all(|pixel| pixel[3] == 0 || pixel == INK.0),
            "the red would take the ink, the palette's only colour"
        );
        assert_eq!(document.batch(&[0], &replace, Some(inside)), set);
        assert_eq!(document.frame_picture(0), Some(shown));
        // Two steps were made since the outline: the replace, and the indexed mode coming on. The last batch set
        // pixels the palette took straight back, and a step that changes nothing is none. Taken back, the mode's
        // step leaves the replace on the stack.
        assert!(document.undo());
        assert_eq!(document.undo.len(), steps + 1);
        assert!(document.undo());
        assert!(!document.indexed, "the mode came on as a step, and goes off with it");
    }

    // The layers of a frame.

    const RED_PX: [u8; 4] = [0, 0, 255, 255];
    const GREEN_PX: [u8; 4] = [0, 255, 0, 255];
    const BLUE_PX: [u8; 4] = [255, 0, 0, 255];
    const YELLOW_PX: [u8; 4] = [0, 255, 255, 255];

    /// A layer of `w x h` pixels, each `colour`, called `name` when that is something.
    fn solid(w: i32, h: i32, colour: [u8; 4], name: &str) -> Layer {
        Layer {
            bgra: colour.iter().copied().cycle().take((w * h * 4) as usize).collect(),
            name: (!name.is_empty()).then(|| name.to_owned()),
        }
    }

    /// A document of one frame, 4 x 3, one layer of paper called nothing.
    fn floored() -> Document {
        let mut document = Document::empty();
        document
            .frames
            .push(Frame::from_bgra(4, 3, PAPER.0.repeat(12), "ground").expect("a frame"));
        document
    }

    /// The layers of frame 0, one line each: what it is called, or `-`, and the colour of its first pixel as
    /// blue, green, red, alpha.
    fn layers_shown(document: &Document) -> Vec<String> {
        document.frames[0]
            .layers
            .iter()
            .map(|layer| {
                let [blue, green, red, alpha] = layer.bgra[..4].try_into().expect("a pixel");
                format!("{}:{blue:02x}{green:02x}{red:02x}{alpha:02x}", layer.name.as_deref().unwrap_or("-"))
            })
            .collect()
    }

    /// `colour` as the lines of `layers_shown` end.
    fn px(colour: [u8; 4]) -> String {
        let [blue, green, red, alpha] = colour;
        format!("{blue:02x}{green:02x}{red:02x}{alpha:02x}")
    }

    /// How many bytes of pixels the steps to undo keep.
    fn kept_bytes(document: &Document) -> usize {
        document.undo.iter().map(Step::bytes).sum()
    }

    #[test]
    fn a_layer_put_in_is_one_step_that_keeps_the_layer_alone() {
        let mut document = floored();
        document.checkpoint();
        assert_eq!(document.add_layer(0, 0, solid(4, 3, RED_PX, "red")), Some(0), "under the paper");
        document.checkpoint();
        assert_eq!(document.add_layer(0, 7, solid(4, 3, BLUE_PX, "blue")), Some(2), "past the top is on top");
        document.checkpoint();
        assert_eq!(
            layers_shown(&document),
            [format!("red:{}", px(RED_PX)), format!("-:{}", px(PAPER.0)), format!("blue:{}", px(BLUE_PX))]
        );
        // Two steps, each keeping one layer's pixels: 4 x 3 x 4 bytes, and not the whole frame both ways.
        assert_eq!(kept_bytes(&document), 2 * 48);
        assert!(document.undo());
        assert_eq!(layers_shown(&document), [format!("red:{}", px(RED_PX)), format!("-:{}", px(PAPER.0))]);
        assert!(document.undo());
        assert_eq!(layers_shown(&document), [format!("-:{}", px(PAPER.0))]);
        assert!(!document.undo());
        assert!(document.redo());
        assert!(document.redo());
        assert_eq!(document.frames[0].layers.len(), 3);
        // No frame, nothing put in, and nothing to undo.
        document = forgettable(document);
        document.checkpoint();
        assert_eq!(document.add_layer(3, 0, solid(4, 3, RED_PX, "red")), None);
        document.checkpoint();
        assert!(!document.undo());
    }

    #[test]
    fn a_layer_taken_out_and_one_changed_in_place_are_one_step_each() {
        let paper = format!("-:{}", px(PAPER.0));
        // The last layer stays.
        let mut document = floored();
        document.checkpoint();
        assert!(!document.remove_layer(0, 0), "one layer, and it stays");
        document.checkpoint();
        assert!(!document.undo());
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document.add_layer(0, 2, solid(4, 3, BLUE_PX, "blue"));
        document = forgettable(document);
        document.checkpoint();
        assert!(!document.remove_layer(0, 7));
        document.checkpoint();
        assert!(!document.undo(), "nothing there to take");
        document.checkpoint();
        assert!(document.remove_layer(0, 1));
        document.checkpoint();
        assert_eq!(layers_shown(&document), [paper.clone(), format!("blue:{}", px(BLUE_PX))]);
        assert_eq!(kept_bytes(&document), 48, "the step that took the layer out keeps that layer alone");
        assert!(document.undo());
        assert_eq!(
            layers_shown(&document),
            [paper.clone(), format!("red:{}", px(RED_PX)), format!("blue:{}", px(BLUE_PX))]
        );
        assert!(document.redo());
        assert_eq!(layers_shown(&document), [paper.clone(), format!("blue:{}", px(BLUE_PX))]);
        document.checkpoint();
        // Changed in place: the one that stood is what the step keeps, and the frame shows the new one.
        assert!(document.replace_layer(0, 1, solid(4, 3, GREEN_PX, "green")));
        document.checkpoint();
        assert_eq!(layers_shown(&document), [paper.clone(), format!("green:{}", px(GREEN_PX))]);
        assert_eq!(kept_bytes(&document), 48 + 96, "the one that stood and the one that stands");
        assert!(document.undo());
        assert_eq!(layers_shown(&document), [paper.clone(), format!("blue:{}", px(BLUE_PX))]);
        assert!(document.redo());
        assert_eq!(layers_shown(&document)[1], format!("green:{}", px(GREEN_PX)));
        // A layer of another size than the frame is not put in place of one, and nothing is noted.
        document.checkpoint();
        assert!(!document.replace_layer(0, 1, solid(3, 3, GREEN_PX, "green")));
        assert!(!document.replace_layer(0, 9, solid(4, 3, GREEN_PX, "green")));
        document.checkpoint();
        assert_eq!(document.undo.len(), 2, "the refusals made no step");
        // The lowest layer goes too when another is under it to stay: it is one of the frame's layers like the rest.
        assert!(document.remove_layer(0, 0));
        document.checkpoint();
        assert_eq!(layers_shown(&document), [format!("green:{}", px(GREEN_PX))]);
    }

    #[test]
    fn a_layer_carried_to_another_place_goes_back_whence_it_came() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document.add_layer(0, 2, solid(4, 3, BLUE_PX, "blue"));
        document.add_layer(0, 3, solid(4, 3, GREEN_PX, "green"));
        document = forgettable(document);
        let stood = layers_shown(&document);
        assert_eq!(stood.len(), 4);
        document.checkpoint();
        assert!(document.move_layer(0, 0, 2), "the paper under the blue");
        assert_eq!(
            layers_shown(&document),
            [
                format!("red:{}", px(RED_PX)),
                format!("blue:{}", px(BLUE_PX)),
                format!("-:{}", px(PAPER.0)),
                format!("green:{}", px(GREEN_PX))
            ]
        );
        assert_eq!(document.dirty, Rect::new(0, 0, 4, 3), "the whole frame shows otherwise");
        document.checkpoint();
        // Carrying is taking out and putting in: the step keeps the layer twice over, once each way.
        assert_eq!(kept_bytes(&document), 2 * 48);
        assert!(document.undo());
        assert_eq!(layers_shown(&document), stood, "back whence it came");
        assert!(document.redo());
        assert_eq!(layers_shown(&document)[2], format!("-:{}", px(PAPER.0)));
        document.checkpoint();
        assert!(document.move_layer(0, 3, 0), "the top one under all");
        assert_eq!(layers_shown(&document)[0], format!("green:{}", px(GREEN_PX)));
        document.checkpoint();
        assert!(document.undo());
        assert!(document.undo());
        assert_eq!(layers_shown(&document), stood);
        // Whence to the same place is no step, nor a layer there is not.
        document.checkpoint();
        assert!(!document.move_layer(0, 1, 1));
        assert!(!document.move_layer(0, 9, 0));
        assert!(!document.move_layer(4, 0, 1));
        document.checkpoint();
        assert!(!document.undo());
    }

    #[test]
    fn what_a_layer_is_called_is_a_step_and_no_name_for_a_file_is_refused() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document = forgettable(document);
        document.checkpoint();
        document.rename_layer(0, 1, Some("  staff ")).expect("a name");
        document.checkpoint();
        assert_eq!(document.frames[0].layers[1].name.as_deref(), Some("staff"), "trimmed");
        assert_eq!(kept_bytes(&document), 0, "a name keeps no pixels");
        assert!(document.undo());
        assert_eq!(document.frames[0].layers[1].name.as_deref(), Some("red"));
        assert!(document.redo());
        assert_eq!(document.frames[0].layers[1].name.as_deref(), Some("staff"));
        document.checkpoint();
        document.rename_layer(0, 1, None).expect("called nothing");
        document.checkpoint();
        assert_eq!(document.frames[0].layers[1].name, None);
        assert!(document.undo());
        assert_eq!(document.frames[0].layers[1].name.as_deref(), Some("staff"));
        let steps = document.undo.len();
        document.checkpoint();
        // Called what it is already is no step, and nor are the refusals.
        document.rename_layer(0, 1, Some("staff")).expect("the same name");
        for refused in [".", "..", "a/b"] {
            assert!(document.rename_layer(0, 1, Some(refused)).is_err(), "{refused:?}");
        }
        assert!(document.rename_layer(0, 9, Some("x")).is_err(), "no layer there");
        document.checkpoint();
        assert_eq!(document.undo.len(), steps, "the refusals and the name it already had noted nothing");
        // Nothing said is no name, which is what it takes to call a layer nothing.
        document.checkpoint();
        document.rename_layer(0, 1, Some("  ")).expect("nothing said");
        document.checkpoint();
        assert_eq!(document.frames[0].layers[1].name, None);
        assert!(document.undo());
        assert_eq!(document.frames[0].layers[1].name.as_deref(), Some("staff"));
    }

    #[test]
    fn pixels_written_in_a_layer_below_the_top_leave_the_top_as_it_was() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document = forgettable(document);
        document.checkpoint();
        let written = document.edit_layer(0, 0, |edit| {
            paint::line(edit, (0, 0), (3, 2), BLUE_PX, None);
        });
        document.checkpoint();
        assert_eq!(written, Rect::new(0, 0, 4, 3));
        assert_eq!(layers_shown(&document)[0], format!("-:{}", px(BLUE_PX)), "the paper's layer, where the line begins");
        assert_eq!(layers_shown(&document)[1], format!("red:{}", px(RED_PX)), "the top layer as it was");
        // Only the blocks written in are kept: the frame is smaller than one block, so the one block of the
        // layer written in, once.
        assert_eq!(kept_bytes(&document), 4 * 3 * 4, "the blocks of the one layer written in");
        assert!(document.undo());
        assert_eq!(layers_shown(&document)[0], format!("-:{}", px(PAPER.0)));
        assert!(document.redo());
        assert_eq!(layers_shown(&document)[0], format!("-:{}", px(BLUE_PX)));
        // No such layer: nothing is written and nothing kept.
        document.checkpoint();
        assert!(document
            .edit_layer(0, 5, |edit| {
                paint::line(edit, (0, 0), (3, 2), BLUE_PX, None);
            })
            .is_empty());
        document.checkpoint();
        assert_eq!(document.undo.len(), 1);
    }

    #[test]
    fn a_step_that_writes_in_a_layer_and_puts_one_in_under_it_is_undone_from_the_end() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document = forgettable(document);
        document.checkpoint();
        document.edit_layer(0, 1, |edit| {
            paint::line(edit, (0, 0), (0, 0), BLUE_PX, None);
        });
        // Two layers go in under the layer written in, which moves up two places.
        document.splice(0, 0, 0, vec![solid(4, 3, YELLOW_PX, "yellow"), solid(4, 3, GREEN_PX, "green")]);
        document.checkpoint();
        assert_eq!(
            layers_shown(&document),
            [
                format!("yellow:{}", px(YELLOW_PX)),
                format!("green:{}", px(GREEN_PX)),
                format!("-:{}", px(PAPER.0)),
                format!("red:{}", px(BLUE_PX)),
            ],
            "the red layer, written in at its corner, two places up"
        );
        assert!(document.undo());
        assert_eq!(
            layers_shown(&document),
            [format!("-:{}", px(PAPER.0)), format!("red:{}", px(RED_PX))],
            "the layers that came in go first, then the pixel that was written stands as it did"
        );
        assert!(document.redo());
        assert_eq!(document.frames[0].layers[3].bgra[..4], BLUE_PX, "the red layer, written in at its corner");
    }

    #[test]
    fn a_step_that_renames_a_layer_and_carries_it_is_undone_the_other_way_round() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document.add_layer(0, 2, solid(4, 3, BLUE_PX, "blue"));
        document = forgettable(document);
        document.checkpoint();
        document.rename_layer(0, 2, Some("sky")).expect("a name");
        assert!(document.move_layer(0, 2, 1));
        document.checkpoint();
        assert_eq!(
            layers_shown(&document),
            [
                format!("-:{}", px(PAPER.0)),
                format!("sky:{}", px(BLUE_PX)),
                format!("red:{}", px(RED_PX))
            ]
        );
        assert!(document.undo());
        assert_eq!(
            layers_shown(&document),
            [
                format!("-:{}", px(PAPER.0)),
                format!("red:{}", px(RED_PX)),
                format!("blue:{}", px(BLUE_PX))
            ],
            "carried back first, so that the name is given back to the layer that had it"
        );
        assert!(document.redo());
        assert_eq!(layers_shown(&document)[1], format!("sky:{}", px(BLUE_PX)));
    }

    #[test]
    fn a_frame_changed_whole_after_its_layers_moved_keeps_the_frame_as_it_stood_before_the_step() {
        let mut document = floored();
        document.add_layer(0, 1, solid(4, 3, RED_PX, "red"));
        document = forgettable(document);
        let stood = document.frames[0].clone();
        document.checkpoint();
        assert!(document.remove_layer(0, 1));
        document.rename_layer(0, 0, Some("ground")).expect("a name");
        // Turned: the whole frame is kept, as it stood when the step began, and what was noted of its layers
        // on the way is folded into that.
        document.rotate(0, 1);
        document.checkpoint();
        assert_eq!(document.undo.len(), 1, "one step");
        let step = &document.undo[0];
        assert!(
            step.changes.iter().all(|change| matches!(change, Change::Frame { .. })),
            "the whole frame alone: {step:?}"
        );
        assert_eq!((document.frames[0].w, document.frames[0].h), (3, 4));
        assert!(document.undo());
        assert_eq!(
            (document.frames[0].w, document.frames[0].h, document.frames[0].layers.clone(), document.frames[0].name.clone()),
            (stood.w, stood.h, stood.layers.clone(), stood.name.clone()),
            "as it stood, its number apart"
        );
        assert!(document.redo());
        assert_eq!((document.frames[0].w, document.frames[0].h), (3, 4));
        assert_eq!(document.frames[0].layers.len(), 1);
        assert_eq!(document.frames[0].layers[0].name.as_deref(), Some("ground"));
    }
}
