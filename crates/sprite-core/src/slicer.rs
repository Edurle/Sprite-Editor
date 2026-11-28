//! Cutting a sheet into slices: where the frames are, and the order they read in.

use std::collections::HashMap;

use anyhow::{Context as _, Result, bail};
use opencv::{
    core::{self, CV_32S, Mat},
    imgproc,
    prelude::*,
};

use crate::{
    SheetImage,
    background::{Background, Masks},
    colour::Matcher,
    rect::Rect,
};

/// A line of paper cuts a region while it is no thicker than this.
const LINE_THICKNESS: i32 = 2;

/// A line of paper cuts a region once it is at least this long.
const LINE_LENGTH: i32 = 4;

/// A lump of sprite is a frame's main one once its area comes to this percent of the largest.
const MAIN_PERCENT: i64 = 30;

/// How a sheet's frames are found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceMode {
    /// Whatever the paper does not reach: one slice per region that stands out of it.
    Connected,
    /// Cells of one size in ranks and files, for sheets whose frames sit in a grid.
    Grid {
        cols: i32,
        rows: i32,
        cell: (i32, i32),
        gap: (i32, i32),
        origin: (i32, i32),
    },
}

/// What the slicer is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliceParams {
    pub mode: SliceMode,
    /// Regions smaller than this many pixels are left out of the slices and kept aside.
    pub min_area: u32,
    /// Whether a line of paper enclosed in a region cuts it apart. It needs a key colour to tell a frame by.
    pub split_inner_lines: bool,
}

impl Default for SliceParams {
    fn default() -> Self {
        Self {
            mode: SliceMode::Connected,
            min_area: 64,
            split_inner_lines: true,
        }
    }
}

/// One slice: a rectangle in sheet pixels, and a name when it has one of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub rect: Rect,
    /// `None` until someone gives it one; export then names the file by its template.
    pub name: Option<String>,
}

impl Slice {
    pub const fn new(rect: Rect) -> Self {
        Self { rect, name: None }
    }
}

/// What one run of the slicer found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SliceRun {
    /// In reading order.
    pub slices: Vec<Slice>,
    /// The regions under the minimum area, in reading order, for the user to look over.
    pub ignored: Vec<Rect>,
}

/// Cuts `image` as `params` say, reading its paper by `background`.
pub fn run(image: &SheetImage, background: &Background, params: &SliceParams) -> Result<SliceRun> {
    match params.mode {
        SliceMode::Grid {
            cols,
            rows,
            cell,
            gap,
            origin,
        } => grid(image.rect(), cols, rows, cell, gap, origin),
        SliceMode::Connected => connected(image, background, params),
    }
}

/// One slice per region the paper does not reach and that is at least the minimum area.
fn connected(
    image: &SheetImage,
    background: &Background,
    params: &SliceParams,
) -> Result<SliceRun> {
    let masks = Masks::build(image, background)?;
    let paper = masks.sheet_bytes()?;
    let mut inside = inside_bytes(image.w, image.h, &masks.sheet)?;
    if params.split_inner_lines && background.key.is_some() {
        cut_inner_lines(&mut inside, paper, image.w, image.h)?;
    }
    let found = {
        let view = Mat::new_rows_cols_with_data::<u8>(image.h, image.w, &inside)?;
        regions(&view, 4)?
    };

    let mut run = SliceRun::default();
    for (rect, area) in found.boxes.iter().zip(&found.areas) {
        if u64::try_from(*area).unwrap_or(0) < u64::from(params.min_area) {
            run.ignored.push(*rect);
        } else {
            run.slices.push(Slice::new(*rect));
        }
    }
    // OpenCV numbers regions in no order a person reads in.
    let order = reading_order(
        &run.slices
            .iter()
            .map(|slice| slice.rect)
            .collect::<Vec<_>>(),
    );
    run.slices = order.iter().map(|&i| run.slices[i].clone()).collect();
    run.ignored = reading_order(&run.ignored)
        .into_iter()
        .map(|i| run.ignored[i])
        .collect();
    Ok(run)
}

/// 255 where the paper does not reach, which is everything that is not paper: the frames and what lies enclosed in them.
///
/// The paper is whatever pixel of the paper mask connects to the sheet's edge, so a frame's own dark outline,
/// walled in by the frame, is not paper even where it is the paper's colour.
fn inside_bytes(w: i32, h: i32, sheet_mask: &Mat) -> Result<Vec<u8>> {
    let paper = regions(sheet_mask, 4)?;
    let reaches_edge: Vec<bool> = paper
        .boxes
        .iter()
        .map(|rect| rect.x == 0 || rect.y == 0 || rect.right() == w || rect.bottom() == h)
        .collect();
    let mut inside = vec![255u8; (w * h) as usize];
    for y in 0..h {
        let labels = paper.labels.at_row::<i32>(y)?;
        let row = &mut inside[(y * w) as usize..((y + 1) * w) as usize];
        for (pixel, label) in row.iter_mut().zip(labels) {
            if *label > 0 && reaches_edge[(*label - 1) as usize] {
                *pixel = 0;
            }
        }
    }
    Ok(inside)
}

/// Takes the lines of paper enclosed in a region out of `inside`, which cuts the region where they run through it.
///
/// A frame's own dark pixels are enclosed too. They are told from a line by their shape: a line is thin and long and
/// straight, an outline or a sleeve is not. What a line cuts apart is held together again by the frame's key colour
/// when it is one frame, which is why this needs a key colour to go by.
fn cut_inner_lines(inside: &mut [u8], paper: &[u8], w: i32, h: i32) -> Result<()> {
    let enclosed: Vec<u8> = inside
        .iter()
        .zip(paper)
        .map(|(inside, paper)| u8::from(*inside != 0 && *paper != 0) * 255)
        .collect();
    let lines = {
        let view = Mat::new_rows_cols_with_data::<u8>(h, w, &enclosed)?;
        regions(&view, 4)?
    };
    for (index, (rect, area)) in lines.boxes.iter().zip(&lines.areas).enumerate() {
        if !is_line(*rect, *area) {
            continue;
        }
        let label = index as i32 + 1;
        for y in rect.y..rect.bottom() {
            let labels = lines.labels.at_row::<i32>(y)?;
            let row = &mut inside[(y * w) as usize..((y + 1) * w) as usize];
            for x in rect.x..rect.right() {
                if labels[x as usize] == label {
                    row[x as usize] = 0;
                }
            }
        }
    }
    Ok(())
}

/// Whether a patch of paper is thin and long like a line, and straight enough to be one.
fn is_line(rect: Rect, area: i32) -> bool {
    let (thin, long) = (rect.w.min(rect.h), rect.w.max(rect.h));
    thin <= LINE_THICKNESS
        && long >= LINE_LENGTH
        && i64::from(area) * 4 >= i64::from(rect.area()) * 3
}

/// The cells of a grid over `bounds`, in reading order; a cell off the sheet is left out.
fn grid(
    bounds: Rect,
    cols: i32,
    rows: i32,
    cell: (i32, i32),
    gap: (i32, i32),
    origin: (i32, i32),
) -> Result<SliceRun> {
    if cols < 1 || rows < 1 || cell.0 < 1 || cell.1 < 1 {
        bail!("a grid needs a row and a column at least, and cells a pixel wide at least");
    }
    if gap.0 < 0 || gap.1 < 0 {
        bail!("a grid's gap cannot be negative");
    }
    let mut run = SliceRun::default();
    for row in 0..rows {
        for col in 0..cols {
            let rect = Rect::new(
                origin.0 + col * (cell.0 + gap.0),
                origin.1 + row * (cell.1 + gap.1),
                cell.0,
                cell.1,
            )
            .clip_to(bounds);
            if !rect.is_empty() {
                run.slices.push(Slice::new(rect));
            }
        }
    }
    Ok(run)
}

/// The indices of `rects` in the order they read: in rows from the top, and from the left in each row.
pub fn reading_order(rects: &[Rect]) -> Vec<usize> {
    rows(rects).into_iter().flatten().collect()
}

/// The indices of `rects` row by row from the top.
///
/// A rectangle joins the row being read while it overlaps that row's vertical range by half its own height or more;
/// otherwise it starts the next row.
pub fn rows(rects: &[Rect]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..rects.len()).collect();
    order.sort_by_key(|&i| (rects[i].y, rects[i].x));
    let mut rows: Vec<(i32, i32, Vec<usize>)> = Vec::new();
    for i in order {
        let rect = rects[i];
        let (top, bottom) = (rect.y, rect.bottom());
        match rows.last_mut() {
            Some(row) if bottom.min(row.1) - top.max(row.0) >= rect.h / 2 => {
                row.1 = row.1.max(bottom);
                row.2.push(i);
            }
            _ => rows.push((top, bottom, vec![i])),
        }
    }
    rows.into_iter()
        .map(|(_, _, mut row)| {
            row.sort_by_key(|&i| rects[i].x);
            row
        })
        .collect()
}

/// One slice where its sprites part: a slice per large lump of sprite, the small lumps going to the nearest large one.
///
/// A frame holds more than one sprite when its parts are divided by key colour. Without a key colour the lumps are
/// whatever is not paper. A slice with one lump, or none, comes back as it is.
pub fn split_by_sprite(
    image: &SheetImage,
    background: &Background,
    rect: Rect,
) -> Result<Vec<Rect>> {
    let rect = rect.clip_to(image.rect());
    if rect.is_empty() {
        bail!("the slice lies off the sheet");
    }
    let (w, h, stride) = (rect.w, rect.h, image.w);
    let key = background
        .key
        .map(|key| Matcher::new(key, background.tolerance));
    let sprite = |x: i32, y: i32| -> bool {
        let i = ((y * stride + x) * 4) as usize;
        let bgra = [
            image.bgra[i],
            image.bgra[i + 1],
            image.bgra[i + 2],
            image.bgra[i + 3],
        ];
        key.map_or_else(|| !background.is_paper(bgra), |key| !key.matches(bgra))
    };
    let is_sprite: Vec<bool> = (0..h)
        .flat_map(|y| (0..w).map(move |x| sprite(rect.x + x, rect.y + y)))
        .collect();
    let lumps: Vec<u8> = is_sprite.iter().map(|&yes| u8::from(yes) * 255).collect();
    let found = {
        let view = Mat::new_rows_cols_with_data::<u8>(h, w, &lumps)?;
        regions(&view, 8)?
    };
    let largest = found.areas.iter().copied().max().unwrap_or(0);
    let main: Vec<(usize, i32)> = found
        .areas
        .iter()
        .enumerate()
        .filter(|(_, area)| i64::from(**area) * 100 >= i64::from(largest) * MAIN_PERCENT)
        .map(|(index, _)| (index, index as i32 + 1))
        .collect();
    if main.len() <= 1 {
        return Ok(vec![rect]);
    }

    // The distance transform gives every pixel the label of the black pixel nearest it: the large lumps stay black,
    // everything else turns white.
    let is_main = |label: i32| main.iter().any(|(_, main)| *main == label);
    let at = |y: i32, x: i32| (y * w + x) as usize;
    let mut seeds = vec![255u8; (w * h) as usize];
    for y in 0..h {
        let labels = found.labels.at_row::<i32>(y)?;
        for x in 0..w {
            if is_main(labels[x as usize]) {
                seeds[at(y, x)] = 0;
            }
        }
    }
    let (mut distances, mut assigned) = (Mat::default(), Mat::default());
    {
        let view = Mat::new_rows_cols_with_data::<u8>(h, w, &seeds)?;
        imgproc::distance_transform_with_labels(
            &view,
            &mut distances,
            &mut assigned,
            imgproc::DIST_L2,
            5,
            imgproc::DIST_LABEL_CCOMP,
        )
        .context("the distance transform failed")?;
    }

    // Which number the transform gave each large lump.
    let mut owner: HashMap<i32, usize> = HashMap::new();
    for y in 0..h {
        let labels = found.labels.at_row::<i32>(y)?;
        let given = assigned.at_row::<i32>(y)?;
        for x in 0..w {
            if let Some((index, _)) = main.iter().find(|(_, main)| *main == labels[x as usize]) {
                owner.entry(given[x as usize]).or_insert(*index);
            }
        }
    }

    let mut boxes: Vec<Option<Rect>> = vec![None; main.len()];
    for y in 0..h {
        let given = assigned.at_row::<i32>(y)?;
        for x in 0..w {
            if !is_sprite[at(y, x)] {
                continue;
            }
            if let Some(index) = owner.get(&given[x as usize]) {
                let pixel = Rect::new(rect.x + x, rect.y + y, 1, 1);
                boxes[*index] = Some(boxes[*index].unwrap_or(pixel).union(pixel));
            }
        }
    }
    let mut parts: Vec<Rect> = boxes.into_iter().flatten().collect();
    let order = reading_order(&parts);
    parts = order.into_iter().map(|i| parts[i]).collect();
    Ok(parts)
}

/// The connected regions of a 0/255 mask.
struct Regions {
    /// Each region's box. The region at `i` here is numbered `i + 1` in `labels`.
    boxes: Vec<Rect>,
    areas: Vec<i32>,
    /// Every pixel's region; 0 where the mask is 0.
    labels: Mat,
}

/// Labels the regions of `mask`, 4- or 8-connected, and measures each one.
fn regions(mask: &impl core::ToInputArray, connectivity: i32) -> Result<Regions> {
    let (mut labels, mut stats, mut centroids) = (Mat::default(), Mat::default(), Mat::default());
    let count = imgproc::connected_components_with_stats(
        mask,
        &mut labels,
        &mut stats,
        &mut centroids,
        connectivity,
        CV_32S,
    )?;
    let count = (count - 1).max(0) as usize;
    let stat = |region: usize, column: i32| -> Result<i32> {
        Ok(*stats.at_2d::<i32>(region as i32 + 1, column)?)
    };
    let mut boxes = Vec::with_capacity(count);
    let mut areas = Vec::with_capacity(count);
    for region in 0..count {
        boxes.push(Rect::new(
            stat(region, imgproc::CC_STAT_LEFT)?,
            stat(region, imgproc::CC_STAT_TOP)?,
            stat(region, imgproc::CC_STAT_WIDTH)?,
            stat(region, imgproc::CC_STAT_HEIGHT)?,
        ));
        areas.push(stat(region, imgproc::CC_STAT_AREA)?);
    }
    Ok(Regions {
        boxes,
        areas,
        labels,
    })
}

#[cfg(test)]
mod tests {
    use super::{SliceMode, SliceParams, SliceRun, reading_order, rows, run, split_by_sprite};
    use crate::{
        SheetImage,
        background::Background,
        colour::Colour,
        rect::Rect,
        testkit::{self, INK, KEY, PAPER},
    };

    const BLACK: Colour = Colour::rgb(0, 0, 0);
    const WHITE: Colour = Colour::rgb(0xFF, 0xFF, 0xFF);
    const RUST: Colour = Colour::rgb(0xC0, 0x30, 0x10);

    /// Cuts `image` with the background read off it.
    fn sliced(image: &SheetImage, params: &SliceParams) -> SliceRun {
        let background = Background::detect(image).expect("a background");
        run(image, &background, params).expect("sliced")
    }

    /// The slices' rectangles, in the order they came.
    fn rects(found: &SliceRun) -> Vec<Rect> {
        found.slices.iter().map(|slice| slice.rect).collect()
    }

    /// A frame of key colour on `image` with a blob of ink in it.
    fn frame(image: &mut SheetImage, at: Rect, ink: Rect) {
        testkit::fill(image, at, KEY);
        testkit::fill(image, ink.translated(at.x, at.y), INK);
    }

    #[test]
    fn frames_apart_on_paper_are_one_slice_each() {
        // Brodan's shape: pink frames on green, a band of paper between them.
        let mut image = testkit::sheet(62, 34, PAPER);
        let frames = [
            Rect::new(3, 3, 16, 12),
            Rect::new(23, 3, 16, 12),
            Rect::new(43, 3, 16, 12),
            Rect::new(3, 19, 16, 12),
            Rect::new(23, 19, 16, 12),
        ];
        for at in frames {
            frame(&mut image, at, Rect::new(4, 3, 8, 6));
        }

        let found = sliced(&image, &SliceParams::default());
        assert_eq!(rects(&found), frames);
        assert!(found.ignored.is_empty(), "nothing is too small");
        assert!(found.slices.iter().all(|slice| slice.name.is_none()));
    }

    #[test]
    fn frames_a_pixel_apart_on_dark_paper_are_told_apart_by_the_line() {
        // Blue Mary's shape: pink frames side by side, a single dark line between them, and the paper the colour
        // of the sprites' outlines.
        let mut image = testkit::sheet(35, 20, BLACK);
        let frames = [
            Rect::new(1, 1, 10, 8),
            Rect::new(12, 1, 10, 8),
            Rect::new(23, 1, 10, 8),
            Rect::new(1, 10, 10, 8),
            Rect::new(12, 10, 10, 8),
        ];
        for at in frames {
            frame(&mut image, at, Rect::new(2, 2, 6, 4));
        }
        // A dark detail walled in by the first sprite, and a dark outline pixel on the frame's edge that the
        // line below reaches: the first stays in the frame, the second is paper, and the frame is whole either way.
        testkit::fill(&mut image, Rect::new(4, 3, 2, 2), BLACK);
        testkit::fill(&mut image, Rect::new(1, 8, 1, 1), BLACK);

        let found = sliced(&image, &SliceParams::default());
        assert_eq!(rects(&found), frames);
        assert!(found.ignored.is_empty());
    }

    #[test]
    fn a_line_enclosed_between_frames_cuts_them_apart_when_asked() {
        // Two frames touching a line of paper, with a pixel of key colour capping each end of the line so the
        // paper outside never reaches it.
        let mut image = testkit::sheet(36, 18, PAPER);
        let (a, b) = (Rect::new(3, 3, 12, 10), Rect::new(16, 3, 12, 10));
        frame(&mut image, a, Rect::new(2, 2, 8, 6));
        frame(&mut image, b, Rect::new(2, 2, 8, 6));
        testkit::fill(&mut image, Rect::new(15, 3, 1, 10), PAPER);
        testkit::fill(&mut image, Rect::new(15, 2, 1, 1), KEY);
        testkit::fill(&mut image, Rect::new(15, 13, 1, 1), KEY);

        let whole = sliced(
            &image,
            &SliceParams {
                split_inner_lines: false,
                ..SliceParams::default()
            },
        );
        assert_eq!(
            rects(&whole),
            [Rect::new(3, 2, 25, 12)],
            "the line joins all of it"
        );

        let apart = sliced(&image, &SliceParams::default());
        assert_eq!(rects(&apart), [a, b]);
        assert_eq!(
            apart.ignored,
            [Rect::new(15, 2, 1, 1), Rect::new(15, 13, 1, 1)],
            "the caps are specks"
        );
    }

    #[test]
    fn a_frame_holding_two_parts_is_still_one_slice() {
        // Blue Mary has frames like this: blood effects, or a limb broken into pieces.
        let mut image = testkit::sheet(40, 20, PAPER);
        let at = Rect::new(4, 3, 20, 12);
        testkit::fill(&mut image, at, KEY);
        testkit::fill(&mut image, Rect::new(6, 5, 5, 8), INK);
        testkit::fill(&mut image, Rect::new(17, 5, 5, 8), INK);

        assert_eq!(rects(&sliced(&image, &SliceParams::default())), [at]);
    }

    #[test]
    fn a_frames_own_thin_dark_parts_are_not_taken_for_lines() {
        // A stripe of the paper's colour, walled in by the sprite, cuts nothing: the frame's key colour holds it.
        let mut image = testkit::sheet(30, 20, BLACK);
        let at = Rect::new(3, 3, 16, 10);
        testkit::fill(&mut image, at, KEY);
        testkit::fill(&mut image, Rect::new(5, 5, 8, 6), INK);
        testkit::fill(&mut image, Rect::new(8, 5, 1, 6), BLACK);

        assert_eq!(rects(&sliced(&image, &SliceParams::default())), [at]);
    }

    #[test]
    fn the_paper_colour_worn_by_a_sprite_is_not_paper() {
        // No key colour here, so a line enclosed in a sprite is left alone: it may be the only thing joining it.
        let mut image = testkit::sheet(80, 40, BLACK);
        for (x, y) in [(6, 6), (40, 20)] {
            testkit::fill(&mut image, Rect::new(x, y, 8, 6), INK);
            testkit::fill(&mut image, Rect::new(x + 3, y + 2, 2, 2), BLACK);
            testkit::fill(&mut image, Rect::new(x + 4, y + 1, 1, 4), BLACK);
        }
        let background = Background::detect(&image).expect("a background");
        assert_eq!(
            background.key, None,
            "ink is under a twentieth of the sheet"
        );

        let params = SliceParams {
            min_area: 10,
            ..SliceParams::default()
        };
        let found = run(&image, &background, &params).expect("sliced");
        assert_eq!(
            rects(&found),
            [Rect::new(6, 6, 8, 6), Rect::new(40, 20, 8, 6)]
        );

        // Outlines on light paper are sprite as much as the ink inside them.
        let mut outlined = testkit::sheet(60, 30, WHITE);
        for (x, y) in [(4, 4), (30, 12)] {
            testkit::fill(&mut outlined, Rect::new(x, y, 10, 8), BLACK);
            testkit::fill(&mut outlined, Rect::new(x + 1, y + 1, 8, 6), INK);
        }
        assert_eq!(
            rects(&sliced(&outlined, &params)),
            [Rect::new(4, 4, 10, 8), Rect::new(30, 12, 10, 8)]
        );
    }

    #[test]
    fn an_effect_spilling_out_of_its_frame_goes_with_it() {
        // The last frames of Brodan's sheet: a whip of effect hangs past the frame.
        let mut image = testkit::sheet(30, 16, PAPER);
        frame(&mut image, Rect::new(3, 3, 10, 8), Rect::new(2, 2, 4, 4));
        testkit::fill(&mut image, Rect::new(13, 5, 3, 2), INK);

        assert_eq!(
            rects(&sliced(&image, &SliceParams::default())),
            [Rect::new(3, 3, 13, 8)]
        );
    }

    #[test]
    fn specks_stay_aside_until_the_minimum_area_comes_down() {
        let mut image = testkit::sheet(40, 20, PAPER);
        frame(&mut image, Rect::new(4, 3, 10, 8), Rect::new(2, 2, 4, 4));
        testkit::fill(&mut image, Rect::new(20, 4, 2, 2), INK);
        testkit::fill(&mut image, Rect::new(28, 10, 3, 1), INK);

        let found = sliced(&image, &SliceParams::default());
        assert_eq!(rects(&found), [Rect::new(4, 3, 10, 8)]);
        assert_eq!(
            found.ignored,
            [Rect::new(20, 4, 2, 2), Rect::new(28, 10, 3, 1)]
        );

        let found = sliced(
            &image,
            &SliceParams {
                min_area: 3,
                ..SliceParams::default()
            },
        );
        assert_eq!(
            rects(&found),
            [
                Rect::new(4, 3, 10, 8),
                Rect::new(20, 4, 2, 2),
                Rect::new(28, 10, 3, 1)
            ]
        );
        assert!(found.ignored.is_empty());
    }

    #[test]
    fn frames_touching_at_a_corner_stay_apart() {
        let mut image = testkit::sheet(20, 20, PAPER);
        frame(&mut image, Rect::new(2, 2, 6, 6), Rect::new(1, 1, 3, 3));
        frame(&mut image, Rect::new(8, 8, 6, 6), Rect::new(1, 1, 3, 3));

        let found = sliced(
            &image,
            &SliceParams {
                min_area: 10,
                ..SliceParams::default()
            },
        );
        assert_eq!(
            rects(&found),
            [Rect::new(2, 2, 6, 6), Rect::new(8, 8, 6, 6)]
        );
    }

    #[test]
    fn a_sheet_with_transparent_paper_is_cut_the_same_way() {
        let mut image = SheetImage::new(30, 16);
        testkit::fill(&mut image, Rect::new(3, 3, 8, 6), INK);
        testkit::fill(&mut image, Rect::new(16, 4, 6, 8), INK);

        let found = sliced(
            &image,
            &SliceParams {
                min_area: 4,
                ..SliceParams::default()
            },
        );
        assert_eq!(
            rects(&found),
            [Rect::new(3, 3, 8, 6), Rect::new(16, 4, 6, 8)]
        );
    }

    #[test]
    fn a_grid_cuts_cells_and_leaves_out_what_hangs_off_the_sheet() {
        let image = testkit::sheet(30, 20, PAPER);
        let cells = SliceParams {
            mode: SliceMode::Grid {
                cols: 3,
                rows: 2,
                cell: (8, 6),
                gap: (2, 2),
                origin: (2, 1),
            },
            ..SliceParams::default()
        };
        assert_eq!(
            rects(&sliced(&image, &cells)),
            [
                Rect::new(2, 1, 8, 6),
                Rect::new(12, 1, 8, 6),
                Rect::new(22, 1, 8, 6),
                Rect::new(2, 9, 8, 6),
                Rect::new(12, 9, 8, 6),
                Rect::new(22, 9, 8, 6),
            ]
        );

        let clipped = SliceParams {
            mode: SliceMode::Grid {
                cols: 4,
                rows: 3,
                cell: (8, 6),
                gap: (2, 2),
                origin: (3, 1),
            },
            ..cells
        };
        assert_eq!(
            rects(&sliced(&image, &clipped)),
            [
                Rect::new(3, 1, 8, 6),
                Rect::new(13, 1, 8, 6),
                Rect::new(23, 1, 7, 6),
                Rect::new(3, 9, 8, 6),
                Rect::new(13, 9, 8, 6),
                Rect::new(23, 9, 7, 6),
                Rect::new(3, 17, 8, 3),
                Rect::new(13, 17, 8, 3),
                Rect::new(23, 17, 7, 3),
            ],
            "the fourth column is off the sheet, the last row is cut short and the third column loses a pixel"
        );
    }

    #[test]
    fn a_grid_with_nothing_in_it_is_refused() {
        let image = testkit::sheet(30, 20, PAPER);
        for (cols, rows, cell, gap) in [
            (0, 2, (8, 6), (2, 2)),
            (2, 0, (8, 6), (2, 2)),
            (2, 2, (0, 6), (2, 2)),
            (2, 2, (8, 6), (-1, 0)),
        ] {
            let params = SliceParams {
                mode: SliceMode::Grid {
                    cols,
                    rows,
                    cell,
                    gap,
                    origin: (0, 0),
                },
                ..SliceParams::default()
            };
            assert!(
                run(
                    &image,
                    &Background::detect(&image).expect("a background"),
                    &params
                )
                .is_err()
            );
        }
    }

    #[test]
    fn the_reading_order_runs_along_rows_from_the_top() {
        let rects = [
            Rect::new(0, 21, 5, 5),
            Rect::new(10, 12, 5, 5),
            Rect::new(0, 0, 5, 5),
            Rect::new(0, 10, 5, 5),
            Rect::new(20, 0, 5, 5),
        ];
        assert_eq!(rows(&rects), [vec![2, 4], vec![3, 1], vec![0]]);
        assert_eq!(reading_order(&rects), [2, 4, 3, 1, 0]);

        // A tall rectangle joins the row it starts in: it overlaps the next by less than half its height.
        let staggered = [
            Rect::new(0, 0, 5, 20),
            Rect::new(10, 8, 5, 6),
            Rect::new(0, 30, 5, 5),
        ];
        assert_eq!(rows(&staggered), [vec![0, 1], vec![2]]);
    }

    #[test]
    fn a_slice_with_two_sprites_parts_into_two() {
        let mut image = testkit::sheet(36, 20, PAPER);
        let at = Rect::new(3, 3, 30, 14);
        testkit::fill(&mut image, at, KEY);
        testkit::fill(&mut image, Rect::new(6, 6, 4, 8), INK);
        testkit::fill(&mut image, Rect::new(22, 6, 4, 8), RUST);
        // A fleck nearer the first sprite than the second goes with the first.
        testkit::fill(&mut image, Rect::new(12, 7, 1, 1), INK);
        let background = Background::detect(&image).expect("a background");

        assert_eq!(
            split_by_sprite(&image, &background, at).expect("split"),
            [Rect::new(6, 6, 7, 8), Rect::new(22, 6, 4, 8)]
        );
    }

    #[test]
    fn a_slice_with_one_sprite_is_not_split() {
        let mut image = testkit::sheet(36, 20, PAPER);
        let at = Rect::new(3, 3, 30, 14);
        testkit::fill(&mut image, at, KEY);
        testkit::fill(&mut image, Rect::new(6, 6, 4, 8), INK);
        testkit::fill(&mut image, Rect::new(20, 6, 2, 2), INK);
        let background = Background::detect(&image).expect("a background");
        assert_eq!(
            split_by_sprite(&image, &background, at).expect("split"),
            [at]
        );

        // Without a key colour the lumps are whatever is not paper.
        let mut bare = testkit::sheet(60, 30, PAPER);
        testkit::fill(&mut bare, Rect::new(6, 6, 4, 8), INK);
        testkit::fill(&mut bare, Rect::new(14, 6, 4, 8), RUST);
        let whole = Rect::new(5, 5, 14, 10);
        let background = Background::detect(&bare).expect("a background");
        assert_eq!(background.key, None);
        assert_eq!(
            split_by_sprite(&bare, &background, whole).expect("split"),
            [Rect::new(6, 6, 4, 8), Rect::new(14, 6, 4, 8)]
        );
    }
}
