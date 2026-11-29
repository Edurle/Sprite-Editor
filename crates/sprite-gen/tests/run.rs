//! A generation run against the fake sd-cli. Each test starts it through a link whose name says what it does,
//! so that the tests, on parallel threads, set nothing that one would leak into another.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use sprite_core::SheetImage;
use sprite_gen::{Cancel, Event, Kind, Models, Outcome, PINNED, Request, Seed, Stage, run, run_with, version};

/// The fake as cargo built it.
const FAKE: &str = env!("CARGO_BIN_EXE_sd-cli-fake");

/// A path under the temporary folder; each call gives a new one.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("sprite-gen-{}-{n}-{name}", std::process::id()))
}

/// An empty folder nothing else uses, and nothing was left in.
fn folder(name: &str) -> PathBuf {
    let dir = scratch(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("make a folder");
    dir
}

/// The fake linked into `dir` under a name holding `word`, which is what makes it do what the word says: the path
/// a run is given.
fn fake(dir: &Path, word: &str) -> PathBuf {
    let path = dir.join(format!("{word}-sd-cli"));
    std::os::unix::fs::symlink(FAKE, &path).expect("link the fake");
    path
}

/// The models of a run. The fake reads none of them.
fn models() -> Models {
    Models {
        kind: Kind::Diffusion,
        diffusion: "/models/fake.gguf".into(),
        vae: None,
        text: Vec::new(),
        vision: None,
    }
}

/// A picture `w x h` of one colour, to be shown to sd-cli.
fn flat(w: i32, h: i32) -> SheetImage {
    let mut image = SheetImage::new(w, h);
    for pixel in image.bgra.chunks_exact_mut(4) {
        pixel.copy_from_slice(&[10, 20, 30, 255]);
    }
    image
}

/// The folders of the generations left in `root`.
fn generations(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .expect("the root is there")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("gen-"))
        })
        .collect()
}

/// Runs the fake at `cli` for `request`, with every event it hands on the way.
fn generate(cli: &Path, request: &Request, root: &Path) -> Result<(Outcome, Vec<Event>)> {
    let me = thread::current().id();
    let mut events = Vec::new();
    let outcome = run(
        cli,
        request,
        &models(),
        root,
        &mut |event| {
            assert_eq!(thread::current().id(), me, "the sink is called by the thread that runs");
            events.push(event);
        },
        Cancel::default(),
    )?;
    Ok((outcome, events))
}

/// Among `events`, the steps: how many are done, of how many.
fn steps(events: &[Event]) -> Vec<(u32, u32)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Step { done, total, .. } => Some((*done, *total)),
            _ => None,
        })
        .collect()
}

/// Among `events`, the stages sd-cli was found in, in their order.
fn stages(events: &[Event]) -> Vec<Stage> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Stage(stage) => Some(*stage),
            _ => None,
        })
        .collect()
}

#[test]
fn a_normal_run_ends_done_with_its_pictures_and_takes_its_folder_with_it() {
    let root = folder("normal");
    let cli = fake(&root, "normal");
    let request = Request {
        size: (64, 32),
        count: 2,
        seed: Seed::Fixed(0x01_02_03),
        ..Request::default()
    };
    let (outcome, events) = generate(&cli, &request, &root).expect("the run");
    let Outcome::Done {
        pictures,
        family,
        seconds,
    } = outcome
    else {
        panic!("done, not {outcome:?}");
    };

    assert_eq!(pictures.len(), 2);
    for (at, picture) in pictures.iter().enumerate() {
        assert_eq!((picture.image.w, picture.image.h), (64, 32));
        // Blue, green and red from the seed, and red further along by the place in the batch.
        assert_eq!(picture.image.pixel(0, 0), Some([1, 2, 3 + at as u8, 255]));
        assert_eq!(picture.image.pixel(63, 31), Some([1, 2, 3 + at as u8, 255]));
        // The file as it stands holds the same picture.
        assert_eq!(
            SheetImage::from_png(&picture.png).expect("the file is a PNG"),
            picture.image
        );
    }
    assert_eq!(family.as_deref(), Some("Fake (sd-cli-fake)"));
    assert!(seconds > 0.0, "{seconds}");
    assert!(generations(&root).is_empty(), "the folder is gone");

    // What it said on the way. The preview is watched apart from the standard output, so it may come before
    // anything read from there: only the events read from the output are in order among themselves.
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Family(_)))
            .collect::<Vec<_>>(),
        [&Event::Family("Fake (sd-cli-fake)".to_owned())],
        "the family is said once"
    );
    assert_eq!(
        stages(&events),
        [Stage::Sampling, Stage::Decoding, Stage::Sampling, Stage::Decoding],
        "a stage for each picture of the batch"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, Event::Saved(_)))
            .collect::<Vec<_>>(),
        [&Event::Saved(0), &Event::Saved(1)]
    );
    let steps = steps(&events);
    assert_eq!(steps.len(), 16, "eight steps for each picture");
    assert!(steps.iter().all(|&(_, total)| total == 8));
    // The preview comes as it is written: a sixteenth of the canvas each way, and more than once.
    let previews: Vec<(i32, i32)> = events
        .iter()
        .filter_map(|event| match event {
            Event::Preview(image) => Some((image.w, image.h)),
            _ => None,
        })
        .collect();
    assert!(previews.len() >= 2, "{previews:?}");
    assert!(previews.iter().all(|&size| size == (4, 2)), "{previews:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_pictures_shown_are_written_where_sd_cli_reads_them_and_the_canvas_is_as_large_as_asked() {
    let root = folder("shown");
    let cli = fake(&root, "shown");
    let request = Request {
        size: (64, 64),
        refs: vec![flat(20, 12), flat(8, 8)],
        init: Some((flat(5, 5), 0.5)),
        ..Request::default()
    };
    let (outcome, _) = generate(&cli, &request, &root).expect("the run");
    let Outcome::Done { pictures, .. } = outcome else {
        panic!("done, not {outcome:?}");
    };
    // The fake ends at once when a picture it is shown cannot be read: that it came says the two shown and
    // the one to start from were written where it was told, before it started.
    assert_eq!(pictures.len(), 1);
    // Both sides asked for, the canvas is as large as that, as large as none of the pictures shown.
    assert_eq!((pictures[0].image.w, pictures[0].image.h), (64, 64));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_failed_run_says_the_last_error_and_keeps_its_folder() {
    let root = folder("fail");
    let cli = fake(&root, "fail");
    let (outcome, events) = generate(&cli, &Request::default(), &root).expect("the run");
    let Outcome::Failed { message, dir } = outcome else {
        panic!("failed, not {outcome:?}");
    };
    assert_eq!(
        message,
        "generate failed: cannot read model family from '/nonexistent/model.safetensors'"
    );
    assert!(events.is_empty(), "it said nothing on the way: {events:?}");
    assert_eq!(generations(&root), [dir.as_path()], "the folder is kept");
    let log = std::fs::read_to_string(dir.join("sd-cli.log")).expect("the log is kept");
    assert!(
        log.contains("[E] generate failed: cannot read model family from '/nonexistent/model.safetensors'"),
        "{log}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_out_of_memory_says_so() {
    let root = folder("oom");
    let cli = fake(&root, "oom");
    let (outcome, _) = generate(&cli, &Request::default(), &root).expect("the run");
    let Outcome::Failed { message, dir } = outcome else {
        panic!("failed, not {outcome:?}");
    };
    assert!(
        message.starts_with("generate failed: line 60, column 14: "),
        "{message}"
    );
    assert!(
        message.contains("cannot make enough memory available on CUDA0"),
        "{message}"
    );
    assert!(!message.contains("--- main.cpp"), "not where it came from: {message}");
    assert_eq!(generations(&root), [dir]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_hanging_run_asked_to_stop_is_stopped_at_once() {
    let root = folder("hang");
    let cli = fake(&root, "hang");
    let cancel = Cancel::default();
    let asker = cancel.clone();
    let mut events = Vec::new();
    let started = Instant::now();
    let outcome = run(
        &cli,
        &Request::default(),
        &models(),
        &root,
        &mut |event| {
            events.push(event.clone());
            // It has started and said so: stop it.
            if matches!(event, Event::Family(_)) {
                asker.ask();
            }
        },
        cancel,
    )
    .expect("the run");

    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    assert_eq!(outcome, Outcome::Stopped);
    assert!(generations(&root).is_empty(), "nothing is left behind");
    assert!(
        events.iter().any(|event| matches!(event, Event::Family(_))),
        "it had started: {events:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_stubborn_run_asked_to_stop_is_killed_after_its_grace() {
    let root = folder("stubborn");
    let cli = fake(&root, "stubborn");
    let cancel = Cancel::default();
    let asker = cancel.clone();
    let mut asked = false;
    let started = Instant::now();
    let outcome = run(
        &cli,
        &Request::default(),
        &models(),
        &root,
        &mut |event| {
            if matches!(event, Event::Family(_)) && !asked {
                asked = true;
                asker.ask();
            }
        },
        cancel,
    )
    .expect("the run");

    // SIGTERM, which it ignores, then SIGKILL two seconds later.
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(1900) && elapsed < Duration::from_secs(4),
        "{elapsed:?}"
    );
    assert_eq!(outcome, Outcome::Stopped);
    assert!(generations(&root).is_empty(), "nothing is left behind");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_silent_for_too_long_is_taken_for_hung() {
    let root = folder("silent");
    let cli = fake(&root, "silent");
    let mut events = Vec::new();
    let outcome = run_with(
        &cli,
        &Request::default(),
        &models(),
        &root,
        Duration::from_millis(300),
        &mut |event| events.push(event),
        Cancel::default(),
    )
    .expect("the run");
    let Outcome::Failed { message, dir } = outcome else {
        panic!("failed, not {outcome:?}");
    };
    assert!(message.contains("hung"), "{message}");
    assert!(message.contains("0.3 s"), "it says how long it was silent: {message}");
    assert!(events.is_empty(), "it said nothing: {events:?}");
    assert_eq!(generations(&root), [dir], "the folder is kept");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_with_much_to_say_is_read_to_its_end() {
    let root = folder("chatty");
    let cli = fake(&root, "chatty");
    let (outcome, events) = generate(&cli, &Request::default(), &root).expect("the run");
    // 200 KB more than a pipe holds: had it not been read as it came, sd-cli would have waited on it.
    let Outcome::Done { pictures, family, .. } = outcome else {
        panic!("done, not {outcome:?}");
    };
    assert_eq!(pictures.len(), 1);
    assert_eq!(family.as_deref(), Some("Fake (sd-cli-fake)"));
    assert_eq!(steps(&events).len(), 8);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_that_writes_no_picture_fails_and_its_folder_is_kept() {
    let root = folder("nofile");
    let cli = fake(&root, "nofile");
    let (outcome, events) = generate(&cli, &Request::default(), &root).expect("the run");
    let Outcome::Failed { message, dir } = outcome else {
        panic!("failed, not {outcome:?}");
    };
    assert!(message.contains("wrote no picture"), "{message}");
    assert_eq!(generations(&root), [dir.as_path()], "the folder is kept");
    let log = std::fs::read_to_string(dir.join("sd-cli.log")).expect("the log is kept");
    assert!(log.contains("1/1 images saved"), "it said it saved one: {log}");
    assert_eq!(events.last(), Some(&Event::Saved(0)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn output_that_matches_nothing_still_ends_done() {
    let root = folder("garbage");
    let cli = fake(&root, "garbage");
    let (outcome, events) = generate(&cli, &Request::default(), &root).expect("the run");
    let Outcome::Done { pictures, family, .. } = outcome else {
        panic!("done, not {outcome:?}");
    };
    assert_eq!(pictures.len(), 1);
    assert_eq!(family, None, "it said no family");
    assert!(events.is_empty(), "no stage, nothing: {events:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_ended_by_sigterm_that_nothing_asked_for_says_so() {
    let root = folder("sigterm");
    let cli = fake(&root, "sigterm");
    let (outcome, events) = generate(&cli, &Request::default(), &root).expect("the run");
    let Outcome::Failed { message, dir } = outcome else {
        panic!("failed, not {outcome:?}");
    };
    assert_eq!(message, "sd-cli was ended by SIGTERM, which nothing here asked for");
    assert_eq!(generations(&root), [dir], "the folder is kept");
    assert!(
        events.iter().any(|event| matches!(event, Event::Family(_))),
        "it had started: {events:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_run_asked_to_stop_before_it_starts_starts_nothing() {
    let root = scratch("unstarted");
    let _ = std::fs::remove_dir_all(&root);
    let cancel = Cancel::default();
    cancel.ask();
    // A program that cannot be started: were it tried, that would be the error.
    let started = Instant::now();
    let outcome = run(
        Path::new("/no/such/sd-cli"),
        &Request::default(),
        &models(),
        &root,
        &mut |_| panic!("nothing is said of a run that never started"),
        cancel,
    )
    .expect("no error: nothing was started");
    assert_eq!(outcome, Outcome::Stopped);
    assert!(
        started.elapsed() < Duration::from_millis(100),
        "{:?}",
        started.elapsed()
    );
    assert!(!root.exists(), "no folder was made");
}

#[test]
fn the_version_of_the_fake_is_the_commit_the_crate_was_tried_against() {
    let root = folder("version");
    let found = version(&fake(&root, "version")).expect("the version");
    assert_eq!(
        found.line,
        "stable-diffusion.cpp version master-1127-79dc7ca-3-g82c19c8, commit 82c19c8"
    );
    assert_eq!(found.commit.as_deref(), Some("82c19c8"));
    assert_eq!(found.commit.as_deref(), Some(PINNED));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn another_build_is_told_by_its_commit() {
    let root = folder("build");
    let found = version(&fake(&root, "other")).expect("the version");
    assert_eq!(
        found.line,
        "stable-diffusion.cpp version master-1127-79dc7ca-3-gdeadbee, commit deadbee"
    );
    assert_eq!(found.commit.as_deref(), Some("deadbee"));
    assert_ne!(found.commit.as_deref(), Some(PINNED));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_program_that_is_not_there_is_an_error_and_no_outcome() {
    let error = version(Path::new("/no/such/sd-cli")).expect_err("it is not there");
    assert!(format!("{error:#}").contains("could not run"), "{error:#}");

    // So it is for a run, and nothing is left behind.
    let root = folder("absent");
    let error = run(
        Path::new("/no/such/sd-cli"),
        &Request::default(),
        &models(),
        &root,
        &mut |_| {},
        Cancel::default(),
    )
    .expect_err("it is not there");
    assert!(format!("{error:#}").contains("could not start"), "{error:#}");
    assert!(generations(&root).is_empty(), "the folder is gone");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_request_that_cannot_be_asked_is_an_error_before_anything_is_made() {
    let root = scratch("unchecked");
    let _ = std::fs::remove_dir_all(&root);
    let request = Request {
        steps: 0,
        ..Request::default()
    };
    let error = run(
        Path::new("/no/such/sd-cli"),
        &request,
        &models(),
        &root,
        &mut |_| {},
        Cancel::default(),
    )
    .expect_err("no step to take");
    assert!(format!("{error}").contains("steps are 0"), "{error:#}");
    assert!(!root.exists(), "no folder was made");
}
