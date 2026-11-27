//! Nearest-neighbour tiles of a sheet: one BGRA buffer per tile.

use crate::{image::SheetImage, rect::Rect};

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

/// Draws `src`, a part of `image`, at `scale`: its [`TileBox`] and its BGRA pixels.
///
/// Buffer pixel (`x`, `y`) takes the sheet pixel under the centre of the tile pixel `box.x + x`, `box.y + y`, measured from the sheet's corner. Outside the sheet the pixel is transparent.
pub fn render(image: &SheetImage, src: Rect, scale: f32) -> (TileBox, Vec<u8>) {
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
    (b, out)
}

#[cfg(test)]
mod tests {
    use super::{TILE, render, tile_box, tile_counts, tile_rect, tile_span};
    use crate::{SheetImage, rect::Rect};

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
        let (b, out) = render(&image, image.rect(), 4.0);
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
        let (b, out) = render(&image, Rect::new(4, 7, 2, 1), 2.0);
        assert_eq!((b.x, b.y, b.w, b.h), (8, 14, 4, 2));
        assert_eq!(pixel(&out, 4, 0, 0), [4, 7, 11, 255]);
        assert_eq!(pixel(&out, 4, 3, 1), [5, 7, 12, 255]);
    }

    #[test]
    fn outside_the_sheet_the_tile_is_transparent() {
        let image = pattern(2, 2);
        let (b, out) = render(&image, Rect::new(-1, -1, 4, 4), 2.0);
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
            let (b, out) = render(&image, image.rect(), scale);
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
}
