//! The `slice` subcommand, run as a program: with no window and no display.

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use sprite_core::{
    Background, Document, ExportOptions, FrameSize, SheetImage, SliceParams,
    colour::Colour,
    export,
    pack,
    palette::Source,
    project,
    rect::Rect,
};

/// The program under test, as cargo built it.
const PROGRAM: &str = env!("CARGO_BIN_EXE_sprite-editor");

/// The paper of the test sheet.
const PAPER: Colour = Colour::rgb(0x66, 0xFF, 0x66);
/// The colour of its frames.
const KEY: Colour = Colour::rgb(0xFF, 0x00, 0xFF);
/// The colour of the sprites in them.
const INK: Colour = Colour::rgb(0x20, 0x40, 0x80);

/// The frames of the test sheet.
const FRAMES: [Rect; 3] = [
    Rect::new(3, 3, 10, 8),
    Rect::new(16, 3, 10, 8),
    Rect::new(29, 3, 10, 8),
];

/// A path for a scratch file; each call gives a new one.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "sprite-editor-cli-{}-{n}-{name}",
        std::process::id()
    ))
}

/// An empty folder nothing else uses.
fn folder(name: &str) -> PathBuf {
    let dir = scratch(name);
    std::fs::create_dir_all(&dir).expect("make a folder");
    dir
}

/// `image` written to a PNG called `name` in a folder of its own; its path.
fn png_file(image: &SheetImage, name: &str) -> PathBuf {
    let path = folder(name).join(name);
    let png = image::RgbaImage::from_fn(image.w as u32, image.h as u32, |x, y| {
        let at = ((y as i32 * image.w + x as i32) * 4) as usize;
        image::Rgba([image.bgra[at + 2], image.bgra[at + 1], image.bgra[at], 255])
    });
    png.save(&path).expect("write a PNG");
    path
}

/// `sheet()` written to a PNG called `hero.png`.
fn sheet_file() -> PathBuf {
    png_file(&sheet(), "hero.png")
}

/// Paints `rect` of `image` with `colour`.
fn paint(image: &mut SheetImage, rect: Rect, colour: Colour) {
    for y in rect.y..rect.bottom() {
        for x in rect.x..rect.right() {
            let at = ((y * image.w + x) * 4) as usize;
            image.bgra[at..at + 4].copy_from_slice(&colour.0);
        }
    }
}

/// The test sheet: three frames of key colour on paper, a blob of ink in each.
fn sheet() -> SheetImage {
    let mut image = SheetImage::new(50, 20);
    paint(&mut image, Rect::new(0, 0, 50, 20), PAPER);
    for at in FRAMES {
        paint(&mut image, at, KEY);
        paint(&mut image, Rect::new(at.x + 2, at.y + 2, 4, 4), INK);
    }
    image
}

/// Runs the program with these arguments.
fn program(words: &[&str]) -> Output {
    Command::new(PROGRAM)
        .args(words)
        .output()
        .expect("the program runs")
}

/// What the program said on its way out.
fn said(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The names of the files in `dir`, sorted.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("a folder")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The bytes of every file in `dir`, by name.
fn bytes(dir: &Path) -> Vec<(String, Vec<u8>)> {
    files(dir)
        .into_iter()
        .map(|name| {
            let bytes = std::fs::read(dir.join(&name)).expect("read a file");
            (name, bytes)
        })
        .collect()
}

/// Cuts `sheet` into a fresh folder with these extra arguments; the folder and what the program said.
fn cut(sheet: &Path, extra: &[&str]) -> (PathBuf, String) {
    let out = folder("frames");
    let mut words = vec![
        "slice",
        sheet.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ];
    words.extend(extra.iter().copied());
    let output = program(&words);
    assert!(output.status.success(), "{}", said(&output));
    (out, said(&output))
}

/// Lays the frames of `from` into a fresh folder with these extra arguments; the folder and what the program
/// said.
fn lay(from: &Path, extra: &[&str]) -> (PathBuf, String) {
    let out = folder("atlas");
    let mut words = vec!["pack", from.to_str().unwrap(), "--out", out.to_str().unwrap()];
    words.extend(extra.iter().copied());
    let output = program(&words);
    assert!(output.status.success(), "{}", said(&output));
    (out, said(&output))
}

/// The test sheet as the editor cuts it on opening, with a frame of each slice named as an export names it.
fn cut_up(sheet: &SheetImage) -> Document {
    let background = Background::detect(sheet).expect("a background");
    let mut document =
        Document::sliced(Arc::new(sheet.clone()), background, SliceParams::default())
            .expect("a document");
    for index in 0..document.slices.len() {
        let named = export::name_of(&document.slices, index, "{stem}_{index:04}", "hero")
            .expect("a name");
        let frame = document
            .frame_from_slice(index, named)
            .expect("a frame");
        document.add_frame(frame);
    }
    document
}

/// What the same frames write through the core alone: an atlas `width` wide, each frame whole or cut to what it
/// shows.
fn core_atlas(width: i32, trim: bool) -> Vec<(String, Vec<u8>)> {
    let document = cut_up(&sheet());
    let plan = pack::Plan::of(
        &document,
        "hero",
        width,
        if trim { FrameSize::Trim } else { FrameSize::Keep },
    )
    .expect("a plan");
    let dir = folder("core");
    pack::write(&plan, &dir).expect("written out");
    let written = bytes(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    written
}

#[test]
fn pack_lays_the_frames_of_a_sheet_in_an_atlas_with_no_window() {
    let sheet = sheet_file();
    let (out, said) = lay(&sheet, &["--width", "300"]);
    assert_eq!(files(&out), ["hero atlas.json", "hero atlas.png"]);
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("hero atlas.json")).expect("read")).expect("JSON");
    assert_eq!(json["image"], "hero atlas.png");
    // Three frames of 10 x 8 in a row along the top of an atlas 300 wide.
    assert_eq!(json["size"], serde_json::json!([300, 8]));
    let frames = json["frames"].as_array().expect("the frames");
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0], serde_json::json!({
        "name": "hero_0001", "x": 0, "y": 0, "w": 10, "h": 8, "source": [10, 8], "offset": [0, 0]
    }));
    assert_eq!((frames[1]["x"].as_i64(), frames[2]["x"].as_i64()), (Some(10), Some(20)));
    assert!(said.contains("3 frames packed into a 300 x 8 atlas"), "{said}");
    assert!(said.contains("hero atlas.json"), "{said}");
    let atlas = SheetImage::load(&out.join("hero atlas.png")).expect("the atlas");
    assert_eq!((atlas.w, atlas.h), (300, 8));
    // Read back by the file beside it, the frames are those of the sheet.
    let index = pack::read(&std::fs::read(out.join("hero atlas.json")).expect("read")).expect("the index");
    let back = pack::cut(&atlas, &index).expect("cut back");
    let document = cut_up(&SheetImage::load(&sheet).expect("the sheet"));
    for (back, frame) in back.iter().zip(&document.frames) {
        assert_eq!(back, &frame.picture());
    }
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
}

#[test]
fn the_command_line_packs_what_the_core_packs() {
    let sheet = sheet_file();
    let cases: [(&[&str], i32, bool); 4] = [
        (&[], 1024, false),
        (&["--width", "12"], 12, false),
        (&["--trim"], 1024, true),
        (&["--width", "12", "--trim"], 12, true),
    ];
    for (extra, width, trim) in cases {
        let (out, _) = lay(&sheet, extra);
        assert_eq!(bytes(&out), core_atlas(width, trim), "{extra:?}");
        let _ = std::fs::remove_dir_all(&out);
    }
    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
}

#[test]
fn a_project_is_packed_by_the_frames_it_holds_and_named_by_its_sheet() {
    let sheet = sheet_file();
    let mut document = cut_up(&SheetImage::load(&sheet).expect("the sheet"));
    // The first frame painted on, as a frame of a project may be: the atlas holds what it holds.
    document.line(0, (0, 0), (9, 7), Colour::rgb(0xFF, 0x00, 0x00), None);
    let kept = folder("kept").join("my work.sprite");
    project::write(
        &project::Plan::of(
            &document,
            export::SheetName {
                file: "hero.png",
                stem: "hero",
            },
            &ExportOptions::default(),
        ),
        &kept,
    )
    .expect("kept");
    let (out, said) = lay(&kept, &["--width", "20"]);
    // Named by the sheet inside the project, not by the project's own name.
    assert_eq!(files(&out), ["hero atlas.json", "hero atlas.png"]);
    // Three frames of 10 x 8, two to a row of a 20-wide atlas: two rows.
    assert!(said.contains("3 frames packed into a 20 x 16 atlas"), "{said}");
    let atlas = SheetImage::load(&out.join("hero atlas.png")).expect("the atlas");
    let index = pack::read(&std::fs::read(out.join("hero atlas.json")).expect("read")).expect("the index");
    for (back, frame) in pack::cut(&atlas, &index)
        .expect("cut back")
        .iter()
        .zip(&document.frames)
    {
        assert_eq!(back, &frame.picture(), "{}", frame.name);
    }
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(kept.parent().unwrap());
    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
}

#[test]
fn packing_what_cannot_be_read_says_why_and_fails() {
    let out = folder("nowhere");
    let absent = scratch("absent.png");
    let missing = program(&["pack", absent.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(said(&missing).contains("could not open"), "{}", said(&missing));
    // A file that is neither a picture nor a project.
    let odd = folder("odd").join("odd.sprite");
    std::fs::write(&odd, b"neither a picture nor a project").expect("write");
    let refused = program(&["pack", odd.to_str().unwrap(), "--out", out.to_str().unwrap()]);
    assert_eq!(refused.status.code(), Some(1));
    for words in [
        vec!["pack"],
        vec!["pack", "a.png"],
        vec!["pack", "a.png", "--out"],
        vec!["pack", "a.png", "--out", "frames", "--nonsense"],
        vec!["pack", "a.png", "--out", "frames", "--width", "0"],
    ] {
        let refused = program(&words);
        assert_eq!(refused.status.code(), Some(2), "{words:?}");
        assert!(
            said(&refused).contains("Usage: sprite-editor pack"),
            "{words:?}: {}",
            said(&refused)
        );
    }
    // Nothing was written anywhere.
    assert!(std::fs::read_dir(&out).expect("a folder").next().is_none());
}

/// The frames the command line packs from the sample sheet, as an atlas 1024 wide.
#[test]
fn on_the_sample_sheet_the_command_line_packs_every_frame() {
    let Some(blue) = fixture("Blue Mary") else {
        return;
    };
    let (out, said) = lay(&blue, &["--width", "1024"]);
    assert!(
        said.contains("815 frames packed into a 1024 x 5072 atlas"),
        "{said}"
    );
    let (png, json) = (
        files(&out)
            .iter()
            .find(|name| name.ends_with("atlas.png"))
            .expect("the atlas")
            .clone(),
        files(&out)
            .iter()
            .find(|name| name.ends_with("atlas.json"))
            .expect("the file beside it")
            .clone(),
    );
    let atlas = SheetImage::load(&out.join(&png)).expect("the atlas");
    assert_eq!((atlas.w, atlas.h), (1024, 5072));
    let index = pack::read(&std::fs::read(out.join(&json)).expect("read")).expect("the index");
    assert_eq!(index.frames.len(), 815);
    assert_eq!(index.image, png);
    let _ = std::fs::remove_dir_all(&out);
}

/// What the same cut writes through the core alone, with the sheet's palette kept to `colours` when that is asked.
fn core_bytes(options: ExportOptions, colours: Option<usize>) -> Vec<(String, Vec<u8>)> {
    let image = sheet();
    let background = Background::detect(&image).expect("a background");
    let mut document =
        Document::sliced(Arc::new(image), background, SliceParams::default()).expect("a document");
    if let Some(colours) = colours {
        document.extract_palette(Source::Sheet, colours);
        assert!(document.set_indexed(true));
    }
    let dir = folder("core");
    export::run(
        &document,
        &dir,
        &options,
        export::SheetName {
            file: "hero.png",
            stem: "hero",
        },
    )
    .expect("written out");
    let written = bytes(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    written
}

/// How many colours an indexed PNG's palette holds, by the core's reading of the file; `None` when it is not one.
fn palette_of(path: &Path) -> Option<usize> {
    let png = export::read_indexed(&std::fs::read(path).expect("a PNG's bytes")).expect("a PNG")?;
    // The colour for the pixels that show nothing is none of the palette's.
    Some(png.entries.len() - usize::from(png.clear.is_some()))
}

#[test]
fn slice_writes_a_png_a_frame_and_an_index_with_no_window() {
    let sheet = sheet_file();
    let (out, said) = cut(&sheet, &[]);

    assert_eq!(
        files(&out),
        [
            "hero.json",
            "hero_0001.png",
            "hero_0002.png",
            "hero_0003.png"
        ]
    );
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(out.join("hero.json")).expect("read")).expect("JSON");
    assert_eq!(json["image"], "hero.png");
    assert_eq!(json["size"], serde_json::json!([50, 20]));
    assert_eq!(json["slices"].as_array().map(Vec::len), Some(3));
    assert!(said.contains("3 frames written to"), "{said}");

    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn the_command_line_and_the_core_write_the_same_bytes() {
    let sheet = sheet_file();
    let cases: [(&[&str], ExportOptions, Option<usize>); 5] = [
        (&[], ExportOptions::default(), None),
        (
            &["--trim"],
            ExportOptions {
                size: FrameSize::Trim,
                ..ExportOptions::default()
            },
            None,
        ),
        (
            &["--name", "{stem}_{index:03}"],
            ExportOptions {
                template: "{stem}_{index:03}".to_string(),
                ..ExportOptions::default()
            },
            None,
        ),
        (&["--colours", "2"], ExportOptions::default(), Some(2)),
        (
            &["--colours", "2", "--trim"],
            ExportOptions {
                size: FrameSize::Trim,
                ..ExportOptions::default()
            },
            Some(2),
        ),
    ];
    for (extra, options, colours) in cases {
        let (out, _) = cut(&sheet, extra);
        assert_eq!(bytes(&out), core_bytes(options, colours), "{extra:?}");
        let _ = std::fs::remove_dir_all(&out);
    }
    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
}

/// Each picture written under `out` is an indexed PNG whose palette holds `colours` colours at most, and no
/// picture shows a colour outside its palette once read back.
fn held_to_a_palette(out: &Path, colours: usize) -> usize {
    let mut pictures = 0;
    for name in files(out) {
        if !name.ends_with(".png") {
            continue;
        }
        pictures += 1;
        let path = out.join(&name);
        let kept = palette_of(&path).expect("an indexed PNG");
        assert!(kept <= colours, "{name}: {kept} colours");
        // Read back, the picture shows as many colours as the palette has, and those that show nothing are
        // transparent.
        let shown = SheetImage::load(&path).expect("a PNG");
        let mut distinct: Vec<[u8; 3]> = Vec::new();
        for pixel in shown.bgra.chunks_exact(4) {
            if pixel[3] != 0 {
                assert_eq!(pixel[3], 255, "{name}: what shows, shows whole");
                let colour = [pixel[2], pixel[1], pixel[0]];
                if !distinct.contains(&colour) {
                    distinct.push(colour);
                }
            }
        }
        assert!(distinct.len() <= colours, "{name}: {} colours read back", distinct.len());
    }
    pictures
}

#[test]
fn the_colours_asked_for_are_what_the_pictures_are_written_by() {
    let sheet = sheet_file();
    // The test sheet shows the ink alone, so one colour is kept of the two asked for.
    let (out, said) = cut(&sheet, &["--colours", "2"]);
    assert_eq!(held_to_a_palette(&out, 2), 3);
    assert!(said.contains("3 frames written to"), "{said}");
    assert!(said.contains(", in 1 colour;"), "{said}");
    let _ = std::fs::remove_dir_all(&out);

    // Asked for none, the pictures are in true colours.
    let (out, _) = cut(&sheet, &[]);
    for name in files(&out).into_iter().filter(|name| name.ends_with(".png")) {
        assert!(
            palette_of(&out.join(&name)).is_none(),
            "{name}: not indexed"
        );
    }
    let _ = std::fs::remove_dir_all(&out);
    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
}

#[test]
fn the_minimum_area_reaches_the_cut() {
    // A speck of three pixels of ink beside the frames: too small to be a frame by default.
    let mut specked = sheet();
    paint(&mut specked, Rect::new(44, 4, 2, 1), INK);
    paint(&mut specked, Rect::new(44, 5, 1, 1), INK);
    let sheet = png_file(&specked, "specked.png");

    let (out, said) = cut(&sheet, &[]);
    assert_eq!(files(&out).len(), 4, "three frames and the index");
    assert!(said.contains("1 regions too small left out"), "{said}");
    let _ = std::fs::remove_dir_all(&out);

    let (out, said) = cut(&sheet, &["--min-area", "3"]);
    assert_eq!(files(&out).len(), 5, "the speck is a frame now");
    assert!(said.contains("4 frames written to"), "{said}");

    let _ = std::fs::remove_dir_all(sheet.parent().unwrap());
    let _ = std::fs::remove_dir_all(&out);
}

#[test]
fn what_cannot_be_cut_says_why_and_fails() {
    let out = scratch("nowhere");
    let absent = scratch("absent.png");
    let missing = program(&[
        "slice",
        absent.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        said(&missing).contains("could not read the sheet"),
        "{}",
        said(&missing)
    );

    for words in [
        vec!["slice"],
        vec!["slice", "a.png"],
        vec!["slice", "a.png", "--out"],
        vec!["slice", "a.png", "--out", "frames", "--nonsense"],
        vec!["slice", "a.png", "--out", "frames", "--name", "{nope}"],
    ] {
        let refused = program(&words);
        assert_eq!(refused.status.code(), Some(2), "{words:?}");
        assert!(
            said(&refused).contains("Usage: sprite-editor slice"),
            "{words:?}: {}",
            said(&refused)
        );
    }
}

/// The sample sheets, once `SPRITE_SHEET_FIXTURES` names the folder holding them: the first whose file name
/// holds `part`. The samples are copyright material and stay out of the repository.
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

#[test]
fn on_the_sample_sheets_the_command_line_writes_what_the_core_writes() {
    let Some(brodan) = fixture("Brodan") else {
        return;
    };
    let blue = fixture("Blue Mary").expect("the fixtures come together");
    for (sheet, default) in [(brodan, 33usize), (blue, 815)] {
        for extra in [
            &[][..],
            &["--min-area", "32"][..],
            &["--trim"][..],
            &["--colours", "16"][..],
            &["--colours", "16", "--trim"][..],
        ] {
            let out = folder("frames");
            let mut words = vec!["slice", sheet.to_str().unwrap(), "--out", out.to_str().unwrap()];
            words.extend(extra.iter().copied());
            let output = program(&words);
            assert!(output.status.success(), "{}", said(&output));
            let written = bytes(&out);
            if extra.is_empty() {
                assert_eq!(
                    written.iter().filter(|(name, _)| name.ends_with(".png")).count(),
                    default,
                    "{}",
                    sheet.display()
                );
            }
            // Held to sixteen colours where they were asked for: every picture is an indexed PNG whose palette
            // holds no more, read back by the core. Cut to what each holds, a slice that holds nothing is no
            // picture.
            if extra.contains(&"--colours") {
                let pictures = held_to_a_palette(&out, 16);
                if extra.contains(&"--trim") {
                    assert!(pictures > 0 && pictures <= default, "{}", sheet.display());
                } else {
                    assert_eq!(pictures, default, "{}", sheet.display());
                }
            }

            // The same cut through the core alone.
            let image = SheetImage::load(&sheet).expect("the fixture reads");
            let background = Background::detect(&image).expect("a background");
            let min_area = if extra.contains(&"--min-area") { 32 } else { 64 };
            let mut document = Document::sliced(
                Arc::new(image),
                Background {
                    tolerance: 0,
                    ..background
                },
                SliceParams {
                    min_area,
                    ..SliceParams::default()
                },
            )
            .expect("a document");
            if extra.contains(&"--colours") {
                document.extract_palette(Source::Sheet, 16);
                assert!(document.set_indexed(true));
            }
            let core = folder("core");
            let options = ExportOptions {
                size: if extra.contains(&"--trim") {
                    FrameSize::Trim
                } else {
                    FrameSize::Keep
                },
                ..ExportOptions::default()
            };
            let (file, stem) = sheet_names(&sheet);
            export::run(
                &document,
                &core,
                &options,
                export::SheetName {
                    file: &file,
                    stem: &stem,
                },
            )
            .expect("written out");
            assert_eq!(
                written,
                bytes(&core),
                "{} {extra:?}: the same bytes",
                sheet.display()
            );
            let _ = std::fs::remove_dir_all(&out);
            let _ = std::fs::remove_dir_all(&core);
        }
    }
}

/// The sheet's file name, and the same without its extension.
fn sheet_names(sheet: &Path) -> (String, String) {
    (
        sheet.file_name().and_then(|name| name.to_str()).unwrap_or("sheet").to_string(),
        sheet.file_stem().and_then(|stem| stem.to_str()).unwrap_or("sheet").to_string(),
    )
}

