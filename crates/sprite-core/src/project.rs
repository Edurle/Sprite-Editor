//! A project file: the sheet with everything made of it, in one file to come back to.
//!
//! The file is a ZIP archive whose entries are stored as they are, not compressed a second time: `project.json`
//! says what the project holds, `sheet.png` is the sheet, and `frame-N-L.png` is layer `L` of frame `N`. A PNG is
//! compressed already, and every unzip tool reads a ZIP, so what a project holds can be looked into from without.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    Document, ExportOptions, FrameSize, SheetImage,
    animation::{self, Animation, Moment, Skin},
    background::Background,
    colour::Colour,
    crc,
    export::SheetName,
    frame::{Frame, Layer},
    palette::{self, Palette},
    rect::Rect,
    slicer::{Slice, SliceMode, SliceParams, SliceRun},
};

/// What a project file is called after its dot.
pub const EXTENSION: &str = "sprite";

/// The layout of the file's description. A reader refuses a file written in a layout newer than the ones it
/// knows, rather than make something of half of it.
pub const FORMAT: u32 = 1;

/// The entry that says what the project holds.
const DESCRIBED: &str = "project.json";

/// The entry holding the sheet.
const SHEET: &str = "sheet.png";

/// The entry holding layer `layer` of the frame at `frame`.
fn layer_entry(frame: usize, layer: usize) -> String {
    format!("frame-{frame}-{layer}.png")
}

/// A frame as the file holds it: what it is called, how large it is, and the pixels and the name of each of its
/// layers, the lowest first. It carries no number saying whether it changed, so two are alike when every byte of
/// them is.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    name: String,
    w: i32,
    h: i32,
    layers: Vec<Vec<u8>>,
    /// What each layer is called, when it is called anything.
    names: Vec<Option<String>>,
}

impl Kept {
    fn of(frame: &Frame) -> Self {
        Self {
            name: frame.name.clone(),
            w: frame.w,
            h: frame.h,
            layers: frame.layers.iter().map(|layer| layer.bgra.clone()).collect(),
            names: frame.layers.iter().map(|layer| layer.name.clone()).collect(),
        }
    }
}

/// A document as its project file's writer takes it: a copy of all the file holds, so that writing can go to
/// another thread. Two plans are alike when every setting and every pixel in them is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// The sheet's file name, as the index of an export records it.
    pub file: String,
    /// The file name without its extension, as the index and the pictures of an export are named by it.
    pub stem: String,
    source: Arc<SheetImage>,
    background: Background,
    params: SliceParams,
    slices: Vec<Slice>,
    ignored: Vec<Rect>,
    selection: Vec<usize>,
    frames: Vec<Kept>,
    animations: Vec<Animation>,
    palette: Option<Palette>,
    indexed: bool,
    export: ExportOptions,
    view: View,
}

/// What a window showed when a project was kept, for it to show the same when the project is opened again. None
/// of it is the document's: a view that speaks of what the project no longer holds is read as showing the sheet,
/// and never keeps the project from opening.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// What stood in the sheet's place: the sheet itself, a frame, or a moment of an animation.
    pub show: Shown,
    /// Which list stood beside the canvas.
    pub list: Listing,
    /// Whether the frames next to the moment on show were showing through it.
    pub skin_on: bool,
    /// How they were showing.
    pub skin: Skin,
}

/// What stood in the sheet's place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shown {
    /// The sheet, with its slices.
    #[default]
    Sheet,
    /// The frame at `frame` among the document's frames.
    Frame { frame: usize },
    /// The moment at `moment` of the animation at `animation` among the document's animations.
    Animation { animation: usize, moment: usize },
}

/// Which list stood beside the canvas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Listing {
    #[default]
    Slices,
    Frames,
    Animations,
    Palette,
}

/// How many moments away from the one on show the skin can reach, as the window keeps the number.
const SKIN_FARTHEST: u8 = 5;

/// A project read back: its sheet, the document made of it, how its pictures are written out, the sheet's file
/// name as the project records it, and what a window showed when it was kept.
pub struct Opened {
    /// The sheet's file name, and the same without its extension.
    pub sheet: (String, String),
    pub source: Arc<SheetImage>,
    /// As the project stood when it was written: nothing to undo, and nothing unsaved.
    pub document: Document,
    pub export: ExportOptions,
    /// What was shown when the project was kept, held against what the project holds.
    pub view: View,
}

impl Plan {
    /// What `doc` holds at this moment, with its sheet called `sheet` and its pictures written by `export`.
    pub fn of(doc: &Document, sheet: SheetName<'_>, export: &ExportOptions) -> Self {
        Self {
            file: sheet.file.to_string(),
            stem: sheet.stem.to_string(),
            source: doc.source.clone(),
            background: doc.background,
            params: doc.params,
            slices: doc.slices.clone(),
            ignored: doc.ignored.clone(),
            selection: doc.selection.clone(),
            frames: doc.frames.iter().map(Kept::of).collect(),
            animations: doc.animations.clone(),
            palette: doc.palette.clone(),
            indexed: doc.indexed,
            export: export.clone(),
            view: View::default(),
        }
    }

    /// The same, kept with `view` as what a window showed of it.
    pub fn showing(mut self, view: View) -> Self {
        self.view = view;
        self
    }

    /// How many slices, frames and animations it holds.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.slices.len(), self.frames.len(), self.animations.len())
    }

    /// What stands otherwise in `other` than in this, each part by its name; nothing when the two are alike.
    /// For a check that has held two plans against each other and found them apart, to say where.
    pub fn apart(&self, other: &Plan) -> Vec<&'static str> {
        let mut apart = Vec::new();
        let mut say = |alike: bool, what: &'static str| {
            if !alike {
                apart.push(what);
            }
        };
        say(self.file == other.file && self.stem == other.stem, "the sheet's name");
        say(self.source == other.source, "the sheet");
        say(self.background == other.background, "how the sheet is read");
        say(self.params == other.params, "how the sheet is cut");
        say(self.slices == other.slices, "the slices");
        say(self.ignored == other.ignored, "the regions left out");
        say(self.selection == other.selection, "the selection");
        say(self.frames == other.frames, "the frames");
        say(self.animations == other.animations, "the animations");
        say(self.palette == other.palette, "the palette");
        say(self.indexed == other.indexed, "the indexed mode");
        say(self.export == other.export, "how the pictures are written");
        say(self.view == other.view, "what was on show");
        apart
    }

    /// The entries of the file: the description, the sheet, and each layer of each frame.
    fn entries(&self) -> Result<Vec<Entry>> {
        let frames = self.frames.iter().enumerate().map(|(index, frame)| Layers {
            name: frame.name.clone(),
            size: [frame.w, frame.h],
            layers: (0..frame.layers.len())
                .map(|layer| layer_entry(index, layer))
                .collect(),
            // What the layers are called is said only when one of them is; a file written before they could be
            // has no word of it, and reads as layers called nothing.
            names: frame.names.iter().any(Option::is_some).then(|| frame.names.clone()),
        });
        let described = Saved {
            format: FORMAT,
            sheet: Sheet {
                name: self.file.clone(),
                size: [self.source.w, self.source.h],
            },
            background: Read {
                sheet: hex(self.background.sheet),
                key: self.background.key.map(hex),
                tolerance: self.background.tolerance,
            },
            cut: Cut {
                mode: match self.params.mode {
                    SliceMode::Connected => Mode::Regions,
                    SliceMode::Grid {
                        cols,
                        rows,
                        cell,
                        gap,
                        origin,
                    } => Mode::Grid {
                        cols,
                        rows,
                        cell: [cell.0, cell.1],
                        gap: [gap.0, gap.1],
                        origin: [origin.0, origin.1],
                    },
                },
                min_area: self.params.min_area,
                split_inner_lines: self.params.split_inner_lines,
            },
            slices: self
                .slices
                .iter()
                .map(|slice| One {
                    rect: [slice.rect.x, slice.rect.y, slice.rect.w, slice.rect.h],
                    name: slice.name.clone(),
                })
                .collect(),
            ignored: self
                .ignored
                .iter()
                .map(|rect| [rect.x, rect.y, rect.w, rect.h])
                .collect(),
            selected: self.selection.clone(),
            frames: frames.collect(),
            animations: self
                .animations
                .iter()
                .map(|animation| Runs {
                    name: animation.name.clone(),
                    repeat: animation.repeat,
                    moments: animation
                        .moments
                        .iter()
                        .map(|moment| Time {
                            frame: moment.frame,
                            ms: moment.ms,
                            offset: [moment.offset.0, moment.offset.1],
                        })
                        .collect(),
                })
                .collect(),
            palette: self.palette.as_ref().map(|palette| Colours {
                colours: palette.colours.iter().map(|colour| hex(*colour)).collect(),
                found: palette.found,
            }),
            indexed: self.indexed,
            export: Written {
                size: match self.export.size {
                    FrameSize::Keep => Size::Keep,
                    FrameSize::Trim => Size::Trim,
                },
                template: self.export.template.clone(),
            },
            view: Some(Sight {
                show: match self.view.show {
                    Shown::Sheet => Showing::Sheet,
                    Shown::Frame { frame } => Showing::Frame { frame },
                    Shown::Animation { animation, moment } => Showing::Animation { animation, moment },
                },
                list: self.view.list.into(),
                skin: Peeling {
                    on: self.view.skin_on,
                    before: self.view.skin.before,
                    after: self.view.skin.after,
                    opacity: self.view.skin.opacity,
                },
            }),
        };
        let mut description = serde_json::to_string_pretty(&described)?;
        description.push('\n');
        let mut entries = vec![
            Entry {
                name: DESCRIBED.to_string(),
                bytes: description.into_bytes(),
            },
            Entry {
                name: SHEET.to_string(),
                bytes: self.source.png()?,
            },
        ];
        for (index, frame) in self.frames.iter().enumerate() {
            for (layer, pixels) in frame.layers.iter().enumerate() {
                entries.push(Entry {
                    name: layer_entry(index, layer),
                    bytes: SheetImage::png_of(frame.w, frame.h, pixels)?,
                });
            }
        }
        Ok(entries)
    }
}

/// Writes `plan` to `path` as a project file; how many bytes it came to. The file is written beside `path` and
/// moved into its place, so that a writing that fails halfway leaves what stood there.
pub fn write(plan: &Plan, path: &Path) -> Result<usize> {
    if plan.source.rect().is_empty() {
        bail!("there is no sheet to keep in a project");
    }
    let bytes = zip(&plan.entries()?)?;
    let mut aside = path.as_os_str().to_owned();
    aside.push(".tmp");
    let aside = PathBuf::from(aside);
    if let Err(error) = fs::write(&aside, &bytes) {
        return Err(error).with_context(|| format!("could not write {}", aside.display()));
    }
    if let Err(error) = fs::rename(&aside, path) {
        let _ = fs::remove_file(&aside);
        return Err(error).with_context(|| format!("could not put the project at {}", path.display()));
    }
    Ok(bytes.len())
}

/// Whether `bytes` are a project file's: a ZIP archive whose first entry is the description.
pub fn is_project(bytes: &[u8]) -> bool {
    let Some(header) = bytes.get(..30) else {
        return false;
    };
    if header[..4] != LOCAL {
        return false;
    }
    let name = usize::from(u16::from_le_bytes([header[26], header[27]]));
    bytes
        .get(30..30 + name)
        .is_some_and(|name| name == DESCRIBED.as_bytes())
}

/// Reads the project in `bytes`. Every entry is held against its checksum, and everything the description says
/// is held against what the entries hold; where any of it fails, the whole is refused and nothing is made of it.
pub fn read(bytes: &[u8]) -> Result<Opened> {
    let entries = entries(bytes)?;
    let described = entries
        .get(DESCRIBED)
        .context("the file does not say what the project holds: its description is not in it")?;
    let saved: Saved = serde_json::from_slice(described)
        .context("what the file says of the project cannot be read")?;
    if saved.format != FORMAT {
        bail!(
            "the project is written in format {}, and this reads format {FORMAT} alone",
            saved.format
        );
    }

    let sheet = entries
        .get(SHEET)
        .with_context(|| format!("the sheet is not in the file: no entry is {SHEET}"))?;
    let source = Arc::new(
        SheetImage::from_png(sheet).context("the sheet the file holds is no PNG the reader knows")?,
    );
    let (w, h) = (saved.sheet.size[0], saved.sheet.size[1]);
    if source.rect().is_empty() || (source.w, source.h) != (w, h) {
        bail!(
            "the sheet is said to be {w} x {h}, and the file holds one {} x {}",
            source.w,
            source.h
        );
    }

    let background = Background {
        sheet: unhex(&saved.background.sheet)?,
        key: saved
            .background
            .key
            .as_deref()
            .map(unhex)
            .transpose()?,
        tolerance: saved.background.tolerance,
    };
    let params = saved.cut.params()?;

    let mut slices = Vec::with_capacity(saved.slices.len());
    for (index, one) in saved.slices.iter().enumerate() {
        let rect = rect_of(one.rect);
        if rect.is_empty() || rect.clip_to(source.rect()) != rect {
            bail!(
                "slice {index} is said to lie at {:?}, which is not on the sheet",
                one.rect
            );
        }
        slices.push(Slice {
            rect,
            name: one.name.clone().filter(|name| !name.trim().is_empty()),
        });
    }
    let selection = saved.selected.clone();
    if let Some(&gone) = selection.iter().find(|&&index| index >= slices.len()) {
        bail!(
            "slice {gone} is said to be selected, and the project holds {}",
            slices.len()
        );
    }

    let mut frames = Vec::with_capacity(saved.frames.len());
    for (index, held) in saved.frames.iter().enumerate() {
        let (w, h) = (held.size[0], held.size[1]);
        if w < 1 || h < 1 {
            bail!("frame {index} is said to be {w} x {h}, and a frame needs a pixel on each side");
        }
        if held.layers.is_empty() {
            bail!("frame {index} is said to have no layer");
        }
        let mut layers = Vec::with_capacity(held.layers.len());
        for (layer, entry) in held.layers.iter().enumerate() {
            let bytes = entries.get(entry).with_context(|| {
                format!("frame {index}'s layer {layer} is not in the file: no entry is {entry}")
            })?;
            let image = SheetImage::from_png(bytes)
                .with_context(|| format!("frame {index}'s layer {layer}, {entry}, is no PNG"))?;
            if (image.w, image.h) != (w, h) {
                bail!(
                    "frame {index} is said to be {w} x {h}, and its layer {layer}, {entry}, is {} x {}",
                    image.w,
                    image.h
                );
            }
            layers.push(Layer {
                bgra: image.bgra,
                name: held.names.as_ref().and_then(|names| names.get(layer)).cloned().flatten(),
            });
        }
        frames.push(Frame {
            w,
            h,
            layers,
            name: held.name.clone(),
            version: 0,
        });
    }

    let mut animations = Vec::with_capacity(saved.animations.len());
    for (index, runs) in saved.animations.iter().enumerate() {
        if runs.moments.is_empty() {
            bail!("animation {index} is said to have no moment");
        }
        let mut moments = Vec::with_capacity(runs.moments.len());
        for (at, time) in runs.moments.iter().enumerate() {
            if time.frame >= frames.len() {
                bail!(
                    "moment {at} of animation {index} is said to show frame {}, and the project holds {}",
                    time.frame,
                    frames.len()
                );
            }
            if !(animation::LEAST_MS..=animation::MOST_MS).contains(&time.ms) {
                bail!(
                    "moment {at} of animation {index} is said to show for {} ms, and a moment shows for {} to {}",
                    time.ms,
                    animation::LEAST_MS,
                    animation::MOST_MS
                );
            }
            let offset = animation::checked_offset(time.offset[0], time.offset[1])
                .with_context(|| format!("moment {at} of animation {index} is said to stand"))?;
            moments.push(Moment {
                frame: time.frame,
                ms: time.ms,
                offset,
            });
        }
        animations.push(Animation {
            name: runs.name.clone(),
            moments,
            repeat: runs.repeat,
        });
    }

    let palette = saved
        .palette
        .as_ref()
        .map(|colours| -> Result<Palette> {
            if colours.colours.len() > palette::MOST {
                bail!(
                    "the palette is said to hold {} colours, and a palette holds {} at most",
                    colours.colours.len(),
                    palette::MOST
                );
            }
            Ok(Palette {
                colours: colours
                    .colours
                    .iter()
                    .map(|text| unhex(text))
                    .collect::<Result<_>>()?,
                found: colours.found,
            })
        })
        .transpose()?;
    if saved.indexed && palette.as_ref().is_none_or(|palette| palette.is_empty()) {
        bail!("the project is said to show the palette's colours alone, and holds no palette");
    }

    let export = ExportOptions {
        size: match saved.export.size {
            Size::Keep => FrameSize::Keep,
            Size::Trim => FrameSize::Trim,
        },
        template: saved.export.template,
    };
    // A name that is no file name leaves the sheet called `sheet`, as a path ending in none does.
    let stem = Path::new(&saved.sheet.name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("sheet")
        .to_string();
    let document = Document::restored(
        source.clone(),
        background,
        params,
        SliceRun {
            slices,
            ignored: saved.ignored.iter().map(|rect| rect_of(*rect)).collect(),
        },
        selection,
        frames,
        animations,
        palette,
        saved.indexed,
    );
    // A file written before views were kept says nothing of what was shown: the sheet was.
    let view = saved
        .view
        .map_or_else(View::default, |sight| sight.held_against(&document));
    Ok(Opened {
        sheet: (saved.sheet.name, stem),
        source,
        document,
        export,
        view,
    })
}

// What the description says.

/// Everything the file says of the project, in its first entry.
#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    format: u32,
    sheet: Sheet,
    background: Read,
    cut: Cut,
    slices: Vec<One>,
    ignored: Vec<[i32; 4]>,
    selected: Vec<usize>,
    frames: Vec<Layers>,
    animations: Vec<Runs>,
    palette: Option<Colours>,
    indexed: bool,
    export: Written,
    /// What a window showed; `None` in a file written before it was kept.
    view: Option<Sight>,
}

/// The sheet: what its file was called, and how large it is.
#[derive(Debug, Serialize, Deserialize)]
struct Sheet {
    name: String,
    size: [i32; 2],
}

/// How the sheet is read. The colours are `#RRGGBBAA`.
#[derive(Debug, Serialize, Deserialize)]
struct Read {
    sheet: String,
    key: Option<String>,
    tolerance: u8,
}

/// How the sheet is cut: by which mode, told by its own key among the rest, and with what the modes share.
#[derive(Debug, Serialize, Deserialize)]
struct Cut {
    #[serde(flatten)]
    mode: Mode,
    min_area: u32,
    split_inner_lines: bool,
}

/// By connected regions, or by a grid.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
enum Mode {
    Regions,
    Grid {
        cols: i32,
        rows: i32,
        cell: [i32; 2],
        gap: [i32; 2],
        origin: [i32; 2],
    },
}

impl Cut {
    fn params(&self) -> Result<SliceParams> {
        let mode = match self.mode {
            Mode::Regions => SliceMode::Connected,
            Mode::Grid {
                cols,
                rows,
                cell,
                gap,
                origin,
            } => SliceMode::Grid {
                cols,
                rows,
                cell: (cell[0], cell[1]),
                gap: (gap[0], gap[1]),
                origin: (origin[0], origin[1]),
            },
        };
        Ok(SliceParams {
            mode,
            min_area: self.min_area,
            split_inner_lines: self.split_inner_lines,
        })
    }
}

/// One slice: where it lies on the sheet, and what it is called when it is called anything.
#[derive(Debug, Serialize, Deserialize)]
struct One {
    rect: [i32; 4],
    name: Option<String>,
}

/// One frame: what it is called, how large it is, and the entry holding each of its layers; and what each layer
/// is called, in a file written since layers could be called anything.
#[derive(Debug, Serialize, Deserialize)]
struct Layers {
    name: String,
    size: [i32; 2],
    layers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    names: Option<Vec<Option<String>>>,
}

/// One animation.
#[derive(Debug, Serialize, Deserialize)]
struct Runs {
    name: String,
    repeat: bool,
    moments: Vec<Time>,
}

/// One moment of an animation.
#[derive(Debug, Serialize, Deserialize)]
struct Time {
    frame: usize,
    ms: u32,
    /// How far the frame is carried from where it would stand: right and down.
    offset: [i32; 2],
}

/// The palette.
#[derive(Debug, Serialize, Deserialize)]
struct Colours {
    colours: Vec<String>,
    found: usize,
}

/// How the pictures are written out.
#[derive(Debug, Serialize, Deserialize)]
struct Written {
    size: Size,
    template: String,
}

/// Whether a picture is the whole slice or only what it holds.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Size {
    Keep,
    Trim,
}

/// What a window showed, as the description says it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Sight {
    /// What stood in the sheet's place, told by its own key among the rest.
    #[serde(flatten)]
    show: Showing,
    #[serde(default)]
    list: KeptListing,
    #[serde(default)]
    skin: Peeling,
}

/// The sheet itself, a frame, or a moment of an animation.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(tag = "show", rename_all = "snake_case")]
enum Showing {
    #[default]
    Sheet,
    Frame {
        frame: usize,
    },
    Animation {
        animation: usize,
        moment: usize,
    },
}

/// Which list stood beside the canvas.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum KeptListing {
    #[default]
    Slices,
    Frames,
    Animations,
    Palette,
}

impl From<Listing> for KeptListing {
    fn from(list: Listing) -> Self {
        match list {
            Listing::Slices => Self::Slices,
            Listing::Frames => Self::Frames,
            Listing::Animations => Self::Animations,
            Listing::Palette => Self::Palette,
        }
    }
}

/// Whether the frames next to the one on show showed through it, and how.
#[derive(Debug, Serialize, Deserialize)]
struct Peeling {
    #[serde(default)]
    on: bool,
    before: u8,
    after: u8,
    opacity: u8,
}

impl Default for Peeling {
    /// The skin off, with its numbers where a window keeps them when nobody has set them.
    fn default() -> Self {
        let skin = Skin::default();
        Self {
            on: false,
            before: skin.before,
            after: skin.after,
            opacity: skin.opacity,
        }
    }
}

impl Sight {
    /// The view as the window can show it: whatever speaks of what `doc` does not hold stands as the sheet, and
    /// a moment past the end of its animation as its last. An animation is shown in its own list alone, and a
    /// frame in the list of the frames or of the palette.
    fn held_against(self, doc: &Document) -> View {
        let show = match self.show {
            Showing::Sheet => Shown::Sheet,
            Showing::Frame { frame } => doc
                .frames
                .get(frame)
                .map_or(Shown::Sheet, |_| Shown::Frame { frame }),
            Showing::Animation { animation, moment } => {
                match doc.animations.get(animation).map_or(0, |run| run.moments.len()) {
                    0 => Shown::Sheet,
                    count => Shown::Animation {
                        animation,
                        moment: moment.min(count - 1),
                    },
                }
            }
        };
        let list = match show {
            Shown::Animation { .. } => Listing::Animations,
            Shown::Frame { .. } => match self.list {
                KeptListing::Palette => Listing::Palette,
                _ => Listing::Frames,
            },
            Shown::Sheet => match self.list {
                KeptListing::Slices => Listing::Slices,
                KeptListing::Frames => Listing::Frames,
                KeptListing::Animations => Listing::Animations,
                KeptListing::Palette => Listing::Palette,
            },
        };
        let skin = Skin {
            before: self.skin.before.min(SKIN_FARTHEST),
            after: self.skin.after.min(SKIN_FARTHEST),
            opacity: self.skin.opacity.min(100),
        };
        View {
            show,
            list,
            skin_on: self.skin.on,
            skin,
        }
    }
}

/// `colour` as the description writes it: `#RRGGBBAA`, the alpha with the rest, for a paper or a key colour
/// that is in part transparent.
fn hex(colour: Colour) -> String {
    let [blue, green, red, alpha] = colour.0;
    format!("#{red:02X}{green:02X}{blue:02X}{alpha:02X}")
}

/// The colour the description writes as `text`.
fn unhex(text: &str) -> Result<Colour> {
    let digits = text
        .strip_prefix('#')
        .with_context(|| format!("{text:?} is no colour: a colour starts with #"))?;
    if digits.len() != 8
        || !digits
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        bail!("{text:?} is no colour: a colour is # and eight hexadecimal digits, red, green, blue and alpha");
    }
    let [red, green, blue, alpha] = u32::from_str_radix(digits, 16)
        .with_context(|| format!("{text:?} is no colour"))?
        .to_be_bytes();
    Ok(Colour([blue, green, red, alpha]))
}

/// The rectangle `[x, y, w, h]`.
fn rect_of([x, y, w, h]: [i32; 4]) -> Rect {
    Rect::new(x, y, w, h)
}

// The archive.

/// One entry of the file: what it is called and its bytes.
struct Entry {
    name: String,
    bytes: Vec<u8>,
}

/// The four bytes every entry's data is headed by, and those of its line in the directory, and of the
/// directory's end.
const LOCAL: [u8; 4] = [0x50, 0x4B, 0x03, 0x04];
const DIRECTORY: [u8; 4] = [0x50, 0x4B, 0x01, 0x02];
const END: [u8; 4] = [0x50, 0x4B, 0x05, 0x06];

/// The compression method of an entry stored as it is.
const STORED: u16 = 0;

/// The first of January 1980 in the count a ZIP keeps dates by, the earliest it can say. It is a fixed one, so
/// that the same project is written the same way every time.
const DATE: u16 = 1 | (1 << 5);
const TIME: u16 = 0;

/// That the entries were filed by a Unix system, as version 2.0 of its tools make them, and that whoever takes
/// them out may read and write them and none else: so that they come out of an unzip with the usual rights of a
/// file, and not with none.
const MADE_BY: u16 = (3 << 8) | 20;
const RIGHTS: u32 = 0o100_644 << 16;

/// The length of the header before an entry's data without its name, and of its line in the directory.
const LOCAL_LEN: usize = 30;
const DIRECTORY_LEN: usize = 46;
const END_LEN: usize = 22;

/// What says that something is past what a ZIP can hold.
const TOO_LARGE: &str = "it is past 4 GiB, and a ZIP holds no more of an entry or in all";

/// `entries` as a ZIP archive: each with its header before its data, then the directory that says where each
/// lies, then the directory's end.
fn zip(entries: &[Entry]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    // Where each entry's header lies, how many bytes it holds, and their checksum.
    let mut placed = Vec::with_capacity(entries.len());
    for entry in entries {
        let at = u32::try_from(out.len()).context(TOO_LARGE)?;
        let bytes = u32::try_from(entry.bytes.len())
            .with_context(|| format!("the entry {} {TOO_LARGE}", entry.name))?;
        let sum = crc::crc32(&entry.bytes);
        let name = entry.name.as_bytes();
        let mut header = Vec::with_capacity(LOCAL_LEN + name.len());
        header.extend_from_slice(&LOCAL);
        header.extend_from_slice(&20u16.to_le_bytes());
        header.extend_from_slice(&0u16.to_le_bytes());
        header.extend_from_slice(&STORED.to_le_bytes());
        header.extend_from_slice(&TIME.to_le_bytes());
        header.extend_from_slice(&DATE.to_le_bytes());
        header.extend_from_slice(&sum.to_le_bytes());
        header.extend_from_slice(&bytes.to_le_bytes());
        header.extend_from_slice(&bytes.to_le_bytes());
        header.extend_from_slice(
            &u16::try_from(name.len())
                .context("an entry's name is too long for a ZIP")?
                .to_le_bytes(),
        );
        header.extend_from_slice(&0u16.to_le_bytes());
        header.extend_from_slice(name);
        out.extend_from_slice(&header);
        out.extend_from_slice(&entry.bytes);
        placed.push((at, bytes, sum));
    }
    let directory = u32::try_from(out.len()).context(TOO_LARGE)?;
    for (entry, &(at, bytes, sum)) in entries.iter().zip(&placed) {
        let name = entry.name.as_bytes();
        let mut line = Vec::with_capacity(DIRECTORY_LEN + name.len());
        line.extend_from_slice(&DIRECTORY);
        line.extend_from_slice(&MADE_BY.to_le_bytes());
        line.extend_from_slice(&20u16.to_le_bytes());
        line.extend_from_slice(&0u16.to_le_bytes());
        line.extend_from_slice(&STORED.to_le_bytes());
        line.extend_from_slice(&TIME.to_le_bytes());
        line.extend_from_slice(&DATE.to_le_bytes());
        line.extend_from_slice(&sum.to_le_bytes());
        line.extend_from_slice(&bytes.to_le_bytes());
        line.extend_from_slice(&bytes.to_le_bytes());
        line.extend_from_slice(
            &u16::try_from(name.len())
                .context("an entry's name is too long for a ZIP")?
                .to_le_bytes(),
        );
        line.extend_from_slice(&0u16.to_le_bytes());
        line.extend_from_slice(&0u16.to_le_bytes());
        line.extend_from_slice(&0u16.to_le_bytes());
        line.extend_from_slice(&0u16.to_le_bytes());
        line.extend_from_slice(&RIGHTS.to_le_bytes());
        line.extend_from_slice(&at.to_le_bytes());
        line.extend_from_slice(name);
        out.extend_from_slice(&line);
    }
    let count = u16::try_from(entries.len()).context("the project has more entries than a ZIP holds")?;
    let size = u32::try_from(out.len() - directory as usize).context(TOO_LARGE)?;
    out.extend_from_slice(&END);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&directory.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

/// The entries of the ZIP archive `bytes`, by name, each as its bytes. Every entry is held against its checksum,
/// and what the directory says of it against the header before its data.
fn entries(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let four = |at: usize| -> Result<[u8; 4]> {
        Ok(bytes
            .get(at..at + 4)
            .context("the archive ends before it says")?
            .try_into()
            .expect("four bytes"))
    };
    let two = |at: usize| -> Result<[u8; 2]> {
        Ok(bytes
            .get(at..at + 2)
            .context("the archive ends before it says")?
            .try_into()
            .expect("two bytes"))
    };
    let word = |at: usize| -> Result<usize> { Ok(u32::from_le_bytes(four(at)?) as usize) };
    let short = |at: usize| -> Result<usize> { Ok(usize::from(u16::from_le_bytes(two(at)?))) };
    // The directory's end lies in the last bytes of the archive, above a comment of at most 65535 bytes.
    let least = bytes.len().saturating_sub(END_LEN + 65_535);
    let end = (least..=bytes.len().saturating_sub(END_LEN))
        .rev()
        .find(|&at| bytes.get(at..at + 4).is_some_and(|four| four == END))
        .context(
            "it is no project file: a ZIP archive ends with its directory's end, and this has none",
        )?;
    let (count, mut at) = (short(end + 10)?, word(end + 16)?);
    let mut found = BTreeMap::new();
    for _ in 0..count {
        if four(at)? != DIRECTORY {
            bail!("the archive's directory is not where its end says");
        }
        // The line says the flags, the method, the checksum, the size twice, the lengths of the name, of the
        // extra field and of a comment, and where the entry's own header lies.
        let (flags, method) = (short(at + 8)?, short(at + 10)?);
        let sum = four(at + 16)?;
        let (stored, size) = (word(at + 20)?, word(at + 24)?);
        let (name_len, extra, comment) = (short(at + 28)?, short(at + 30)?, short(at + 32)?);
        let local = word(at + 42)?;
        let name = bytes
            .get(at + DIRECTORY_LEN..at + DIRECTORY_LEN + name_len)
            .context("the archive's directory ends before it says")?;
        at += DIRECTORY_LEN + name_len + extra + comment;
        let name = String::from_utf8(name.to_vec()).context("an entry's name is not text")?;
        if flags != 0 {
            bail!("the entry {name} is encrypted, or says its length after its data: neither is read");
        }
        if method != usize::from(STORED) {
            bail!(
                "the entry {name} is compressed by method {method}, and a project's entries are stored as they are"
            );
        }
        if stored != size {
            bail!("the entry {name} is said to be {stored} bytes stored and {size} long");
        }
        // The header before the data says the same as the directory, and the data follows it.
        if four(local)? != LOCAL {
            bail!("the entry {name}'s data is not where the directory says");
        }
        let local_extra = short(local + 28)?;
        if short(local + 6)? != 0
            || short(local + 8)? != usize::from(STORED)
            || four(local + 14)? != sum
            || word(local + 18)? != size
            || word(local + 22)? != size
            || short(local + 26)? != name_len
            || bytes.get(local + LOCAL_LEN..local + LOCAL_LEN + name_len) != Some(name.as_bytes())
        {
            bail!("the entry {name} says one thing in the directory and another before its data");
        }
        let data = bytes
            .get(local + LOCAL_LEN + name_len + local_extra..)
            .and_then(|rest| rest.get(..size))
            .with_context(|| format!("the entry {name} ends before the archive does"))?;
        if crc::crc32(data) != u32::from_le_bytes(sum) {
            bail!("the checksum of the entry {name} is wrong");
        }
        found.insert(name, data.to_vec());
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use std::{
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicU32, Ordering},
        },
    };

    use super::{
        DESCRIBED, Entry, FORMAT, LOCAL_LEN, SHEET, entries, is_project, read, write, zip,
    };
    use crate::{
        Document, ExportOptions, FrameSize,
        animation::{Animation, Skin},
        background::Background,
        colour::Colour,
        export::SheetName,
        frame::{Frame, Layer},
        palette::{self, Source},
        rect::Rect,
        slicer::SliceParams,
        testkit::{self, INK, KEY, PAPER},
    };

    /// A path for a scratch file; each call gives a new name.
    fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "sprite-core-project-{}-{n}-{name}",
            std::process::id()
        ))
    }

    /// The frames of `everything()`'s sheet.
    const FRAMES: [Rect; 4] = [
        Rect::new(3, 3, 10, 8),
        Rect::new(16, 3, 10, 8),
        Rect::new(29, 3, 10, 8),
        Rect::new(3, 14, 10, 8),
    ];

    /// `w x h` pixels of `colour`.
    fn solid(w: i32, h: i32, colour: Colour) -> Vec<u8> {
        colour.0.iter().copied().cycle().take((w * h * 4) as usize).collect()
    }

    /// A document with something of everything in it: the sheet read with a tolerance, slices moved, named,
    /// added and selected, a region left out, frames of one layer and of two, an animation whose moments keep
    /// their own times and one is carried, a palette and the indexed mode. What it holds is what a project has
    /// to give back.
    fn everything() -> Document {
        let mut image = testkit::sheet(50, 26, PAPER);
        for at in FRAMES {
            testkit::fill(&mut image, at, KEY);
            testkit::fill(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
        }
        // A speck too small to be a frame: one of the regions left out.
        testkit::fill(&mut image, Rect::new(44, 20, 2, 1), INK);
        let background = Background::detect(&image).expect("a background");
        let mut document = Document::sliced(
            Arc::new(image),
            Background {
                tolerance: 3,
                ..background
            },
            SliceParams::default(),
        )
        .expect("a document");
        document.move_slice(0, 2, 1);
        document
            .rename(1, Some("the second".to_string()))
            .expect("a slice");
        document.add(Rect::new(40, 3, 6, 6)).expect("a slice");
        document.select([3, 0]);
        // Two frames of slices, their transparent pixels still holding the key colour under them; and one of
        // two layers, made by hand.
        for (index, name) in [(0, "walk_0001"), (2, "walk_0002")] {
            let frame = document.frame_from_slice(index, name.to_string()).expect("a frame");
            document.add_frame(frame);
        }
        let mut upper = Frame::new(6, 4, "over").expect("a frame");
        upper.layers.push(Layer::of(solid(6, 4, INK)));
        document.add_frame(upper);
        // A stroke on the first frame, so that it no longer shows what its slice does.
        document.line(0, (1, 1), (4, 1), Colour::rgb(0xFF, 0x00, 0x00), None);
        let mut animation = Animation::new("walk", [2, 0, 1, 0], 120).expect("an animation");
        animation.moments[1].ms = 250;
        animation.moments[3].offset = (-4, 6);
        animation.repeat = false;
        document.add_animation(animation).expect("an animation");
        document.extract_palette(Source::Frames, palette::MOST);
        assert!(document.set_indexed(true));
        document
    }

    /// How `everything()` is written: its sheet's name, and the options its pictures go by.
    fn sheet() -> SheetName<'static> {
        SheetName {
            file: "everything.png",
            stem: "everything",
        }
    }

    fn options() -> ExportOptions {
        ExportOptions {
            size: FrameSize::Trim,
            template: "{stem}_{index:03}".to_string(),
        }
    }

    /// The plan of `document`, as its file is written.
    fn plan(document: &Document) -> super::Plan {
        super::Plan::of(document, sheet(), &options())
    }

    /// `document` written to a file of its own; the path and the file's bytes.
    fn saved(document: &Document) -> (PathBuf, Vec<u8>) {
        let path = scratch("everything.sprite");
        let plan = plan(document);
        let written = write(&plan, &path).expect("written");
        let bytes = std::fs::read(&path).expect("the file");
        assert_eq!(written, bytes.len());
        assert!(is_project(&bytes), "a project file by its bytes");
        (path, bytes)
    }

    /// The file as `plan` would write it, with its description changed by `change`.
    fn described_so(
        plan: &super::Plan,
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Vec<u8> {
        let mut entries = plan.entries().expect("the entries");
        let mut description: serde_json::Value =
            serde_json::from_slice(&entries[0].bytes).expect("the description is JSON");
        change(&mut description);
        entries[0].bytes = description.to_string().into_bytes();
        zip(&entries).expect("an archive")
    }

    /// Why the project in `bytes` was refused, as it was.
    fn refused(bytes: &[u8]) -> String {
        match read(bytes) {
            Err(error) => error.to_string(),
            Ok(_) => panic!("the project in {} bytes was read, and should have been refused", bytes.len()),
        }
    }

    #[test]
    fn a_project_holds_the_whole_document_and_gives_it_back() {
        let document = everything();
        let before = plan(&document);
        let (path, bytes) = saved(&document);

        let opened = read(&bytes).expect("read back");
        assert_eq!(
            opened.sheet,
            ("everything.png".to_string(), "everything".to_string())
        );
        assert_eq!(opened.export, options(), "how the pictures are written");
        assert_eq!(
            super::Plan::of(&opened.document, sheet(), &opened.export),
            before,
            "every setting and every pixel as they stood"
        );
        // What is held is what was asked for, field by field.
        let doc = &opened.document;
        assert_eq!(doc.background.tolerance, 3);
        assert_eq!(doc.slices.len(), 5, "four cut and one added");
        assert_eq!(doc.slices[1].name.as_deref(), Some("the second"));
        assert_eq!(doc.slices[0].rect, FRAMES[0].translated(2, 1));
        assert_eq!(doc.selection, [0, 3], "the selection as the document keeps it, smallest first");
        assert_eq!(doc.ignored.len(), 1, "the speck left out");
        assert_eq!(doc.frames.len(), 3);
        assert_eq!(doc.frames[2].layers.len(), 2, "both layers");
        assert_eq!(doc.frames[2].layers[1].bgra, solid(6, 4, INK));
        // The first frame's pixels where nothing show keep the key colour under them, as they did.
        let transparent = |frame: &Frame| {
            frame.layers[0]
                .bgra
                .chunks_exact(4)
                .find(|pixel| pixel[3] == 0)
                .expect("a transparent pixel")
                .to_vec()
        };
        assert_eq!(transparent(&doc.frames[0]), transparent(&document.frames[0]));
        assert_ne!(transparent(&doc.frames[0]), [0, 0, 0, 0]);
        let animation = &doc.animations[0];
        assert!(!animation.repeat);
        assert_eq!(animation.moments[1].ms, 250);
        assert_eq!(animation.moments[3].offset, (-4, 6));
        assert!(doc.indexed);
        assert_eq!(doc.palette, document.palette);
        // Nothing to undo, and nothing unsaved.
        assert!(!doc.can_undo() && !doc.can_redo() && !doc.unsaved());
        // Each frame has a number of its own: a cache can tell one frame from another by it.
        let mut versions: Vec<u64> = doc.frames.iter().map(|frame| frame.version).collect();
        versions.sort_unstable();
        versions.dedup();
        assert_eq!(versions.len(), doc.frames.len());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_same_document_is_written_the_same_way_twice_and_nothing_is_left_beside() {
        let document = everything();
        let (first, bytes) = saved(&document);
        let second = scratch("again.sprite");
        write(&plan(&document), &second).expect("written");
        assert_eq!(bytes, std::fs::read(&second).expect("the file"));
        // Beside the path there is nothing: the file was written aside and moved into its place.
        let mut aside = second.as_os_str().to_owned();
        aside.push(".tmp");
        assert!(!Path::new(&aside).exists());
        let _ = std::fs::remove_file(first);
        let _ = std::fs::remove_file(second);
    }

    #[test]
    fn a_file_whose_folder_is_not_there_cannot_be_written_and_nothing_is_left() {
        let document = everything();
        let path = scratch("nowhere").join("none.sprite");
        let error = write(&plan(&document), &path).expect_err("nowhere to write");
        assert!(error.to_string().contains("could not write"), "{error:#}");
        assert!(!path.parent().expect("a folder").exists());
    }

    #[test]
    fn two_plans_are_held_against_each_other_part_by_part() {
        let plan = plan(&everything());
        assert!(plan.apart(&plan).is_empty(), "a plan is alike to itself");
        // Another sheet's name, another way of cutting, another frame, no animation and not in the indexed
        // mode: each said by name. The sheet, how it is read, the slices and the rest are alike, and are not.
        let mut other = everything();
        other.params.min_area = 32;
        other.add_frame(Frame::new(4, 4, "fourth").expect("a frame"));
        other.animations.clear();
        other.indexed = false;
        let apart = plan.apart(&super::Plan::of(
            &other,
            SheetName {
                file: "other.png",
                stem: "other",
            },
            &options(),
        ));
        assert_eq!(
            apart,
            [
                "the sheet's name",
                "how the sheet is cut",
                "the frames",
                "the animations",
                "the indexed mode",
            ]
        );
        // What was on show is held against what was on show.
        let shown = plan.clone().showing(super::View {
            show: super::Shown::Frame { frame: 1 },
            ..super::View::default()
        });
        assert_eq!(shown.apart(&plan), ["what was on show"]);
    }

    /// The description of `plan`'s file, as JSON.
    fn description(plan: &super::Plan) -> serde_json::Value {
        let entries = plan.entries().expect("the entries");
        serde_json::from_slice(&entries[0].bytes).expect("the description is JSON")
    }

    #[test]
    fn what_a_window_showed_is_kept_with_the_project_and_read_back() {
        let document = everything();
        let views = [
            // An animation, at its third moment, with the frames before it showing through.
            super::View {
                show: super::Shown::Animation {
                    animation: 0,
                    moment: 2,
                },
                list: super::Listing::Animations,
                skin_on: true,
                skin: Skin {
                    before: 3,
                    after: 0,
                    opacity: 20,
                },
            },
            // A frame, in the list of the frames and in the palette's.
            super::View {
                show: super::Shown::Frame { frame: 2 },
                list: super::Listing::Frames,
                skin_on: false,
                skin: Skin::default(),
            },
            super::View {
                show: super::Shown::Frame { frame: 1 },
                list: super::Listing::Palette,
                ..super::View::default()
            },
            // The sheet, under each of the lists it can stand in.
            super::View {
                show: super::Shown::Sheet,
                list: super::Listing::Animations,
                skin_on: true,
                skin: Skin {
                    before: 0,
                    after: 5,
                    opacity: 100,
                },
            },
            super::View {
                list: super::Listing::Palette,
                ..super::View::default()
            },
            super::View::default(),
        ];
        for view in views {
            let path = scratch("shown.sprite");
            write(&plan(&document).showing(view), &path).expect("written");
            let opened = read(&std::fs::read(&path).expect("the file")).expect("read back");
            assert_eq!(opened.view, view, "{view:?}");
            // What was opened, kept again as it stands, is the plan that was kept: the view among the rest.
            let again = super::Plan::of(&opened.document, sheet(), &opened.export).showing(opened.view);
            assert!(plan(&document).showing(view).apart(&again).is_empty(), "{view:?}");
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn the_view_is_written_as_plain_words() {
        let document = everything();
        let said = |view| description(&plan(&document).showing(view))["view"].clone();
        assert_eq!(
            said(super::View {
                show: super::Shown::Animation {
                    animation: 0,
                    moment: 1,
                },
                list: super::Listing::Animations,
                skin_on: true,
                skin: Skin {
                    before: 2,
                    after: 1,
                    opacity: 50,
                },
            }),
            serde_json::json!({
                "show": "animation",
                "animation": 0,
                "moment": 1,
                "list": "animations",
                "skin": { "on": true, "before": 2, "after": 1, "opacity": 50 }
            })
        );
        assert_eq!(
            said(super::View {
                show: super::Shown::Frame { frame: 2 },
                ..super::View::default()
            })["show"],
            "frame"
        );
        assert_eq!(said(super::View::default())["show"], "sheet");
        // A file written before views were kept says nothing of them, and opens with the sheet on show and
        // everything else as a window keeps it. A view that says only part of it: the rest likewise, and a
        // frame stands in the list of the frames.
        let base = plan(&document);
        let older = described_so(&base, |described| {
            described.as_object_mut().expect("an object").remove("view");
        });
        assert_eq!(read(&older).expect("read back").view, super::View::default());
        let partial = described_so(&base, |described| {
            described["view"] = serde_json::json!({ "show": "frame", "frame": 0 });
        });
        assert_eq!(
            read(&partial).expect("read back").view,
            super::View {
                show: super::Shown::Frame { frame: 0 },
                list: super::Listing::Frames,
                ..super::View::default()
            }
        );
    }

    #[test]
    fn a_view_that_speaks_of_what_the_project_does_not_hold_stands_as_the_sheet() {
        let document = everything();
        let base = plan(&document);
        // The project is opened whatever the view says: it is not the document's.
        let view_so = |said: serde_json::Value| {
            let bytes = described_so(&base, |described| described["view"] = said);
            read(&bytes)
                .expect("a view never keeps a project from opening")
                .view
        };
        assert_eq!(
            view_so(serde_json::json!({ "show": "frame", "frame": 9 })),
            super::View::default(),
            "there is no ninth frame"
        );
        assert_eq!(
            view_so(serde_json::json!({ "show": "animation", "animation": 3, "moment": 0 })),
            super::View::default(),
            "no fourth animation"
        );
        // A moment past the end of its animation is its last, and the skin's numbers go no further than a
        // window keeps them. An animation is shown in its own list, whatever the file says.
        assert_eq!(
            view_so(serde_json::json!({
                "show": "animation", "animation": 0, "moment": 99, "list": "frames",
                "skin": { "on": true, "before": 40, "after": 200, "opacity": 250 }
            })),
            super::View {
                show: super::Shown::Animation {
                    animation: 0,
                    moment: 3,
                },
                list: super::Listing::Animations,
                skin_on: true,
                skin: Skin {
                    before: super::SKIN_FARTHEST,
                    after: super::SKIN_FARTHEST,
                    opacity: 100,
                },
            }
        );
        // A frame is shown in the list of the frames, or of the palette; the sheet in any of the four.
        let list_so = |list: &str| {
            view_so(serde_json::json!({ "show": "frame", "frame": 0, "list": list })).list
        };
        assert_eq!(list_so("slices"), super::Listing::Frames);
        assert_eq!(list_so("animations"), super::Listing::Frames);
        assert_eq!(list_so("frames"), super::Listing::Frames);
        assert_eq!(list_so("palette"), super::Listing::Palette);
        let lists = [
            ("slices", super::Listing::Slices),
            ("frames", super::Listing::Frames),
            ("animations", super::Listing::Animations),
            ("palette", super::Listing::Palette),
        ];
        for (said, list) in lists {
            assert_eq!(
                view_so(serde_json::json!({ "show": "sheet", "list": said })).list,
                list,
                "{said}"
            );
        }
    }

    #[test]
    fn a_project_is_known_by_its_bytes() {
        let document = everything();
        let (_, bytes) = saved(&document);
        assert!(is_project(&bytes));
        // A PNG, a ZIP whose first entry is something else, and too few bytes to say anything.
        let png = document.source.png().expect("a PNG");
        assert!(!is_project(&png));
        let other = zip(&[
            Entry {
                name: "readme.txt".to_string(),
                bytes: b"nothing".to_vec(),
            },
            Entry {
                name: DESCRIBED.to_string(),
                bytes: b"{}".to_vec(),
            },
        ])
        .expect("an archive");
        assert!(!is_project(&other));
        for short in [&bytes[..3], &bytes[..29], &[][..]] {
            assert!(!is_project(short));
        }
    }

    #[test]
    fn a_byte_turned_in_an_entry_is_refused_by_its_checksum() {
        let document = everything();
        let entries = plan(&document).entries().expect("the entries");
        // The sheet's data begins after the description's whole entry, and its own header and name.
        let described = LOCAL_LEN + DESCRIBED.len() + entries[0].bytes.len();
        let sheet = described + LOCAL_LEN + SHEET.len();
        let (path, _) = saved(&document);
        let mut turned = std::fs::read(&path).expect("the file");
        turned[sheet + 40] ^= 0xFF;
        assert!(is_project(&turned), "still a project by its first bytes");
        assert!(
            refused(&turned).contains("the checksum of the entry sheet.png is wrong"),
            "{}",
            refused(&turned)
        );
        // The file on disk is as it was written, and reads.
        read(&std::fs::read(&path).expect("the file")).expect("read back");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn an_entry_taken_out_is_refused() {
        let document = everything();
        let mut entries = plan(&document).entries().expect("the entries");
        let gone = entries.len() - 1;
        assert_eq!(entries[gone].name, "frame-2-1.png", "the last layer of the last frame");
        entries.remove(gone);
        let bytes = zip(&entries).expect("an archive");
        let why = refused(&bytes);
        assert!(
            why.contains("frame 2's layer 1 is not in the file"),
            "{why}"
        );
        // The sheet gone too: said as well.
        let mut entries = plan(&document).entries().expect("the entries");
        entries.remove(1);
        let why = refused(&zip(&entries).expect("an archive"));
        assert!(why.contains("the sheet is not in the file"), "{why}");
    }

    #[test]
    fn what_the_description_says_is_held_against_what_the_file_holds() {
        let document = everything();
        let plan = plan(&document);
        let cases: Vec<(&str, Box<dyn FnOnce(&mut serde_json::Value)>, &str)> = vec![
            (
                "a format from ahead",
                Box::new(|said: &mut serde_json::Value| said["format"] = (FORMAT + 1).into()),
                "written in format 2",
            ),
            (
                "a slice off the sheet",
                Box::new(|said: &mut serde_json::Value| said["slices"][0]["rect"] = [60, 0, 5, 5].into()),
                "slice 0 is said to lie at",
            ),
            (
                "a slice of nothing",
                Box::new(|said: &mut serde_json::Value| said["slices"][2]["rect"] = [10, 10, 0, 4].into()),
                "slice 2 is said to lie at",
            ),
            (
                "a selected slice that is not there",
                Box::new(|said: &mut serde_json::Value| said["selected"] = [9].into()),
                "slice 9 is said to be selected",
            ),
            (
                "a frame of another size",
                Box::new(|said: &mut serde_json::Value| said["frames"][0]["size"] = [3, 3].into()),
                "frame 0 is said to be 3 x 3",
            ),
            (
                "a frame with no layer",
                Box::new(|said: &mut serde_json::Value| said["frames"][0]["layers"] = serde_json::json!([])),
                "frame 0 is said to have no layer",
            ),
            (
                "a layer that is not there",
                Box::new(|said: &mut serde_json::Value| said["frames"][0]["layers"] = ["frame-9-9.png"].into()),
                "frame 0's layer 0 is not in the file",
            ),
            (
                "a moment naming a frame that is not there",
                Box::new(|said: &mut serde_json::Value| said["animations"][0]["moments"][0]["frame"] = 9.into()),
                "moment 0 of animation 0 is said to show frame 9",
            ),
            (
                "a moment too short",
                Box::new(|said: &mut serde_json::Value| said["animations"][0]["moments"][0]["ms"] = 5.into()),
                "is said to show for 5 ms",
            ),
            (
                "a frame carried too far",
                Box::new(|said: &mut serde_json::Value| said["animations"][0]["moments"][0]["offset"] = [300, 0].into()),
                "moment 0 of animation 0 is said to stand",
            ),
            (
                "the indexed mode without a palette",
                Box::new(|said: &mut serde_json::Value| said["palette"] = serde_json::Value::Null),
                "and holds no palette",
            ),
            (
                "a sheet of another size",
                Box::new(|said: &mut serde_json::Value| said["sheet"]["size"] = [1, 1].into()),
                "the sheet is said to be 1 x 1",
            ),
            (
                "a colour written wrong",
                Box::new(|said: &mut serde_json::Value| said["background"]["sheet"] = "green".into()),
                "is no colour",
            ),
            (
                "a colour with no alpha",
                Box::new(|said: &mut serde_json::Value| said["background"]["key"] = "#FF00FF".into()),
                "is no colour",
            ),
            (
                "a thing the description does without",
                Box::new(|said: &mut serde_json::Value| {
                    said.as_object_mut().expect("an object").remove("frames");
                }),
                "cannot be read",
            ),
        ];
        for (what, change, said) in cases {
            let why = refused(&described_so(&plan, change));
            assert!(why.contains(said), "{what}: {why}");
        }
        // A project with no frame, no animation and no palette is still one.
        let bare = Document::sliced(
            Arc::new(document.source.as_ref().clone()),
            document.background,
            SliceParams::default(),
        )
        .expect("a document");
        let opened = read(&{
            let (_, bytes) = saved(&bare);
            bytes
        })
        .expect("read back");
        assert!(opened.document.frames.is_empty());
        assert!(opened.document.animations.is_empty());
        assert!(opened.document.palette.is_none());
    }

    #[test]
    fn the_entries_of_an_archive_that_is_not_one_are_not_read() {
        let document = everything();
        let (_, bytes) = saved(&document);
        for short in [&bytes[..12], &bytes[..100], &[][..]] {
            assert!(entries(short).is_err(), "{} bytes", short.len());
        }
        assert!(entries(b"PK\x03\x04 and nothing that ends it, whatever that would be").is_err());
        assert!(entries(&document.source.png().expect("a PNG")).is_err());
        // The directory's end pointing away from a directory: refused.
        let end = bytes.len() - 22;
        let mut led = bytes.clone();
        led[end + 16..end + 20].copy_from_slice(&7u32.to_le_bytes());
        assert!(refused(&led).contains("directory is not where its end says"), "{}", refused(&led));
        // The sheet's header saying one method and its line in the directory another: refused as such.
        let mut squeezed = bytes.clone();
        let sheet = LOCAL_LEN + DESCRIBED.len() + entries(&bytes).expect("entries")[DESCRIBED].len();
        squeezed[sheet + 8] = 8;
        let why = refused(&squeezed);
        assert!(why.contains("says one thing in the directory and another"), "{why}");
        // Both saying it is compressed, by a method this does not read: refused as such. The sheet's line is
        // the second in the directory, which the archive's end says where lies.
        let directory = u32::from_le_bytes(
            bytes[bytes.len() - 6..bytes.len() - 2]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        squeezed[directory + 46 + DESCRIBED.len() + 10] = 8;
        let why = refused(&squeezed);
        assert!(why.contains("compressed by method 8"), "{why}");
    }

    #[test]
    fn the_file_says_what_each_layer_is_called_and_one_written_before_it_does_not() {
        let mut doc = everything();
        let mut upper = Frame::new(6, 4, "over").expect("a frame");
        upper.layers.push(Layer::of(solid(6, 4, INK)));
        upper.layers.push(Layer {
            bgra: solid(6, 4, INK),
            name: Some("staff".to_owned()),
        });
        doc.add_frame(upper);
        let over = doc.frames.len() - 1;
        doc.checkpoint();
        doc.rename_layer(over, 0, Some("source")).expect("a name");
        doc.checkpoint();
        doc.saved();
        let (_, bytes) = saved(&doc);
        let back = read(&bytes).expect("read back").document;
        let names = |frames: &[Frame]| {
            frames[over]
                .layers
                .iter()
                .map(|layer| layer.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&back.frames),
            vec![Some("source".to_owned()), None, Some("staff".to_owned())],
            "a layer called nothing between two that are"
        );
        assert_eq!(back.frames[over].layers, doc.frames[over].layers, "pixels and names, all three");
        // A file written before layers could be called anything says no word of it, and reads as layers called
        // nothing.
        let plain = described_so(&plan(&doc), |said| {
            said["frames"][over].as_object_mut().expect("a frame").remove("names");
        });
        let back = read(&plain).expect("read back").document;
        assert!(back.frames[over].layers.iter().all(|layer| layer.name.is_none()));
        // And what the plan says of two documents is alike only when the names are.
        let apart = plan(&doc).apart(&plan(&back));
        assert_eq!(apart, vec!["the frames"], "pixels alike, names apart");
    }
}
