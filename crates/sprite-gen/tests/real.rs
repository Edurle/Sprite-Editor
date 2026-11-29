//! The real sd-cli and a real model. Run only when `SPRITE_GEN_CLI` says where sd-cli is and `SPRITE_GEN_MODELS`
//! a file saying a model as the editor's settings do, as JSON; without them each test says so and runs nothing.
//!
//! With them the tests take the graphics card for a minute or two, one at a time: a model is some gigabytes, and
//! two at once would not fit.

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use sprite_gen::{Cancel, Encoder, Event, Kind, Models, PINNED, Request, Seed, run, version};

/// The model as its file says it: the editor's settings' shape.
#[derive(serde::Deserialize)]
struct Said {
    /// `Checkpoint` or `Diffusion`.
    #[serde(default = "checkpoint")]
    kind: String,
    diffusion: PathBuf,
    vae: Option<PathBuf>,
    /// Each an encoder's kind and its file: `[["Llm", "/models/llm.gguf"]]`.
    #[serde(default)]
    text: Vec<(String, PathBuf)>,
    vision: Option<PathBuf>,
    #[serde(default = "eight")]
    steps: u32,
    #[serde(default = "one")]
    cfg: f32,
    #[serde(default = "euler")]
    method: String,
    /// A list of sigmas or the name of a schedule sd-cli knows.
    sigmas: Option<String>,
}

fn checkpoint() -> String {
    "Checkpoint".to_owned()
}

fn eight() -> u32 {
    8
}

fn one() -> f32 {
    1.0
}

fn euler() -> String {
    "euler".to_owned()
}

/// The real sd-cli and the model to ask, as the environment says.
struct Real {
    cli: PathBuf,
    models: Models,
    steps: u32,
    cfg: f32,
    method: String,
    preset: Option<String>,
}

/// What the crate says of a run, on the standard error: a test has no logger of its own, and why a run failed
/// is said there.
struct Spoken;

impl log::Log for Spoken {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }

    fn log(&self, record: &log::Record) {
        if record.target().starts_with("sprite_gen") {
            eprintln!("real: {}", record.args());
        }
    }

    fn flush(&self) {}
}

/// Says what the crate says, once for the test program.
fn say() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Spoken).expect("one logger for the program");
        log::set_max_level(log::LevelFilter::Info);
    });
}

/// The real sd-cli and the model, when the environment says where; `None` otherwise, and then it is said.
fn real() -> Option<Real> {
    let Some(cli) = std::env::var_os("SPRITE_GEN_CLI") else {
        eprintln!("real sd-cli: SPRITE_GEN_CLI does not say where it is; nothing was run");
        return None;
    };
    let Some(said) = std::env::var_os("SPRITE_GEN_MODELS") else {
        eprintln!("real sd-cli: SPRITE_GEN_MODELS does not say a model; nothing was run");
        return None;
    };
    say();
    let text = std::fs::read_to_string(&said).expect("the model's file reads");
    let said: Said = serde_json::from_str(&text).expect("the model's file says a model");
    let text = said
        .text
        .into_iter()
        .map(|(kind, path)| {
            let kind = match kind.as_str() {
                "ClipG" => Encoder::ClipG,
                "T5Xxl" => Encoder::T5Xxl,
                "Llm" => Encoder::Llm,
                _ => Encoder::ClipL,
            };
            (kind, path)
        })
        .collect();
    Some(Real {
        cli: cli.into(),
        models: Models {
            kind: if said.kind == "Diffusion" {
                Kind::Diffusion
            } else {
                Kind::Checkpoint
            },
            diffusion: said.diffusion,
            vae: said.vae,
            text,
            vision: said.vision,
        },
        steps: said.steps,
        cfg: said.cfg,
        method: said.method,
        preset: said.sigmas.filter(|sigmas| sigmas.parse::<f32>().is_err()),
    })
}

/// The model asked for one picture `size`, from the seed 7.
fn asked(real: &Real, size: (i32, i32)) -> Request {
    Request {
        size,
        seed: Seed::Fixed(7),
        steps: real.steps,
        cfg: real.cfg,
        method: real.method.clone(),
        preset: real.preset.clone(),
        ..Request::default()
    }
}

/// A path under the temporary folder; each call gives a new one.
fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("sprite-gen-real-{}-{n}-{name}", std::process::id()))
}

/// The graphics card, one test at a time.
static CARD: Mutex<()> = Mutex::new(());

/// Holds the card for the test.
fn card() -> std::sync::MutexGuard<'static, ()> {
    CARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The folders of the generations left in `root`.
fn generations(root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with("gen-"))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// What one asking came to.
struct Came {
    /// How long the whole run took.
    taken: Duration,
    /// From the moment the stop was asked to sd-cli gone; when none was.
    stopping: Option<Duration>,
    outcome: sprite_gen::Outcome,
    events: Vec<Event>,
    /// What was left under the root once sd-cli was gone.
    left: Vec<PathBuf>,
    /// The root itself: gone once the run came or was stopped, kept while it failed, to look into.
    root: PathBuf,
}

/// The last lines of what sd-cli wrote in the folder of a run, each no longer than its last 300 characters.
fn last_words(dir: &Path) -> String {
    let end = |line: &str| {
        let mut kept: Vec<char> = line.chars().rev().take(300).collect();
        kept.reverse();
        kept.into_iter().collect::<String>()
    };
    std::fs::read_to_string(dir.join(sprite_gen::request::LOG))
        .map(|text| {
            let mut lines: Vec<&str> = text.lines().collect();
            lines.drain(..lines.len().saturating_sub(40));
            lines.iter().map(|line| end(line)).collect::<Vec<_>>().join("\n")
        })
        .unwrap_or_else(|error| format!("the log cannot be read: {error}"))
}

/// Asks for `request` until it comes or the graphics card has run out twice. The card running out while decoding
/// is sd-cli's own doing, a few times in a hundred on the card tried with nothing kept from it, and is not what
/// is asked of it here; each time it is said.
fn asked_till_it_came(real: &Real, request: &Request, which: &str) -> Came {
    let mut came = asking(real, request, false).expect("the run");
    if let sprite_gen::Outcome::Failed { message, .. } = &came.outcome
        && sprite_gen::ran_out(message)
    {
        println!("real: the {which} ask {message}; asked again");
        gone(&came);
        came = asking(real, request, false).expect("the run");
    }
    came
}

/// Takes the root of `came` away, a failed run's folder with it.
fn gone(came: &Came) {
    let _ = std::fs::remove_dir_all(&came.root);
}

/// Asks for `request`, stopping once sd-cli says its first step when `stop_at_a_step`.
fn asking(real: &Real, request: &Request, stop_at_a_step: bool) -> Result<Came> {
    let root = scratch("root");
    std::fs::create_dir_all(&root).expect("the root");
    let cancel = Cancel::default();
    let stopping = cancel.clone();
    let mut events = Vec::new();
    let (begun, asked) = (Instant::now(), std::sync::Mutex::new(None));
    let outcome = run(
        &real.cli,
        request,
        &real.models,
        &root,
        &mut |event| {
            if stop_at_a_step && matches!(event, Event::Step { .. }) {
                *asked.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(Instant::now());
                stopping.ask();
            }
            events.push(event);
        },
        cancel,
    )?;
    let ended = Instant::now();
    // What a failed run kept stays until the test has said what is in it; the rest is let go of now.
    let kept = matches!(outcome, sprite_gen::Outcome::Failed { .. });
    let came = Came {
        taken: ended.duration_since(begun),
        stopping: asked
            .into_inner()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .map(|asked| ended.duration_since(asked)),
        outcome,
        events,
        left: generations(&root),
        root,
    };
    if !kept {
        gone(&came);
    }
    Ok(came)
}

#[test]
fn the_same_picture_asked_for_twice_comes_out_the_same() {
    let Some(real) = real() else {
        return;
    };
    let _held = card();
    let request = asked(&real, (1024, 1024));
    let first = asked_till_it_came(&real, &request, "first");
    let second = asked_till_it_came(&real, &request, "second");
    // What a run that came or was stopped leaves behind is its folder; one that failed keeps it, and says why.
    for (run, came) in [("first", &first), ("second", &second)] {
        if came.left.is_empty() {
            continue;
        }
        let kept: Vec<String> = came
            .left
            .iter()
            .map(|path| {
                let files: Vec<String> = std::fs::read_dir(path)
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| {
                                let size = entry.metadata().map_or(0, |found| found.len());
                                format!("{} ({size} bytes)", entry.file_name().to_string_lossy())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                format!("{} with {files:?}", path.display())
            })
            .collect();
        let said: Vec<String> = came
            .left
            .iter()
            .map(|path| format!("{}:\n{}", path.display(), last_words(path)))
            .collect();
        // The folders stay for looking into: they are under the temporary folder, and named above.
        panic!("the {run} run left behind {kept:?}; it came {:?}\n--- the last of what it wrote ---\n{}", came.outcome, said.join("\n"));
    }
    gone(&first);
    gone(&second);
    let (first_taken, second_taken, first_events, second_events) =
        (first.taken, second.taken, first.events, second.events);
    let (sprite_gen::Outcome::Done { pictures: first_pictures, .. }, sprite_gen::Outcome::Done {
        pictures: second_pictures, ..
    }) = (&first.outcome, &second.outcome)
    else {
        panic!("the first came {:?}, the second {:?}", first.outcome, second.outcome);
    };
    let (one, two) = (&first_pictures[0], &second_pictures[0]);
    let steps = |events: &[Event]| {
        events
            .iter()
            .filter(|event| matches!(event, Event::Step { .. }))
            .count()
    };
    println!(
        "real: 1024 x 1024 in {} steps: {:.1} s the first time, {:.1} s the second; {} and {} steps read",
        real.steps,
        first_taken.as_secs_f64(),
        second_taken.as_secs_f64(),
        steps(&first_events),
        steps(&second_events)
    );
    assert_eq!((one.image.w, one.image.h), (1024, 1024));
    assert_eq!(one.image, two.image, "the same picture, pixel for pixel");
    assert_eq!(one.png, two.png, "and the same bytes, as sd-cli writes them");
}

#[test]
fn stopping_once_the_first_step_is_said_ends_within_two_seconds() {
    let Some(real) = real() else {
        return;
    };
    let _held = card();
    let request = asked(&real, (1024, 1024));
    let came = asking(&real, &request, true).expect("the run");
    assert!(came.events.iter().any(|event| matches!(event, Event::Step { .. })));
    // From the step that asked for the stop to sd-cli gone: SIGTERM ends it at once, and the loop looks every
    // fifth of a second.
    let stopping = came.stopping.expect("the stop was asked");
    println!(
        "real: stopped at the first step, {stopping:?} from the stop to sd-cli gone (the whole run {:?}), {} events on the way",
        came.taken,
        came.events.len()
    );
    assert!(matches!(came.outcome, sprite_gen::Outcome::Stopped), "{:?}", came.outcome);
    assert!(stopping < Duration::from_secs(2), "{stopping:?} from the stop to sd-cli gone");
    assert!(came.left.is_empty(), "nothing is left behind of a run that was stopped");
    gone(&came);
}

#[test]
fn a_model_file_that_is_not_there_is_a_failure_that_keeps_what_sd_cli_said() {
    let Some(real) = real() else {
        return;
    };
    let _held = card();
    let mut real = real;
    real.models.diffusion = PathBuf::from("/models/there-is-no-such-model.gguf");
    let request = asked(&real, (512, 512));
    let root = scratch("root");
    std::fs::create_dir_all(&root).expect("the root");
    let outcome = run(
        &real.cli,
        &request,
        &real.models,
        &root,
        &mut |_| {},
        Cancel::default(),
    )
    .expect("the run");
    let sprite_gen::Outcome::Failed { message, dir } = outcome else {
        panic!("a model that is not there came {outcome:?}");
    };
    println!("real: a model that is not there: {message}");
    assert!(message.contains("generate failed"), "{message}");
    assert!(dir.join(sprite_gen::request::LOG).is_file(), "what sd-cli said is kept");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_version_is_the_commit_the_crate_was_tried_against() {
    let Some(real) = real() else {
        return;
    };
    let found = version(&real.cli).expect("sd-cli says its version");
    println!("real: {} says {:?}", found.line, found.commit);
    assert_eq!(found.commit.as_deref(), Some(PINNED));
}
