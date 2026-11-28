//! An animation as it is written out: as a GIF that keeps its time, and as one picture with its moments in a row.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::Write as _,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use serde::Serialize;

use crate::{
    Document, animation,
    export::{self, Picture},
    rect::Rect,
};

/// The colours a GIF frame can hold, one of them for the pixels that show nothing.
const COLOURS: usize = 256;

/// One moment of an animation as it is written: the name of the frame it shows, how long it shows, and what it
/// shows on the animation's stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub frame: String,
    pub ms: u32,
    pub picture: Picture,
}

/// An animation as its writers take it: a copy of what it is called, whether it repeats, and what each moment
/// shows, so that writing can go to another thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reel {
    /// What its files are named by.
    pub name: String,
    pub repeat: bool,
    pub moments: Vec<Shown>,
}

impl Reel {
    /// The animation at `index` of `doc`.
    pub fn of(doc: &Document, index: usize) -> Result<Self> {
        let animation = doc
            .animations
            .get(index)
            .context("there is no animation at this place")?;
        let mut moments = Vec::with_capacity(animation.moments.len());
        for (at, moment) in animation.moments.iter().enumerate() {
            let frame = doc
                .frames
                .get(moment.frame)
                .context("a moment of the animation names a frame that is not there")?;
            moments.push(Shown {
                frame: frame.name.clone(),
                ms: moment.ms,
                picture: doc.stage(index, at, None)?,
            });
        }
        Ok(Self {
            name: animation.name.clone(),
            repeat: animation.repeat,
            moments,
        })
    }

    /// How many moments it has.
    pub fn len(&self) -> usize {
        self.moments.len()
    }

    /// How long the whole animation takes, once round.
    pub fn total_ms(&self) -> u32 {
        self.moments.iter().map(|shown| shown.ms).sum()
    }

    /// How large the stage is, every moment showing a picture of that size. `Err` when there is no moment, or
    /// when it is too large for a GIF.
    fn size(&self) -> Result<(i32, i32)> {
        let shown = self
            .moments
            .first()
            .context("an animation needs a moment")?;
        let too_large =
            "the animation is too large for a GIF, which holds 65535 pixels a side at most";
        Ok((
            i32::try_from(u16::try_from(shown.picture.w).context(too_large)?).expect("a u16"),
            i32::try_from(u16::try_from(shown.picture.h).context(too_large)?).expect("a u16"),
        ))
    }

    /// Whether it can be written, which takes a name files can go by.
    fn check(&self) -> Result<()> {
        if !export::is_file_name(&self.name) {
            bail!("{:?} is no name for a file", self.name);
        }
        self.size()?;
        Ok(())
    }
}

/// What a GIF holds, read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub size: (i32, i32),
    /// Whether it starts again at the end.
    pub repeat: bool,
    /// How long each frame shows.
    pub ms: Vec<u32>,
}

/// What writing a strip came to: the picture, and the file beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Strip {
    pub png: PathBuf,
    pub json: PathBuf,
}

/// Writes the animation to `path` as a GIF: each moment a frame the size of the stage, showing for its time to
/// the nearest ten milliseconds, the whole starting again at the end when the animation repeats.
///
/// Every frame is cleared again before the next is laid over it. A GIF leaves what stood where the next frame
/// shows nothing, which would let each frame's pixels hang on under the ones after it.
///
/// Each frame brings its own colours: as many as it shows when that is 255 at most, each its own, and one for
/// the pixels that show nothing. Past that the colours that show the most keep theirs, and each other pixel takes
/// the nearest of them. A pixel that shows in part shows whole: a GIF has no half.
pub fn write_gif(reel: &Reel, path: &Path) -> Result<()> {
    reel.check()?;
    let (w, h) = reel.size()?;
    let (gw, gh) = (w as u16, h as u16);
    if let Some(dir) = path.parent()
        && let Err(error) = fs::create_dir_all(dir)
    {
        bail!("could not make {}: {error}", dir.display());
    }
    let mut encoder = gif::Encoder::new(
        File::create(path).with_context(|| format!("could not make {}", path.display()))?,
        gw,
        gh,
        &[],
    )
    .context("could not start the GIF")?;
    encoder.set_repeat(if reel.repeat {
        gif::Repeat::Infinite
    } else {
        gif::Repeat::Finite(0)
    })?;
    let times: Vec<u32> = reel.moments.iter().map(|shown| shown.ms).collect();
    for (shown, delay) in reel.moments.iter().zip(animation::gif_delays(&times)) {
        let Indexed {
            indices,
            palette,
            transparent,
        } = indexed(&shown.picture);
        let mut frame = gif::Frame::from_palette_pixels(gw, gh, indices, palette, transparent);
        frame.delay = delay;
        frame.dispose = gif::DisposalMethod::Background;
        encoder.write_frame(&frame)?;
    }
    let mut file = encoder.into_inner()?;
    file.flush()?;
    Ok(())
}

/// Reads a GIF back: its size, whether it repeats, and how long each of its frames shows.
pub fn read(path: &Path) -> Result<Read> {
    let file = File::open(path).with_context(|| format!("could not read {}", path.display()))?;
    let mut decoder = gif::DecodeOptions::new()
        .read_info(file)
        .with_context(|| format!("{} is no GIF", path.display()))?;
    let size = (i32::from(decoder.width()), i32::from(decoder.height()));
    let mut ms = Vec::new();
    while let Some(frame) = decoder.next_frame_info()? {
        ms.push(u32::from(frame.delay) * 10);
    }
    // Read after the frames: whether it repeats is said before them, and only read on the way.
    Ok(Read {
        size,
        repeat: decoder.repeat() == gif::Repeat::Infinite,
        ms,
    })
}

/// What the file beside a strip says.
#[derive(Serialize)]
struct Sheet<'a> {
    image: &'a str,
    /// The size of one moment, which is the strip's height and its share of its width.
    frame: [i32; 2],
    repeat: bool,
    moments: Vec<One<'a>>,
}

/// One moment in that file.
#[derive(Serialize)]
struct One<'a> {
    frame: &'a str,
    ms: u32,
}

/// Writes the animation as one picture under `dir`, its moments in a row from left to right, each on the
/// animation's stage; and beside it a file saying the size of a moment and what each shows and for how long.
pub fn write_strip(reel: &Reel, dir: &Path) -> Result<Strip> {
    reel.check()?;
    let (w, h) = reel.size()?;
    let across = w
        .checked_mul(reel.len() as i32)
        .context("the strip is too wide to hold")?;
    let mut strip = Picture {
        w: across,
        h,
        bgra: vec![0u8; (across as usize * h as usize * 4).max(0)],
        content: Rect::default(),
    };
    for (at, shown) in reel.moments.iter().enumerate() {
        let picture = &shown.picture;
        let row = (w * 4) as usize;
        for (y, pixels) in picture.bgra.chunks_exact(row).enumerate() {
            let to = (y as i32 * across + at as i32 * w) as usize * 4;
            strip.bgra[to..to + row].copy_from_slice(pixels);
        }
        strip.content = strip
            .content
            .union(picture.content.translated(at as i32 * w, 0));
    }
    let png = dir.join(format!("{}.png", reel.name));
    let json = dir.join(format!("{}.json", reel.name));
    fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;
    export::write_png(&png, &strip)?;
    let sheet = Sheet {
        image: png
            .file_name()
            .and_then(|name| name.to_str())
            .context("the name is not valid UTF-8")?,
        frame: [w, h],
        repeat: reel.repeat,
        moments: reel
            .moments
            .iter()
            .map(|shown| One {
                frame: &shown.frame,
                ms: shown.ms,
            })
            .collect(),
    };
    let mut text = serde_json::to_string_pretty(&sheet)?;
    text.push('\n');
    fs::write(&json, text).with_context(|| format!("could not write {}", json.display()))?;
    Ok(Strip { png, json })
}

/// A picture as a GIF frame holds it.
struct Indexed {
    /// The place in the palette of each pixel's colour, a row at a time.
    indices: Vec<u8>,
    /// Red, green and blue for each colour.
    palette: Vec<u8>,
    /// The place of the colour that shows nothing, when some pixel does. It stands first, and is black.
    transparent: Option<u8>,
}

/// `picture` in the colours a GIF frame can hold; see [`write_gif`] for which.
fn indexed(picture: &Picture) -> Indexed {
    let clear = picture.bgra.chunks_exact(4).any(|pixel| pixel[3] == 0);
    // Each colour that shows, and how often.
    let mut counts: HashMap<[u8; 3], usize> = HashMap::new();
    for pixel in picture.bgra.chunks_exact(4).filter(|pixel| pixel[3] != 0) {
        *counts.entry([pixel[2], pixel[1], pixel[0]]).or_insert(0) += 1;
    }
    // One place is kept for the colour that shows nothing, when there is one. Where more colours show than
    // there are places, those that show the most keep theirs; where as many show, the lesser colour comes
    // first, so that a picture is always written the same way.
    let most = COLOURS - usize::from(clear);
    let mut by_times: Vec<(usize, [u8; 3])> = counts
        .into_iter()
        .map(|(colour, times)| (times, colour))
        .collect();
    by_times.sort_unstable_by_key(|&(times, colour)| (std::cmp::Reverse(times), colour));
    let kept: Vec<[u8; 3]> = by_times
        .into_iter()
        .take(most)
        .map(|(_, colour)| colour)
        .collect();
    // The colour that shows nothing stands first.
    let offset = usize::from(clear);
    let places: HashMap<[u8; 3], u8> = kept
        .iter()
        .enumerate()
        .map(|(at, &colour)| (colour, (at + offset) as u8))
        .collect();
    let indices = picture
        .bgra
        .chunks_exact(4)
        .map(|pixel| {
            if pixel[3] == 0 {
                return 0;
            }
            let colour = [pixel[2], pixel[1], pixel[0]];
            match places.get(&colour) {
                Some(&place) => place,
                // A colour that lost its place takes the nearest that kept one; of two as near, the first.
                None => kept
                    .iter()
                    .enumerate()
                    .map(|(at, &kept)| (apart(colour, kept), at))
                    .min()
                    .map_or(0, |(_, at)| (at + offset) as u8),
            }
        })
        .collect();
    let mut palette = Vec::with_capacity((kept.len() + offset) * 3);
    palette.extend(std::iter::repeat_n(0u8, offset * 3));
    for colour in &kept {
        palette.extend(colour);
    }
    Indexed {
        indices,
        palette,
        transparent: clear.then_some(0),
    }
}

/// How far apart two colours are, each channel from its own, squared.
fn apart(a: [u8; 3], b: [u8; 3]) -> u32 {
    (0..3)
        .map(|channel| (i32::from(a[channel]) - i32::from(b[channel])).pow(2) as u32)
        .sum()
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, sync::Arc};

    use super::{Indexed, Read, Reel, Strip, indexed, read, write_gif, write_strip};
    use crate::{
        Document, SheetImage,
        animation::{Animation, DEFAULT_MS},
        background::Background,
        export::Picture,
        rect::Rect,
        slicer::SliceParams,
        testkit::{self, INK, KEY, PAPER},
    };

    /// The frames of `document()`: three in a row, each with a blob of ink in it.
    const FRAMES: [Rect; 3] = [
        Rect::new(3, 3, 10, 8),
        Rect::new(16, 3, 10, 8),
        Rect::new(29, 3, 10, 8),
    ];

    /// A folder nothing else uses.
    fn scratch(name: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sprite-core-reel-{}-{n}-{name}",
            std::process::id()
        ))
    }

    /// A document with a frame of each of three slices, the third turned on its side, and an animation
    /// walking through them: `walk`, whose stage is 10 x 10.
    fn document() -> Document {
        let mut image = testkit::sheet(50, 20, PAPER);
        for at in FRAMES {
            testkit::fill(&mut image, at, KEY);
            testkit::fill(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
        }
        let background = Background::detect(&image).expect("a background");
        let mut document = Document::sliced(Arc::new(image), background, SliceParams::default())
            .expect("a document");
        for index in 0..3 {
            document.checkpoint();
            let frame = document
                .frame_from_slice(index, format!("hero_000{}", index + 1))
                .expect("a frame");
            document.add_frame(frame);
        }
        document.checkpoint();
        document.rotate(2, 1);
        document.checkpoint();
        document
            .add_animation(Animation::new("walk", [0, 1, 2, 1], DEFAULT_MS).expect("an animation"))
            .expect("an animation");
        document
    }

    #[test]
    fn a_reel_is_the_animation_as_its_writers_take_it() {
        let document = document();
        let reel = Reel::of(&document, 0).expect("a reel");
        assert_eq!(reel.name, "walk");
        assert!(reel.repeat);
        assert_eq!((reel.len(), reel.total_ms()), (4, 400));
        assert_eq!(
            reel.moments[3].frame, "hero_0002",
            "a frame may be the one of any number of moments"
        );
        for (at, shown) in reel.moments.iter().enumerate() {
            assert_eq!(
                shown.picture,
                document.stage(0, at, None).expect("a stage"),
                "moment {at} shows what the document says"
            );
            assert_eq!((shown.picture.w, shown.picture.h), (10, 10));
        }
        assert!(Reel::of(&document, 9).is_err(), "no such animation");

        // With no moment there is nothing to size it by, and so nothing to write.
        let none = Reel {
            name: "none".into(),
            repeat: true,
            moments: Vec::new(),
        };
        let gif = scratch("none.gif");
        assert!(write_gif(&none, &gif).is_err());
        assert!(!gif.exists());
    }

    #[test]
    fn a_gif_shows_each_moment_for_its_time_and_in_its_colours() {
        let mut document = document();
        // Times that are not multiples of ten. Thirty-three twice ends at 66, which a GIF reaches in 70.
        for (at, ms) in [(0, 100), (1, 33), (2, 33), (3, 100)] {
            document.set_moment_ms(0, at, ms).expect("a time");
        }
        let reel = Reel::of(&document, 0).expect("a reel");
        let path = scratch("walk.gif");
        write_gif(&reel, &path).expect("written");
        assert_eq!(
            read(&path).expect("read back"),
            Read {
                size: (10, 10),
                repeat: true,
                ms: vec![100, 30, 40, 100],
            }
        );

        // Frame for frame, what each shows: its colours where it shows anything, nothing where it shows
        // nothing.
        // Asked for colours: left to itself the decoder hands back places in the palette.
        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options
            .read_info(fs::File::open(&path).expect("the file"))
            .expect("a GIF");
        for shown in &reel.moments {
            let frame = decoder
                .read_next_frame()
                .expect("a frame")
                .expect("another frame");
            assert_eq!((frame.width, frame.height), (10, 10));
            // Each frame clears the one before it: it is the whole stage, and shows nothing where the
            // frame before it may have shown something.
            assert_eq!(frame.dispose, gif::DisposalMethod::Background);
            for (pixel, wanted) in frame
                .buffer
                .chunks_exact(4)
                .zip(shown.picture.bgra.chunks_exact(4))
            {
                if wanted[3] == 0 {
                    assert_eq!(pixel[3], 0);
                } else {
                    assert_eq!(pixel, [wanted[2], wanted[1], wanted[0], 255]);
                }
            }
        }
        assert!(decoder.read_next_frame().expect("at the end").is_none());

        // Made not to repeat, it says so.
        let once = Reel {
            repeat: false,
            ..reel
        };
        let path = scratch("once.gif");
        write_gif(&once, &path).expect("written");
        assert!(!read(&path).expect("read back").repeat);

        // A name that is no name for a file writes nothing.
        let bad = Reel {
            name: "a/b".into(),
            ..once
        };
        let gif = scratch("bad.gif");
        let dir = scratch("bad-strip");
        assert!(write_gif(&bad, &gif).is_err());
        assert!(write_strip(&bad, &dir).is_err());
        assert!(!gif.exists());
        assert!(!dir.exists(), "refused before anything is made");
    }

    #[test]
    fn every_colour_keeps_its_place_while_they_fit() {
        // Two hundred and fifty-six colours and nothing clear: all of them, the lesser first.
        let mut bgra = Vec::new();
        for red in 0..=255u8 {
            bgra.extend([0, 0, red, 255]);
        }
        let picture = Picture {
            w: 256,
            h: 1,
            bgra,
            content: Rect::new(0, 0, 256, 1),
        };
        let Indexed {
            indices,
            palette,
            transparent,
        } = indexed(&picture);
        assert_eq!(palette.len(), 256 * 3);
        assert_eq!(transparent, None);
        assert_eq!(indices, (0..=255u8).collect::<Vec<u8>>());
        assert_eq!(
            &palette[3 * 200..3 * 200 + 3],
            [200, 0, 0],
            "red, green and blue"
        );

        // A pixel that shows nothing takes a place of its own, the first, and is black.
        let picture = Picture {
            w: 257,
            h: 1,
            bgra: picture.bgra.into_iter().chain([90, 80, 70, 0]).collect(),
            content: Rect::new(0, 0, 256, 1),
        };
        let Indexed {
            indices,
            palette,
            transparent,
        } = indexed(&picture);
        assert_eq!(transparent, Some(0));
        assert_eq!(&palette[..6], [0, 0, 0, 0, 0, 0]);
        assert_eq!(indices[..255], (1..=255u8).collect::<Vec<u8>>()[..]);
        // Red two hundred and fifty-five lost its place to the colour that shows nothing, being the
        // greater, and takes the nearest that kept one: red two hundred and fifty-four.
        assert_eq!((indices[255], indices[256]), (255, 0));
    }

    #[test]
    fn past_the_places_the_colours_that_show_the_most_keep_theirs() {
        // Two hundred and fifty-seven colours, each once but black, which shows three times, and one that
        // shows in part.
        let mut bgra = Vec::new();
        for red in 1..=255u8 {
            bgra.extend([0, 0, red, 255]);
        }
        bgra.extend([0, 255, 0, 255]);
        bgra.extend([0, 0, 0, 255]);
        bgra.extend([0, 0, 0, 128]);
        bgra.extend([0, 0, 0, 255]);
        let picture = Picture {
            w: 259,
            h: 1,
            bgra,
            content: Rect::new(0, 0, 259, 1),
        };
        let Indexed {
            indices,
            palette,
            transparent,
        } = indexed(&picture);
        assert_eq!(transparent, None, "a pixel that shows in part shows whole");
        assert_eq!(palette.len(), 256 * 3);
        assert_eq!(
            &palette[..6],
            [0, 0, 0, 0, 255, 0],
            "black, which shows the most, is first; green, the lesser colour, next"
        );
        // Black's pixels all point at it, the half one among them.
        assert_eq!(&indices[256..], [0, 0, 0]);
        assert_eq!(indices[255], 1, "green kept its place");
        // Red two hundred and fifty-five, the greatest colour, lost its place to the rest, which show as
        // often: it takes the nearest that kept one, red two hundred and fifty-four, which stands two
        // hundred and fifty-five places in.
        assert_eq!((indices[253], indices[254]), (255, 255));
    }

    #[test]
    fn a_strip_lays_the_moments_in_a_row_and_says_what_each_is() {
        let reel = Reel::of(&document(), 0).expect("a reel");
        let dir = scratch("strip");
        assert_eq!(
            write_strip(&reel, &dir).expect("written"),
            Strip {
                png: dir.join("walk.png"),
                json: dir.join("walk.json"),
            }
        );
        let back = SheetImage::load(&dir.join("walk.png")).expect("a PNG");
        assert_eq!((back.w, back.h), (40, 10));
        for (at, shown) in reel.moments.iter().enumerate() {
            let row = (shown.picture.w * 4) as usize;
            for (y, pixels) in shown.picture.bgra.chunks_exact(row).enumerate() {
                let from = ((y as i32 * 40 + at as i32 * 10) * 4) as usize;
                assert_eq!(&back.bgra[from..from + row], pixels, "moment {at}, row {y}");
            }
        }

        // The file beside it says the size of a moment, and what each shows and for how long.
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(dir.join("walk.json")).expect("read"))
                .expect("JSON");
        assert_eq!(json["image"], "walk.png");
        assert_eq!(json["frame"], serde_json::json!([10, 10]));
        assert_eq!(json["repeat"], true);
        assert_eq!(json["moments"].as_array().map(Vec::len), Some(4));
        assert_eq!(
            json["moments"][1],
            serde_json::json!({"frame": "hero_0002", "ms": 100})
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
