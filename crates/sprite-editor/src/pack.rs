//! The `pack` subcommand: lay the frames of a sheet or of a project in one atlas, with no window.

use std::{
    path::PathBuf,
    time::Instant,
};

use anyhow::Result;
use sprite_core::{
    Background, DEFAULT_TEMPLATE, Document, FrameSize, SliceParams, export,
};

use crate::{
    app::Loaded,
    args::PackArgs,
    slice::sheet_names,
};

/// What packing came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packed {
    /// The folder written to.
    pub out: PathBuf,
    /// The atlas.
    pub png: PathBuf,
    /// The file beside it saying where each frame lies.
    pub json: PathBuf,
    /// How many frames there are.
    pub frames: usize,
    /// How many of them show nothing, were cut to what they show, and so took no room.
    pub blank: usize,
    /// How large the atlas is.
    pub size: (i32, i32),
    /// How full the atlas is, in per cent.
    pub full: u32,
}

/// Lays the frames of what `args` names and writes the atlas into `args.out`.
///
/// A sheet is cut as the editor cuts one on opening, and each slice is made a frame, named as an export names
/// it. A project brings the frames it holds, and goes by the name of the sheet in it. The atlas is written by
/// the function the window's button writes by, so both give the same bytes.
pub fn run(args: &PackArgs) -> Result<Packed> {
    let (document, stem) = match crate::app::load(&args.from)? {
        Loaded::Sheet(source) => {
            let (_, stem) = sheet_names(&args.from);
            let found = Background::detect(&source)?;
            let mut document = Document::sliced(source, found, SliceParams::default())?;
            for index in 0..document.slices.len() {
                let named = export::name_of(&document.slices, index, DEFAULT_TEMPLATE, &stem)?;
                let frame = document.frame_from_slice(index, named)?;
                document.add_frame(frame);
            }
            (document, stem)
        }
        Loaded::Project(opened) => (opened.document, opened.sheet.1),
    };
    let size = if args.trim {
        FrameSize::Trim
    } else {
        FrameSize::Keep
    };
    let plan = sprite_core::pack::Plan::of(&document, &stem, args.width as i32, size)?;
    let blank = plan
        .frames()
        .iter()
        .filter(|placed| placed.rect.is_none())
        .count();
    let (frames, atlas, full) = (plan.len(), plan.size(), plan.full());
    let written = sprite_core::pack::write(&plan, &args.out)?;
    Ok(Packed {
        out: args.out.clone(),
        png: written.png,
        json: written.json,
        frames,
        blank,
        size: atlas,
        full,
    })
}

/// Says what `run` came to, on the standard output.
pub fn report(packed: &Packed, started: Instant) {
    let mut line = format!(
        "{} frames packed into a {} x {} atlas, {}% full: {}",
        packed.frames,
        packed.size.0,
        packed.size.1,
        packed.full,
        packed.png.display()
    );
    if packed.blank > 0 {
        line.push_str(&format!(
            "; {} of the frames show nothing and took no room",
            packed.blank
        ));
    }
    println!(
        "{line}; the file beside it {} in {} ms",
        packed.json.display(),
        started.elapsed().as_millis()
    );
}
