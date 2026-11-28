//! Writing the slices out: one PNG a slice, and a file saying where in the sheet each came from.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail};
use opencv::{
    core::{Mat, Vec4b, Vector},
    imgcodecs,
};
use serde::Serialize;

use crate::{
    SheetImage,
    background::Background,
    colour::Matcher,
    document::Document,
    rect::Rect,
    slicer::{self, Slice},
};

/// What files are named when nothing else is asked.
pub const DEFAULT_TEMPLATE: &str = "{stem}_{index:04}";

/// How large the picture of a slice is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameSize {
    /// The whole slice, so a sprite stays where it stood in its frame.
    #[default]
    Keep,
    /// Only what the slice holds.
    Trim,
}

/// How a document is written out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOptions {
    pub size: FrameSize,
    /// How the files are named; see [`check_template`].
    pub template: String,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            size: FrameSize::Keep,
            template: DEFAULT_TEMPLATE.to_string(),
        }
    }
}

/// The picture of one slice: its pixels with the key colour and the paper made transparent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub w: i32,
    pub h: i32,
    /// Blue, green, red, alpha, a row at a time.
    pub bgra: Vec<u8>,
    /// What the slice holds, counted from the picture's corner; empty when it holds nothing.
    pub content: Rect,
}

impl Picture {
    /// The same picture cut down to what it holds; `None` when it holds nothing.
    pub fn trimmed(&self) -> Option<Picture> {
        let content = self.content;
        if content.is_empty() {
            return None;
        }
        let mut bgra = Vec::with_capacity((content.area() * 4) as usize);
        for y in content.y..content.bottom() {
            let from = ((y * self.w + content.x) * 4) as usize;
            bgra.extend_from_slice(&self.bgra[from..from + (content.w * 4) as usize]);
        }
        Some(Picture {
            w: content.w,
            h: content.h,
            bgra,
            content: Rect::new(0, 0, content.w, content.h),
        })
    }

    /// The pixel at (`x`, `y`), blue first; `None` outside the picture.
    pub fn pixel(&self, x: i32, y: i32) -> Option<[u8; 4]> {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return None;
        }
        let at = ((y * self.w + x) * 4) as usize;
        Some([
            self.bgra[at],
            self.bgra[at + 1],
            self.bgra[at + 2],
            self.bgra[at + 3],
        ])
    }
}

/// The pixel of `image` at (`x`, `y`), which must lie on it.
fn pixel(image: &SheetImage, x: i32, y: i32) -> [u8; 4] {
    image.pixel(x, y).expect("the caller keeps to the sheet")
}

/// The box of key colour inside `rect`, counted from the rect's corner; `None` when the sheet or the rect has none.
pub fn key_box(image: &SheetImage, background: &Background, rect: Rect) -> Option<Rect> {
    let key = Matcher::new(background.key?, background.tolerance);
    let rect = rect.clip_to(image.rect());
    let mut found: Option<Rect> = None;
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            if key.matches(pixel(image, x, y)) {
                let at = Rect::new(x, y, 1, 1);
                found = Some(found.map_or(at, |found| found.union(at)));
            }
        }
    }
    found.map(|found| found.translated(-rect.x, -rect.y))
}

/// Whether the pixel `from`, at (`x`, `y`) of the sheet inside a slice, is written out: it is not key colour, and
/// it lies in the slice's box of key colour or is not paper. `key` is that box where it lies in the sheet.
pub fn shown(background: &Background, key: Option<Rect>, x: i32, y: i32, from: [u8; 4]) -> bool {
    let in_frame = key.is_some_and(|key| key.contains(x, y));
    !background.is_key(from) && (in_frame || !background.is_paper(from)) && from[3] != 0
}

/// The picture of the slice `rect` of `image`. `key` is the box of key colour in it, as [`key_box`] counts it.
///
/// A pixel is shown when it is not key colour, and either lies in the box of key colour or is not paper. So the
/// paper's own colour stays where it is a sprite's outline, and an effect hanging past the frame stays too.
pub fn picture(
    image: &SheetImage,
    background: &Background,
    rect: Rect,
    key: Option<Rect>,
) -> Picture {
    let rect = rect.clip_to(image.rect());
    let (w, h) = (rect.w.max(0), rect.h.max(0));
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    // The box of key colour as it lies in the sheet.
    let key = key.map(|key| key.translated(rect.x, rect.y));
    let mut content: Option<Rect> = None;
    for y in 0..h {
        for x in 0..w {
            let from = pixel(image, rect.x + x, rect.y + y);
            let shown = shown(background, key, rect.x + x, rect.y + y, from);
            let to = ((y * w + x) * 4) as usize;
            bgra[to..to + 3].copy_from_slice(&from[..3]);
            bgra[to + 3] = if shown { from[3] } else { 0 };
            if shown {
                let at = Rect::new(x, y, 1, 1);
                content = Some(content.map_or(at, |content| content.union(at)));
            }
        }
    }
    Picture {
        w,
        h,
        bgra,
        content: content.unwrap_or_default(),
    }
}

/// A picture no larger than `fit` on either side, on a transparent field of that size with the picture in its middle.
///
/// Enlarged, it grows by a whole number so that its pixels stay square; made small, each of its pixels is the mean
/// of what it covers. What the picture holds is where it stands on the field.
pub fn thumbnail(picture: &Picture, fit: (i32, i32)) -> Picture {
    let (fw, fh) = (fit.0.max(1), fit.1.max(1));
    if picture.w <= 0 || picture.h <= 0 {
        return Picture {
            w: fw,
            h: fh,
            bgra: vec![0u8; (fw * fh * 4) as usize],
            content: Rect::default(),
        };
    }
    let mut field = vec![0u8; (fw * fh * 4) as usize];
    let ratio = (fw as f32 / picture.w as f32).min(fh as f32 / picture.h as f32);
    let (tw, th) = if ratio >= 1.0 {
        let times = ratio.floor() as i32;
        (picture.w * times, picture.h * times)
    } else {
        let across = 1.max((picture.w as f32 * ratio).round() as i32);
        let down = 1.max((picture.h as f32 * ratio).round() as i32);
        (across, down)
    };
    let small = if (tw, th) == (picture.w, picture.h) {
        picture.bgra.clone()
    } else if tw > picture.w {
        let times = tw / picture.w;
        let mut grown = Vec::with_capacity((tw * th * 4) as usize);
        for y in 0..th {
            let from = ((y / times) * picture.w * 4) as usize;
            let row = &picture.bgra[from..from + (picture.w * 4) as usize];
            for pixel in row.chunks_exact(4) {
                for _ in 0..times {
                    grown.extend_from_slice(pixel);
                }
            }
        }
        grown
    } else {
        mean(picture, tw, th)
    };
    let (ox, oy) = ((fw - tw) / 2, (fh - th) / 2);
    for y in 0..th {
        let from = (y * tw * 4) as usize;
        let to = (((oy + y) * fw + ox) * 4) as usize;
        field[to..to + (tw * 4) as usize].copy_from_slice(&small[from..from + (tw * 4) as usize]);
    }
    Picture {
        w: fw,
        h: fh,
        bgra: field,
        content: Rect::new(ox, oy, tw, th),
    }
}

/// `picture` at `w x h`, smaller than it is: each pixel the mean of the pixels of the picture it covers, counted
/// by how much of it they cover and by their own alpha.
fn mean(picture: &Picture, w: i32, h: i32) -> Vec<u8> {
    let columns: Vec<Vec<(i32, f32)>> = (0..w).map(|x| cover(x, w, picture.w)).collect();
    let mut out = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let rows = cover(y, h, picture.h);
        for x in 0..w {
            let [mut blue, mut green, mut red, mut clear] = [0f32; 4];
            for &(sy, down) in &rows {
                for &(sx, across) in &columns[x as usize] {
                    let at = ((sy * picture.w + sx) * 4) as usize;
                    let pixel = &picture.bgra[at..at + 4];
                    // What this pixel of the picture counts for: the share of the pixel it covers, by its alpha.
                    let weight = down * across * f32::from(pixel[3]);
                    blue += weight * f32::from(pixel[0]);
                    green += weight * f32::from(pixel[1]);
                    red += weight * f32::from(pixel[2]);
                    clear += weight;
                }
            }
            if clear > 0.0 {
                let mean = |sum: f32| (sum / clear).round() as u8;
                let at = ((y * w + x) * 4) as usize;
                out[at..at + 4].copy_from_slice(&[
                    mean(blue),
                    mean(green),
                    mean(red),
                    clear.round() as u8,
                ]);
            }
        }
    }
    out
}

/// The lines of a side of `length` that the line `at` of `count` lines covers, each with the share of `at` it takes.
fn cover(at: i32, count: i32, length: i32) -> Vec<(i32, f32)> {
    let (from, to) = (
        at as f32 * length as f32 / count as f32,
        (at + 1) as f32 * length as f32 / count as f32,
    );
    let mut lines = Vec::new();
    let mut line = from.floor() as i32;
    while (line as f32) < to && line < length {
        let start = from.max(line as f32);
        let end = to.min((line + 1) as f32);
        lines.push((line.max(0), (end - start) / (to - from)));
        line += 1;
    }
    lines
}

/// What a template may say about one slice.
struct Tokens<'a> {
    stem: &'a str,
    index: usize,
    row: usize,
    col: usize,
}

/// `value` in decimals, padded with zeros to `width` when it has one.
fn padded(value: usize, width: Option<usize>) -> String {
    match width {
        Some(width) => format!("{value:0width$}"),
        None => value.to_string(),
    }
}

/// `template` with its tokens filled in: `{stem}`, `{index}`, `{row}` and `{col}`, each followed by `:0` and a
/// width to be padded with zeros, as in `{index:04}`.
fn render(template: &str, tokens: &Tokens) -> Result<String> {
    let mut out = String::with_capacity(template.len() + 8);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after
            .find('}')
            .with_context(|| format!("{template:?} has a {{ with no }} after it"))?;
        let token = &after[..close];
        let (name, pad) = token.split_once(':').unwrap_or((token, ""));
        let width = || -> Result<Option<usize>> {
            match pad {
                "" => Ok(None),
                _ => pad
                    .strip_prefix('0')
                    .and_then(|zeros| zeros.parse::<usize>().ok())
                    .filter(|width| *width > 0)
                    .map(Some)
                    .with_context(|| {
                        format!(
                            "{template:?}: to pad {name}, write :0 and a width, as in {name}:04"
                        )
                    }),
            }
        };
        let value = match name {
            "stem" => {
                if !pad.is_empty() {
                    bail!("{template:?}: stem takes no width");
                }
                tokens.stem.to_string()
            }
            "index" => padded(tokens.index, width()?),
            "row" => padded(tokens.row, width()?),
            "col" => padded(tokens.col, width()?),
            other => bail!("{template:?}: {{{other}}} is no token; stem, index, row and col are"),
        };
        out.push_str(&value);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Whether `template` can name a file; see [`render`] for what it may say.
pub fn check_template(template: &str) -> Result<()> {
    if template.trim().is_empty() {
        bail!("the name template is empty");
    }
    render(
        template,
        &Tokens {
            stem: "stem",
            index: 1,
            row: 1,
            col: 1,
        },
    )?;
    Ok(())
}

/// The file name of every slice without its extension, in the order of the document.
///
/// A slice with a name of its own goes by it. Otherwise the template does, with the slice's place in the reading
/// order, its row and its column, each counted from one.
pub fn names(slices: &[Slice], template: &str, stem: &str) -> Result<Vec<String>> {
    let numbered = numbered(slices);
    (0..slices.len())
        .map(|index| one_name(slices, index, &numbered, template, stem))
        .collect()
}

/// The file name of the slice at `index` as [`names`] gives it: what a frame made of the slice is called.
pub fn name_of(
    slices: &[Slice],
    index: usize,
    template: &str,
    stem: &str,
) -> Result<String> {
    one_name(slices, index, &numbered(slices), template, stem)
}

/// Each slice's row and its column in the reading order, counted from zero.
fn numbered(slices: &[Slice]) -> (Vec<usize>, Vec<usize>) {
    let rects: Vec<Rect> = slices.iter().map(|slice| slice.rect).collect();
    let (mut rows, mut cols) = (vec![0usize; rects.len()], vec![0usize; rects.len()]);
    for (row, members) in slicer::rows(&rects).into_iter().enumerate() {
        for (col, index) in members.into_iter().enumerate() {
            rows[index] = row;
            cols[index] = col;
        }
    }
    (rows, cols)
}

/// The name of one slice: its own, or the template's with its place, row and column.
fn one_name(
    slices: &[Slice],
    index: usize,
    numbered: &(Vec<usize>, Vec<usize>),
    template: &str,
    stem: &str,
) -> Result<String> {
    let slice = slices
        .get(index)
        .with_context(|| format!("there is no slice at place {index} to name"))?;
    let name = match &slice.name {
        Some(name) => name.trim().to_string(),
        None => render(
            template,
            &Tokens {
                stem,
                index: index + 1,
                row: numbered.0[index] + 1,
                col: numbered.1[index] + 1,
            },
        )?,
    };
    if !is_file_name(&name) {
        bail!("{name:?} is no name for a file");
    }
    Ok(name)
}

/// Whether `name` can be a file's name.
pub(crate) fn is_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// The sheet a document was opened from, as its files are named after it.
pub struct SheetName<'a> {
    /// The sheet's file name, as the index records it.
    pub file: &'a str,
    /// The file name without its extension, as the index file is named.
    pub stem: &'a str,
}

/// What writing a document out came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportReport {
    /// The folder written to.
    pub dir: PathBuf,
    /// Each slice's picture in the order of the document; `None` where a slice holds nothing and was cut to it.
    pub frames: Vec<Option<PathBuf>>,
    /// The file saying where in the sheet each slice lies.
    pub index: PathBuf,
}

/// What the index file holds.
#[derive(Serialize)]
struct Index<'a> {
    image: &'a str,
    size: [i32; 2],
    slices: Vec<Entry<'a>>,
}

/// One slice in the index file.
#[derive(Serialize)]
struct Entry<'a> {
    name: &'a str,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// What the slice holds, counted from the slice's corner.
    content: [i32; 4],
}

/// A document as its writer takes it: a copy of what it needs, so that writing can go to another thread.
#[derive(Clone, Debug)]
pub struct Plan {
    source: Arc<SheetImage>,
    background: Background,
    slices: Vec<Slice>,
}

impl Plan {
    /// What `doc` holds at this moment.
    pub fn of(doc: &Document) -> Self {
        Self {
            source: doc.source.clone(),
            background: doc.background,
            slices: doc.slices.clone(),
        }
    }
}

/// Writes every slice of `plan` under `dir` as a PNG, and beside them a file saying where in the sheet each lies.
///
/// The same plan, options and sheet give the same bytes every time, so the command line and the window agree.
pub fn write(
    plan: &Plan,
    dir: &Path,
    options: &ExportOptions,
    sheet: SheetName,
) -> Result<ExportReport> {
    check_template(&options.template)?;
    let names = names(&plan.slices, &options.template, sheet.stem)?;
    let mut seen = HashSet::new();
    for name in &names {
        if !seen.insert(name) {
            bail!("two slices would both be written as {name}.png");
        }
    }
    fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;

    let mut frames = Vec::with_capacity(names.len());
    let mut entries = Vec::with_capacity(names.len());
    let places = plan.slices.iter().zip(names.iter().map(String::as_str));
    for (slice, name) in places {
        let key = key_box(&plan.source, &plan.background, slice.rect);
        let mut shown = picture(&plan.source, &plan.background, slice.rect, key);
        // Counted from the slice's corner, whatever is cut off the picture.
        let held = shown.content;
        let entry = Entry {
            name,
            x: slice.rect.x,
            y: slice.rect.y,
            w: slice.rect.w,
            h: slice.rect.h,
            content: [held.x, held.y, held.w, held.h],
        };
        if options.size == FrameSize::Trim {
            match shown.trimmed() {
                Some(trimmed) => shown = trimmed,
                None => {
                    entries.push(entry);
                    frames.push(None);
                    continue;
                }
            }
        }
        let path = dir.join(format!("{name}.png"));
        write_png(&path, &shown)?;
        frames.push(Some(path));
        entries.push(entry);
    }

    let index = Index {
        image: sheet.file,
        size: [plan.source.w, plan.source.h],
        slices: entries,
    };
    let index_path = dir.join(format!("{}.json", sheet.stem));
    let mut json = serde_json::to_string_pretty(&index)?;
    json.push('\n');
    fs::write(&index_path, json)
        .with_context(|| format!("could not write {}", index_path.display()))?;
    Ok(ExportReport {
        dir: dir.to_path_buf(),
        frames,
        index: index_path,
    })
}

/// Writes `doc` out, as [`write`] does.
pub fn run(
    doc: &Document,
    dir: &Path,
    options: &ExportOptions,
    sheet: SheetName,
) -> Result<ExportReport> {
    write(&Plan::of(doc), dir, options, sheet)
}

/// A document's frames as their writer takes them: a copy of what each shows and its name, so that writing can go
/// to another thread.
#[derive(Clone, Debug)]
pub struct FramePlan {
    frames: Vec<(String, Picture)>,
}

impl FramePlan {
    /// Every frame of `doc`, in their order.
    pub fn of(doc: &Document) -> Self {
        Self {
            frames: (0..doc.frames.len())
                .filter_map(|index| Self::one(doc, index))
                .map(|plan| plan.frames)
                .flatten()
                .collect(),
        }
    }

    /// The frame of `doc` at `index`, when there is one.
    pub fn one(doc: &Document, index: usize) -> Option<Self> {
        let frame = doc.frames.get(index)?;
        Some(Self {
            frames: vec![(frame.name.clone(), frame.picture())],
        })
    }

    /// How many frames it holds.
    pub fn len(&self) -> usize {
        self.frames.len()
    }
}

/// What writing frames out came to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FramesReport {
    /// The folder written to.
    pub dir: PathBuf,
    /// Each frame's picture in the order of the plan; `None` where a frame shows nothing and was cut to it.
    pub frames: Vec<Option<PathBuf>>,
}

/// Writes every frame of `plan` under `dir` as a PNG, by its name: whole, or cut down to what it shows when `size`
/// says so.
///
/// Two frames with one name are refused, and then nothing is written.
pub fn write_frames(plan: &FramePlan, dir: &Path, size: FrameSize) -> Result<FramesReport> {
    let mut seen = HashSet::new();
    for (name, _) in &plan.frames {
        if !is_file_name(name) {
            bail!("{name:?} is no name for a file");
        }
        if !seen.insert(name.as_str()) {
            bail!("two frames would both be written as {name}.png");
        }
    }
    fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;

    let mut frames = Vec::with_capacity(plan.frames.len());
    for (name, picture) in &plan.frames {
        let cut;
        let picture = if size == FrameSize::Trim {
            match picture.trimmed() {
                Some(trimmed) => {
                    cut = trimmed;
                    &cut
                }
                None => {
                    frames.push(None);
                    continue;
                }
            }
        } else {
            picture
        };
        let path = dir.join(format!("{name}.png"));
        write_png(&path, picture)?;
        frames.push(Some(path));
    }
    Ok(FramesReport {
        dir: dir.to_path_buf(),
        frames,
    })
}

/// Writes `picture` to `path` as a PNG.
pub(crate) fn write_png(path: &Path, picture: &Picture) -> Result<()> {
    let view = Mat::new_rows_cols_with_bytes::<Vec4b>(picture.h, picture.w, &picture.bgra)
        .context("the picture's pixels do not match its size")?;
    let written = imgcodecs::imwrite(path, &view, &Vector::new())
        .with_context(|| format!("could not write {}", path.display()))?;
    if !written {
        bail!("could not write {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, sync::Arc};

    use super::{
        DEFAULT_TEMPLATE, ExportOptions, FramePlan, FrameSize, FramesReport, SheetName, check_template,
        name_of, names, picture, run, thumbnail, write_frames,
    };
    use crate::{
        SheetImage,
        background::Background,
        document::Document,
        frame::Frame,
        rect::Rect,
        slicer::SliceParams,
        testkit::{self, INK, KEY, PAPER},
    };

    const HERO: SheetName = SheetName {
        file: "hero.png",
        stem: "hero",
    };

    /// A sheet of three frames in a row on paper, each with a blob of ink in it.
    fn sheet() -> crate::SheetImage {
        let mut image = testkit::sheet(50, 20, PAPER);
        for at in [
            Rect::new(3, 3, 10, 8),
            Rect::new(16, 3, 10, 8),
            Rect::new(29, 3, 10, 8),
        ] {
            testkit::fill(&mut image, at, KEY);
            testkit::fill(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
        }
        image
    }

    /// `sheet()` as a document.
    fn document() -> Document {
        let image = sheet();
        let background = Background::detect(&image).expect("a background");
        Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document")
    }

    /// A folder nothing else uses.
    fn scratch() -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::env::temp_dir().join(format!("sprite-core-export-{}-{n}", std::process::id()))
    }

    #[test]
    fn a_frame_shows_what_it_holds_and_nothing_else() {
        // In the first frame, a pixel of the paper's colour walled in by the frame, and an effect hanging past it.
        let mut image = sheet();
        testkit::fill(&mut image, Rect::new(4, 4, 1, 1), PAPER);
        testkit::fill(&mut image, Rect::new(13, 4, 1, 1), INK);
        let background = Background::detect(&image).expect("a background");
        let doc = Document::sliced(Arc::new(image), background, SliceParams::default())
            .expect("a document");

        assert_eq!(
            doc.slices[0].rect,
            Rect::new(3, 3, 11, 8),
            "the effect hangs past the frame"
        );
        assert_eq!(
            doc.key_box(0),
            Some(Rect::new(0, 0, 10, 8)),
            "the key colour stops short of it"
        );
        let shown = picture(
            &doc.source,
            &doc.background,
            doc.slices[0].rect,
            doc.key_box(0),
        );
        assert_eq!((shown.w, shown.h), (11, 8));
        assert_eq!(shown.pixel(2, 2), Some([0x80, 0x40, 0x20, 255]), "ink");
        assert_eq!(
            shown.pixel(0, 0),
            Some([0xFF, 0x00, 0xFF, 0]),
            "key colour goes"
        );
        assert_eq!(
            shown.pixel(1, 1),
            Some([0x66, 0xFF, 0x66, 255]),
            "the paper's colour inside the frame stays"
        );
        assert_eq!(
            shown.pixel(10, 0),
            Some([0x66, 0xFF, 0x66, 0]),
            "paper past the frame goes"
        );
        assert_eq!(
            shown.pixel(10, 1),
            Some([0x80, 0x40, 0x20, 255]),
            "the effect past the frame stays"
        );
        assert_eq!(shown.pixel(11, 0), None);
        // From the paper's colour inside the frame at (1, 1) to the effect at (10, 1).
        assert_eq!(shown.content, Rect::new(1, 1, 10, 5));

        let trimmed = shown.trimmed().expect("it holds something");
        assert_eq!((trimmed.w, trimmed.h), (10, 5));
        assert_eq!(trimmed.content, Rect::new(0, 0, 10, 5));
        assert_eq!(trimmed.pixel(9, 0), Some([0x80, 0x40, 0x20, 255]));

        let bare = picture(&doc.source, &doc.background, Rect::new(20, 15, 5, 3), None);
        assert!(bare.content.is_empty(), "paper alone holds nothing");
        assert!(bare.bgra.chunks_exact(4).all(|pixel| pixel[3] == 0));
        assert!(bare.trimmed().is_none());
    }

    #[test]
    fn a_sheet_read_without_a_key_colour_shows_what_is_not_paper() {
        let mut image = testkit::sheet(30, 16, PAPER);
        testkit::fill(&mut image, Rect::new(3, 3, 8, 6), INK);
        testkit::fill(&mut image, Rect::new(6, 5, 2, 2), PAPER);
        let read = Background {
            key: None,
            tolerance: 0,
            ..Background::detect(&image).expect("a background")
        };

        // Ink with paper enclosed in it: the paper goes, the ink stays, and there is no frame to keep it.
        let shown = picture(&image, &read, Rect::new(3, 3, 8, 6), None);
        assert_eq!(shown.pixel(0, 0).map(|pixel| pixel[3]), Some(255));
        assert_eq!(shown.pixel(3, 2).map(|pixel| pixel[3]), Some(0));
        assert_eq!(shown.content, Rect::new(0, 0, 8, 6));
    }

    #[test]
    fn names_follow_the_template_and_a_name_of_their_own() {
        let mut doc = document();
        let cases = [
            (
                DEFAULT_TEMPLATE,
                vec!["hero_0001", "hero_0002", "hero_0003"],
            ),
            ("{index}", vec!["1", "2", "3"]),
            (
                "{stem}_{row}{col}_{index:03}",
                vec!["hero_11_001", "hero_12_002", "hero_13_003"],
            ),
        ];
        for (template, expected) in cases {
            let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
            assert_eq!(
                names(&doc.slices, template, "hero").expect("names"),
                expected,
                "{template}"
            );
        }
        assert!(
            names(&doc.slices, "frame", "hero").is_ok(),
            "the same name twice is for writing out to refuse"
        );

        doc.rename(1, Some(" victory ".into())).expect("a slice");
        assert_eq!(
            names(&doc.slices, DEFAULT_TEMPLATE, "hero").expect("names"),
            ["hero_0001", "victory", "hero_0003"]
        );
    }

    #[test]
    fn a_template_says_only_what_is_known() {
        for good in [
            DEFAULT_TEMPLATE,
            "{stem}",
            "{index}",
            "{row:02}{col:02}",
            "plain",
            "a{stem}b{index:01}c",
        ] {
            check_template(good).unwrap_or_else(|error| panic!("{good}: {error}"));
        }
        for bad in [
            "",
            "  ",
            "{index",
            "{}",
            "{nope}",
            "{index:4}",
            "{index:0}",
            "{stem:02}",
            "{index:x}",
        ] {
            assert!(check_template(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_name_that_is_no_file_name_is_refused() {
        let mut doc = document();
        for name in ["a/b", ".."] {
            doc.rename(0, Some(name.to_string())).expect("a slice");
            assert!(
                names(&doc.slices, DEFAULT_TEMPLATE, "hero").is_err(),
                "{name:?}"
            );
        }
        doc.rename(0, Some("   ".into())).expect("a slice");
        assert_eq!(doc.slices[0].name, None, "a blank name is no name");
    }

    #[test]
    fn writing_out_gives_a_png_a_slice_and_an_index() {
        let doc = document();
        let dir = scratch();
        let report = run(&doc, &dir, &ExportOptions::default(), HERO).expect("written");

        assert_eq!(report.dir, dir);
        assert_eq!(report.index, dir.join("hero.json"));
        let written: Vec<&PathBuf> = report.frames.iter().flatten().collect();
        assert_eq!(
            written
                .iter()
                .map(|path| path.file_name().unwrap().to_str().unwrap())
                .collect::<Vec<_>>(),
            ["hero_0001.png", "hero_0002.png", "hero_0003.png"]
        );

        // The index says where each slice lies in the sheet and what it holds.
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&report.index).expect("read")).expect("JSON");
        assert_eq!(json["image"], "hero.png");
        assert_eq!(json["size"], serde_json::json!([50, 20]));
        assert_eq!(
            json["slices"][1],
            serde_json::json!({
                "name": "hero_0002", "x": 16, "y": 3, "w": 10, "h": 8, "content": [2, 2, 4, 4]
            })
        );

        // The file reads back as it was written.
        let read = SheetImage::load(written[1]).expect("a PNG");
        assert_eq!((read.w, read.h), (10, 8));
        let shown = picture(
            &doc.source,
            &doc.background,
            doc.slices[1].rect,
            doc.key_box(1),
        );
        assert_eq!(read.bgra, shown.bgra);

        // Writing the same document again gives the same bytes.
        let again = scratch();
        let repeated = run(&doc, &again, &ExportOptions::default(), HERO).expect("written");
        for (first, second) in report.frames.iter().zip(&repeated.frames) {
            let (first, second) = (
                first.as_ref().expect("written"),
                second.as_ref().expect("written"),
            );
            assert_eq!(
                fs::read(first).expect("bytes"),
                fs::read(second).expect("bytes"),
                "{}",
                first.display()
            );
        }
        assert_eq!(
            fs::read_to_string(&report.index).expect("bytes"),
            fs::read_to_string(&repeated.index).expect("bytes")
        );

        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&again);
    }

    #[test]
    fn cutting_to_what_is_held_skips_a_slice_that_holds_nothing() {
        let mut doc = document();
        doc.add(Rect::new(20, 14, 6, 4))
            .expect("a slice over bare paper");

        let dir = scratch();
        let report = run(
            &doc,
            &dir,
            &ExportOptions {
                size: FrameSize::Trim,
                ..ExportOptions::default()
            },
            HERO,
        )
        .expect("written");
        assert_eq!(report.frames.len(), 4);
        assert!(
            report.frames[3].is_none(),
            "nothing to write for bare paper"
        );
        let cut = SheetImage::load(report.frames[1].as_ref().expect("written")).expect("a PNG");
        assert_eq!((cut.w, cut.h), (4, 4), "cut down to the ink");

        // The index still says where the whole slice lies, and what it holds inside it.
        let json: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&report.index).expect("read")).expect("JSON");
        assert_eq!(json["slices"][1]["w"], 10);
        assert_eq!(
            json["slices"][1]["content"],
            serde_json::json!([2, 2, 4, 4])
        );
        assert_eq!(
            json["slices"][3]["content"],
            serde_json::json!([0, 0, 0, 0])
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_slices_that_would_share_a_file_are_refused() {
        let mut doc = document();
        doc.rename(1, Some("hero_0003".into())).expect("a slice");
        assert!(run(&doc, &scratch(), &ExportOptions::default(), HERO).is_err());
    }

    #[test]
    fn a_thumbnail_fits_its_field_and_keeps_its_pixels_square() {
        let solid = |w: i32, h: i32, colour: [u8; 4]| super::Picture {
            w,
            h,
            bgra: colour
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
            content: Rect::new(0, 0, w, h),
        };
        let pixel = |thumb: &super::Picture, x: i32, y: i32| thumb.pixel(x, y).expect("on the field");

        // Twice a 2 x 2 picture goes four times into a 9 x 9 field: whole, and in the middle.
        let small = thumbnail(&solid(2, 2, [10, 20, 30, 255]), (9, 9));
        assert_eq!((small.w, small.h), (9, 9));
        assert_eq!(small.content, Rect::new(0, 0, 8, 8));
        assert_eq!(pixel(&small, 0, 0), [10, 20, 30, 255]);
        assert_eq!(pixel(&small, 8, 8), [0, 0, 0, 0], "the field is clear");

        // A 10 x 6 picture in a 5 x 5 field comes to 5 x 3, each pixel the mean of four.
        let mut wide = solid(10, 6, [0, 0, 0, 255]);
        for (at, colour) in wide.bgra.chunks_exact_mut(4).enumerate() {
            // The left half black and the right half white.
            let shade = if at % 10 < 5 { 0 } else { 255 };
            colour.copy_from_slice(&[shade, shade, shade, 255]);
        }
        let thumb = thumbnail(&wide, (5, 5));
        assert_eq!(thumb.content, Rect::new(0, 1, 5, 3));
        assert_eq!(pixel(&thumb, 1, 2), [0, 0, 0, 255]);
        assert_eq!(pixel(&thumb, 4, 2), [255, 255, 255, 255]);

        // A transparent pixel counts for nothing in the mean.
        let mut faint = solid(2, 1, [0, 0, 0, 0]);
        faint.bgra[..4].copy_from_slice(&[200, 0, 0, 255]);
        let thumb = thumbnail(&faint, (1, 1));
        assert_eq!(
            pixel(&thumb, 0, 0),
            [200, 0, 0, 128],
            "half covered, in that colour"
        );

        assert_eq!(
            thumbnail(&solid(0, 0, [0; 4]), (3, 2)).content,
            Rect::default(),
            "nothing to show"
        );
    }

    #[test]
    fn the_name_of_one_slice_is_its_name_among_all_of_them() {
        let mut doc = document();
        doc.rename(1, Some("victory".into())).expect("a slice");
        let all = names(&doc.slices, DEFAULT_TEMPLATE, "hero").expect("names");
        for (index, name) in all.iter().enumerate() {
            assert_eq!(
                name_of(&doc.slices, index, DEFAULT_TEMPLATE, "hero").expect("a name"),
                *name,
                "slice {index}"
            );
        }
        assert_eq!(
            name_of(&doc.slices, 1, "plain", "hero").expect("a name"),
            "victory",
            "a name of its own, whatever the template"
        );
        assert!(name_of(&doc.slices, 9, "plain", "hero").is_err(), "no such slice");
        assert!(name_of(&doc.slices, 0, "{nope}", "hero").is_err(), "no such token");
    }

    #[test]
    fn frames_are_written_by_their_names_whole_or_cut_to_what_shows() {
        let mut doc = document();
        doc.checkpoint();
        let frame = doc
            .frame_from_slice(1, name_of(&doc.slices, 1, DEFAULT_TEMPLATE, "hero").expect("a name"))
            .expect("a frame");
        doc.add_frame(frame);
        let shown = doc.frame_picture(0).expect("a frame").bgra.clone();
        assert_eq!(FramePlan::of(&doc).len(), 1);
        assert_eq!(FramePlan::one(&doc, 0).expect("a plan").len(), 1);
        assert!(FramePlan::one(&doc, 5).is_none());

        // Whole, by the name export would give the slice it was made of: the same bytes, in fact.
        let dir = scratch();
        let report = write_frames(&FramePlan::of(&doc), &dir, FrameSize::Keep).expect("written");
        assert_eq!(
            report,
            FramesReport {
                dir: dir.clone(),
                frames: vec![Some(dir.join("hero_0002.png"))],
            }
        );
        let back = SheetImage::load(report.frames[0].as_ref().expect("written")).expect("a PNG");
        assert_eq!(back.bgra, shown, "as it shows");
        let exports = scratch();
        fs::create_dir_all(&exports).expect("a folder");
        run(&doc, &exports, &ExportOptions::default(), HERO).expect("written out");
        assert_eq!(
            fs::read(dir.join("hero_0002.png")).expect("bytes"),
            fs::read(exports.join("hero_0002.png")).expect("bytes"),
            "what export writes for the slice"
        );

        // Cut down to what shows: the blob of ink.
        let cut = scratch();
        let report = write_frames(&FramePlan::of(&doc), &cut, FrameSize::Trim).expect("written");
        let trimmed = SheetImage::load(report.frames[0].as_ref().expect("written")).expect("a PNG");
        assert_eq!((trimmed.w, trimmed.h), (4, 4));

        // Written again, the same bytes.
        let again = scratch();
        write_frames(&FramePlan::of(&doc), &again, FrameSize::Keep).expect("written");
        assert_eq!(
            fs::read(dir.join("hero_0002.png")).expect("bytes"),
            fs::read(again.join("hero_0002.png")).expect("bytes")
        );
        for dir in [dir, exports, cut, again] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn two_frames_with_one_name_are_refused_and_nothing_is_written() {
        let mut doc = document();
        for index in [0, 1] {
            doc.checkpoint();
            let frame = doc.frame_from_slice(index, "same".into()).expect("a frame");
            doc.add_frame(frame);
        }
        let dir = scratch();
        assert!(write_frames(&FramePlan::of(&doc), &dir, FrameSize::Keep).is_err());
        assert!(!dir.exists(), "refused before anything was made");
        doc.rename_frame(1, "other").expect("a frame");
        assert_eq!(
            write_frames(&FramePlan::of(&doc), &dir, FrameSize::Keep)
                .expect("written")
                .frames
                .len(),
            2
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_frame_that_shows_nothing_is_cut_to_nothing() {
        let mut doc = document();
        doc.checkpoint();
        doc.add_frame(Frame::new(4, 4, "blank").expect("a frame"));
        let cut = scratch();
        let report = write_frames(&FramePlan::of(&doc), &cut, FrameSize::Trim).expect("written");
        assert_eq!(report.frames, [None]);
        assert_eq!(fs::read_dir(&cut).expect("a folder").count(), 0, "no file");
        let whole = scratch();
        let report = write_frames(&FramePlan::of(&doc), &whole, FrameSize::Keep).expect("written");
        let blank = SheetImage::load(report.frames[0].as_ref().expect("written")).expect("a PNG");
        assert!(blank.bgra.chunks_exact(4).all(|pixel| pixel == [0, 0, 0, 0]));
        let _ = fs::remove_dir_all(cut);
        let _ = fs::remove_dir_all(whole);
    }

    #[test]
    fn a_picture_needs_pixels_enough_for_its_size() {
        let empty = super::Picture {
            w: 2,
            h: 2,
            bgra: Vec::new(),
            content: Rect::default(),
        };
        let path = scratch();
        assert!(super::write_png(&path, &empty).is_err());
        assert!(!path.exists());
    }
}
