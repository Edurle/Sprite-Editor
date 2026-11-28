//! The `slice` subcommand: cut a sheet and write its frames out, with no window.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use anyhow::{Context as _, Result, bail};
use sprite_core::{
    Background, Document, ExportOptions, FrameSize, SheetImage, SliceParams, export,
    palette::Source,
};

use crate::args::SliceArgs;

/// What cutting and writing a sheet came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sliced {
    /// The folder the frames and the index were written to.
    pub out: PathBuf,
    /// The file saying where in the sheet each slice lies.
    pub index: PathBuf,
    /// How many slices were written.
    pub frames: usize,
    /// How many regions were under the minimum area and left out.
    pub ignored: usize,
    /// How many colours the pictures were written by, when they were written by a palette's.
    pub colours: Option<usize>,
}

/// The sheet's file name as a path ends in it, and the same without its extension.
///
/// A path that ends in no name, or in one that is not text, is a sheet called `sheet`.
pub fn sheet_names(sheet: &Path) -> (String, String) {
    let file = sheet
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("sheet")
        .to_string();
    let stem = sheet
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("sheet")
        .to_string();
    (file, stem)
}

/// Cuts the sheet of `args` as the editor first cuts it, and writes the frames into `args.out`.
pub fn run(args: &SliceArgs) -> Result<Sliced> {
    let sheet = SheetImage::load(&args.sheet)
        .with_context(|| format!("could not read the sheet {}", args.sheet.display()))?;
    let found = Background::detect(&sheet)?;
    let background = Background {
        tolerance: args.tolerance,
        ..found
    };
    let params = SliceParams {
        min_area: args.min_area,
        ..SliceParams::default()
    };
    let mut document = Document::sliced(Arc::new(sheet), background, params)?;

    // Written by a palette's colours when so many are asked for: the sheet's own palette, kept to that many.
    let colours = match args.colours {
        Some(limit) => {
            let kept = document.extract_palette(Source::Sheet, usize::from(limit));
            if !document.set_indexed(true) {
                bail!("the sheet shows no colour to keep to a palette");
            }
            Some(kept)
        }
        None => None,
    };

    let (file, stem) = sheet_names(&args.sheet);
    let options = ExportOptions {
        size: if args.trim {
            FrameSize::Trim
        } else {
            FrameSize::Keep
        },
        template: args.name.clone(),
    };
    let report = export::run(
        &document,
        &args.out,
        &options,
        export::SheetName {
            file: &file,
            stem: &stem,
        },
    )?;
    Ok(Sliced {
        out: report.dir,
        index: report.index,
        frames: report.frames.iter().flatten().count(),
        ignored: document.ignored.len(),
        colours,
    })
}

/// Says what `run` came to, on the standard output.
pub fn report(sliced: &Sliced, started: Instant) {
    let mut line = format!(
        "{} frames written to {}",
        sliced.frames,
        sliced.out.display()
    );
    if let Some(colours) = sliced.colours {
        // One colour or more: the word goes with the number.
        line.push_str(&match colours {
            1 => ", in 1 colour".to_string(),
            n => format!(", in {n} colours"),
        });
    }
    if sliced.ignored > 0 {
        line.push_str(&format!(", {} regions too small left out", sliced.ignored));
    }
    println!(
        "{line}; index {} in {} ms",
        sliced.index.display(),
        started.elapsed().as_millis()
    );
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::sheet_names;

    #[test]
    fn a_sheet_is_named_by_its_file_and_its_stem() {
        assert_eq!(
            sheet_names(Path::new("/sheets/Blue Mary.png")),
            ("Blue Mary.png".to_string(), "Blue Mary".to_string())
        );
        assert_eq!(
            sheet_names(Path::new("sheets")),
            ("sheets".into(), "sheets".into())
        );
        assert_eq!(sheet_names(Path::new("")), ("sheet".into(), "sheet".into()));
        assert_eq!(
            sheet_names(Path::new("/")),
            ("sheet".into(), "sheet".into())
        );
    }
}
