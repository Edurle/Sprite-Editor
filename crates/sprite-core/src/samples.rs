//! The two real sheets, once a folder holding them is named: what the slicer has to find in them.
//!
//! `SPRITE_SHEET_FIXTURES` names a folder with a file whose name holds "Blue Mary" and one whose name holds
//! "Brodan". They are copyright material and stay out of the repository; without the variable every test here
//! passes without looking.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use super::{
    SheetImage,
    background::Background,
    slicer::{self, SliceParams, SliceRun},
};

/// Where a sheet of the fixtures is, when there is one with `part` in its file name.
fn fixture(part: &str) -> Option<PathBuf> {
    let dir = std::env::var_os("SPRITE_SHEET_FIXTURES")?;
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    paths.sort();
    paths.into_iter().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().contains(part))
    })
}

/// The fixture with `part` in its file name.
fn sheet(part: &str) -> Option<SheetImage> {
    let path = fixture(part)?;
    println!("sample: {}", path.display());
    Some(SheetImage::load(&path).expect("the fixture reads"))
}

/// How long each stage took with the default settings.
struct Timed {
    detected: Duration,
    sliced: Duration,
    run: SliceRun,
}

fn time(image: &SheetImage, params: &SliceParams) -> Timed {
    let started = Instant::now();
    let background = Background::detect(image).expect("a background");
    let detected = started.elapsed();
    let started = Instant::now();
    let run = slicer::run(image, &background, params).expect("sliced");
    let sliced = started.elapsed();
    Timed {
        detected,
        sliced,
        run,
    }
}

#[test]
fn brodan_slices_into_33() {
    let Some(image) = sheet("Brodan") else {
        return;
    };
    let Timed {
        detected,
        sliced,
        run,
    } = time(&image, &SliceParams::default());
    println!("sample: Brodan, {detected:?} to read the background, {sliced:?} to slice");

    assert_eq!((image.w, image.h), (888, 1248));
    assert_eq!(run.slices.len(), 33, "slices");
    assert_eq!(run.ignored.len(), 12, "specks too small to be frames");
    assert!(
        run.slices
            .iter()
            .all(|slice| slice.rect == slice.rect.clip_to(image.rect()))
    );

    // Thirty-one frames of one size, and two that an effect stretched downwards.
    let mut sizes: Vec<(i32, i32)> = run
        .slices
        .iter()
        .map(|slice| (slice.rect.w, slice.rect.h))
        .collect();
    sizes.sort_unstable();
    let mut expected = vec![(168, 104); 31];
    expected.extend([(168, 116), (168, 117)]);
    expected.sort_unstable();
    assert_eq!(sizes, expected);
}

#[test]
fn blue_mary_slices_into_815_whether_or_not_enclosed_lines_cut() {
    let Some(image) = sheet("Blue Mary") else {
        return;
    };
    assert_eq!((image.w, image.h), (1920, 3775));

    for split_inner_lines in [true, false] {
        let Timed {
            detected,
            sliced,
            run,
        } = time(
            &image,
            &SliceParams {
                split_inner_lines,
                ..SliceParams::default()
            },
        );
        println!(
            "sample: Blue Mary, enclosed lines cut {split_inner_lines}: {detected:?} to read the background, {sliced:?} to slice"
        );
        assert_eq!(
            run.slices.len(),
            815,
            "slices with enclosed lines cut set to {split_inner_lines}"
        );
        assert_eq!(run.ignored.len(), 23, "fragments too small to be frames");
        // The budget for seeing a change of settings. A debug build is not held to it.
        if !cfg!(debug_assertions) {
            assert!(
                sliced < Duration::from_millis(300),
                "slicing took {sliced:?}"
            );
        }
    }
}
