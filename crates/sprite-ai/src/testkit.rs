//! Stands for what a test here has no real one of: pictures of a known look, a model answered from a script or by
//! the stand-in `sd-cli`, and a run that keeps what was said.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{OnceLock, atomic::{AtomicU32, Ordering}},
    time::Duration,
};

use base64::Engine as _;
use sprite_core::{Mask, SheetImage};
use sprite_gen::{Encoder, Kind, Models};

use crate::{
    Cancel, Catalog, Event, Input, Job, LayerPiece, Local, Outcome, Picture, Stage, Task,
    backend::Sent,
    catalog::{Provider, built_in},
    events::{Event::Again, Failure},
    job::{Params, param},
};

/// Blue, green, red, alpha: a pure red that shows whole.
pub(crate) const RED: [u8; 4] = [0, 0, 255, 255];
/// A pure blue that shows whole.
pub(crate) const BLUE: [u8; 4] = [255, 0, 0, 255];
/// A green that shows whole.
pub(crate) const GREEN: [u8; 4] = [0x30, 0xC0, 0x10, 255];
/// The green paper of the sample sheets.
pub(crate) const PAPER: [u8; 4] = [0x66, 0xFF, 0x66, 255];
/// Nothing showing, over magenta.
pub(crate) const CLEAR: [u8; 4] = [255, 0, 255, 0];
/// A magenta that shows whole, as a key colour does.
pub(crate) const KEY: [u8; 4] = [255, 0, 255, 255];
/// An ink: a dark blue.
pub(crate) const INK: [u8; 4] = [0x80, 0x40, 0x20, 255];

/// A `w x h` picture of one colour, by the name the core's tests know it by.
pub(crate) fn sheet(w: i32, h: i32, colour: [u8; 4]) -> SheetImage {
    flat(w, h, colour)
}

/// A picture `w x h` of one colour.
pub(crate) fn flat(w: i32, h: i32, bgra: [u8; 4]) -> SheetImage {
    let mut image = SheetImage::new(w, h);
    for pixel in image.bgra.chunks_exact_mut(4) {
        pixel.copy_from_slice(&bgra);
    }
    image
}

/// A picture `w x h` with a byte of its own on every pixel and in every channel, so that no pixel can pass for
/// another and nothing can be half read.
pub(crate) fn varied(w: i32, h: i32) -> SheetImage {
    let mut image = SheetImage::new(w, h);
    for (at, pixel) in image.bgra.chunks_exact_mut(4).enumerate() {
        pixel.copy_from_slice(&[
            (at * 7 % 251) as u8 | 1,
            (at * 13 % 241 + 7) as u8,
            (at * 29 % 239 + 3) as u8,
            (at * 31 % 254 + 1) as u8,
        ]);
    }
    image
}

/// A picture as a request carries it.
pub(crate) fn carried(image: &SheetImage) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(image.png().expect("a PNG"))
    )
}

/// A picture as MiniMax hands one back.
pub(crate) fn handed(image: &SheetImage) -> String {
    base64::engine::general_purpose::STANDARD.encode(image.png().expect("a PNG"))
}

/// A region over a `w x h` picture: a block in the middle of it, a quarter each way.
pub(crate) fn region(w: i32, h: i32) -> Mask {
    let mut mask = Mask::new(w, h);
    for y in h / 4..h * 3 / 4 {
        for x in w / 4..w * 3 / 4 {
            mask.cover[(y * w + x) as usize] = 255;
        }
    }
    mask
}

/// The provider `protocol` at an address nothing listens to: the wire is a script.
pub(crate) fn provider(protocol: &str) -> Provider {
    Provider {
        protocol: protocol.to_owned(),
        base_url: "http://127.0.0.1:9/v1".to_owned(),
        api_key: None,
        timeout: 5,
        extra: Default::default(),
    }
}

/// A model of the settings, with its files said and `sd-cli` where `cli` says.
pub(crate) fn local(profile: &str, cli: Option<&str>) -> Local {
    Local {
        profile: profile.to_owned(),
        cli: cli.map(PathBuf::from),
        models: Models {
            kind: Kind::Diffusion,
            diffusion: "/models/qwen.gguf".into(),
            vae: Some("/models/vae.safetensors".into()),
            text: vec![(Encoder::Llm, "/models/llm.gguf".into())],
            vision: Some("/models/mmproj.gguf".into()),
        },
    }
}

/// The built-in models with the settings' ones and the keys said in the view.
pub(crate) fn catalog(local: Vec<Local>, keys: &[(&str, &str)]) -> Catalog {
    let keys: BTreeMap<String, String> = keys
        .iter()
        .map(|(id, key)| ((*id).to_owned(), (*key).to_owned()))
        .collect();
    Catalog::new(built_in(), None, local, keys).0
}

/// The keys of the three built-in providers, said.
pub(crate) const KEYS: [(&str, &str); 3] = [("bailian", "sk-b"), ("volcengine", "sk-v"), ("minimax", "sk-m")];

// The call on processes that std leaves out, as `sprite-gen` has it.
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// The error of asking after a process that is no more.
const ESRCH: i32 = 3;

/// The name every folder of a test process starts with, in the temporary folder.
const NAMED: &str = "sprite-ai-";

/// The folder of this process under the temporary folder, made at first use: every run's folder and every link to
/// the stand-in is made in it. What test processes that are no more left there is taken away first, so that the
/// tests leave nothing behind them but this one folder, and the next run takes that away in its turn: nothing runs
/// in a test process after its last test, to take it away then.
fn own() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        let temp = std::env::temp_dir();
        sweep(&temp);
        let own = temp.join(format!("{NAMED}{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&own);
        std::fs::create_dir_all(&own).expect("the folder of this process's runs");
        own
    })
}

/// Takes away, from `temp`, what the test processes that are no more left there: each of their folders and links
/// is named for its process after [`NAMED`], and one of a process still running is left alone.
fn sweep(temp: &Path) {
    let Ok(left) = std::fs::read_dir(temp) else {
        return;
    };
    for left in left.flatten() {
        let process = left
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix(NAMED))
            .and_then(|rest| rest.split('-').next())
            .and_then(|process| process.parse::<i32>().ok());
        if let Some(process) = process
            && !alive(process)
        {
            let _ = std::fs::remove_dir_all(left.path());
        }
    }
}

/// Whether a process of this number is still running, whoever owns it.
fn alive(process: i32) -> bool {
    // SAFETY: no signal is asked for, so none is sent; it is only said whether there is a process to ask.
    let asked = unsafe { kill(process, 0) };
    asked == 0 || std::io::Error::last_os_error().raw_os_error() != Some(ESRCH)
}

/// A folder for a run to write in that nothing else uses.
pub(crate) fn root() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = own().join(format!("run-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("the folder for runs");
    root
}

/// What a job is sent as, for the model `id`: its picture the size the model takes, and a region when one is
/// drawn again in. The parameters of the local model are set to what the view would set.
pub(crate) fn sent(catalog: &Catalog, id: &str, task: Task) -> Sent {
    let model = catalog.model(id).expect("the model is in the catalogue").clone();
    let size = if model.is_local() { (64, 64) } else { (1280, 960) };
    let mut sent = Sent {
        provider: catalog.provider(&model).cloned(),
        task,
        prompt: "a blue slime".to_owned(),
        negative: None,
        images: Vec::new(),
        region: None,
        size,
        count: 1,
        seed: Some(7),
        transparent: false,
        params: Params::new(),
        root: root(),
        model,
    };
    if task != Task::Generate {
        sent.images.push(Input::Base(flat(size.0, size.1, PAPER)));
    }
    if task == Task::Inpaint {
        sent.region = Some(region(size.0, size.1));
    }
    if sent.model.is_local() {
        sent.params.insert(param::STEPS.to_owned(), 1.into());
        sent.params.insert(param::STRENGTH.to_owned(), 0.75.into());
    }
    sent
}

/// A job for the model `id` in `catalog`, as the view would ask: its picture the size the model takes, and a
/// region when one is drawn again in.
pub(crate) fn job(catalog: &Catalog, id: &str, task: Task) -> Job {
    let model = catalog.model(id).expect("the model is in the catalogue");
    let size = if model.is_local() { (64, 64) } else { (1280, 960) };
    let mut job = Job::new(id, task, "a blue slime");
    job.seed = model.seed.then_some(7);
    if task != Task::Generate {
        job.images.push(Input::Base(varied(size.0, size.1)));
    }
    if task == Task::Inpaint {
        job.region = Some(region(size.0, size.1));
    }
    if model.is_local() {
        job.params.insert(param::STEPS.to_owned(), 1.into());
    }
    job.size = Some(size);
    job
}

/// The picture a request carries, at the JSON `pointer` in its body, read back out of its data address.
pub(crate) fn shown_in(request: &serde_json::Value, pointer: &str) -> SheetImage {
    let address = request
        .pointer(pointer)
        .and_then(|value| value.as_str())
        .expect("a picture in the request");
    let bytes =
        crate::backend::online::from_base64(address.trim_start_matches("data:image/png;base64,")).expect("base64");
    SheetImage::from_png(&bytes).expect("a PNG")
}

/// Asks to stop once `wait` has passed, from a thread of its own.
pub(crate) fn stop_later(cancel: Cancel, wait: Duration) {
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        cancel.ask();
    });
}

/// A link to the stand-in `sd-cli` under a name holding `mode`.
pub(crate) fn stand_in(mode: &str) -> PathBuf {
    use std::os::unix::fs::symlink;
    let built = std::env::current_exe()
        .expect("where the test runs")
        .parent()
        .and_then(Path::parent)
        .expect("the build's folder")
        .join("sd-cli-fake");
    assert!(
        built.is_file(),
        "sd-cli-fake is not built; cargo test --workspace builds it"
    );
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let called = own().join(format!("{}-{mode}-sd-cli", NEXT.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_file(&called);
    symlink(&built, &called).expect("a link to the stand-in");
    called
}

/// What a run came to, and what it said on the way.
#[derive(Debug)]
pub(crate) struct Ran {
    pub outcome: Outcome,
    pub events: Vec<Event>,
}

/// The job through the runner, to the end, with a folder of its own.
pub(crate) fn run_job(job: &Job, catalog: &Catalog) -> Ran {
    let mut events = Vec::new();
    let outcome = crate::run(
        job,
        catalog,
        &root(),
        &mut |event| events.push(event),
        Cancel::default(),
    )
    .expect("the run itself went");
    Ran { outcome, events }
}

/// The stages a run went through, each once in a row.
pub(crate) fn stages(events: &[Event]) -> Vec<Stage> {
    let mut stages: Vec<Stage> = Vec::new();
    for event in events {
        if let Event::Stage(stage) = event
            && stages.last() != Some(stage)
        {
            stages.push(*stage);
        }
    }
    stages
}

/// Whether it was said that the run was asked again.
pub(crate) fn asked_again(events: &[Event]) -> bool {
    events.iter().any(|event| matches!(event, Again))
}

/// The failure of a run that failed.
pub(crate) fn failed(outcome: &Outcome) -> Failure {
    match outcome {
        Outcome::Failed(failure) => failure.clone(),
        other => panic!("it did not fail: {other:?}"),
    }
}

/// The pictures of a run that came.
pub(crate) fn pictures(outcome: &Outcome) -> &[Picture] {
    match outcome {
        Outcome::Done { pictures, .. } => pictures,
        other => panic!("nothing came: {other:?}"),
    }
}

/// The layers of a run that came.
pub(crate) fn layers(outcome: &Outcome) -> &[LayerPiece] {
    match outcome {
        Outcome::Done { layers, .. } => layers,
        other => panic!("nothing came: {other:?}"),
    }
}

/// What the run said of what came.
pub(crate) fn notes(outcome: &Outcome) -> &[String] {
    match outcome {
        Outcome::Done { notes, .. } => notes,
        other => panic!("nothing came: {other:?}"),
    }
}

/// Whether the run was asked again and so came.
pub(crate) fn again(outcome: &Outcome) -> bool {
    match outcome {
        Outcome::Done { again, .. } => *again,
        other => panic!("nothing came: {other:?}"),
    }
}

#[test]
fn what_the_test_processes_that_are_no_more_left_is_taken_away_and_what_runs_is_left_alone() {
    // A process that is no more: one started here, and waited for.
    let mut child = std::process::Command::new("true").spawn().expect("a process of a moment");
    let gone = child.id() as i32;
    child.wait().expect("it ends");
    assert!(alive(std::process::id() as i32) && !alive(gone));
    // In a folder of this process's own, as the temporary folder would have them.
    let temp = root();
    let made = |name: String| {
        let path = temp.join(name);
        std::fs::create_dir_all(&path).expect("a folder");
        path
    };
    let folder = made(format!("{NAMED}{gone}-0"));
    let link = temp.join(format!("{NAMED}{gone}-0-fail-sd-cli"));
    std::os::unix::fs::symlink("/nowhere/at/all", &link).expect("a link");
    let running = made(format!("{NAMED}{}-1", std::process::id()));
    let elsewhere = made(format!("{NAMED}{gone}s-2"));
    let other = made("something-else".to_owned());
    sweep(&temp);
    assert!(!folder.exists() && !link.exists(), "what a process that is no more left is taken away, links too");
    assert!(running.is_dir(), "the folder of a process still running is left alone");
    assert!(elsewhere.is_dir() && other.is_dir(), "what is not named for a process is left alone");
}
