//! The two real sheets, once a folder holding them is named: what the slicer has to find in them.
//!
//! `SPRITE_SHEET_FIXTURES` names a folder with a file whose name holds "Blue Mary" and one whose name holds
//! "Brodan". They are copyright material and stay out of the repository; without the variable every test here
//! passes without looking.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    SheetImage,
    animation::{self, Animation},
    background::Background,
    document::Document,
    export::{self, ExportOptions, FrameSize, SheetName},
    frame::Frame,
    reel,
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

/// Both sheets write out whole, and no picture that comes back shows an opaque pixel of its key colour.
#[test]
fn the_samples_write_out_with_no_key_colour_left_showing() {
    let Some(brodan) = sheet("Brodan") else {
        return;
    };
    let blue = sheet("Blue Mary").expect("the fixtures come together");
    for (name, image, count) in [("Brodan", brodan, 33), ("Blue Mary", blue, 815)] {
        let background = Background::detect(&image).expect("a background");
        let document = Document::sliced(Arc::new(image), background, SliceParams::default())
            .expect("a document");
        assert_eq!(document.slices.len(), count);

        let dir = std::env::temp_dir().join(format!(
            "sprite-core-sample-{}-{}",
            std::process::id(),
            name.replace(' ', "-")
        ));
        let started = Instant::now();
        let report = export::run(
            &document,
            &dir,
            &ExportOptions::default(),
            SheetName {
                file: "sheet.png",
                stem: name,
            },
        )
        .expect("written out");
        println!(
            "sample: {name}, {:?} to write {count} frames",
            started.elapsed()
        );

        let key = document
            .background
            .key
            .expect("the samples have a key colour");
        for (index, path) in report.frames.iter().enumerate() {
            let written = SheetImage::load(path.as_ref().expect("a frame")).expect("a PNG");
            assert_eq!(
                (written.w, written.h),
                (document.slices[index].rect.w, document.slices[index].rect.h),
                "{name}, frame {index}"
            );
            for (at, pixel) in written.bgra.chunks_exact(4).enumerate() {
                assert!(
                    pixel[3] == 0 || pixel[..3] != key.0[..3],
                    "{name}, frame {index} shows its key colour at pixel {at}"
                );
            }
        }

        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&report.index).expect("the index reads"))
                .expect("JSON");
        assert_eq!(
            json["size"],
            serde_json::json!([document.source.w, document.source.h])
        );
        assert_eq!(json["slices"].as_array().map(Vec::len), Some(count));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Frames of the real sheets save as they show and read back the same: one made of a slice, one of the whole sheet.
#[test]
fn the_samples_frames_save_as_they_show() {
    let Some(brodan) = sheet("Brodan") else {
        return;
    };
    let blue = sheet("Blue Mary").expect("the fixtures come together");
    for (name, image) in [("Brodan", brodan), ("Blue Mary", blue)] {
        let background = Background::detect(&image).expect("a background");
        let mut document =
            Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document");
        document.checkpoint();
        let of_slice = document.frame_from_slice(0, "of a slice".into()).expect("a frame");
        document.add_frame(of_slice);
        document.checkpoint();
        document.add_frame(document.frame_from_sheet("of the sheet".into()).expect("a frame"));

        let dir = std::env::temp_dir().join(format!(
            "sprite-core-sample-frames-{}-{}",
            std::process::id(),
            name.replace(' ', "-")
        ));
        let started = Instant::now();
        let report = export::write_frames(&export::FramePlan::of(&document), &dir, FrameSize::Keep)
            .expect("written out");
        println!(
            "sample: {name}, {:?} to save a frame of a slice and one of the whole sheet, {} x {}",
            started.elapsed(),
            document.frames[1].w,
            document.frames[1].h
        );
        assert_eq!(report.frames.len(), 2);
        for (index, path) in report.frames.iter().enumerate() {
            let back = Frame::load(path.as_ref().expect("a frame")).expect("a PNG");
            assert_eq!(
                back.picture().bgra,
                document.frames[index].picture().bgra,
                "{name}, frame {index}"
            );
        }

        // The frame of the first slice is what export gives for it, and it is the first frame export writes.
        let exports = std::env::temp_dir().join(format!(
            "sprite-core-sample-slices-{}-{}",
            std::process::id(),
            name.replace(' ', "-")
        ));
        let written = export::run(
            &document,
            &exports,
            &ExportOptions::default(),
            SheetName {
                file: "sheet.png",
                stem: name,
            },
        )
        .expect("written out");
        assert_eq!(
            std::fs::read(written.frames[0].as_ref().expect("a frame")).expect("bytes"),
            std::fs::read(report.frames[0].as_ref().expect("a frame")).expect("bytes"),
            "{name}: the frame of a slice and the slice's picture are one"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&exports);
    }
}

/// The walk among the first slices of Blue Mary writes as a GIF and as a strip, which read back as they were
/// written: a frame for each moment, each for its time, on the stage.
#[test]
fn the_sample_walk_writes_as_a_gif_and_a_strip() {
    let Some(blue) = sheet("Blue Mary") else {
        return;
    };
    let background = Background::detect(&blue).expect("a background");
    let mut document =
        Document::sliced(Arc::new(blue), background, SliceParams::default()).expect("a document");
    // The first thirteen slices: a stand, and the walk after it.
    let stem = "Blue Mary";
    let mut frames = Vec::new();
    for index in 0..13 {
        let name = export::name_of(&document.slices, index, export::DEFAULT_TEMPLATE, stem)
            .expect("a name");
        let frame = document
            .frame_from_slice(index, name)
            .expect("a frame");
        frames.push(document.add_frame(frame));
    }
    document.checkpoint();
    let at = document
        .add_animation(
            Animation::new("Blue Mary walk", frames, animation::DEFAULT_MS)
                .expect("an animation"),
        )
        .expect("an animation");

    let started = Instant::now();
    let reel = reel::Reel::of(&document, at).expect("a reel");
    let taken = started.elapsed();
    let dir = std::env::temp_dir().join(format!("sprite-core-sample-walk-{}", std::process::id()));
    let gif = dir.join("walk.gif");
    reel::write_gif(&reel, &gif).expect("written");
    let strip = reel::write_strip(&reel, &dir).expect("written");
    let (w, h) = (reel.moments[0].picture.w, reel.moments[0].picture.h);
    println!(
        "sample: Blue Mary, {taken:?} to take the reel, {:?} to write {} moments as a GIF and a strip, {w} x {h} each, {} bytes of GIF",
        started.elapsed() - taken,
        reel.len(),
        std::fs::metadata(&gif).expect("the file").len()
    );

    let back = reel::read(&gif).expect("read back");
    assert_eq!(back.ms, vec![animation::DEFAULT_MS; 13]);
    assert_eq!(back.size, (80, 112), "the widest and the tallest of the frames");
    assert!(back.repeat);
    let strip = SheetImage::load(&strip.png).expect("a PNG");
    assert_eq!((strip.w, strip.h), (80 * 13, 112));
    let _ = std::fs::remove_dir_all(&dir);
}
