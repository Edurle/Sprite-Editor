//! The tiles on screen, kept from frame to frame and let go of gpui's atlas when they leave.

use std::{collections::HashMap, sync::Arc};

use gpui::{RenderImage, Window};
use image::ImageBuffer;
use sprite_core::{SheetImage, Viewport, tiles};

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

/// The tiles of one sheet at one scale.
#[derive(Default)]
pub struct TileStore {
    /// The sheet the tiles show, by address.
    sheet: Option<usize>,
    scale: f32,
    tiles: HashMap<(i32, i32), Kept>,
    frames: u64,
    /// Tiles the view needs that are not drawn yet.
    pub pending: usize,
}

impl TileStore {
    /// Every tile of `viewport` that meets a `view_w x view_h` canvas, in reading order.
    ///
    /// A missing tile is generated from `image` until the frame's budget runs out; the rest are counted in [`Self::pending`].
    pub fn tiles(
        &mut self,
        image: &Arc<SheetImage>,
        viewport: Viewport,
        view: (f32, f32),
        window: &mut Window,
    ) -> Vec<Tile> {
        let sheet = Arc::as_ptr(image) as usize;
        if self.sheet != Some(sheet) || self.scale != viewport.scale {
            self.forget(window);
            self.sheet = Some(sheet);
            self.scale = viewport.scale;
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
        let mut budget = PER_FRAME;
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
                let (place, pixels) = tiles::render(image, src, viewport.scale);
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
