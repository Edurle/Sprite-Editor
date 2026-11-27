//! Comparing a capture of the window with the sheet it shows.

use std::collections::HashMap;

use sprite_core::{SheetImage, Viewport};

/// What the comparison found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verify {
    /// Captured pixels that fell on the sheet.
    pub pixels: u32,
    /// Sheet pixels those captured pixels belong to.
    pub blocks: u32,
    /// Sheet pixels that show more than one colour: blur, or a tile edge out of place.
    pub mixed_blocks: u32,
    /// The largest difference, in one channel, between a sheet pixel and what the screen shows for it.
    pub max_diff: u8,
}

/// Compares a capture with the sheet a canvas shows.
///
/// The capture is RGBA with a pixel for each device pixel, the whole window from its top-left corner. `origin` is the canvas's corner in the window and `view` its size, both in device pixels.
///
/// Every sheet pixel the canvas shows must be one flat colour on screen, and that colour must be the sheet pixel's. Pixels outside the sheet are not looked at.
pub fn against_sheet(
    image: &SheetImage,
    viewport: Viewport,
    view: (f32, f32),
    origin: (f32, f32),
    shot: &[u8],
    width: i32,
    height: i32,
) -> Option<Verify> {
    if shot.len() < (width * height * 4) as usize {
        return None;
    }
    // Each sheet pixel: the first colour seen for it, and whether every pixel since matched.
    let mut blocks: HashMap<(i32, i32), ([u8; 3], bool)> = HashMap::new();
    let mut pixels = 0u32;
    for y in 0..height {
        for x in 0..width {
            let (cx, cy) = (x as f32 - origin.0, y as f32 - origin.1);
            if cx < 0.0 || cy < 0.0 || cx >= view.0 || cy >= view.1 {
                continue;
            }
            let (sx, sy) = viewport.to_sheet(cx + 0.5, cy + 0.5);
            if sx < 0.0 || sy < 0.0 || sx >= image.w as f32 || sy >= image.h as f32 {
                continue;
            }
            let i = ((y * width + x) * 4) as usize;
            let shown = [shot[i], shot[i + 1], shot[i + 2]];
            let block = blocks.entry((sx as i32, sy as i32)).or_insert((shown, true));
            if block.0 != shown {
                block.1 = false;
            }
            pixels += 1;
        }
    }
    let mut verify = Verify {
        pixels,
        blocks: blocks.len() as u32,
        mixed_blocks: 0,
        max_diff: 0,
    };
    for ((x, y), (shown, flat)) in blocks {
        if !flat {
            verify.mixed_blocks += 1;
        }
        let Some(bgra) = image.pixel(x, y) else {
            continue;
        };
        // The capture is red, green, blue; the sheet is blue, green, red.
        for (a, b) in shown.iter().zip([bgra[2], bgra[1], bgra[0]]) {
            verify.max_diff = verify.max_diff.max(a.abs_diff(b));
        }
    }
    Some(verify)
}

#[cfg(test)]
mod tests {
    use super::{against_sheet, Verify};
    use sprite_core::{SheetImage, Viewport};

    const WIDTH: i32 = 200;
    const HEIGHT: i32 = 100;

    /// A 4 x 2 sheet whose pixel (x, y) is [x, y, x + y, 255]: blue x, green y, red x + y.
    fn sheet() -> SheetImage {
        let mut bgra = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                bgra.extend_from_slice(&[x as u8, y as u8, (x + y) as u8, 255]);
            }
        }
        SheetImage::from_bgra(4, 4, bgra).expect("sizes match")
    }

    /// A capture of the whole window. The canvas fills it, and the sheet's corner sits at (10, 20) at two device pixels per sheet pixel.
    fn capture(shown: impl Fn(i32, i32) -> [u8; 3]) -> Vec<u8> {
        let mut shot = Vec::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                shot.extend(shown(x, y));
                shot.push(255);
            }
        }
        shot
    }

    /// The sheet pixel under a captured pixel, when there is one.
    fn under(x: i32, y: i32) -> Option<(i32, i32)> {
        let (sx, sy) = ((x - 10) / 2, (y - 20) / 2);
        (x >= 10 && y >= 20 && (0..4).contains(&sx) && (0..4).contains(&sy)).then_some((sx, sy))
    }

    /// The sheet pixel's colour on screen: red, green, blue.
    fn colour(sx: i32, sy: i32) -> [u8; 3] {
        [(sx + sy) as u8, sy as u8, sx as u8]
    }

    fn check(shot: &[u8]) -> Verify {
        against_sheet(
            &sheet(),
            Viewport::new(10.0, 20.0, 2.0),
            (WIDTH as f32, HEIGHT as f32),
            (0.0, 0.0),
            shot,
            WIDTH,
            HEIGHT,
        )
        .expect("a long enough capture")
    }

    #[test]
    fn flat_squares_in_the_sheet_colours_pass_and_only_the_sheet_is_counted() {
        let shot = capture(|x, y| under(x, y).map_or([255, 0, 255], |(sx, sy)| colour(sx, sy)));
        assert_eq!(
            check(&shot),
            Verify {
                pixels: 16 * 4,
                blocks: 16,
                mixed_blocks: 0,
                max_diff: 0
            }
        );
    }

    #[test]
    fn a_blurred_capture_has_mixed_blocks() {
        // The right column of every square is one step bluer: each square then shows two colours.
        let shot = capture(|x, y| under(x, y).map_or([255, 0, 255], |(sx, sy)| {
            let mut c = colour(sx, sy);
            c[2] += (x % 2) as u8;
            c
        }));
        let verify = check(&shot);
        assert_eq!(verify.mixed_blocks, 16);
        // Each square's first colour is still the sheet's.
        assert_eq!(verify.max_diff, 0);
    }

    #[test]
    fn a_capture_whose_colour_is_off_by_one_is_still_flat() {
        let shot = capture(|x, y| under(x, y).map_or([255, 0, 255], |(sx, sy)| {
            colour(sx, sy).map(|c| c.saturating_add(1))
        }));
        let verify = check(&shot);
        assert_eq!(verify.mixed_blocks, 0);
        assert_eq!(verify.max_diff, 1);
    }

    #[test]
    fn a_tile_in_the_wrong_place_shows_as_mixed_blocks() {
        // The sheet's right half is drawn one pixel to the right.
        let shot = capture(|x, y| under(x, y).map_or([255, 0, 255], |(sx, _)| {
            match under(x - if sx >= 2 { 1 } else { 0 }, y) {
                Some((sx, sy)) => colour(sx, sy),
                None => [255, 0, 255],
            }
        }));
        let verify = check(&shot);
        assert!(verify.mixed_blocks > 0, "{verify:?}");
    }

    #[test]
    fn a_capture_too_short_is_refused() {
        assert_eq!(
            against_sheet(&sheet(), Viewport::new(0.0, 0.0, 1.0), (4.0, 4.0), (0.0, 0.0), &[0; 8], 4, 4),
            None
        );
    }

    #[test]
    fn the_canvas_may_sit_anywhere_in_the_window() {
        // A 400 x 120 window whose canvas starts at (300, 40) and is 90 x 70.
        let (width, height) = (400, 120);
        let mut shot = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let (cx, cy) = (x - 300, y - 40);
                let (sx, sy) = ((cx - 10) / 2, (cy - 20) / 2);
                let on_sheet = (0..90).contains(&cx)
                    && (0..70).contains(&cy)
                    && cx >= 10
                    && cy >= 20
                    && (0..4).contains(&sx)
                    && (0..4).contains(&sy);
                let colour = if on_sheet { colour(sx, sy) } else { [7, 7, 7] };
                shot.extend(colour);
                shot.push(255);
            }
        }
        let verify = against_sheet(
            &sheet(),
            Viewport::new(10.0, 20.0, 2.0),
            (90.0, 70.0),
            (300.0, 40.0),
            &shot,
            width,
            height,
        )
        .expect("a long enough capture");
        assert_eq!(verify.mixed_blocks, 0);
        assert_eq!(verify.pixels, 16 * 4);
    }
}
