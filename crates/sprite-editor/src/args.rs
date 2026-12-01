//! Command-line arguments, parsed by hand: the list is short.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use sprite_core::DEFAULT_TEMPLATE;

/// How the editor starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    /// A sheet to open at once.
    pub path: Option<PathBuf>,
    /// Where to write a picture of the window once the sheet is on screen.
    pub shot: Option<PathBuf>,
    /// The scale to show the sheet at, in device pixels per sheet pixel. The default fits it to the window.
    pub scale: Option<f32>,
    /// With `shot`: compare the picture with the sheet, pixel by pixel.
    pub verify: bool,
    /// Pan the sheet automatically for this many seconds and report the frame times.
    pub perf: Option<f32>,
    /// The window size to ask for, width and height in points.
    pub size: Option<(f32, f32)>,
    /// Make a frame of the first slice, paint on it with every tool and show it: for the screenshot check, which
    /// then holds the window against the frame as it was saved.
    pub paint: bool,
    /// Make an animation of the first thirteen slices, a hundred milliseconds a moment, and show it: for the
    /// checks on an animation.
    pub animate: bool,
    /// With `animate`: show the onion skin, and stand on the third moment.
    pub onion: bool,
    /// With `animate`: write the animation as a GIF to this file, read it back, and say whether it keeps the
    /// animation's moments and their times.
    pub gif: Option<PathBuf>,
    /// With `perf`: measure the frame times without panning anything, as while an animation plays.
    pub still: bool,
    /// Take the sheet's palette, make a frame of the first slice, keep the palette to `colours` colours and show
    /// the frame in the indexed mode: for the checks on a palette.
    pub palette: bool,
    /// With `palette` or `project`: how many colours to keep, sixteen by default.
    pub colours: Option<u16>,
    /// With `palette`: write the frame as an indexed PNG to this file, read it back, and say whether it shows the
    /// palette's colours alone.
    pub png: Option<PathBuf>,
    /// Make an animation of the first slices, paint on it, carry a moment, keep the palette to `colours` and
    /// keep the document as a project, then open that project again and hold it against what was kept: for the
    /// checks on a project.
    pub project: bool,
    /// With `project`: where to keep the project. Beside the picture of the window when there is one, else in
    /// the temporary folder.
    pub save: Option<PathBuf>,
    /// With `project`: pack the frames of the project opened again into this folder, and hold them against the
    /// document's frames once cut back.
    pub pack: Option<PathBuf>,
    /// Move a slice, ask to close the window, and see that whether to save first is asked and the window
    /// stays; with `shot`, the picture is of the question, which has to be on screen. The question is then
    /// put away without an answer: for the checks on leaving what is not saved.
    pub ask: bool,
    /// Make a frame of the first slice, open the generating view over it and ask `sd-cli` for a picture from a
    /// fixed seed; make a frame of what comes and show it: for the checks on generating. With `shot`, the picture
    /// of the window is of the view with what came on show, and what came is written beside it.
    pub generate: bool,
    /// Open the parts view and give it a picture, a slice of the sheet or the file `--split-picture` names, and
    /// ask for a part of it, a part ringed, and, online, its layers: for the checks on splitting a picture into
    /// parts, with a sheet open or from the welcome page. With `--shot`, the picture of the window is of the view
    /// with what came on show. It takes the same options as `--generate` for who is asked.
    pub split: bool,
    /// With `--generate` or `--split`: where `sd-cli` is. Without it the stand-in `sd-cli-fake` beside the editor
    /// is asked.
    pub gen_cli: Option<PathBuf>,
    /// With `--generate` or `--split`: a file saying a model as the settings do, to ask with. Without it a
    /// made-up model is asked for, which only the stand-in takes for one.
    pub gen_models: Option<PathBuf>,
    /// With `--generate` or `--split`: ask a service instead of `sd-cli`, with a stand-in for the service inside
    /// the program answering on this machine; for the checks on asking online, which costs nothing.
    pub online: bool,
    /// With `--split`: a file saying what is asked for on the picture, as the parts view's fields say it: `thing`,
    /// what is kept; `remove`, what goes, when anything is said of it; `ring`, where the ellipse is drawn,
    /// `x0, y0, x1, y1` in the picture's pixels; and `ringed`, what is kept inside it, when anything else is.
    /// Without it a part called "her hair" is kept, and the middle third of the frame is ringed.
    pub split_case: Option<PathBuf>,
    /// With `--split`: a picture to cut parts from, given to the view as its 「加文件…」 gives one, in place of a
    /// slice of the sheet: for the checks with no sheet open.
    pub split_picture: Option<PathBuf>,
}

impl Args {
    /// How to call the editor.
    pub const USAGE: &str = "Usage: sprite-editor [SHEET] [--scale S] [--shot FILE [--verify] [--paint | --animate [--onion] | --palette [--colours N] [--png FILE] | --project [--colours N] [--save FILE] [--pack DIR] | --generate [--gen-cli FILE] [--gen-models FILE] [--online] | --split [--gen-cli FILE] [--gen-models FILE] [--online] [--split-case FILE] [--split-picture FILE]]]] [--gif FILE] [--perf SECONDS [--still]] [--size WxH] [--ask]";

    /// Reads arguments from `words`.
    pub fn from<I: IntoIterator<Item = String>>(words: I) -> Result<Self> {
        let mut args = Self::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            // The word after an option, which every option here needs.
            let mut value = |option: &'static str| -> Result<String> {
                words
                    .next()
                    .with_context(|| format!("{option} needs a value"))
            };
            match word.as_str() {
                "--shot" => args.shot = Some(PathBuf::from(value("--shot")?)),
                "--scale" => {
                    let scale = value("--scale")?;
                    args.scale = Some(
                        scale
                            .parse()
                            .with_context(|| format!("--scale {scale:?} is not a number"))?,
                    );
                }
                "--verify" => args.verify = true,
                "--perf" => {
                    let seconds = value("--perf")?;
                    args.perf = Some(
                        seconds
                            .parse()
                            .with_context(|| format!("--perf {seconds:?} is not a number"))?,
                    );
                }
                "--size" => args.size = Some(parse_size(&value("--size")?)?),
                "--paint" => args.paint = true,
                "--animate" => args.animate = true,
                "--onion" => args.onion = true,
                "--gif" => args.gif = Some(PathBuf::from(value("--gif")?)),
                "--still" => args.still = true,
                "--palette" => args.palette = true,
                "--project" => args.project = true,
                "--save" => args.save = Some(PathBuf::from(value("--save")?)),
                "--pack" => args.pack = Some(PathBuf::from(value("--pack")?)),
                "--colours" => {
                    let colours = value("--colours")?;
                    args.colours = Some(
                        u16::try_from(colours.parse::<u32>().with_context(|| format!("--colours {colours:?} is not a whole number"))?)
                            .ok()
                            .filter(|colours| (1..=sprite_core::palette::MOST as u16).contains(colours))
                            .context("--colours lies between 1 and 255, a PNG's palette less one place")?,
                    );
                }
                "--png" => args.png = Some(PathBuf::from(value("--png")?)),
                "--ask" => args.ask = true,
                "--generate" => args.generate = true,
                "--split" => args.split = true,
                "--gen-cli" => args.gen_cli = Some(PathBuf::from(value("--gen-cli")?)),
                "--gen-models" => {
                    args.gen_models = Some(PathBuf::from(value("--gen-models")?))
                }
                "--online" => args.online = true,
                "--split-case" => args.split_case = Some(PathBuf::from(value("--split-case")?)),
                "--split-picture" => {
                    args.split_picture = Some(PathBuf::from(value("--split-picture")?))
                }
                option if option.starts_with('-') => bail!("unknown option {option}"),
                sheet => args.path = Some(PathBuf::from(sheet)),
            }
        }
        if args.verify && args.shot.is_none() {
            bail!("--verify compares a --shot; give both");
        }
        if (args.paint || args.palette || args.project) && args.scale.is_none() {
            bail!("--paint, --palette and --project show a frame at a --scale; give both, as in --scale 4");
        }
        // The checks on a frame, on an animation, on a palette, on a project, on generating and on splitting
        // each take the canvas.
        if usize::from(args.paint)
            + usize::from(args.animate)
            + usize::from(args.palette)
            + usize::from(args.project)
            + usize::from(args.generate)
            + usize::from(args.split)
            > 1
        {
            bail!("--paint, --animate, --palette, --project, --generate and --split each take the canvas; give one of them");
        }
        if (args.gen_cli.is_some() || args.gen_models.is_some()) && !(args.generate || args.split) {
            bail!("--gen-cli and --gen-models are of generating or of splitting; give --generate or --split too");
        }
        if args.online && !(args.generate || args.split) {
            bail!("--online is of generating or of splitting; give --generate or --split too");
        }
        if args.split_case.is_some() && !args.split {
            bail!("--split-case is of splitting; give --split too");
        }
        if args.split_picture.is_some() && !args.split {
            bail!("--split-picture is of splitting; give --split too");
        }
        if (args.onion || args.gif.is_some()) && !args.animate {
            bail!("--onion and --gif are of an animation; give --animate too");
        }
        if args.png.is_some() && !args.palette {
            bail!("--png is of a palette; give --palette too");
        }
        if args.colours.is_some() && !(args.palette || args.project) {
            bail!("--colours is of a palette or of a project; give --palette or --project too");
        }
        if (args.save.is_some() || args.pack.is_some()) && !args.project {
            bail!("--save and --pack are of a project; give --project too");
        }
        if args.ask && args.path.is_none() {
            bail!("--ask leaves something open to ask about; give a sheet");
        }
        if args.ask && args.verify {
            bail!("--ask draws its question over the canvas, and --verify would hold the picture against what is under it; give one of them");
        }
        if args.ask && (args.generate || args.split) {
            bail!("--ask, --generate and --split each take the window in turn and keep their own picture of it; give one of them");
        }
        Ok(args)
    }
}

/// `WxH`, as in `1280x800`.
fn parse_size(text: &str) -> Result<(f32, f32)> {
    let (w, h) = text
        .split_once('x')
        .with_context(|| format!("--size {text:?} is not WxH"))?;
    let parse = |n: &str| n.parse::<f32>().with_context(|| format!("--size {text:?} is not WxH"));
    Ok((parse(w)?, parse(h)?))
}

/// What `sprite-editor slice` is asked: cut a sheet and write its frames out, with no window.
#[derive(Clone, Debug, PartialEq)]
pub struct SliceArgs {
    /// The sheet to cut.
    pub sheet: PathBuf,
    /// The folder to write the frames and the index into. It is made when it is not there.
    pub out: PathBuf,
    /// Regions under this many pixels are no frame.
    pub min_area: u32,
    /// How far each channel of a pixel may be from the paper or the key colour.
    pub tolerance: u8,
    /// Whether to write only what each slice holds, and not the whole slice.
    pub trim: bool,
    /// How the files are named.
    pub name: String,
    /// To write each picture as a PNG of a palette's colours: the sheet's palette, kept to this many. `None`
    /// writes true colours.
    pub colours: Option<u16>,
}

impl Default for SliceArgs {
    fn default() -> Self {
        Self {
            sheet: PathBuf::new(),
            out: PathBuf::new(),
            min_area: 64,
            tolerance: 0,
            trim: false,
            name: DEFAULT_TEMPLATE.to_string(),
            colours: None,
        }
    }
}

impl SliceArgs {
    /// How to call the subcommand.
    pub const USAGE: &str = "Usage: sprite-editor slice SHEET --out DIR [--min-area N] [--tolerance N] [--trim] [--name TEMPLATE] [--colours N]";

    /// Reads the subcommand's arguments from `words`: those after the word `slice`.
    pub fn from<I: IntoIterator<Item = String>>(words: I) -> Result<Self> {
        let mut args = Self::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            let mut value = |option: &'static str| -> Result<String> {
                words
                    .next()
                    .with_context(|| format!("{option} needs a value"))
            };
            let number = |option: &'static str, text: String| -> Result<u32> {
                text.parse()
                    .with_context(|| format!("{option} {text:?} is not a whole number"))
            };
            match word.as_str() {
                "--out" => args.out = PathBuf::from(value("--out")?),
                "--min-area" => {
                    let text = value("--min-area")?;
                    args.min_area = number("--min-area", text)?;
                }
                "--tolerance" => {
                    let text = value("--tolerance")?;
                    args.tolerance = u8::try_from(number("--tolerance", text)?)
                        .context("--tolerance lies between 0 and 255")?;
                }
                "--trim" => args.trim = true,
                "--colours" => {
                    let text = value("--colours")?;
                    args.colours = Some(
                        u16::try_from(number("--colours", text)?)
                            .ok()
                            .filter(|colours| (1..=sprite_core::palette::MOST as u16).contains(colours))
                            .context("--colours lies between 1 and 255, a PNG's palette less one place")?,
                    );
                }
                "--name" => {
                    args.name = value("--name")?;
                    sprite_core::export::check_template(&args.name)?;
                }
                option if option.starts_with('-') => bail!("unknown option {option}"),
                sheet if args.sheet.as_os_str().is_empty() => args.sheet = PathBuf::from(sheet),
                _ => bail!("two sheets given; slice cuts one"),
            }
        }
        if args.sheet.as_os_str().is_empty() {
            bail!("slice needs the sheet to cut");
        }
        if args.out.as_os_str().is_empty() {
            bail!("slice needs --out, the folder to write to");
        }
        Ok(args)
    }
}

/// What `sprite-editor pack` is asked: lay frames in one atlas, with no window.
#[derive(Clone, Debug, PartialEq)]
pub struct PackArgs {
    /// A sheet, cut as the editor cuts it on opening, each slice a frame; or a project, with the frames it holds.
    pub from: PathBuf,
    /// The folder to write the atlas and the file beside it into. It is made when it is not there.
    pub out: PathBuf,
    /// How wide the atlas is, in pixels. A frame wider than that widens it.
    pub width: u32,
    /// Whether to pack only what each frame shows, and not the whole frame.
    pub trim: bool,
}

impl Default for PackArgs {
    fn default() -> Self {
        Self {
            from: PathBuf::new(),
            out: PathBuf::new(),
            width: sprite_core::pack::WIDTH as u32,
            trim: false,
        }
    }
}

impl PackArgs {
    /// How to call the subcommand.
    pub const USAGE: &str =
        "Usage: sprite-editor pack SHEET_OR_PROJECT --out DIR [--width N] [--trim]";

    /// Reads the subcommand's arguments from `words`: those after the word `pack`.
    pub fn from<I: IntoIterator<Item = String>>(words: I) -> Result<Self> {
        let mut args = Self::default();
        let mut words = words.into_iter();
        while let Some(word) = words.next() {
            let mut value = |option: &'static str| -> Result<String> {
                words
                    .next()
                    .with_context(|| format!("{option} needs a value"))
            };
            match word.as_str() {
                "--out" => args.out = PathBuf::from(value("--out")?),
                "--trim" => args.trim = true,
                "--width" => {
                    let text = value("--width")?;
                    let width = text
                        .parse::<u32>()
                        .with_context(|| format!("--width {text:?} is not a whole number"))?;
                    if !(1..=16_384).contains(&width) {
                        bail!("--width lies between 1 and 16384 pixels");
                    }
                    args.width = width;
                }
                option if option.starts_with('-') => bail!("unknown option {option}"),
                from if args.from.as_os_str().is_empty() => args.from = PathBuf::from(from),
                _ => bail!("two files given; pack takes one, a sheet or a project"),
            }
        }
        if args.from.as_os_str().is_empty() {
            bail!("pack needs a sheet or a project to lay out");
        }
        if args.out.as_os_str().is_empty() {
            bail!("pack needs --out, the folder to write to");
        }
        Ok(args)
    }
}

#[cfg(test)]
mod tests {
    use super::{Args, PackArgs, SliceArgs};
    use sprite_core::DEFAULT_TEMPLATE;
    use std::path::{Path, PathBuf};

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_sheet_and_options_are_read() {
        let args = Args::from(words("a.png --scale 4 --shot out.png --verify --paint --size 3840x2160"))
            .expect("valid");
        assert_eq!(args.path.as_deref(), Some(Path::new("a.png")));
        assert_eq!(args.scale, Some(4.0));
        assert_eq!(args.shot.as_deref(), Some(Path::new("out.png")));
        assert!(args.verify);
        assert!(args.paint);
        assert_eq!(args.size, Some((3840.0, 2160.0)));

        let args = Args::from(words("a.png --animate --onion --gif walk.gif --perf 5 --still --shot out.png --verify"))
            .expect("valid");
        assert!(args.animate && args.onion && args.still && args.verify);
        assert_eq!(args.gif.as_deref(), Some(Path::new("walk.gif")));
        assert_eq!(args.perf, Some(5.0));
        assert_eq!(args.shot.as_deref(), Some(Path::new("out.png")));

        let args = Args::from(words("a.png --scale 4 --palette --colours 8 --png indexed.png --shot out.png --verify"))
            .expect("valid");
        assert!(args.palette && args.verify);
        assert_eq!(args.colours, Some(8));
        assert_eq!(args.png.as_deref(), Some(Path::new("indexed.png")));

        let args = Args::from(words("a.png --scale 4 --ask --shot question.png")).expect("valid");
        assert!(args.ask);
        assert_eq!(args.shot.as_deref(), Some(Path::new("question.png")));
        assert!(!args.verify);

        // Splitting takes the options of generating for who is asked, and a shot of its own.
        // Not a picture called parts.png: to the scan of the words' keys that would look like one of them.
        let args = Args::from(words("a.png --split --gen-cli sd-cli --gen-models model.json --online --shot cut.png --verify"))
            .expect("valid");
        assert!(args.split && args.online && args.verify && !args.generate);
        assert_eq!(args.gen_cli.as_deref(), Some(Path::new("sd-cli")));
        assert_eq!(args.gen_models.as_deref(), Some(Path::new("model.json")));
        assert_eq!(args.shot.as_deref(), Some(Path::new("cut.png")));
        let args = Args::from(words("a.png --split --split-case thorn.json")).expect("valid");
        assert_eq!(args.split_case.as_deref(), Some(Path::new("thorn.json")));
        // With no sheet open, the view is given a picture of its own.
        let args = Args::from(words("--split --split-picture stand.png --shot cut.png")).expect("valid");
        assert_eq!(args.path, None, "no sheet is named");
        assert_eq!(args.split_picture.as_deref(), Some(Path::new("stand.png")));
        assert!(Args::from(words("a.png --split-picture stand.png")).is_err(), "of --split alone");
    }

    #[test]
    fn nothing_is_the_default() {
        assert_eq!(Args::from(words("")).expect("valid"), Args::default());
    }

    #[test]
    fn broken_input_says_what_is_wrong() {
        for text in [
            "--scale",
            "--scale four",
            "--verify",
            "--nonsense",
            "--size big",
            "--perf",
            "--paint",
            "a.png --paint",
            "--gif",
            "a.png --animate --paint",
            "a.png --onion",
            "a.png --gif walk.gif",
            "a.png --palette",
            "a.png --animate --palette",
            "a.png --colours 8",
            "a.png --colours",
            "a.png --colours many",
            "a.png --colours 256",
            "a.png --png indexed.png",
            "a.png --palette --scale 4 --png",
            "--ask",
            "--ask --shot question.png",
            "a.png --ask --shot question.png --verify",
            "--online",
            "a.png --online",
            "a.png --split --paint",
            "a.png --ask --split",
            "a.png --gen-cli sd-cli",
            "a.png --split --gen-cli",
            "--split --shot",
            "a.png --split-case thorn.json",
            "a.png --generate --split-case thorn.json",
        ] {
            let error = Args::from(words(text)).expect_err(text);
            assert!(!error.to_string().is_empty(), "{text}");
        }
    }

    #[test]
    fn the_slice_subcommand_reads_a_sheet_and_its_options() {
        let args = SliceArgs::from(words("a.png --out frames")).expect("valid");
        assert_eq!(
            args,
            SliceArgs {
                sheet: "a.png".into(),
                out: "frames".into(),
                ..SliceArgs::default()
            }
        );
        assert_eq!(SliceArgs::default().name, DEFAULT_TEMPLATE);

        let args = SliceArgs::from(words(
            "a.png --out frames --min-area 8 --tolerance 3 --trim --name {index:03} --colours 16",
        ))
        .expect("valid");
        assert_eq!((args.min_area, args.tolerance, args.trim), (8, 3, true));
        assert_eq!(args.name, "{index:03}");
        assert_eq!(args.colours, Some(16));
    }

    #[test]
    fn the_slice_subcommand_refuses_what_it_cannot_cut() {
        for text in [
            "",
            "a.png",
            "--out frames",
            "a.png b.png --out frames",
            "a.png --out",
            "a.png --out frames --min-area many",
            "a.png --out frames --tolerance 300",
            "a.png --out frames --name {nope}",
            "a.png --out frames --nonsense",
            "a.png --out frames --colours",
            "a.png --out frames --colours many",
            "a.png --out frames --colours 0",
            "a.png --out frames --colours 256",
        ] {
            let error = SliceArgs::from(words(text)).expect_err(text);
            assert!(!error.to_string().is_empty(), "{text}");
        }
    }

    #[test]
    fn the_pack_subcommand_reads_a_sheet_or_a_project_and_its_options() {
        let pack = PackArgs::from(
            ["a.png", "--out", "frames", "--trim", "--width", "512"]
                .map(String::from),
        )
        .expect("valid arguments");
        assert_eq!(pack.from, PathBuf::from("a.png"));
        assert_eq!(pack.out, PathBuf::from("frames"));
        assert!(pack.trim);
        assert_eq!(pack.width, 512);
        // The width is the atlas's usual one when none is asked for.
        let pack = PackArgs::from(["a.sprite", "--out", "frames"].map(String::from))
            .expect("valid arguments");
        assert_eq!(pack.width, 1024);
        assert!(!pack.trim);
    }

    #[test]
    fn the_pack_subcommand_says_what_it_cannot_read() {
        for words in [
            vec!["pack"],
            vec!["pack", "a.png"],
            vec!["pack", "a.png", "--out"],
            vec!["pack", "a.png", "--out", "frames", "--nonsense"],
            vec!["pack", "a.png", "--out", "frames", "--width", "0"],
            vec!["pack", "a.png", "--out", "frames", "--width", "wide"],
            vec!["pack", "a.png", "b.png", "--out", "frames"],
        ] {
            let refused = PackArgs::from(words.iter().map(|word| word.to_string()));
            assert!(refused.is_err(), "{words:?}");
        }
    }
}
