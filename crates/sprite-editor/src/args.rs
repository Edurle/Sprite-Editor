//! Command-line arguments, parsed by hand: the list is short.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};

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
}

impl Args {
    /// How to call the editor.
    pub const USAGE: &str = "Usage: sprite-editor [SHEET] [--scale S] [--shot FILE [--verify]] [--perf SECONDS] [--size WxH]";

    /// Reads the process arguments.
    pub fn parse() -> Result<Self> {
        Self::from(std::env::args().skip(1))
    }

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
                option if option.starts_with('-') => bail!("unknown option {option}"),
                sheet => args.path = Some(PathBuf::from(sheet)),
            }
        }
        if args.verify && args.shot.is_none() {
            bail!("--verify compares a --shot; give both");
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

#[cfg(test)]
mod tests {
    use super::Args;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_sheet_and_options_are_read() {
        let args = Args::from(words("a.png --scale 4 --shot out.png --verify --size 3840x2160")).expect("valid");
        assert_eq!(args.path.as_deref(), Some(std::path::Path::new("a.png")));
        assert_eq!(args.scale, Some(4.0));
        assert_eq!(args.shot.as_deref(), Some(std::path::Path::new("out.png")));
        assert!(args.verify);
        assert_eq!(args.size, Some((3840.0, 2160.0)));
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
        ] {
            let error = Args::from(words(text)).expect_err(text);
            assert!(!error.to_string().is_empty(), "{text}");
        }
    }
}
