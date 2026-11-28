//! Animations: their moments, the stage each frame of one stands on, how the frames around one show through it,
//! and the time a GIF keeps.

use anyhow::{Result, bail};

use crate::{export::Picture, frame, rect::Rect};

/// How long a moment shows its frame unless told otherwise.
pub const DEFAULT_MS: u32 = 100;

/// The least time a moment shows its frame: the unit a GIF keeps time by.
pub const LEAST_MS: u32 = 10;

/// The most, so that a moment is never mistaken for one that never ends.
pub const MOST_MS: u32 = 60_000;

/// How far a moment's frame may stand from where it would with no offset of its own, each way. A stage grows to
/// hold the frames carried off it, so this keeps a stage from growing without measure.
pub const FARTHEST: i32 = 255;

/// One moment of an animation: the frame it shows, by its place among the document's frames, for how long, and
/// how far its frame stands from where it would with no offset of its own.
///
/// A frame may be the one of any number of moments: a hold, or a movement there and back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Moment {
    pub frame: usize,
    pub ms: u32,
    /// How far the frame is carried from where it would stand: to the right and down. Most moments carry none.
    pub offset: (i32, i32),
}

/// An animation: what it is called, and its moments in the order they show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Animation {
    /// What its GIF and its strip are written by.
    pub name: String,
    pub moments: Vec<Moment>,
    /// Whether the first moment follows the last.
    pub repeat: bool,
}

/// The onion skin: the frames next to the one on show, showing through it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Skin {
    /// How many moments before the one on show, and how many after.
    pub before: u8,
    pub after: u8,
    /// How much of each of them shows, in per cent.
    pub opacity: u8,
}

impl Default for Skin {
    /// The moment next to the one on show on either side, half showing.
    fn default() -> Self {
        Self {
            before: 1,
            after: 1,
            opacity: 50,
        }
    }
}

/// `ms` as the time of a moment, when a moment can show for it.
pub fn checked(ms: u32) -> Result<u32> {
    if (LEAST_MS..=MOST_MS).contains(&ms) {
        Ok(ms)
    } else {
        bail!("a moment shows its frame for {LEAST_MS} to {MOST_MS} ms, not {ms}")
    }
}

/// (`x`, `y`) as the offset of a moment's frame, when a frame can be carried that far.
pub fn checked_offset(x: i32, y: i32) -> Result<(i32, i32)> {
    if x.unsigned_abs() > FARTHEST.unsigned_abs() || y.unsigned_abs() > FARTHEST.unsigned_abs() {
        bail!("a moment's frame stands at most {FARTHEST} pixels from where it would, not at ({x}, {y})");
    }
    Ok((x, y))
}

impl Animation {
    /// An animation called `name` showing each of `frames` in turn for `ms`, each where it would stand with no
    /// offset; a moment short of a frame or of a time it can show for is refused.
    pub fn new(
        name: impl Into<String>,
        frames: impl IntoIterator<Item = usize>,
        ms: u32,
    ) -> Result<Self> {
        let ms = checked(ms)?;
        let moments: Vec<Moment> = frames
            .into_iter()
            .map(|frame| Moment {
                frame,
                ms,
                offset: (0, 0),
            })
            .collect();
        if moments.is_empty() {
            bail!("an animation needs a moment");
        }
        Ok(Self {
            name: name.into(),
            moments,
            repeat: true,
        })
    }

    /// How long the whole animation takes, once round.
    pub fn total_ms(&self) -> u32 {
        self.moments.iter().map(|moment| moment.ms).sum()
    }

    /// The stage the animation shows on, before any moment's offset is taken: as wide as its widest frame and as
    /// tall as its tallest. `None` where a moment names a frame that is not among `frames`.
    fn widest_and_tallest(&self, frames: &[frame::Frame]) -> Option<(i32, i32)> {
        let mut size = (0, 0);
        for moment in &self.moments {
            let frame = frames.get(moment.frame)?;
            size = (size.0.max(frame.w), size.1.max(frame.h));
        }
        Some(size)
    }

    /// How large the stage the animation shows on is; see [`Self::stage`]. `None` where a moment names a frame
    /// that is not among `frames`.
    pub fn stage_size(&self, frames: &[frame::Frame]) -> Option<(i32, i32)> {
        self.stage(frames).map(|stage| stage.size)
    }

    /// The stage the animation shows on: how large, and where the frame of each moment has its corner on it.
    /// `None` where a moment names a frame that is not among `frames`.
    ///
    /// A frame would stand as [`stands`] puts it, on a stage as wide as the widest frame and as tall as the
    /// tallest, and a moment's offset carries its frame from there. The stage is that stage and every frame's
    /// rectangle as carried, in one box, moved to have its corner at the origin. So the frames carry nothing off
    /// the stage, and those with no offset keep their places relative to each other: where every offset is
    /// nothing, this is the stage [`stands`] alone would give.
    pub fn stage(&self, frames: &[frame::Frame]) -> Option<Stage> {
        let size = self.widest_and_tallest(frames)?;
        let carried: Vec<(i32, i32, (i32, i32))> = self
            .moments
            .iter()
            .map(|moment| {
                let frame = &frames[moment.frame];
                let (x, y) = stands(size, (frame.w, frame.h));
                (x + moment.offset.0, y + moment.offset.1, (frame.w, frame.h))
            })
            .collect();
        let mut room = Rect::new(0, 0, size.0, size.1);
        for &(x, y, (w, h)) in &carried {
            room = room.union(Rect::new(x, y, w, h));
        }
        Some(Stage {
            size: (room.w, room.h),
            at: carried
                .into_iter()
                .map(|(x, y, _)| (x - room.x, y - room.y))
                .collect(),
        })
    }
}

/// The stage an animation shows on: how large, and where the frame of each of its moments stands on it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stage {
    pub size: (i32, i32),
    /// Where each moment's frame has its corner, in the order of the moments.
    pub at: Vec<(i32, i32)>,
}

/// Where a frame of `size` stands on a stage of `stage` when nothing carries it from there: in the middle from
/// left to right, its bottom on the stage's, so that however tall a frame is its feet are on one line. A
/// difference that is odd leaves the extra pixel on the right.
pub const fn stands(stage: (i32, i32), size: (i32, i32)) -> (i32, i32) {
    ((stage.0 - size.0) / 2, stage.1 - size.1)
}

/// The moments the skin shows around the moment `at` of `n`, farthest first, each with its distance: the moment
/// `d` before it and the one `d` after, as far as the skin reaches and the animation goes. The skin shows nothing
/// when none of it shows.
pub fn around(n: usize, at: usize, skin: Skin) -> Vec<(usize, u8)> {
    if skin.opacity == 0 {
        return Vec::new();
    }
    let farthest = usize::from(skin.before.max(skin.after)).min(n.saturating_sub(1));
    (1..=farthest)
        .rev()
        .flat_map(|d| {
            // The moment `d` before, and the one `d` after, each as far as that side reaches.
            let before = (d <= usize::from(skin.before))
                .then(|| at.checked_sub(d))
                .flatten();
            let after = (d <= usize::from(skin.after) && at + d < n).then_some(at + d);
            before
                .into_iter()
                .chain(after)
                .map(move |moment| (moment, d as u8))
        })
        .collect()
}

/// What a moment of an animation shows on a stage of `size`: the frame on show, standing with its corner at `at`,
/// over the frames of `skins`, each with where it stands and how much of it shows, in per cent. The skins are
/// taken farthest first, so the last of them is the nearest, and the frame on show covers them where it shows
/// anything. A frame carried past the stage shows only the part of it that lies on the stage.
pub fn curtain(
    size: (i32, i32),
    frame: &Picture,
    at: (i32, i32),
    skins: &[(&Picture, (i32, i32), u32)],
) -> Picture {
    let (w, h) = size;
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for (under, at, share) in skins {
        lay(&mut bgra, size, under, *at, u32::from(*share));
    }
    lay(&mut bgra, size, frame, at, 100);
    let mut content = Rect::default();
    for (at, pixel) in bgra.chunks_exact(4).enumerate() {
        if pixel[3] != 0 {
            content = content.union(Rect::new(at as i32 % w, at as i32 / w, 1, 1));
        }
    }
    Picture {
        w,
        h,
        bgra,
        content,
    }
}

/// Lays `picture` over the stage with its corner at `at`, each of its pixels counting for `share` per cent of
/// itself, where the pixel lies on the stage.
fn lay(stage: &mut [u8], size: (i32, i32), picture: &Picture, at: (i32, i32), share: u32) {
    let (x0, y0) = at;
    let row = (picture.w * 4) as usize;
    for (y, pixels) in picture.bgra.chunks_exact(row).enumerate() {
        let on = y0 + y as i32;
        if on < 0 || on >= size.1 {
            continue;
        }
        for (x, pixel) in pixels.chunks_exact(4).enumerate() {
            let across = x0 + x as i32;
            if across < 0 || across >= size.0 {
                continue;
            }
            let to = ((on * size.0 + across) as usize) * 4;
            let under: [u8; 4] = stage[to..to + 4].try_into().expect("a pixel of the stage");
            let top: [u8; 4] = pixel.try_into().expect("a pixel of the picture");
            stage[to..to + 4].copy_from_slice(&frame::over(under, faded(top, share)));
        }
    }
}

/// The pixel with `share` per cent of it showing, its colour as it is.
fn faded(pixel: [u8; 4], share: u32) -> [u8; 4] {
    [
        pixel[0],
        pixel[1],
        pixel[2],
        ((u32::from(pixel[3]) * share + 50) / 100) as u8,
    ]
}

/// The delay of each moment of `ms`, in the units a GIF keeps time by: hundredths of a second. Each is the time
/// the moment ends at, rounded, less the one before, so that rounding does not add up: the last moment ends within
/// five milliseconds of when the animation does.
pub fn gif_delays(ms: &[u32]) -> Vec<u16> {
    let (mut so_far, mut ended) = (0u32, 0u32);
    ms.iter()
        .map(|&ms| {
            so_far += ms;
            let end = (so_far + 5) / 10;
            let delay = end - ended;
            ended = end;
            delay as u16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        Animation, DEFAULT_MS, FARTHEST, Skin, around, checked, checked_offset, curtain, gif_delays, stands,
    };
    use crate::{colour::Colour, export::Picture, frame::Frame, rect::Rect};

    /// The blue and the red of the palette, opaque.
    const BLUE: Colour = Colour::rgb(0x00, 0x00, 0xFF);
    const GREEN: Colour = Colour::rgb(0x00, 0xFF, 0x00);
    const RED: Colour = Colour::rgb(0xFF, 0x00, 0x00);

    /// A `w x h` picture of one colour, or of nothing when the colour is `None`.
    fn solid(w: i32, h: i32, colour: Option<Colour>) -> Picture {
        Picture {
            w,
            h,
            bgra: colour.map_or_else(
                || vec![0; (w * h * 4) as usize],
                |colour| {
                    colour
                        .0
                        .iter()
                        .copied()
                        .cycle()
                        .take((w * h * 4) as usize)
                        .collect()
                },
            ),
            content: colour.map_or(Rect::default(), |_| Rect::new(0, 0, w, h)),
        }
    }

    /// The pixel at (`x`, `y`) of a picture.
    fn at(picture: &Picture, x: i32, y: i32) -> [u8; 4] {
        picture.pixel(x, y).expect("on the picture")
    }

    #[test]
    fn a_frame_stands_bottom_centre_on_the_stage() {
        // Sixteen lower than the middle, and eight in from the left.
        assert_eq!(stands((80, 112), (64, 96)), (8, 16));
        // An odd difference leaves the extra pixel on the right.
        assert_eq!(stands((81, 112), (64, 97)), (8, 15));
        assert_eq!(stands((64, 112), (64, 112)), (0, 0));

        let frames = [
            Frame::new(64, 112, "tall").expect("a frame"),
            Frame::new(80, 96, "wide").expect("a frame"),
        ];
        let animation = Animation::new("walk", [0, 1, 0], DEFAULT_MS).expect("an animation");
        assert_eq!(animation.stage_size(&frames), Some((80, 112)));
        assert_eq!(animation.total_ms(), 300);
        // A moment naming a frame that is not there: no stage to show on.
        assert_eq!(
            Animation::new("gone", [2], DEFAULT_MS)
                .expect("an animation")
                .stage_size(&frames),
            None
        );
    }

    /// A tall frame and a wide one, and an animation showing the tall one, the wide one and the tall one again,
    /// the first carried twelve left and the last eight up.
    fn carried() -> (Vec<Frame>, Animation) {
        let frames = vec![
            Frame::new(64, 112, "tall").expect("a frame"),
            Frame::new(80, 96, "wide").expect("a frame"),
        ];
        let mut animation = Animation::new("walk", [0, 1, 0], DEFAULT_MS).expect("an animation");
        animation.moments[0].offset = (-12, 0);
        animation.moments[2].offset = (0, -8);
        (frames, animation)
    }

    #[test]
    fn with_no_offset_the_stage_is_where_every_frame_would_stand() {
        let frames = [
            Frame::new(64, 112, "tall").expect("a frame"),
            Frame::new(80, 96, "wide").expect("a frame"),
        ];
        let animation = Animation::new("walk", [0, 1, 0], DEFAULT_MS).expect("an animation");
        let stage = animation.stage(&frames).expect("a stage");
        assert_eq!(stage.size, (80, 112));
        // The tall one in the middle, the wide one on the bottom line: what `stands` says of each.
        assert_eq!(stage.at, [(8, 0), (0, 16), (8, 0)]);
        // A moment naming a frame that is not there: no stage at all.
        assert!(
            Animation::new("gone", [2], DEFAULT_MS)
                .expect("an animation")
                .stage(&frames)
                .is_none()
        );
    }

    #[test]
    fn a_frame_carried_off_the_stage_is_held_by_a_larger_one_and_the_others_move_with_it() {
        let (frames, animation) = carried();
        let stage = animation.stage(&frames).expect("a stage");
        // The first moment's frame is carried twelve left, to four columns short of the stage's left edge, and
        // the last eight rows short of its top. The stage grows to 84 x 120, and its corner stays at the
        // origin: every frame stands four right and eight down from where it would on the old stage.
        assert_eq!(stage.size, (84, 120));
        assert_eq!(stage.at, [(0, 8), (4, 24), (12, 0)]);
        // The tall frame carried left stands four pixels left of where the wide one begins: it was carried to
        // twelve left of eight in. The wide one, carried nowhere, keeps its distance from the last tall one.
        assert_eq!(stage.at[0].0, stage.at[1].0 - 4);
        assert_eq!(stage.at[2].0 - stage.at[1].0, 8);

        // Carried right and down instead: the stage grows on those sides, and no frame moves.
        let (frames, mut animation) = carried();
        animation.moments[0].offset = (0, 0);
        animation.moments[2].offset = (0, 0);
        animation.moments[1].offset = (3, 20);
        let stage = animation.stage(&frames).expect("a stage");
        assert_eq!(stage.size, (83, 132));
        assert_eq!(stage.at, [(8, 0), (3, 36), (8, 0)]);
    }

    #[test]
    fn a_frame_is_carried_at_most_so_far() {
        assert_eq!(checked_offset(0, 0).expect("no offset"), (0, 0));
        assert_eq!(
            checked_offset(FARTHEST, -FARTHEST).expect("as far as it goes"),
            (255, -255)
        );
        for (x, y) in [(256, 0), (0, -256), (i32::MIN, 0), (0, i32::MIN)] {
            assert!(checked_offset(x, y).is_err(), "({x}, {y}) is too far");
        }
    }

    #[test]
    fn a_frame_carried_past_the_edge_of_a_stage_shows_what_lies_on_it() {
        // The stage an animation is given holds its frames, as its stage is sized to; `curtain` keeps to the
        // stage it is given all the same. A 2 x 2 red frame with its corner at (1, 1) on a 2 x 2 stage shows
        // one pixel of itself.
        let frame = solid(2, 2, Some(RED));
        let shown = curtain((2, 2), &frame, (1, 1), &[]);
        assert_eq!(shown.content, Rect::new(1, 1, 1, 1));
        assert_eq!(at(&shown, 1, 1), RED.0);
        assert_eq!(at(&shown, 0, 0), [0, 0, 0, 0]);
        // Carried a column past the left edge, its other column shows along it.
        let shown = curtain((2, 2), &frame, (-1, 0), &[]);
        assert_eq!(shown.content, Rect::new(0, 0, 1, 2));
        assert_eq!(at(&shown, 0, 1), RED.0);
        assert_eq!(at(&shown, 1, 1), [0, 0, 0, 0]);
    }

    #[test]
    fn an_animation_needs_a_moment_a_frame_and_a_time_it_can_show() {
        assert!(Animation::new("none", [], DEFAULT_MS).is_err(), "no moment");
        assert_eq!(
            Animation::new("one", [0], DEFAULT_MS)
                .expect("an animation")
                .moments
                .len(),
            1
        );
        for ms in [0, 9, 60_001] {
            assert!(Animation::new("short", [0], ms).is_err(), "{ms} ms");
            assert!(checked(ms).is_err(), "{ms} ms");
        }
        for ms in [10, 100, 60_000] {
            assert_eq!(checked(ms).expect("a time"), ms);
        }
    }

    #[test]
    fn the_skin_reaches_as_far_each_way_as_asked_farthest_first() {
        let skin = Skin {
            before: 2,
            after: 1,
            opacity: 50,
        };
        assert_eq!(around(5, 2, skin), [(0, 2), (1, 1), (3, 1)]);
        // At the first moment there is nothing before to show, and none is fetched round from the end.
        assert_eq!(
            around(
                5,
                0,
                Skin {
                    before: 3,
                    after: 2,
                    ..skin
                }
            ),
            [(2, 2), (1, 1)]
        );
        assert_eq!(
            around(
                5,
                4,
                Skin {
                    before: 1,
                    after: 4,
                    ..skin
                }
            ),
            [(3, 1)]
        );
        // Only one side, or nothing of either: none of it shows.
        assert_eq!(
            around(
                5,
                2,
                Skin {
                    before: 0,
                    after: 1,
                    ..skin
                }
            ),
            [(3, 1)]
        );
        assert_eq!(
            around(
                5,
                2,
                Skin {
                    before: 0,
                    after: 0,
                    ..skin
                }
            ),
            []
        );
        assert_eq!(around(5, 2, Skin { opacity: 0, ..skin }), []);
        // A reach past the end stops there.
        assert_eq!(
            around(
                2,
                0,
                Skin {
                    before: 5,
                    after: 5,
                    ..skin
                }
            ),
            [(1, 1)]
        );
    }

    #[test]
    fn the_stage_shows_the_frame_over_the_skins_by_how_much_of_them_shows() {
        // A red frame 2 x 2 stands at (1, 2) on a 4 x 4 stage, over a blue skin that covers the stage.
        let frame = solid(2, 2, Some(RED));
        let blue = solid(4, 4, Some(BLUE));
        let shown = curtain((4, 4), &frame, (1, 2), &[(&blue, (0, 0), 50)]);
        assert_eq!((shown.w, shown.h), (4, 4));
        assert_eq!(
            at(&shown, 0, 0),
            [255, 0, 0, 128],
            "half the blue, in its own colour"
        );
        assert_eq!(at(&shown, 1, 2), RED.0, "the frame covers it, whole");
        assert_eq!(
            at(&shown, 0, 2),
            [255, 0, 0, 128],
            "and only where it stands"
        );
        assert_eq!(shown.content, Rect::new(0, 0, 4, 4));

        // A green skin over the blue one, each half: green counts for 128 of the 191 that show, blue for 63.
        let green = solid(4, 4, Some(GREEN));
        let shown = curtain((4, 4), &frame, (1, 2), &[(&blue, (0, 0), 50), (&green, (0, 0), 50)]);
        assert_eq!(at(&shown, 0, 0), [84, 171, 0, 191]);
        assert_eq!(at(&shown, 1, 2), RED.0, "the frame still covers them");

        // Whole, a skin is itself; and a frame that shows nothing where a skin does lets it through.
        let shown = curtain((4, 4), &solid(2, 2, None), (1, 2), &[(&green, (0, 0), 100)]);
        assert_eq!(at(&shown, 0, 0), GREEN.0);
        assert_eq!(at(&shown, 1, 2), GREEN.0);
        assert_eq!(shown.content, Rect::new(0, 0, 4, 4));
        // Nothing over nothing: nothing, and nothing held.
        let bare = curtain((3, 2), &solid(2, 2, None), (0, 0), &[]);
        assert_eq!(bare.content, Rect::default());
        assert!(bare.bgra.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
    }

    #[test]
    fn a_frame_that_shows_nothing_there_lets_the_skin_show_through_it() {
        // A 2 x 2 red frame with its bottom-right pixel transparent, over blue whole: the hole is the skin.
        let mut frame = solid(2, 2, Some(RED));
        frame.bgra[12..16].copy_from_slice(&[0, 0, 0, 0]);
        let shown = curtain((2, 2), &frame, (0, 0), &[(&solid(2, 2, Some(BLUE)), (0, 0), 25)]);
        assert_eq!(at(&shown, 0, 0), RED.0);
        assert_eq!(
            at(&shown, 1, 1),
            [255, 0, 0, 64],
            "a quarter of the blue, rounded"
        );
        assert_eq!(shown.content, Rect::new(0, 0, 2, 2));
    }

    #[test]
    fn gif_delays_round_the_running_time_not_each_moment() {
        assert_eq!(gif_delays(&[100, 100, 250]), [10, 10, 25]);
        // Thirty-three milliseconds three times is 99: the moments end at 30, 70 and 100.
        assert_eq!(gif_delays(&[33, 33, 33]), [3, 4, 3]);
        assert_eq!(gif_delays(&[15, 15]), [2, 1]);
        assert_eq!(gif_delays(&[10, 25]), [1, 3]);
        // Every moment shows for a unit at least.
        let delays = gif_delays(&[10, 11, 12, 13, 14, 15, 19, 29]);
        assert!(delays.iter().all(|&delay| delay >= 1));
    }
}
