//! The tiles on screen, kept from frame to frame and let go of gpui's atlas when they leave.

use std::{collections::HashMap, sync::Arc};

use gpui::{RenderImage, Window};
use image::ImageBuffer;
use sprite_core::{Rect, SheetImage, Viewport, tiles};

/// Tiles generated in one frame at most; the rest wait for the next frame.
const PER_FRAME: usize = 12;

/// Tiles kept. Each is at most 256 KiB, so this is about 64 MB.
const KEPT: usize = 256;

/// A tile ready to paint: its pixels and its rectangle in canvas device pixels.
pub struct Tile {
    pub image: Arc<RenderImage>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

struct Kept {
    image: Arc<RenderImage>,
    /// Its place from the sheet's corner, in device pixels.
    place: tiles::TileBox,
    /// The frame that last asked for it.
    used: u64,
}

/// The tiles of one sheet at one scale, cut one way.
#[derive(Default)]
pub struct TileStore {
    /// The sheet the tiles show, by address.
    sheet: Option<usize>,
    /// The sheet's size, to tell which tiles show a given part of it.
    size: (i32, i32),
    scale: f32,
    /// Whether the tiles show the sheet as export writes it, its frames transparent.
    preview: bool,
    tiles: HashMap<(i32, i32), Kept>,
    frames: u64,
    /// Tiles the view needs that are not drawn yet.
    pub pending: usize,
}

impl TileStore {
    /// Every tile of `viewport` that meets a `view_w x view_h` canvas, in reading order.
    ///
    /// A missing tile is generated from `image` until the frame's budget runs out; the rest are counted in [`Self::pending`].
    /// With `hidden`, each tile leaves transparent what export leaves out of the slices it shows.
    ///
    /// A `rush` draws every missing tile this frame whatever the budget, for an image written over whole: its
    /// old tiles must not be seen a frame longer. Another image than the one before, or another scale, is a
    /// rush by itself, since there is nothing of it on screen to show meanwhile.
    pub fn tiles(
        &mut self,
        image: &Arc<SheetImage>,
        viewport: Viewport,
        view: (f32, f32),
        hidden: Option<&tiles::Preview>,
        rush: bool,
        window: &mut Window,
    ) -> Vec<Tile> {
        let sheet = Arc::as_ptr(image) as usize;
        let preview = hidden.is_some();
        let rush = rush
            || self.sheet != Some(sheet)
            || self.scale != viewport.scale
            || self.preview != preview;
        if rush {
            self.forget(window);
            self.sheet = Some(sheet);
            self.size = (image.w, image.h);
            self.scale = viewport.scale;
            self.preview = preview;
        }
        self.frames += 1;
        self.pending = 0;
        let Some((first_col, last_col, first_row, last_row)) = visible(image, viewport, view)
        else {
            return Vec::new();
        };
        let rect = image.rect();
        let span = tiles::tile_span(viewport.scale);
        let mut out = Vec::new();
        let mut budget = if rush { usize::MAX } else { PER_FRAME };
        for row in first_row..=last_row {
            for col in first_col..=last_col {
                let key = (col, row);
                if let Some(kept) = self.tiles.get_mut(&key) {
                    kept.used = self.frames;
                    out.push(Tile::new(kept.image.clone(), kept.place, viewport));
                    continue;
                }
                if budget == 0 {
                    self.pending += 1;
                    continue;
                }
                budget -= 1;
                let src = tiles::tile_rect(col, row, span, rect.w, rect.h);
                let (place, pixels) = tiles::render(image, src, viewport.scale, hidden);
                let buffer = ImageBuffer::from_raw(place.w.max(0) as u32, place.h.max(0) as u32, pixels)
                    .expect("the buffer holds the tile");
                let frame = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                out.push(Tile::new(frame.clone(), place, viewport));
                self.tiles.insert(
                    key,
                    Kept {
                        image: frame,
                        place,
                        used: self.frames,
                    },
                );
            }
        }
        self.trim(window);
        out
    }

    /// Forgets every tile, freeing them from the atlas.
    pub fn clear(&mut self, window: &mut Window) {
        self.forget(window);
        self.sheet = None;
    }

    /// How many tiles are kept.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    /// Lets go of the tiles that show any part of `dirty`, a rectangle of the sheet, so that they are cut again.
    pub fn invalidate(&mut self, dirty: Rect, window: &mut Window) {
        if dirty.is_empty() || self.sheet.is_none() {
            return;
        }
        let span = tiles::tile_span(self.scale);
        self.tiles.retain(|&(col, row), kept| {
            let shows = tiles::tile_rect(col, row, span, self.size.0, self.size.1).intersects(dirty);
            if shows {
                release(kept.image.clone(), window);
            }
            !shows
        });
    }

    /// Lets the tiles nobody looked at for the longest go, until at most [`KEPT`] remain.
    fn trim(&mut self, window: &mut Window) {
        while self.tiles.len() > KEPT {
            let oldest = self
                .tiles
                .iter()
                .min_by_key(|(_, kept)| kept.used)
                .map(|(key, _)| *key);
            let Some(oldest) = oldest else { break };
            // Everything that is left is on screen this frame.
            if self.tiles[&oldest].used == self.frames {
                break;
            }
            if let Some(kept) = self.tiles.remove(&oldest) {
                release(kept.image, window);
            }
        }
    }

    fn forget(&mut self, window: &mut Window) {
        for (_, kept) in self.tiles.drain() {
            release(kept.image, window);
        }
    }
}

impl Tile {
    fn new(image: Arc<RenderImage>, place: tiles::TileBox, viewport: Viewport) -> Self {
        Self {
            image,
            x: viewport.x as i32 + place.x,
            y: viewport.y as i32 + place.y,
            w: place.w,
            h: place.h,
        }
    }
}

fn release(image: Arc<RenderImage>, window: &mut Window) {
    if let Err(error) = window.drop_image(image) {
        log::error!("canvas: a tile stayed in the atlas: {error}");
    }
}

/// The tile columns and rows, first and last, that can meet the canvas. `None` when the sheet is out of it.
fn visible(
    image: &SheetImage,
    viewport: Viewport,
    view: (f32, f32),
) -> Option<(i32, i32, i32, i32)> {
    let rect = image.rect();
    let span = tiles::tile_span(viewport.scale);
    let (cols, rows) = tiles::tile_counts(span, rect.w, rect.h);
    // A tile's width on screen, in device pixels.
    let step = span as f32 * viewport.scale;
    let (vw, vh) = view;
    let (sheet_w, sheet_h) = (
        rect.w as f32 * viewport.scale,
        rect.h as f32 * viewport.scale,
    );
    if viewport.x >= vw
        || viewport.x + sheet_w <= 0.0
        || viewport.y >= vh
        || viewport.y + sheet_h <= 0.0
    {
        return None;
    }
    let range = |offset: f32, view: f32, count: i32| {
        // One spare device pixel on each side covers the rounding of a tile's edge.
        let first = ((-offset - 1.0) / step).floor().max(0.0) as i32;
        let last = (((view - offset + 1.0) / step).floor() as i32).min(count - 1);
        (first, last)
    };
    let (first_col, last_col) = range(viewport.x, vw, cols);
    let (first_row, last_row) = range(viewport.y, vh, rows);
    Some((first_col, last_col, first_row, last_row))
}

#[cfg(test)]
mod tests {
    use gpui::{EmptyView, TestAppContext};
    use sprite_core::{Rect, SheetImage, Viewport};

    use super::TileStore;

    #[gpui::test]
    fn invalidating_a_part_lets_go_of_only_the_tiles_that_show_it(cx: &mut TestAppContext) {
        let (_view, cx) = cx.add_window_view(|_, _| EmptyView);
        cx.update(|window, _| {
            let image = Arc::new(SheetImage::new(600, 600));
            let viewport = Viewport::new(0.0, 0.0, 1.0);
            let mut store = TileStore::default();
            assert_eq!(store.tiles(&image, viewport, (600.0, 600.0), None, false, window).len(), 9);
            assert_eq!(store.len(), 9);

            // Inside the top tile of the middle column, and nowhere else.
            store.invalidate(Rect::new(300, 10, 5, 5), window);
            assert_eq!(store.len(), 8);

            // Across a corner where four tiles meet, one of them gone already.
            store.invalidate(Rect::new(250, 250, 20, 20), window);
            assert_eq!(store.len(), 5);

            store.invalidate(Rect::default(), window);
            assert_eq!(store.len(), 5, "an empty rectangle shows in no tile");

            // Asked for again, the tiles are cut again.
            assert_eq!(store.tiles(&image, viewport, (600.0, 600.0), None, false, window).len(), 9);
            assert_eq!(store.len(), 9);
        });
    }

    #[gpui::test]
    fn a_rush_cuts_every_tile_at_once(cx: &mut TestAppContext) {
        let (_view, cx) = cx.add_window_view(|_, _| EmptyView);
        cx.update(|window, _| {
            // A hundred tiles to the view, more than a frame's budget of twelve.
            let image = Arc::new(SheetImage::new(2400, 2400));
            let viewport = Viewport::new(0.0, 0.0, 1.0);
            let view = (2400.0, 2400.0);
            let mut store = TileStore::default();
            // Another image than the one before, here the first, is a rush by itself.
            assert_eq!(store.tiles(&image, viewport, view, None, false, window).len(), 100);
            assert_eq!(store.pending, 0);

            // Thirty-six tiles gone: they come back twelve at a frame.
            store.invalidate(Rect::new(0, 0, 1536, 1536), window);
            assert_eq!(store.len(), 64);
            assert_eq!(store.tiles(&image, viewport, view, None, false, window).len(), 76);
            assert_eq!(store.pending, 24);
            assert_eq!(store.tiles(&image, viewport, view, None, false, window).len(), 88);
            assert_eq!(store.pending, 12);

            // An image written over whole: every tile is cut again, in one go.
            store.invalidate(Rect::new(0, 0, 1536, 1536), window);
            let cut = store.tiles(&image, viewport, view, None, true, window);
            assert_eq!((cut.len(), store.pending), (100, 0));
            assert_eq!(store.len(), 100);
        });
    }

    use std::sync::Arc;
}

