//! The frames of a document in one atlas, with a file beside it saying where each lies: the way back from
//! separate pictures to the one sheet an engine reads.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    Document, Frame, FrameSize, SheetImage,
    export::{self, Picture},
    palette::Palette,
    rect::Rect,
};

/// How wide an atlas is unless asked otherwise, in pixels.
pub const WIDTH: i32 = 1024;

/// What the atlas's files are named after the sheet's own name.
const ATLAS: &str = "atlas";

/// One frame of an atlas, as the file beside it says where it lies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub name: String,
    /// Where the frame lies on the atlas. `None` when the frame shows nothing and was cut to what it shows, so
    /// that nothing of it was packed.
    pub rect: Option<Rect>,
    /// How large the frame is.
    pub source: (i32, i32),
    /// Where what was packed stands in the frame: its top-left corner. Nowhere else, when the whole frame was
    /// packed.
    pub offset: (i32, i32),
}

/// A document's frames as the atlas's writer takes them: a copy of the atlas's pixels and of where each frame
/// lies on it, so that writing can go to another thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// What its two files are named by.
    pub name: String,
    atlas: Picture,
    frames: Vec<Placed>,
    /// How many pixels the frames hold between them.
    held: u64,
    /// The palette the atlas is written by, while the document is indexed.
    palette: Option<Palette>,
}

impl Plan {
    /// Every frame of `doc`, in its order, laid in an atlas `width` wide: the whole of each frame, or only what
    /// it shows when `size` says so. The atlas is as wide as the widest frame where that is wider. Its files are
    /// named after `stem`. Two frames with one name are refused, as a frame whose name is no name for a file.
    pub fn of(doc: &Document, stem: &str, width: i32, size: FrameSize) -> Result<Self> {
        if doc.frames.is_empty() {
            bail!("there is no frame to pack");
        }
        let mut names = HashSet::new();
        for frame in &doc.frames {
            if !export::is_file_name(&frame.name) {
                bail!("{:?} is no name for a frame of the atlas", frame.name);
            }
            if !names.insert(frame.name.as_str()) {
                bail!("two frames would both be called {} in the atlas", frame.name);
            }
        }
        // What is packed of each frame: the frame as it shows, or only what it shows.
        let packed: Vec<Option<Picture>> = doc
            .frames
            .iter()
            .map(|frame| match size {
                FrameSize::Keep => Some(frame.picture()),
                FrameSize::Trim => frame.picture().trimmed(),
            })
            .collect();
        let sizes: Vec<(i32, i32)> = packed
            .iter()
            .flatten()
            .map(|picture| (picture.w, picture.h))
            .collect();
        let ((w, h), places) = shelves(&sizes, width);
        let mut atlas = Picture {
            w,
            h,
            bgra: vec![0u8; (w * h * 4) as usize],
            content: Rect::default(),
        };
        let mut frames = Vec::with_capacity(doc.frames.len());
        let mut held = 0;
        let mut next = places.into_iter();
        for (frame, packed) in doc.frames.iter().zip(packed) {
            // Where what is packed stands in the frame, and what it is packed of.
            let (offset, rect) = match packed {
                Some(picture) => {
                    let rect = next.next().expect("a place for each picture packed");
                    for y in 0..picture.h {
                        let row = (picture.w * 4) as usize;
                        let from = (y as usize) * row;
                        let to = ((rect.y + y) as usize * w as usize + rect.x as usize) * 4;
                        atlas.bgra[to..to + row].copy_from_slice(&picture.bgra[from..from + row]);
                    }
                    atlas.content = atlas.content.union(rect);
                    held += u64::from(rect.area());
                    (offset_of(frame, size), Some(rect))
                }
                // A frame cut to what it shows, showing nothing: nothing of it on the atlas.
                None => ((0, 0), None),
            };
            frames.push(Placed {
                name: frame.name.clone(),
                rect,
                source: (frame.w, frame.h),
                offset,
            });
        }
        Ok(Self {
            name: format!("{stem} {ATLAS}"),
            atlas,
            frames,
            held,
            palette: doc.palette.clone().filter(|_| doc.indexed),
        })
    }

    /// How many frames it holds.
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    /// How large the atlas is.
    pub fn size(&self) -> (i32, i32) {
        (self.atlas.w, self.atlas.h)
    }

    /// The atlas's pixels, as the file holds them.
    pub fn atlas(&self) -> &Picture {
        &self.atlas
    }

    /// Where each frame lies on the atlas, in the order of the document.
    pub fn frames(&self) -> &[Placed] {
        &self.frames
    }

    /// How full the atlas is: the share of its pixels that lie in some frame, in per cent.
    pub fn full(&self) -> u32 {
        let room = u64::try_from(self.atlas.w).expect("a size") * u64::try_from(self.atlas.h).expect("a size");
        ((self.held * 100 + room / 2) / room.max(1)) as u32
    }
}

/// Where what is packed of `frame` stands in it: the corner of what the frame shows, when only that is packed.
fn offset_of(frame: &Frame, size: FrameSize) -> (i32, i32) {
    match size {
        FrameSize::Keep => (0, 0),
        FrameSize::Trim => {
            let content = frame.content();
            (content.x, content.y)
        }
    }
}

/// Where pictures of `sizes` lie in an atlas `width` wide, or as wide as the widest of them, in the order given.
/// The tallest come first along each row, and of two as tall the one given first; a row ends where the next
/// would not fit, and is as tall as its tallest. How large the atlas is, and where each lies.
fn shelves(sizes: &[(i32, i32)], width: i32) -> ((i32, i32), Vec<Rect>) {
    let width = width.max(1).max(sizes.iter().map(|&(w, _)| w).max().unwrap_or(0));
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_unstable_by_key(|&index| (std::cmp::Reverse(sizes[index].1), index));
    let mut placed = vec![Rect::default(); sizes.len()];
    let (mut x, mut y, mut row) = (0, 0, 0);
    for index in order {
        let (w, h) = sizes[index];
        if x > 0 && x + w > width {
            x = 0;
            y += row;
            row = 0;
        }
        placed[index] = Rect::new(x, y, w, h);
        x += w;
        row = row.max(h);
    }
    ((width, (y + row).max(1)), placed)
}

/// What writing an atlas came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packed {
    /// The atlas.
    pub png: PathBuf,
    /// The file beside it saying where each frame lies.
    pub json: PathBuf,
}

/// What the file beside an atlas says.
#[derive(Serialize, Deserialize)]
struct Said {
    image: String,
    size: [i32; 2],
    frames: Vec<SaidOne>,
}

/// One frame in that file.
#[derive(Serialize, Deserialize)]
struct SaidOne {
    name: String,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// How large the frame is.
    source: [i32; 2],
    /// Where what was packed stands in the frame.
    offset: [i32; 2],
}

impl From<&Placed> for SaidOne {
    fn from(placed: &Placed) -> Self {
        // A frame nothing of which was packed lies nowhere, and is said to hold nothing.
        let rect = placed.rect.unwrap_or_default();
        SaidOne {
            name: placed.name.clone(),
            x: rect.x,
            y: rect.y,
            w: rect.w,
            h: rect.h,
            source: [placed.source.0, placed.source.1],
            offset: [placed.offset.0, placed.offset.1],
        }
    }
}

/// Writes the atlas under `dir` as a PNG, and beside it a file saying how large it is and where each frame lies
/// in it. In the indexed mode the PNG is an indexed one, by the palette's colours.
///
/// The same plan gives the same bytes every time.
pub fn write(plan: &Plan, dir: &Path) -> Result<Packed> {
    if !export::is_file_name(&plan.name) {
        bail!("{:?} is no name for the atlas's files", plan.name);
    }
    let png = dir.join(format!("{}.png", plan.name));
    let json = dir.join(format!("{}.json", plan.name));
    fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;
    match plan.palette.as_ref() {
        Some(palette) => export::write_indexed_png(&png, &plan.atlas, palette)?,
        None => export::write_png(&png, &plan.atlas)?,
    }
    let said = Said {
        image: png
            .file_name()
            .and_then(|name| name.to_str())
            .context("the atlas's name is not text")?
            .to_string(),
        size: [plan.atlas.w, plan.atlas.h],
        frames: plan.frames.iter().map(SaidOne::from).collect(),
    };
    let mut text = serde_json::to_string_pretty(&said)?;
    text.push('\n');
    fs::write(&json, text).with_context(|| format!("could not write {}", json.display()))?;
    Ok(Packed { png, json })
}

/// What the file beside an atlas says, read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    /// The atlas's file name.
    pub image: String,
    /// How large the atlas is.
    pub size: (i32, i32),
    /// Each frame, in the order the file lists them.
    pub frames: Vec<Placed>,
}

/// Reads the file beside an atlas. Everything it says of a frame is held against what can lie on the atlas and
/// in the frame.
pub fn read(json: &[u8]) -> Result<Index> {
    let said: Said =
        serde_json::from_slice(json).context("what the file says of the atlas cannot be read")?;
    let size = (said.size[0], said.size[1]);
    if size.0 < 1 || size.1 < 1 {
        bail!(
            "the atlas is said to be {} x {}, and an atlas needs a pixel on each side",
            size.0,
            size.1
        );
    }
    let mut frames = Vec::with_capacity(said.frames.len());
    for (index, one) in said.frames.into_iter().enumerate() {
        let SaidOne {
            name,
            x,
            y,
            w,
            h,
            source,
            offset,
        } = one;
        if !export::is_file_name(&name) {
            bail!("frame {index} is said to be called {name:?}, which is no name for a frame");
        }
        let (sw, sh) = (source[0], source[1]);
        if sw < 1 || sh < 1 {
            bail!("frame {index}, {name}, is said to be {sw} x {sh}, and a frame needs a pixel on each side");
        }
        if w < 0
            || h < 0
            || offset[0] < 0
            || offset[1] < 0
            || offset[0] + w > sw
            || offset[1] + h > sh
        {
            bail!(
                "frame {index}, {name}, is said to hold a picture {w} x {h} at ({}, {}) of a frame {sw} x {sh}, which does not fit it",
                offset[0],
                offset[1]
            );
        }
        let rect = if w == 0 || h == 0 {
            if w != 0 || h != 0 {
                bail!("frame {index}, {name}, is said to hold a picture {w} x {h}, which shows nothing on one side");
            }
            None
        } else {
            let rect = Rect::new(x, y, w, h);
            if rect.clip_to(Rect::new(0, 0, size.0, size.1)) != rect {
                bail!(
                    "frame {index}, {name}, is said to lie at ({x}, {y}), {w} x {h}, which is not on an atlas {} x {}",
                    size.0,
                    size.1
                );
            }
            Some(rect)
        };
        frames.push(Placed {
            name,
            rect,
            source: (sw, sh),
            offset: (offset[0], offset[1]),
        });
    }
    Ok(Index {
        image: said.image,
        size,
        frames,
    })
}

/// The frames of `atlas` as `index` says they lie in it, in the index's order: each as large as the frame was,
/// with what was packed of it lying where it stood in the frame.
pub fn cut(atlas: &SheetImage, index: &Index) -> Result<Vec<Picture>> {
    if (atlas.w, atlas.h) != index.size {
        bail!(
            "the atlas is {} x {}, and its file says {} x {}",
            atlas.w,
            atlas.h,
            index.size.0,
            index.size.1
        );
    }
    Ok(index.frames.iter().map(|placed| placed.cut(atlas)).collect())
}

impl Placed {
    /// The frame as it stands in `atlas`.
    fn cut(&self, atlas: &SheetImage) -> Picture {
        let (w, h) = self.source;
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        if let Some(rect) = self.rect {
            let row = (rect.w * 4) as usize;
            for y in 0..rect.h {
                let from = ((rect.y + y) as usize * atlas.w as usize + rect.x as usize) * 4;
                let to = ((self.offset.1 + y) as usize * w as usize + self.offset.0 as usize) * 4;
                bgra[to..to + row].copy_from_slice(&atlas.bgra[from..from + row]);
            }
        }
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
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        },
    };

    use super::{Placed, WIDTH, cut, read, shelves, write, Plan};
    use crate::{
        Document, FrameSize, SheetImage,
        background::Background,
        colour::Colour,
        frame::{Frame, Layer},
        palette::Source,
        rect::Rect,
        slicer::SliceParams,
        testkit::{self, INK, KEY, PAPER},
    };

    /// A path for a scratch file; each call gives a new name.
    fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sprite-core-pack-{}-{n}-{name}", std::process::id()))
    }

    /// The frames of `document()`'s sheet.
    const FRAMES: [Rect; 3] = [
        Rect::new(3, 3, 10, 8),
        Rect::new(16, 3, 10, 8),
        Rect::new(29, 3, 10, 8),
    ];

    /// A document of a sheet with three frames of one size, each with a frame of its own: the frames of its
    /// slices, and one of two layers that shows something in its bottom right corner alone.
    fn document() -> Document {
        let mut image = testkit::sheet(50, 20, PAPER);
        for at in FRAMES {
            testkit::fill(&mut image, at, KEY);
            testkit::fill(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
        }
        let background = Background::detect(&image).expect("a background");
        let mut document =
            Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document");
        for (index, name) in [(0, "one"), (1, "two"), (2, "three")] {
            let frame = document
                .frame_from_slice(index, name.to_string())
                .expect("a frame");
            document.add_frame(frame);
        }
        // A frame of two layers, 6 x 4, showing a red square two in from its top-left corner and nothing else.
        let mut frame = Frame::new(6, 4, "corner").expect("a frame");
        frame.layers.push(Layer {
            bgra: frame.layers[0].bgra.clone(),
        });
        for y in 1..3 {
            for x in 2..4 {
                let at = ((y * 6 + x) * 4) as usize;
                frame.layers[1].bgra[at..at + 4].copy_from_slice(&Colour::rgb(0xFF, 0x00, 0x00).0);
            }
        }
        document.add_frame(frame);
        document
    }

    /// Where the frames of `document()` lie on an atlas `width` wide, and how large it is.
    fn laid(width: i32) -> ((i32, i32), Vec<Option<Rect>>) {
        let plan = Plan::of(&document(), "sheet", width, FrameSize::Keep).expect("a plan");
        let places = plan
            .frames()
            .iter()
            .map(|placed| placed.rect)
            .collect();
        (plan.size(), places)
    }

    #[test]
    fn the_tallest_come_first_along_each_row_and_a_row_ends_where_the_next_will_not_fit() {
        // Four, two and three wide and two tall, one two wide and four tall, one two wide and three tall, and
        // one five wide and two tall.
        let (size, placed) = shelves(&[(4, 2), (2, 4), (3, 2), (2, 3), (5, 2)], 8);
        assert_eq!(size, (8, 6));
        // The two tall ones take the first row's left, with the four-wide picture beside them: eight across.
        // The next does not fit and begins a second row, where the five-wide one fills it to eight again.
        assert_eq!(
            placed,
            [
                Rect::new(4, 0, 4, 2),
                Rect::new(0, 0, 2, 4),
                Rect::new(0, 4, 3, 2),
                Rect::new(2, 0, 2, 3),
                Rect::new(3, 4, 5, 2),
            ]
        );
        // Of two as tall, the one given first comes first; a picture as wide as the atlas has a row to itself.
        let (size, placed) = shelves(&[(2, 2), (2, 2), (6, 2), (6, 2)], 6);
        assert_eq!(size, (6, 6));
        assert_eq!(
            placed,
            [
                Rect::new(0, 0, 2, 2),
                Rect::new(2, 0, 2, 2),
                Rect::new(0, 2, 6, 2),
                Rect::new(0, 4, 6, 2),
            ]
        );
        // A picture wider than the atlas asked for widens the atlas to hold it.
        let (size, placed) = shelves(&[(12, 3), (4, 2)], 8);
        assert_eq!(size, (12, 5));
        assert_eq!(placed, [Rect::new(0, 0, 12, 3), Rect::new(0, 3, 4, 2)]);
        // Nothing to lay: an atlas a pixel square, so that it is still a picture.
        let (size, placed) = shelves(&[], 8);
        assert_eq!((size, placed.len()), ((8, 1), 0));
    }

    #[test]
    fn the_frames_of_a_document_fill_an_atlas_row_by_row_and_come_back_whole() {
        let document = document();
        let (size, places) = laid(26);
        // Three frames of 10 x 8 and one of 6 x 4: the tall ones take the first two rows, two and one, and the
        // small one lies after the third, on the right.
        assert_eq!(size, (26, 16));
        assert_eq!(
            places,
            [
                Some(Rect::new(0, 0, 10, 8)),
                Some(Rect::new(10, 0, 10, 8)),
                Some(Rect::new(0, 8, 10, 8)),
                Some(Rect::new(10, 8, 6, 4)),
            ]
        );
        // The atlas is as full as its frames make it: 264 of 416 pixels.
        let plan = Plan::of(&document, "sheet", 26, FrameSize::Keep).expect("a plan");
        assert_eq!(plan.len(), 4);
        assert_eq!(plan.name, "sheet atlas");
        assert_eq!(plan.full(), 63);
        assert_eq!(plan.atlas().content, Rect::new(0, 0, 20, 16));

        // Written, read back and cut apart: every frame as it stood, byte for byte, the colours under its
        // transparent pixels among them.
        let dir = scratch("atlas");
        let written = write(&plan, &dir).expect("written");
        assert_eq!(written.png, dir.join("sheet atlas.png"));
        assert_eq!(written.json, dir.join("sheet atlas.json"));
        let atlas = SheetImage::load(&written.png).expect("the atlas");
        assert_eq!((atlas.w, atlas.h), (26, 16));
        let index = read(&std::fs::read(&written.json).expect("the file")).expect("the index");
        assert_eq!(index.image, "sheet atlas.png");
        assert_eq!(index.size, (26, 16));
        let cut = cut(&atlas, &index).expect("cut");
        assert_eq!(cut.len(), 4);
        for (back, frame) in cut.iter().zip(&document.frames) {
            assert_eq!(back, &frame.picture(), "{}", frame.name);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cut_to_what_each_frame_shows_the_file_says_where_it_stood_in_the_frame() {
        let document = document();
        let plan = Plan::of(&document, "sheet", 8, FrameSize::Trim).expect("a plan");
        // What the frames of slices show is their ink, 4 x 4 at (2, 2) of each; the corner frame shows 2 x 2
        // red at (2, 1). All as tall as each other, they lie in the order given, two and two.
        assert_eq!(plan.size(), (8, 8));
        let said: Vec<(Option<Rect>, (i32, i32), (i32, i32))> = plan
            .frames()
            .iter()
            .map(|placed| (placed.rect, placed.source, placed.offset))
            .collect();
        assert_eq!(
            said,
            [
                (Some(Rect::new(0, 0, 4, 4)), (10, 8), (2, 2)),
                (Some(Rect::new(4, 0, 4, 4)), (10, 8), (2, 2)),
                (Some(Rect::new(0, 4, 4, 4)), (10, 8), (2, 2)),
                (Some(Rect::new(4, 4, 2, 2)), (6, 4), (2, 1)),
            ]
        );
        // Read back and cut apart: each frame as large as it was, showing what it showed where it showed it.
        let dir = scratch("trim");
        let written = write(&plan, &dir).expect("written");
        let atlas = SheetImage::load(&written.png).expect("the atlas");
        let index = read(&std::fs::read(&written.json).expect("the file")).expect("the index");
        let cut = cut(&atlas, &index).expect("cut");
        for (back, frame) in cut.iter().zip(&document.frames) {
            let shown = frame.picture();
            assert_eq!((back.w, back.h), (shown.w, shown.h));
            assert_eq!(back.content, shown.content, "{}", frame.name);
            // What shows is as it was. What shows nothing was not packed, and comes back keeping no colour:
            // the frame keeps the key colour under such a pixel.
            for y in 0..shown.h {
                for x in 0..shown.w {
                    let a = back.pixel(x, y).expect("on the frame");
                    let b = shown.pixel(x, y).expect("on the frame");
                    assert_eq!(a[3], b[3], "{} at ({x}, {y})", frame.name);
                    if a[3] != 0 {
                        assert_eq!(a, b, "{} at ({x}, {y})", frame.name);
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_frame_that_shows_nothing_takes_no_room_and_is_said_to_hold_none() {
        let mut document = document();
        document.add_frame(Frame::new(5, 5, "blank").expect("a frame"));
        let plan = Plan::of(&document, "sheet", 8, FrameSize::Trim).expect("a plan");
        // The blank frame changed nothing on the atlas, and lies nowhere.
        assert_eq!(plan.size(), (8, 8));
        let blank = plan.frames().last().expect("the blank frame");
        assert_eq!(
            (blank.rect, blank.source, blank.offset),
            (None, (5, 5), (0, 0))
        );
        let dir = scratch("blank");
        let written = write(&plan, &dir).expect("written");
        let atlas = SheetImage::load(&written.png).expect("the atlas");
        let index = read(&std::fs::read(&written.json).expect("the file")).expect("the index");
        let back = cut(&atlas, &index).expect("cut");
        let blank = back.last().expect("the blank frame");
        assert_eq!((blank.w, blank.h), (5, 5));
        assert!(blank.content.is_empty());
        assert!(blank.bgra.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn what_cannot_be_packed_is_refused() {
        let mut doc = document();
        // Two frames with one name.
        let again = doc.frame_from_slice(0, "two".to_string()).expect("a frame");
        doc.add_frame(again);
        for size in [FrameSize::Keep, FrameSize::Trim] {
            let refused = Plan::of(&doc, "sheet", WIDTH, size).expect_err("refused");
            assert!(refused.to_string().contains("two frames would both be called two"), "{refused}");
        }
        // A name that is no name for a file.
        let mut doc = document();
        doc.add_frame(doc.frame_from_slice(0, "a/b".to_string()).expect("a frame"));
        let refused = Plan::of(&doc, "sheet", WIDTH, FrameSize::Keep).expect_err("refused");
        assert!(refused.to_string().contains("is no name for a frame"), "{refused}");
        // No frame at all.
        let bare = Document::sliced(
            Arc::new(doc.source.as_ref().clone()),
            doc.background,
            SliceParams::default(),
        )
        .expect("a document");
        assert!(Plan::of(&bare, "sheet", WIDTH, FrameSize::Keep).is_err());
        // The same plan written twice gives the same bytes.
        let plan = Plan::of(&document(), "sheet", 12, FrameSize::Keep).expect("a plan");
        let (first, second) = (scratch("twice-a"), scratch("twice-b"));
        let a = write(&plan, &first).expect("written");
        let b = write(&plan, &second).expect("written");
        assert_eq!(
            std::fs::read(&a.json).expect("bytes"),
            std::fs::read(&b.json).expect("bytes")
        );
        assert_eq!(
            std::fs::read(&a.png).expect("bytes"),
            std::fs::read(&b.png).expect("bytes")
        );
        let _ = std::fs::remove_dir_all(first);
        let _ = std::fs::remove_dir_all(second);
    }

    #[test]
    fn in_the_indexed_mode_the_atlas_is_an_indexed_png() {
        let mut document = document();
        let colours = document.extract_palette(Source::Frames, 4);
        assert!(document.set_indexed(true));
        let plan = Plan::of(&document, "sheet", 20, FrameSize::Keep).expect("a plan");
        let dir = scratch("indexed");
        let written = write(&plan, &dir).expect("written");
        let png = crate::export::read_indexed(&std::fs::read(&written.png).expect("bytes"))
            .expect("a PNG")
            .expect("an indexed PNG");
        let kept = png.entries.len() - usize::from(png.clear.is_some());
        assert!(kept <= colours.min(4), "{kept} colours kept of {colours}");
        // The frames come back showing what the document has them show. A pixel that shows nothing reads
        // back as the palette's one for those, black: what the frame keeps under it is not the atlas's to say.
        let atlas = SheetImage::load(&written.png).expect("the atlas");
        let index = read(&std::fs::read(&written.json).expect("the file")).expect("the index");
        for (back, frame) in cut(&atlas, &index).expect("cut").iter().zip(&document.frames) {
            let shown = frame.picture();
            assert_eq!(back.content, shown.content, "{}", frame.name);
            for (a, b) in back.bgra.chunks_exact(4).zip(shown.bgra.chunks_exact(4)) {
                assert_eq!(a[3], b[3], "{}", frame.name);
                if a[3] != 0 {
                    assert_eq!(a, b, "{}", frame.name);
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_two_frames_share_a_pixel_of_the_atlas_and_all_lie_on_it() {
        // Sizes from a line of numbers, so that the test is the same each time: 400 pictures of no side more
        // than 40, in an atlas 100 wide.
        let mut next = 0x2545_F491_4F6C_DD1Du64;
        let mut sizes = Vec::new();
        for _ in 0..400 {
            next = next.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            sizes.push(((1 + (next >> 33) % 40) as i32, (1 + (next >> 48) % 40) as i32));
        }
        let ((w, h), placed) = shelves(&sizes, 100);
        assert_eq!(w, 100);
        let mut held = 0u64;
        for (index, rect) in placed.iter().enumerate() {
            assert_eq!((rect.w, rect.h), sizes[index]);
            assert!(
                rect.x >= 0 && rect.y >= 0 && rect.right() <= w && rect.bottom() <= h,
                "{index}: {rect:?} on {w} x {h}"
            );
            for (other, that) in placed.iter().enumerate().skip(index + 1) {
                assert!(!rect.intersects(*that), "{index} at {rect:?} meets {other} at {that:?}");
            }
            held += u64::from(rect.area());
        }
        assert!(held <= w as u64 * h as u64);
        // The last row ends the atlas: nothing is left under it.
        assert_eq!(placed.iter().map(|rect| rect.bottom()).max(), Some(h));
    }

    #[test]
    fn a_file_that_says_what_cannot_be_is_refused_and_so_is_another_atlas() {
        let document = document();
        let plan = Plan::of(&document, "sheet", 20, FrameSize::Keep).expect("a plan");
        let dir = scratch("said");
        let written = write(&plan, &dir).expect("written");
        let json = std::fs::read(&written.json).expect("the file");
        assert!(read(&json).is_ok());
        assert!(read(b"{}").is_err());
        let said: serde_json::Value = serde_json::from_slice(&json).expect("JSON");
        let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>)> = vec![
            ("an atlas of nothing", Box::new(|said: &mut serde_json::Value| said["size"] = [0, 16].into())),
            ("a frame off the atlas", Box::new(|said: &mut serde_json::Value| said["frames"][0]["x"] = 15.into())),
            ("a frame with no name for a file", Box::new(|said: &mut serde_json::Value| said["frames"][0]["name"] = "a/b".into())),
            ("a frame of nothing", Box::new(|said: &mut serde_json::Value| said["frames"][0]["source"] = [0, 8].into())),
            ("a picture that does not fit its frame", Box::new(|said: &mut serde_json::Value| said["frames"][0]["offset"] = [1, 0].into())),
            ("a picture that shows nothing on one side", Box::new(|said: &mut serde_json::Value| said["frames"][0]["h"] = 0.into())),
            ("a thing the file does without", Box::new(|said: &mut serde_json::Value| {
                said.as_object_mut().expect("an object").remove("image");
            })),
        ];
        for (what, change) in cases {
            let mut said = said.clone();
            change(&mut said);
            assert!(read(said.to_string().as_bytes()).is_err(), "{what}");
        }
        // An atlas of another size than its file says is not cut by it.
        let atlas = SheetImage::new(20, 15);
        let index = read(&json).expect("the index");
        let refused = cut(&atlas, &index).expect_err("refused");
        assert!(refused.to_string().contains("its file says 20 x 16"), "{refused}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_placed_frame_is_read_as_it_was_written() {
        let placed = Placed {
            name: "one".to_string(),
            rect: Some(Rect::new(3, 4, 5, 6)),
            source: (8, 10),
            offset: (2, 1),
        };
        let said = super::SaidOne::from(&placed);
        let text = serde_json::to_string(&said).expect("JSON");
        assert_eq!(
            text,
            r#"{"name":"one","x":3,"y":4,"w":5,"h":6,"source":[8,10],"offset":[2,1]}"#
        );
    }
}
