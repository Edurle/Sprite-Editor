//! The two real sheets, once a folder holding them is named: what the slicer has to find in them.
//!
//! `SPRITE_SHEET_FIXTURES` names a folder with a file whose name holds "Blue Mary" and one whose name holds
//! "Brodan". They are copyright material and stay out of the repository; without the variable every test here
//! passes without looking.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use super::{
    SheetImage,
    animation::{self, Animation},
    background::Background,
    batch::Batch,
    colour::Colour,
    document::Document,
    export::{self, ExportOptions, FrameSize, SheetName},
    frame::Frame,
    pack,
    palette::{self, Source},
    project,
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

/// How far apart two colours are, each channel from its own, squared.
fn apart(a: [u8; 3], b: [u8; 3]) -> u32 {
    (0..3)
        .map(|channel| (i32::from(a[channel]) - i32::from(b[channel])).pow(2) as u32)
        .sum()
}

/// The palettes of the real sheets hold every colour their slices show and no other; kept to fewer colours they
/// hold that many colours of the sheet, and every other colour has one of them near. Written in the indexed mode,
/// every picture is an indexed PNG that holds no colour the palette does not.
#[test]
fn the_sample_palettes_hold_what_the_slices_show_and_write_indexed() {
    let Some(brodan) = sheet("Brodan") else {
        return;
    };
    let blue = sheet("Blue Mary").expect("the fixtures come together");
    for (name, image, count) in [("Brodan", brodan, 33), ("Blue Mary", blue, 815)] {
        let background = Background::detect(&image).expect("a background");
        let mut document =
            Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document");
        assert_eq!(document.slices.len(), count);

        // What export shows of every slice, counted by hand: each colour, and how many pixels show it.
        let mut times: HashMap<[u8; 3], usize> = HashMap::new();
        for index in 0..count {
            let shown = export::picture(&document.source, &document.background, document.slices[index].rect, document.key_box(index));
            for pixel in shown.bgra.chunks_exact(4).filter(|pixel| pixel[3] != 0) {
                *times.entry([pixel[2], pixel[1], pixel[0]]).or_insert(0) += 1;
            }
        }
        let key = document.background.key.expect("the samples have a key colour");
        assert!(
            !times.contains_key(&[key.0[2], key.0[1], key.0[0]]),
            "{name}: the key colour is shown by no slice"
        );

        // The whole of it: every colour, each found by the palette.
        let started = Instant::now();
        let whole = document.palette_of(Source::Sheet, palette::MOST);
        let taken = started.elapsed();
        assert_eq!(whole.found, times.len(), "{name}");
        assert_eq!(
            whole.colours.iter().map(|colour| [colour.0[2], colour.0[1], colour.0[0]]).collect::<HashSet<_>>(),
            times.keys().copied().collect::<HashSet<_>>(),
            "{name}: every colour the slices show, and no other"
        );
        // The most shown first.
        let most = |a: &crate::Colour, b: &crate::Colour| times[&[a.0[2], a.0[1], a.0[0]]] >= times[&[b.0[2], b.0[1], b.0[0]]];
        assert!(whole.colours.windows(2).all(|pair| most(&pair[0], &pair[1])), "{name}: the most shown first");
        println!(
            "sample: {name}, {} colours among what its slices show, {taken:?} to find them",
            whole.len()
        );

        // Kept to fewer: that many colours of the sheet, and how far the rest lie from the nearest of them.
        for limit in [4usize, 8, 16, 32] {
            if times.len() <= limit {
                continue;
            }
            let kept = document.palette_of(Source::Sheet, limit);
            assert_eq!(kept.len(), limit, "{name}");
            let colours: Vec<[u8; 3]> = kept.colours.iter().map(|colour| [colour.0[2], colour.0[1], colour.0[0]]).collect();
            assert!(colours.iter().all(|colour| times.contains_key(colour)), "{name}: colours of the sheet");
            let (mut squared, mut worst) = (0u64, 0u32);
            for (colour, shown) in &times {
                let nearest = colours.iter().map(|kept| apart(*colour, *kept)).min().expect("a colour kept");
                squared += u64::from(nearest) * *shown as u64;
                worst = worst.max(nearest);
            }
            println!(
                "sample: {name} in {limit} colours: squared error {} a pixel on average, {worst} at worst",
                squared / times.values().sum::<usize>() as u64,
            );
        }

        // Written in the indexed mode by sixteen colours: every picture an indexed PNG, none showing a colour
        // the palette does not.
        let kept = document.extract_palette(Source::Sheet, 16);
        assert!(kept <= 16);
        assert!(document.set_indexed(true));
        let dir = std::env::temp_dir().join(format!(
            "sprite-core-sample-indexed-{}-{}",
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
        assert_eq!(report.frames.iter().flatten().count(), count);
        println!(
            "sample: {name}, {:?} to write {count} pictures in {kept} colours",
            started.elapsed()
        );
        for path in report.frames.iter().flatten() {
            let png = export::read_indexed(&std::fs::read(path).expect("the bytes"))
                .expect("a PNG")
                .expect("indexed");
            assert!(
                png.entries.len() <= kept + 1,
                "{name}, {}: {} colours",
                path.display(),
                png.entries.len()
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// A batch operation on the real sheets' frames, and how long each takes: on a frame of a slice, and on one of the
/// whole sheet, the largest a frame gets here. Each is done to a document of its own, since one that changes
/// nothing is no step to take back.
#[test]
fn the_sample_frames_take_a_batch_operation() {
    let Some(brodan) = sheet("Brodan") else {
        return;
    };
    let blue = sheet("Blue Mary").expect("the fixtures come together");
    let red = Colour::rgb(0xFF, 0x00, 0x00);
    for (name, image) in [("Brodan", brodan), ("Blue Mary", blue)] {
        let background = Background::detect(&image).expect("a background");
        let image = Arc::new(image);
        let paper = background.sheet;
        let batches = [
            (
                "an outline",
                Batch::Outline {
                    colour: red,
                    corners: true,
                },
            ),
            (
                "a speck-clean under two pixels",
                Batch::Despeckle { min: 2 },
            ),
            (
                "a replace of the paper's colour",
                Batch::Replace {
                    from: paper,
                    to: red,
                    tolerance: 0,
                },
            ),
        ];
        for (what, batch) in batches {
            let mut document =
                Document::sliced(image.clone(), background, SliceParams::default())
                    .expect("a document");
            document.checkpoint();
            document.add_frame(document.frame_from_slice(0, "of a slice".into()).expect("a frame"));
            document.checkpoint();
            let whole = document.add_frame(document.frame_from_sheet("of the sheet".into()).expect("a frame"));
            // A debug build is not held to the time, and the whole sheet's frame takes seconds in one: in a
            // release build alone is it done to.
            let frames: Vec<usize> = if cfg!(debug_assertions) {
                vec![0]
            } else {
                vec![0, whole]
            };
            for index in frames {
                document.checkpoint();
                let started = Instant::now();
                let set = document.batch(&[index], &batch, None);
                let took = started.elapsed();
                let frame = &document.frames[index];
                println!(
                    "sample: {name}, {what} on a frame of {} x {}: {set} pixels in {took:?}",
                    frame.w, frame.h
                );
            }
        }
    }
}

/// What a frame shows next to what a picture cut from an atlas shows, pixel for pixel where they show: what
/// shows nothing in the picture keeps no colour, and what shows is as the frame has it.
fn shows_the_same(back: &export::Picture, shown: &export::Picture) -> bool {
    (back.w, back.h) == (shown.w, shown.h)
        && back.bgra.chunks_exact(4).zip(shown.bgra.chunks_exact(4)).all(|(a, b)| {
            a[3] == b[3] && (a[3] == 0 || a == b)
        })
}

/// Each sample's frames, one for each of its slices, with an animation of the first thirteen and the sheet's
/// palette, are kept in a project file and come back from it whole; and Blue Mary's 815 pack into one atlas
/// with a file that cuts them all back as they were. Timed, to be held against a second each.
#[test]
fn the_sample_frames_are_kept_in_a_project_and_pack_into_an_atlas() {
    let Some(brodan) = sheet("Brodan") else {
        return;
    };
    let blue = sheet("Blue Mary").expect("the fixtures come together");
    for (name, image, count) in [("Brodan", brodan, 33), ("Blue Mary", blue, 815)] {
        let background = Background::detect(&image).expect("a background");
        let mut document =
            Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document");
        for index in 0..count {
            let frame = document
                .frame_from_slice(index, format!("{name}_{:04}", index + 1))
                .expect("a frame");
            document.add_frame(frame);
        }
        // A walk of the first thirteen moments, one of them carried from where it would stand; and the palette.
        let mut walk = Animation::new(format!("{name} walk"), 0..13, animation::DEFAULT_MS)
            .expect("an animation");
        walk.moments[3].offset = (4, -8);
        document.add_animation(walk).expect("an animation");
        document.extract_palette(Source::Sheet, palette::MOST);
        let sheet = SheetName {
            file: &format!("{name}.png"),
            stem: name,
        };

        // Kept in a project file and read back: every setting and every pixel as they stood.
        let started = Instant::now();
        let plan = project::Plan::of(&document, sheet, &ExportOptions::default());
        let path = std::env::temp_dir().join(format!(
            "sprite-core-sample-project-{}-{}.sprite",
            std::process::id(),
            name.replace(' ', "-")
        ));
        let bytes = project::write(&plan, &path).expect("written");
        let wrote = started.elapsed();
        let started = Instant::now();
        let opened = project::read(&std::fs::read(&path).expect("the file")).expect("read back");
        let took = started.elapsed();
        assert_eq!(
            project::Plan::of(&opened.document, sheet, &opened.export),
            plan,
            "{name}: every setting and every pixel as they stood"
        );
        println!(
            "sample: {name}, {} slices, {count} frames and an animation of 13 kept in a project of {} KB: {wrote:?} to write, {took:?} to read back",
            document.slices.len(),
            (bytes + 1023) / 1024,
        );
        let _ = std::fs::remove_file(&path);
        if name != "Blue Mary" {
            continue;
        }

        // Packed whole, and packed cut to what each frame shows: the file beside each atlas cuts all 815 back.
        for (size, width, what) in [
            (FrameSize::Keep, pack::WIDTH, "whole"),
            (FrameSize::Trim, 512, "cut to what they show"),
        ] {
            let started = Instant::now();
            let plan = pack::Plan::of(&opened.document, name, width, size).expect("a plan");
            let laid = started.elapsed();
            let dir = std::env::temp_dir().join(format!(
                "sprite-core-sample-pack-{}-{}",
                std::process::id(),
                what.replace(' ', "-")
            ));
            let written = pack::write(&plan, &dir).expect("written");
            let wrote = started.elapsed() - laid;
            let atlas = SheetImage::load(&written.png).expect("the atlas");
            let index = pack::read(&std::fs::read(&written.json).expect("the file")).expect("the index");
            let cut = pack::cut(&atlas, &index).expect("cut back");
            let took = started.elapsed() - laid - wrote;
            assert_eq!(plan.len(), 815);
            assert_eq!(cut.len(), 815);
            for (at, (back, frame)) in cut.iter().zip(&opened.document.frames).enumerate() {
                let shown = frame.picture();
                if size == FrameSize::Keep {
                    assert_eq!(back, &shown, "{what}: frame {at}, byte for byte");
                } else {
                    assert!(shows_the_same(back, &shown), "{what}: frame {at}");
                }
            }
            let (w, h) = plan.size();
            println!(
                "sample: Blue Mary, 815 frames {what} in an atlas {w} x {h}, {}% full: {laid:?} to lay out, {wrote:?} to write {} KB of PNG and {} KB of JSON, {took:?} to read back and cut apart",
                plan.full(),
                std::fs::metadata(&written.png).expect("the PNG").len() / 1024,
                std::fs::metadata(&written.json).expect("the JSON").len() / 1024,
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
