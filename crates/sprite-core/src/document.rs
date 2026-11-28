//! The open sheet as the editor changes it: its slices, which of them are selected, and the way back.

use std::{cell::RefCell, sync::Arc};

use anyhow::{Context as _, Result, bail};

use crate::{
    SheetImage,
    background::Background,
    colour::Colour,
    export,
    rect::Rect,
    slicer::{self, Slice, SliceParams, SliceRun},
};

/// Steps kept to go back through.
const UNDO_STEPS: usize = 200;

/// The slices of one sheet as they stand, with the steps back to how they stood before.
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
    /// The part of the sheet whose pixels were changed by the last edit and so must be drawn again; empty when
    /// the edit only moved the selection.
    pub dirty: Rect,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// How everything stood when the step under way began, until it turns out whether the step changed anything.
    pending: Option<Snapshot>,
    /// The box of key colour of each slice, counted from the slice's corner, once asked for.
    frames: RefCell<Vec<Option<Option<Rect>>>>,
}

/// How the document stood at one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Snapshot {
    background: Background,
    params: SliceParams,
    slices: Vec<Slice>,
    ignored: Vec<Rect>,
    selection: Vec<usize>,
}

impl Document {
    /// A document with no sheet and no slices, until a sheet is opened.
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
            undo: Vec::new(),
            redo: Vec::new(),
            pending: None,
            frames: RefCell::new(Vec::new()),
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

    /// Starts a step: whatever changes until the next step begins is undone together, back to how everything is now.
    pub fn checkpoint(&mut self) {
        self.close();
        self.pending = Some(Snapshot::of(self));
    }

    /// Puts the step under way among those to undo, if it changed anything.
    fn close(&mut self) {
        if let Some(before) = self.pending.take()
            && before.no_longer_stands(self)
        {
            self.undo.push(before);
            if self.undo.len() > UNDO_STEPS {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    /// Takes back the last step that changed something. Whether there was one.
    pub fn undo(&mut self) -> bool {
        self.close();
        let Some(before) = self.undo.pop() else {
            return false;
        };
        self.redo.push(Snapshot::of(self));
        self.restore(before);
        true
    }

    /// Brings back a step that was taken back. Whether there was one.
    pub fn redo(&mut self) -> bool {
        self.close();
        let Some(after) = self.redo.pop() else {
            return false;
        };
        self.undo.push(Snapshot::of(self));
        self.restore(after);
        true
    }

    /// Whether a step is there to take back, counting the one under way.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
            || self
                .pending
                .as_ref()
                .is_some_and(|before| before.no_longer_stands(self))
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
        } = snapshot;
        self.background = background;
        self.params = params;
        self.slices = slices;
        self.ignored = ignored;
        self.selection = selection;
        self.whole();
    }

    /// Notes that every pixel of the sheet may have changed.
    fn whole(&mut self) -> Rect {
        self.frames.borrow_mut().clear();
        self.dirty = self.source.rect();
        self.dirty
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
            if let Some(frame) = self.frames.borrow_mut().get_mut(*index) {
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
        if let Some(frame) = self.frames.borrow_mut().get_mut(index) {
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
        self.frames.borrow_mut().clear();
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
        self.frames.borrow_mut().clear();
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
        self.frames.borrow_mut().clear();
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
        self.frames.borrow_mut().clear();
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
        self.frames.borrow_mut().clear();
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
        self.frames.borrow_mut().clear();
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
        let mut frames = self.frames.borrow_mut();
        if frames.len() <= index {
            frames.resize(index + 1, None);
        }
        if let Some(found) = frames[index] {
            return found;
        }
        let found = export::key_box(&self.source, &self.background, rect);
        frames[index] = Some(found);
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
        }
    }

    /// Whether the document no longer stands as this snapshot, so a step changed something.
    fn no_longer_stands(&self, document: &Document) -> bool {
        self.background != document.background
            || self.params != document.params
            || self.slices != document.slices
            || self.ignored != document.ignored
            || self.selection != document.selection
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::Document;
    use crate::{
        SheetImage,
        background::Background,
        colour::Colour,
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
}
