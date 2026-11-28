//! Nearest-neighbour tiles of a sheet: one BGRA buffer per tile.

use crate::{background::Background, document::Document, export, image::SheetImage, rect::Rect};

/// How many device pixels a tile is at most, on each side.
pub const TILE: i32 = 256;

/// How many sheet pixels a tile covers on each side at `scale`, so a tile is at most [`TILE`] device pixels wide.
pub fn tile_span(scale: f32) -> i32 {
    ((TILE as f32) / scale).floor().max(1.0) as i32
}

/// How many tile columns and rows cover a `sheet_w x sheet_h` sheet.
pub fn tile_counts(span: i32, sheet_w: i32, sheet_h: i32) -> (i32, i32) {
    let count = |len: i32| (len + span - 1) / span;
    (count(sheet_w), count(sheet_h))
}

/// Tile (`col`, `row`) of a sheet: the sheet rectangle it covers, cut at the sheet's edge.
pub fn tile_rect(col: i32, row: i32, span: i32, sheet_w: i32, sheet_h: i32) -> Rect {
    Rect::new(col * span, row * span, span, span).clip_to(Rect::new(0, 0, sheet_w, sheet_h))
}

/// Where a tile lands when its sheet is drawn: device pixels from the sheet's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TileBox {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// The place `src` takes at `scale`. Each edge is rounded onto a device pixel, so neighbouring tiles share an edge and leave no gap.
pub fn tile_box(src: Rect, scale: f32) -> TileBox {
    let place = |start: i32, end: i32| {
        let start = (start as f32 * scale).round() as i32;
        (start, (end as f32 * scale).round() as i32 - start)
    };
    let (x, w) = place(src.x, src.right());
    let (y, h) = place(src.y, src.bottom());
    TileBox { x, y, w, h }
}

/// What a tile leaves transparent besides the space outside the sheet: the pixels export makes transparent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub background: Background,
    /// Each slice with the box of key colour in it, counted from the slice's corner.
    pub slices: Vec<(Rect, Option<Rect>)>,
}

impl Preview {
    /// What `doc` holds now.
    pub fn of(doc: &Document) -> Self {
        Self {
            background: doc.background,
            slices: (0..doc.slices.len())
                .map(|index| (doc.slices[index].rect, doc.key_box(index)))
                .collect(),
        }
    }
}

/// Draws `src`, a part of `image`, at `scale`: its [`TileBox`] and its BGRA pixels.
///
/// Buffer pixel (`x`, `y`) takes the sheet pixel under the centre of the tile pixel `box.x + x`, `box.y + y`, measured from the sheet's corner. Outside the sheet the pixel is transparent, and with `preview` so is what export leaves out.
pub fn render(
    image: &SheetImage,
    src: Rect,
    scale: f32,
    preview: Option<&Preview>,
) -> (TileBox, Vec<u8>) {
    let b = tile_box(src, scale);
    let (w, h) = (b.w.max(0), b.h.max(0));
    let mut out = vec![0u8; (w * h * 4) as usize];
    if src.is_empty() || scale <= 0.0 || w == 0 || h == 0 {
        return (b, out);
    }
    // The sheet column under each buffer column.
    let columns: Vec<i32> = (0..w)
        .map(|x| (((b.x + x) as f32 + 0.5) / scale).floor() as i32)
        .collect();
    let stride = (image.w * 4) as usize;
    for y in 0..h {
        let sy = (((b.y + y) as f32 + 0.5) / scale).floor() as i32;
        if sy < 0 || sy >= image.h {
            continue;
        }
        let row = &mut out[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        for (pixel, sx) in row.chunks_exact_mut(4).zip(&columns) {
            if *sx >= 0 && *sx < image.w {
                let i = sy as usize * stride + *sx as usize * 4;
                pixel.copy_from_slice(&image.bgra[i..i + 4]);
            }
        }
    }
    if let Some(preview) = preview {
        hide(image, src, b, scale, &mut out, preview);
    }
    (b, out)
}

/// Makes transparent in `out` the pixels of the slices that `preview` shows and export leaves out.
fn hide(image: &SheetImage, src: Rect, b: TileBox, scale: f32, out: &mut [u8], preview: &Preview) {
    let (w, h) = (b.w.max(0), b.h.max(0));
    let mut hidden = vec![false; (w * h) as usize];
    for (slice, key) in &preview.slices {
        if !slice.intersects(src) {
            continue;
        }
        // The box of key colour as it lies in the sheet.
        let key = key.map(|key| key.translated(slice.x, slice.y));
        for y in slice.y.max(src.y)..slice.bottom().min(src.bottom()) {
            for x in slice.x.max(src.x)..slice.right().min(src.right()) {
                let from = image.pixel(x, y).expect("the slice and the tile lie on the sheet");
                if export::shown(&preview.background, key, x, y, from) {
                    continue;
                }
                let (first_x, last_x) = span(x, scale, b.x, w);
                let (first_y, last_y) = span(y, scale, b.y, h);
                for row in first_y..last_y {
                    for column in first_x..last_x {
                        hidden[(row * w + column) as usize] = true;
                    }
                }
            }
        }
    }
    for (pixel, hidden) in out.chunks_exact_mut(4).zip(hidden) {
        if hidden {
            pixel[3] = 0;
        }
    }
}

/// The buffer lines, the first and the first past the last, that show the sheet line `s`: those whose centre
/// `from` counts from lies over it.
fn span(s: i32, scale: f32, from: i32, count: i32) -> (i32, i32) {
    let over = |line: i32| (line as f32 * scale - 0.5).ceil() as i32 - from;
    (over(s).max(0), over(s + 1).min(count))
}

#[cfg(test)]
mod tests {
    use super::{Preview, TILE, render, tile_box, tile_counts, tile_rect, tile_span};
    use crate::{
        SheetImage,
        background::Background,
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    /// A `w x h` image whose pixel (x, y) is [x, y, x + y, 255].
    fn pattern(w: i32, h: i32) -> SheetImage {
        let mut bgra = Vec::new();
        for y in 0..h {
            for x in 0..w {
                bgra.extend_from_slice(&[x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        SheetImage::from_bgra(w, h, bgra).expect("sizes match")
    }

    fn pixel(out: &[u8], w: i32, x: i32, y: i32) -> Vec<u8> {
        out[((y * w + x) * 4) as usize..((y * w + x) * 4 + 4) as usize].to_vec()
    }

    #[test]
    fn a_whole_number_scale_gives_every_sheet_pixel_a_solid_square() {
        let image = pattern(3, 2);
        let (b, out) = render(&image, image.rect(), 4.0, None);
        assert_eq!((b.x, b.y, b.w, b.h), (0, 0, 12, 8));
        for y in 0..8 {
            for x in 0..12 {
                let expected = [(x / 4) as u8, (y / 4) as u8, (x / 4 + y / 4) as u8, 255];
                assert_eq!(pixel(&out, 12, x, y), expected, "pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn a_part_of_the_sheet_draws_in_its_own_place() {
        let image = pattern(10, 10);
        let (b, out) = render(&image, Rect::new(4, 7, 2, 1), 2.0, None);
        assert_eq!((b.x, b.y, b.w, b.h), (8, 14, 4, 2));
        assert_eq!(pixel(&out, 4, 0, 0), [4, 7, 11, 255]);
        assert_eq!(pixel(&out, 4, 3, 1), [5, 7, 12, 255]);
    }

    #[test]
    fn outside_the_sheet_the_tile_is_transparent() {
        let image = pattern(2, 2);
        let (b, out) = render(&image, Rect::new(-1, -1, 4, 4), 2.0, None);
        assert_eq!((b.x, b.y, b.w, b.h), (-2, -2, 8, 8));
        assert_eq!(pixel(&out, 8, 0, 0), [0, 0, 0, 0]);
        assert_eq!(pixel(&out, 8, 1, 1), [0, 0, 0, 0]);
        assert_eq!(pixel(&out, 8, 2, 2), [0, 0, 0, 255]);
        assert_eq!(pixel(&out, 8, 5, 5), [1, 1, 2, 255]);
        assert_eq!(pixel(&out, 8, 6, 6), [0, 0, 0, 0]);
        assert_eq!(pixel(&out, 8, 7, 7), [0, 0, 0, 0]);
    }

    #[test]
    fn a_fractional_scale_draws_every_sheet_pixel_it_covers_and_nothing_else() {
        let image = pattern(7, 5);
        for scale in [0.25f32, 0.3, 0.5, 1.5, 2.5] {
            let (b, out) = render(&image, image.rect(), scale, None);
            assert_eq!(out.len(), (b.w * b.h * 4) as usize, "scale {scale}");
            let mut clear = 0;
            for y in 0..b.h {
                for x in 0..b.w {
                    // The sheet pixel under this tile pixel, the way render finds it.
                    let (sx, sy) = (
                        ((x as f32 + 0.5) / scale).floor() as i32,
                        ((y as f32 + 0.5) / scale).floor() as i32,
                    );
                    let got = pixel(&out, b.w, x, y);
                    match image.pixel(sx, sy) {
                        Some(expected) => {
                            assert_eq!(got, expected, "scale {scale}, pixel ({x}, {y})");
                        }
                        None => {
                            assert_eq!(got, [0, 0, 0, 0], "scale {scale}, pixel ({x}, {y})");
                            clear += 1;
                        }
                    }
                }
            }
            // Only the last row or column can be rounded past the sheet's edge.
            assert!(clear <= b.w + b.h, "scale {scale}: {clear} clear pixels");
        }
    }

    #[test]
    fn neighbouring_tiles_share_an_edge_at_any_scale() {
        for scale in [0.3f32, 0.5, 1.0, 3.0, 2.5, 16.0] {
            let span = tile_span(scale);
            let a = tile_box(tile_rect(0, 0, span, 1000, 40), scale);
            let b = tile_box(tile_rect(1, 0, span, 1000, 40), scale);
            assert_eq!(a.x + a.w, b.x, "scale {scale}");
            assert_eq!((a.y, a.h), (b.y, b.h));
        }
    }

    #[test]
    fn a_tile_is_never_wider_than_the_limit() {
        for scale in [
            0.125f32, 0.25, 0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0,
        ] {
            let span = tile_span(scale);
            assert!((span as f32 * scale).floor() as i32 <= TILE, "scale {scale}");
            assert!(
                (span + 1) as f32 * scale > TILE as f32,
                "scale {scale}: a longer tile would fit"
            );
        }
        assert_eq!(tile_span(3.0), 85);
        assert_eq!(tile_span(0.25), TILE * 4);
    }

    #[test]
    fn tiles_cover_the_sheet_and_the_edge_tiles_are_cut() {
        assert_eq!(tile_counts(64, 1920, 3775), (30, 59));
        assert_eq!(tile_rect(29, 58, 64, 1920, 3775), Rect::new(1856, 3712, 64, 63));
        assert_eq!(tile_rect(0, 0, 64, 1920, 3775), Rect::new(0, 0, 64, 64));
    }

    #[test]
    fn with_a_preview_the_tile_leaves_out_what_export_leaves_out() {
        // A frame of key colour on paper with a blob of ink in it, and an effect past the frame.
        let mut image = testkit::sheet(30, 20, PAPER);
        let frame = Rect::new(4, 4, 12, 8);
        testkit::fill(&mut image, frame, KEY);
        testkit::fill(&mut image, Rect::new(7, 6, 5, 4), INK);
        testkit::fill(&mut image, Rect::new(16, 7, 2, 1), INK);
        let background = Background::detect(&image).expect("a background");
        let key = crate::export::key_box(&image, &background, frame);

        for scale in [1.0f32, 4.0, 0.5, 2.5] {
            let (b, out) = render(&image, image.rect(), scale, None);
            let (_, shown) = render(
                &image,
                image.rect(),
                scale,
                Some(&Preview {
                    background,
                    slices: vec![(frame, key)],
                }),
            );
            assert_eq!(shown.len(), out.len(), "scale {scale}");
            for y in 0..b.h {
                for x in 0..b.w {
                    let (sx, sy) = (
                        ((b.x + x) as f32 + 0.5).floor(),
                        ((b.y + y) as f32 + 0.5).floor(),
                    );
                    let (sx, sy) = ((sx / scale).floor() as i32, (sy / scale).floor() as i32);
                    let at = ((y * b.w + x) * 4) as usize;
                    let in_slice = frame.contains(sx, sy);
                    if !in_slice {
                        assert_eq!(shown[at + 3], out[at + 3], "scale {scale}, ({x}, {y}) is outside the slice");
                        continue;
                    }
                    let from = image.pixel(sx, sy).expect("on the sheet");
                    let written = crate::export::shown(&background, key.map(|k| k.translated(frame.x, frame.y)), sx, sy, from);
                    // A sheet pixel too small for the tile to show any of it at this scale has no say.
                    if shown[at + 3] == 0 || written || out[at + 3] == 0 {
                        assert_eq!(shown[at + 3], if written { out[at + 3] } else { 0 }, "scale {scale}, ({x}, {y})");
                    }
                }
            }
            // The paper stays where it is in the frame, the key colour goes and the ink stays.
            let colour = |x: f32, y: f32| {
                let (x, y) = ((x * scale).floor() as i32, (y * scale).floor() as i32);
                shown[((y * b.w + x) * 4 + 3) as usize]
            };
            assert_eq!(colour(5.0, 5.0), 0, "scale {scale}: key colour goes");
            assert_eq!(colour(8.0, 7.0), 255, "scale {scale}: ink stays");
        }
    }
}

