//! A palette: the colours of what a sheet or its frames show, kept to a number, and the one nearest to any other.

use std::collections::HashMap;

use crate::{
    SheetImage,
    background::Background,
    colour::Colour,
    export,
    paint::Surface,
    rect::Rect,
    slicer::Slice,
};

/// The most colours a palette holds. A PNG's palette has 256 places, and one is kept for the pixels that show
/// nothing.
pub const MOST: usize = 255;

/// The pixels of a BGRA buffer, blue, green, red, alpha each.
pub(crate) fn pixels(bgra: &[u8]) -> impl Iterator<Item = [u8; 4]> + '_ {
    bgra
        .chunks_exact(4)
        .map(|pixel| [pixel[0], pixel[1], pixel[2], pixel[3]])
}

/// The palette of what export shows of the `slices` of a sheet, kept to `limit` colours.
pub fn of_sheet(
    sheet: &SheetImage,
    background: &Background,
    slices: &[Slice],
    limit: usize,
) -> Palette {
    let mut tally = Tally::default();
    for slice in slices {
        let key = export::key_box(sheet, background, slice.rect);
        let shown = export::picture(sheet, background, slice.rect, key);
        tally.count(pixels(&shown.bgra));
    }
    tally.palette(limit)
}

/// The palette of what each of the `pictures` shows, each blue, green, red, alpha a pixel, kept to `limit`
/// colours.
pub fn of_shown<'a>(pictures: impl IntoIterator<Item = &'a [u8]>, limit: usize) -> Palette {
    let mut tally = Tally::default();
    for picture in pictures {
        tally.count(pixels(picture));
    }
    tally.palette(limit)
}

/// Where a palette is taken from: what export shows of the sheet's slices, or what each frame shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Sheet,
    Frames,
}

/// A palette: the colours kept, the one that shows the most first, and how many there were to keep from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    /// The colours. Where as many pixels show two of them, the lesser colour comes first.
    pub colours: Vec<Colour>,
    /// How many colours there were, before any was let go.
    pub found: usize,
}

impl Palette {
    /// The palette of `pixels`, blue, green, red, alpha: the colours of those that show, as often as each shows.
    ///
    /// Up to `limit` colours are kept, the limit lying between one and [`MOST`], and every one when there are no
    /// more: the one that shows the most first, and where as many show, the lesser colour first. Past the limit
    /// the colours are cut apart as [`cut`] cuts them, and of each part the colour that shows the most is kept.
    pub fn of(pixels: impl Iterator<Item = [u8; 4]>, limit: usize) -> Self {
        let mut tally = Tally::default();
        tally.count(pixels);
        tally.palette(limit)
    }

    /// How many colours it holds.
    pub fn len(&self) -> usize {
        self.colours.len()
    }

    /// Whether it holds none.
    pub fn is_empty(&self) -> bool {
        self.colours.is_empty()
    }

    /// The place of the colour nearest to `pixel`'s, red, green and blue each from its own; of two as near, the
    /// first. The place is nothing when the palette holds no colour.
    pub fn nearest(&self, pixel: [u8; 4]) -> usize {
        self.colours
            .iter()
            .enumerate()
            .map(|(at, colour)| (apart(colour.0, pixel), at))
            .min()
            .map_or(0, |(_, at)| at)
    }

    /// `pixel` as the palette shows it: a pixel that shows takes the colour nearest to its own and shows whole,
    /// and one that shows nothing is left as it is, the colour it stores too.
    pub fn shown(&self, pixel: [u8; 4]) -> [u8; 4] {
        if pixel[3] == 0 {
            return pixel;
        }
        self.colours
            .get(self.nearest(pixel))
            .map_or(pixel, |colour| colour.0)
    }
}

/// A counting of the colours that show, over pictures that come one at a time, to make a palette of.
#[derive(Default)]
pub(crate) struct Tally {
    /// Each colour that shows, by red, green and blue, and how many pixels show it.
    times: HashMap<[u8; 3], usize>,
}

impl Tally {
    /// Counts the colours of `pixels`, blue, green, red, alpha: of those that show. How much of a pixel shows is
    /// no part of its colour.
    pub fn count(&mut self, pixels: impl Iterator<Item = [u8; 4]>) {
        for [blue, green, red, alpha] in pixels {
            if alpha != 0 {
                *self.times.entry([red, green, blue]).or_insert(0) += 1;
            }
        }
    }

    /// The palette of the colours counted, kept to `limit` as [`Palette::of`] keeps them.
    pub fn palette(self, limit: usize) -> Palette {
        let limit = limit.clamp(1, MOST);
        // The most shown first; where as many show, the lesser colour, so that a picture gives the same palette every time.
        let mut by_times: Vec<(usize, [u8; 3])> = self
            .times
            .into_iter()
            .map(|(colour, times)| (times, colour))
            .collect();
        by_times.sort_unstable_by_key(|&(times, colour)| (std::cmp::Reverse(times), colour));
        let found = by_times.len();
        let kept = if found <= limit {
            by_times.into_iter().map(|(_, colour)| colour).collect()
        } else {
            cut(by_times, limit)
        };
        let colours = kept
            .into_iter()
            .map(|[red, green, blue]| Colour::rgb(red, green, blue))
            .collect();
        Palette { colours, found }
    }
}

/// `limit` of the colours in `by_times`, each with how many pixels show it.
///
/// The colours start as one part. While there are fewer parts than that, the part with the most pixels over its
/// widest channel, the first of two as large, is cut in two: along its widest channel, red before green before
/// blue where they are as wide, at the colour where half its pixels lie below the cut. Of each part the colour
/// that shows the most is kept, where as many, the lesser colour; the parts come out with the most pixels first.
fn cut(by_times: Vec<(usize, [u8; 3])>, limit: usize) -> Vec<[u8; 3]> {
    let mut parts = vec![Part::of(by_times)];
    while parts.len() < limit {
        // The last of two as large is what is found, so the place is turned about to have the first.
        let at = parts
            .iter()
            .enumerate()
            .filter(|(_, part)| part.colours.len() > 1)
            .map(|(at, part)| (part.asking(), std::cmp::Reverse(at)))
            .max()
            .map(|(_, std::cmp::Reverse(at))| at)
            .expect(
                "a part holds two colours to cut as long as there are fewer parts than the limit",
            );
        let part = parts.remove(at);
        let (low, high) = part.cut();
        parts.insert(at, low);
        parts.insert(at + 1, high);
    }
    // Each part keeps the colour that shows the most in it, and stands by how many pixels show any of its colours.
    let mut kept: Vec<(usize, [u8; 3])> = parts
        .iter()
        .map(|part| (part.pixels, part.kept()))
        .collect();
    kept.sort_unstable_by_key(|&(times, colour)| (std::cmp::Reverse(times), colour));
    kept.into_iter().map(|(_, colour)| colour).collect()
}

/// Colours that lie together, with how many pixels show each.
struct Part {
    colours: Vec<(usize, [u8; 3])>,
    /// How many pixels show one of them.
    pixels: usize,
    /// How far apart they lie on each channel, red, green and blue.
    ranges: [u8; 3],
}

impl Part {
    fn of(colours: Vec<(usize, [u8; 3])>) -> Self {
        let pixels = colours.iter().map(|(times, _)| times).sum();
        let mut ranges = [0u8; 3];
        for channel in 0..3 {
            let (low, high) = colours
                .iter()
                .fold((u8::MAX, u8::MIN), |(low, high), (_, colour)| {
                    (low.min(colour[channel]), high.max(colour[channel]))
                });
            ranges[channel] = high - low;
        }
        Self {
            colours,
            pixels,
            ranges,
        }
    }

    /// How much the part asks to be cut: its pixels over its widest channel.
    fn asking(&self) -> usize {
        self.pixels * usize::from(*self.ranges.iter().max().unwrap_or(&0))
    }

    /// The part in two along its widest channel, at the colour where half its pixels lie below the cut; the
    /// colours lower on the channel, and the higher, each keeping at least one colour.
    fn cut(mut self) -> (Self, Self) {
        let channel = widest(self.ranges);
        self.colours
            .sort_unstable_by_key(|&(_, colour)| (colour[channel], colour));
        let pixels = self.pixels;
        let mut below = 0;
        let at = self
            .colours
            .iter()
            .position(|(times, _)| {
                below += times;
                below * 2 >= pixels
            })
            .map_or(self.colours.len() - 1, |at| at + 1)
            .clamp(1, self.colours.len() - 1);
        let high = self.colours.split_off(at);
        (Self::of(self.colours), Self::of(high))
    }

    /// The colour that shows the most; where as many, the lesser colour.
    fn kept(&self) -> [u8; 3] {
        self.colours
            .iter()
            .min_by_key(|&(times, colour)| (std::cmp::Reverse(times), colour))
            .expect("a part holds a colour")
            .1
    }
}

/// The widest channel of `ranges`; of two as wide, red before green before blue.
fn widest(ranges: [u8; 3]) -> usize {
    (0..3)
        .max_by_key(|&channel| (ranges[channel], std::cmp::Reverse(channel)))
        .expect("three channels")
}

/// How far apart two pixels' colours are, each channel from its own, squared.
fn apart(a: [u8; 4], b: [u8; 4]) -> u32 {
    (0..3)
        .map(|channel| (i32::from(a[channel]) - i32::from(b[channel])).pow(2) as u32)
        .sum()
}

/// The places of colours in a palette, found quickly: the palette's own at once, and any other by looking once.
pub(crate) struct Lookup<'a> {
    palette: &'a Palette,
    /// The places of the palette's own colours, by red, green and blue.
    places: HashMap<[u8; 3], usize>,
    /// The places found for other colours.
    found: HashMap<[u8; 3], usize>,
}

impl<'a> Lookup<'a> {
    pub fn of(palette: &'a Palette) -> Self {
        Self {
            places: palette
                .colours
                .iter()
                .enumerate()
                .map(|(at, colour)| ([colour.0[2], colour.0[1], colour.0[0]], at))
                .collect(),
            found: HashMap::new(),
            palette,
        }
    }

    /// The place of the colour nearest to `pixel`'s, as [`Palette::nearest`] finds it.
    pub fn place(&mut self, pixel: [u8; 4]) -> usize {
        let colour = [pixel[2], pixel[1], pixel[0]];
        if let Some(&place) = self.places.get(&colour) {
            return place;
        }
        let palette = self.palette;
        *self
            .found
            .entry(colour)
            .or_insert_with(|| palette.nearest(pixel))
    }

    /// `pixel` as the palette shows it, as [`Palette::shown`] gives it.
    pub fn shown(&mut self, pixel: [u8; 4]) -> [u8; 4] {
        if pixel[3] == 0 {
            return pixel;
        }
        self.palette
            .colours
            .get(self.place(pixel))
            .map_or(pixel, |colour| colour.0)
    }
}

/// Makes every pixel of `region` of `surface` show a colour of the palette, as [`Palette::shown`] shows it, and
/// leaves those that show nothing as they are. How many pixels changed.
pub fn snap<S: Surface>(surface: &mut S, region: Rect, palette: &Palette) -> usize {
    let (w, h) = surface.size();
    let region = region.clip_to(Rect::new(0, 0, w, h));
    let mut lookup = Lookup::of(palette);
    let mut changed = 0;
    for y in region.y..region.bottom() {
        for x in region.x..region.right() {
            let Some(pixel) = surface.get(x, y) else {
                continue;
            };
            let shown = lookup.shown(pixel);
            if shown != pixel {
                surface.set(x, y, shown);
                changed += 1;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::{Lookup, MOST, Palette, snap};
    use crate::{
        paint::Surface,
        rect::Rect,
        testkit::{Bitmap, INK, KEY, PAPER},
    };

    const CLEAR: [u8; 4] = [0, 0, 0, 0];

    /// A pixel as it is stored, from red, green, blue and alpha.
    const fn pixel(red: u8, green: u8, blue: u8, alpha: u8) -> [u8; 4] {
        [blue, green, red, alpha]
    }

    /// `colour` shown `times`.
    fn shown(colour: [u8; 4], times: usize) -> Vec<[u8; 4]> {
        vec![colour; times]
    }

    /// A palette's colours as red, green and blue.
    fn rgb(palette: &Palette) -> Vec<[u8; 3]> {
        palette
            .colours
            .iter()
            .map(|colour| [colour.0[2], colour.0[1], colour.0[0]])
            .collect()
    }

    #[test]
    fn every_colour_is_kept_when_there_are_no_more_than_the_limit() {
        let (ink, key, paper) = (INK.0, KEY.0, PAPER.0);
        let faint = pixel(0x10, 0x20, 0x30, 128);
        let mut pixels = Vec::new();
        pixels.extend(shown(ink, 1));
        pixels.extend(shown(key, 3));
        pixels.extend(shown(paper, 2));
        // One that shows in part is a colour like the rest; how much of it shows is not kept.
        pixels.extend(shown(faint, 1));
        // What shows nothing is no colour of the picture, whatever colour it stores.
        pixels.extend(shown(CLEAR, 5));
        pixels.extend(shown(pixel(90, 80, 70, 0), 2));

        let palette = Palette::of(pixels.iter().copied(), MOST);
        // The most shown first; where as many show, the lesser colour: (0x10, 0x20, 0x30) before the ink's (0x20, 0x40, 0x80).
        assert_eq!(
            rgb(&palette),
            [
                [0xFF, 0x00, 0xFF],
                [0x66, 0xFF, 0x66],
                [0x10, 0x20, 0x30],
                [0x20, 0x40, 0x80],
            ]
        );
        assert_eq!(palette.found, 4);
        assert_eq!(palette.len(), 4);
        assert!(!palette.is_empty());
        // Each comes out opaque, and the one that showed in part is the colour it had.
        assert!(palette.colours.iter().all(|colour| colour.0[3] == 255));

        // The limit at exactly the count keeps every one, and a limit past the most is the most.
        for limit in [4, 999] {
            assert_eq!(
                Palette::of(pixels.iter().copied(), limit),
                palette,
                "limit {limit}"
            );
        }

        let none = Palette::of([CLEAR; 3].into_iter(), MOST);
        assert!(none.is_empty());
        assert_eq!(none.len(), 0);
        assert_eq!(none.found, 0);
    }

    #[test]
    fn past_the_limit_the_colours_are_cut_apart_and_the_most_shown_of_each_part_kept() {
        // Four reds in two pairs, each colour shown by as many pixels: dark (0 and 10) and light (200 and 210).
        let dark = [pixel(0, 0, 0, 255), pixel(10, 0, 0, 255)];
        let light = [pixel(200, 0, 0, 255), pixel(210, 0, 0, 255)];
        let mut pixels = Vec::new();
        for colour in dark.into_iter().chain(light) {
            pixels.extend(shown(colour, 10));
        }

        // Two parts: cut where half the pixels lie, so the dark pair from the light pair. Of each, the lesser colour.
        let two = Palette::of(pixels.iter().copied(), 2);
        assert_eq!(rgb(&two), [[0, 0, 0], [200, 0, 0]]);
        assert_eq!(two.found, 4, "how many there were is still said");

        // Three: of two parts as large the first is cut, the dark pair, into its two colours. The light part has
        // twice the pixels, so its colour comes first.
        let three = Palette::of(pixels.iter().copied(), 3);
        assert_eq!(rgb(&three), [[200, 0, 0], [0, 0, 0], [10, 0, 0]]);

        // Every colour kept is one the pixels showed.
        for palette in [&two, &three] {
            assert!(palette.colours.iter().all(|kept| pixels.contains(&kept.0)));
        }
    }

    #[test]
    fn a_colour_few_pixels_show_gives_way_to_one_many_do() {
        let mut pixels = shown(pixel(0, 0, 0, 255), 1000);
        pixels.extend(shown(pixel(100, 0, 0, 255), 1));
        pixels.extend(shown(pixel(200, 0, 0, 255), 1));
        // One part holds all: half the pixels lie behind the first colour, so it stands alone and the two that
        // one pixel shows each share the other part, of which the lesser colour is kept.
        let palette = Palette::of(pixels.iter().copied(), 2);
        assert_eq!(rgb(&palette), [[0, 0, 0], [100, 0, 0]]);
    }

    #[test]
    fn a_part_is_cut_along_its_widest_channel_red_first() {
        // Blue is the widest channel here, so the order is by blue; green and red are as wide below, and red wins.
        let mut pixels = Vec::new();
        for (colour, times) in [
            (pixel(10, 20, 30, 255), 5),
            (pixel(10, 20, 40, 255), 5),
            (pixel(10, 25, 30, 255), 5),
        ] {
            pixels.extend(shown(colour, times));
        }
        // Blue is the widest channel here, so the order is by blue: (30, 30) lies below the cut and (40) above,
        // and of the first part the lesser colour is kept.
        assert_eq!(
            rgb(&Palette::of(pixels.iter().copied(), 2)),
            [[10, 20, 30], [10, 20, 40]]
        );

        let mut pixels = Vec::new();
        for (colour, times) in [
            (pixel(0, 0, 0, 255), 1),
            (pixel(50, 40, 0, 255), 9),
            (pixel(40, 50, 0, 255), 1),
        ] {
            pixels.extend(shown(colour, times));
        }
        // Red and green are as wide. By red the order is (0), (40), (50), and the nine lie above the cut, alone
        // in the second part; the first keeps the lesser of its two. By green the nine would have lain with
        // (0, 0, 0), and (40, 50, 0) been kept.
        assert_eq!(
            rgb(&Palette::of(pixels.iter().copied(), 2)),
            [[50, 40, 0], [0, 0, 0]]
        );
    }

    #[test]
    fn the_limit_is_kept_between_one_and_the_most() {
        let mut pixels = shown(KEY.0, 2);
        pixels.extend(shown(PAPER.0, 1));
        pixels.extend(shown(INK.0, 1));
        assert_eq!(
            rgb(&Palette::of(pixels.iter().copied(), 0)),
            [[0xFF, 0x00, 0xFF]]
        );
        let one = Palette::of(pixels.iter().copied(), 1);
        assert_eq!(one.len(), 1);
        assert_eq!(Palette::of(pixels.iter().copied(), MOST).len(), 3);
        assert_eq!(
            MOST, 255,
            "a PNG's palette has 256 places, one kept for what shows nothing"
        );
    }

    #[test]
    fn the_nearest_colour_is_the_least_apart_and_of_two_the_first() {
        let mut pixels = shown(pixel(10, 0, 0, 255), 2);
        pixels.extend(shown(pixel(20, 0, 0, 255), 1));
        let palette = Palette::of(pixels.iter().copied(), MOST);
        assert_eq!(palette.nearest(pixel(10, 0, 0, 255)), 0, "its own");
        assert_eq!(palette.nearest(pixel(20, 0, 0, 255)), 1);
        assert_eq!(
            palette.nearest(pixel(16, 0, 0, 255)),
            1,
            "nearer the second"
        );
        assert_eq!(
            palette.nearest(pixel(15, 0, 0, 255)),
            0,
            "as near each: the first"
        );
        // Every channel counts.
        assert_eq!(palette.nearest(pixel(10, 0, 12, 255)), 0);
        assert_eq!(
            Palette::of([CLEAR; 1].into_iter(), MOST).nearest(INK.0),
            0,
            "nothing to be near"
        );
    }

    #[test]
    fn a_pixel_shows_whole_in_the_nearest_colour_and_one_that_shows_nothing_stays() {
        let palette = Palette::of(shown(INK.0, 3).into_iter(), MOST);
        assert_eq!(palette.shown(INK.0), INK.0);
        assert_eq!(
            palette.shown(pixel(0x21, 0x41, 0x81, 128)),
            INK.0,
            "whole, and in the colour"
        );
        assert_eq!(
            palette.shown(pixel(90, 80, 70, 0)),
            pixel(90, 80, 70, 0),
            "the colour it stores stays"
        );
        let none = Palette::of([CLEAR; 1].into_iter(), MOST);
        assert_eq!(
            none.shown(INK.0),
            INK.0,
            "with no colour to show, the pixel stands"
        );
    }

    #[test]
    fn snapping_changes_the_pixels_that_show_to_the_palette_and_no_other() {
        let mut bitmap = Bitmap::new(4, 2, CLEAR);
        let stray = pixel(0x81, 0x40, 0x20, 255);
        bitmap.set(1, 0, stray);
        bitmap.set(2, 0, INK.0);
        bitmap.set(3, 0, pixel(90, 80, 70, 0));
        bitmap.set(0, 1, pixel(0x20, 0x40, 0x81, 128));
        bitmap.set(1, 1, KEY.0);
        let palette = Palette::of(shown(INK.0, 1).into_iter(), MOST);

        // The whole of it.
        assert_eq!(snap(&mut bitmap, Rect::new(0, 0, 4, 2), &palette), 3);
        let shown = [
            [CLEAR, INK.0, INK.0, pixel(90, 80, 70, 0)], //
            [INK.0, INK.0, CLEAR, CLEAR],
        ];
        for (y, row) in shown.iter().enumerate() {
            for (x, expected) in row.iter().enumerate() {
                assert_eq!(
                    bitmap.pixel(x as i32, y as i32),
                    Some(*expected),
                    "pixel ({x}, {y})"
                );
            }
        }
        assert_eq!(
            snap(&mut bitmap, Rect::new(0, 0, 4, 2), &palette),
            0,
            "nothing left to change"
        );
        assert_eq!(bitmap.count(INK.0), 4);

        // Only the region asked for, cut to the surface.
        bitmap.set(3, 1, stray);
        bitmap.set(0, 0, stray);
        assert_eq!(snap(&mut bitmap, Rect::new(2, 1, 9, 9), &palette), 1);
        assert_eq!(bitmap.pixel(3, 1), Some(INK.0));
        assert_eq!(bitmap.pixel(0, 0), Some(stray), "outside the region");
        assert_eq!(
            snap(&mut bitmap, Rect::new(7, 7, 2, 2), &palette),
            0,
            "a region off the surface"
        );
    }

    #[test]
    fn a_lookup_finds_what_the_palette_finds() {
        let mut pixels = shown(KEY.0, 4);
        pixels.extend(shown(PAPER.0, 3));
        pixels.extend(shown(INK.0, 2));
        pixels.extend(shown(pixel(200, 10, 10, 255), 1));
        pixels.extend(shown(pixel(10, 200, 10, 255), 1));
        pixels.extend(shown(pixel(10, 10, 200, 255), 1));
        let palette = Palette::of(pixels.iter().copied(), 4);
        let mut lookup = Lookup::of(&palette);
        let mut asked = pixels.clone();
        // Neighbours of the palette's colours, midway between two, and far off.
        let neighbours = palette
            .colours
            .iter()
            .flat_map(|colour| {
                (0..3).map(move |channel| {
                    let mut near = colour.0;
                    near[channel] = near[channel].saturating_sub(7);
                    near
                })
            })
            .collect::<Vec<_>>();
        for near in neighbours {
            asked.push(near);
            asked.push(pixel(127, 128, 129, 255));
        }
        for pixel in asked {
            assert_eq!(lookup.place(pixel), palette.nearest(pixel), "{pixel:?}");
            assert_eq!(lookup.shown(pixel), palette.shown(pixel), "{pixel:?}");
            // Asked again, the answer is the same.
            assert_eq!(lookup.shown(pixel), palette.shown(pixel), "{pixel:?} again");
        }
        assert_eq!(lookup.shown(CLEAR), CLEAR);
    }

    #[test]
    fn a_palette_comes_out_the_same_whatever_order_the_pixels_come_in() {
        let colours = [
            INK.0,
            KEY.0,
            PAPER.0,
            pixel(7, 128, 250, 255),
            pixel(1, 2, 3, 255),
            pixel(250, 128, 7, 255),
        ];
        let mut pixels = Vec::new();
        for (at, colour) in colours.iter().enumerate() {
            pixels.extend(shown(*colour, at + 1));
        }
        let forwards = Palette::of(pixels.iter().copied(), 3);
        let backwards = Palette::of(pixels.iter().rev().copied(), 3);
        assert_eq!(forwards, backwards);
        assert_eq!(forwards.len(), 3);
    }
}
