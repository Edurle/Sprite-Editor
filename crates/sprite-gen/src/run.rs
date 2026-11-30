//! Starting sd-cli for a generation and following it to its end: what it says as events, its preview as it comes,
//! and how it ended.

use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result, bail};
use sprite_core::SheetImage;

use crate::{
    Event, Models, Request, Stage, argv, check,
    events::{Reader, error, errors},
    request::{INIT, LOG, MASK, PREVIEW, output, reference},
};

#[cfg(unix)]
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};

// The calls on processes that std leaves out.
#[cfg(unix)]
unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
    fn getppid() -> i32;
    fn prctl(option: std::ffi::c_int, ...) -> std::ffi::c_int;
}

/// The commit `sd-cli` was tried against; `version` says whether the one at hand is another.
pub const PINNED: &str = "82c19c8";

/// How long sd-cli is given to end after SIGTERM, before it is killed.
const GRACE: Duration = Duration::from_secs(2);
/// How long the loop waits for sd-cli to say something before it looks at the run again.
const TICK: Duration = Duration::from_millis(200);
/// The same once no reader is left to wake the loop.
const SHORT: Duration = Duration::from_millis(10);
/// How much is read from a pipe at a time.
const CHUNK: usize = 8192;
/// SIGTERM, which sd-cli has no handler for, and so ends on at once.
const SIGTERM: i32 = 15;
/// SIGABRT, which ggml kills sd-cli with when the graphics card cannot give it memory.
const SIGABRT: i32 = 6;
/// `prctl`'s asking for a process to be sent a signal when its parent is gone.
const PR_SET_PDEATHSIG: std::ffi::c_int = 1;
/// The error of a process that is no more.
const ESRCH: i32 = 3;

/// Gives each generation's folder its own number in the process.
static SERIAL: AtomicU32 = AtomicU32::new(0);

/// Asks a run to stop; every clone of it asks the same run.
#[derive(Clone, Default)]
pub struct Cancel {
    asked: Arc<AtomicBool>,
}

impl Cancel {
    /// Asks. The run sends sd-cli SIGTERM, and kills it should that not end it.
    pub fn ask(&self) {
        self.asked.store(true, Ordering::SeqCst);
    }

    /// Whether it has been asked.
    pub fn asked(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
}

/// A picture sd-cli wrote: its file as it stands, and its pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    /// The bytes of the PNG file, as sd-cli wrote it.
    pub png: Vec<u8>,
    pub image: SheetImage,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// sd-cli wrote its pictures. Nothing is left behind.
    Done {
        pictures: Vec<Picture>,
        family: Option<String>,
        seconds: f64,
    },
    /// The run was stopped as asked. Nothing is left behind either.
    Stopped,
    /// sd-cli failed, was taken for hung, or wrote nothing. The folder is kept, for looking into: its
    /// `sd-cli.log` holds everything sd-cli wrote.
    Failed { message: String, dir: PathBuf },
}

/// What `sd-cli --version` says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    /// The line it says.
    pub line: String,
    /// The commit it was built from, when the line tells.
    pub commit: Option<String>,
}

/// What `sd-cli --version` says. It runs no model and touches no GPU.
pub fn version(cli: &Path) -> Result<Version> {
    let mut command = Command::new(cli);
    command.arg("--version");
    die_with_parent(&mut command);
    let out = command
        .output()
        .with_context(|| format!("could not run {} to ask its version", cli.display()))?;
    if !out.status.success() {
        let said = [out.stderr.as_slice(), out.stdout.as_slice()]
            .into_iter()
            .flat_map(lines)
            .find(|line| !line.is_empty());
        bail!(
            "asking {} its version ended with {}: {}",
            cli.display(),
            out.status,
            said.as_deref().unwrap_or("it said nothing")
        );
    }
    version_in(&out.stdout, &out.stderr).with_context(|| format!("{} --version said nothing", cli.display()))
}

/// The lines of what was written, each without the ends of its line and the space around it.
fn lines(bytes: &[u8]) -> impl Iterator<Item = String> + '_ {
    bytes
        .split(|&byte| byte == b'\n')
        .map(|line| String::from_utf8_lossy(line).trim().to_owned())
}

/// The version in what `--version` wrote: the first line that says something, and the commit it names, which is
/// the text after `commit ` up to a space or the end.
fn version_in(stdout: &[u8], stderr: &[u8]) -> Option<Version> {
    const COMMIT: &str = "commit ";

    let line = [stdout, stderr]
        .into_iter()
        .flat_map(lines)
        .find(|line| !line.is_empty())?;
    let commit = line.find(COMMIT).map_or(String::new(), |at| {
        line[at + COMMIT.len()..].split(' ').next().unwrap_or("").to_owned()
    });
    let commit = (!commit.is_empty()).then_some(commit);
    Some(Version { commit, line })
}

/// Runs one generation with a ten-minute silence taken as hanging.
pub fn run(
    cli: &Path,
    request: &Request,
    models: &Models,
    root: &Path,
    sink: &mut dyn FnMut(Event),
    cancel: Cancel,
) -> Result<Outcome> {
    run_with(cli, request, models, root, Duration::from_secs(600), sink, cancel)
}

/// The same, with `hang` as the silence taken as hanging.
pub fn run_with(
    cli: &Path,
    request: &Request,
    models: &Models,
    root: &Path,
    hang: Duration,
    sink: &mut dyn FnMut(Event),
    cancel: Cancel,
) -> Result<Outcome> {
    check(request, models)?;
    // Asked to stop before it starts, nothing starts.
    if cancel.asked() {
        return Ok(Outcome::Stopped);
    }
    let started = Instant::now();
    let dir = root.join(format!(
        "gen-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("could not make the folder {} for the generation", dir.display()))?;
    // What could not even start leaves nothing behind.
    let child = match prepare(request, &dir).and_then(|()| start(cli, request, models, &dir)) {
        Ok(child) => child,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error);
        }
    };
    let watched = watch(child, &dir, hang, sink, &cancel);
    let seconds = started.elapsed().as_secs_f64();
    Ok(outcome(watched, request.count, hang, &dir, seconds))
}

/// Writes to `dir` the pictures sd-cli is to read: the references, and the one to start from.
fn prepare(request: &Request, dir: &Path) -> Result<()> {
    let mut shown: Vec<(&SheetImage, PathBuf)> = request
        .refs
        .iter()
        .enumerate()
        .map(|(at, image)| (image, reference(dir, at)))
        .collect();
    if let Some((image, _)) = &request.init {
        shown.push((image, dir.join(INIT)));
    }
    if let Some(mask) = &request.mask {
        let path = dir.join(MASK);
        let png = mask
            .png()
            .with_context(|| format!("the mask cannot be written as a PNG, to {}", path.display()))?;
        std::fs::write(&path, png).with_context(|| format!("could not write {}", path.display()))?;
    }
    for (image, path) in shown {
        let png = image
            .png()
            .with_context(|| format!("{} cannot be written as a PNG", path.display()))?;
        std::fs::write(&path, png).with_context(|| format!("could not write {}", path.display()))?;
    }
    Ok(())
}

/// Starts sd-cli in `dir`, with no shell between and nothing attached to it but its pipes.
fn start(cli: &Path, request: &Request, models: &Models, dir: &Path) -> Result<Child> {
    let args = argv(request, models, dir);
    log::debug!("gen: {} in {}, {:?}", cli.display(), dir.display(), args);
    let mut command = Command::new(cli);
    command
        .args(&args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    die_with_parent(&mut command);
    command
        .spawn()
        .with_context(|| format!("could not start {}", cli.display()))
}

/// Has the process `command` starts end by SIGTERM when the thread that started it is gone, so that sd-cli never
/// outlives the editor, whether its window is closed or it crashes. The thread is the one in `run_with`, which
/// stays in the run until sd-cli is gone.
#[cfg(unix)]
fn die_with_parent(command: &mut Command) {
    let ends = ends_with_parent(std::process::id());
    // SAFETY: the closure runs in the child between fork and exec, where locks of other threads may be held. It
    // calls prctl and getppid alone, which set and read an attribute of the process, and allocates nothing.
    unsafe { command.pre_exec(ends) };
}

#[cfg(not(unix))]
fn die_with_parent(_command: &mut Command) {}

/// What the child does between fork and exec, `parent` being the process that started it.
#[cfg(unix)]
fn ends_with_parent(parent: u32) -> impl FnMut() -> io::Result<()> + Send + Sync + 'static {
    move || {
        // SAFETY: prctl(PR_SET_PDEATHSIG) sets an attribute of this process and nothing else, and is safe between
        // fork and exec.
        if unsafe { prctl(PR_SET_PDEATHSIG, SIGTERM as std::ffi::c_long) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // The signal is sent for a death after this was set. Should the parent have gone before, none is left to
        // end this process, and it ends itself instead of running on.
        // SAFETY: getppid reads the parent's id, and is safe between fork and exec.
        if unsafe { getppid() } != parent as i32 {
            return Err(io::Error::from_raw_os_error(ESRCH));
        }
        Ok(())
    }
}

/// What a run came to.
struct Watched {
    /// How sd-cli ended.
    status: ExitStatus,
    /// Why it was sent SIGTERM, when it was.
    sent: Option<Sent>,
    /// Everything it wrote to its standard error.
    stderr: Vec<u8>,
    /// The last lines of its standard output that said something, the newest last.
    tail: Vec<String>,
    /// What it was last found doing.
    stage: Stage,
    /// The model family it reported.
    family: Option<String>,
}

/// Why a run was made to end before it did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sent {
    /// It was asked to stop.
    Asked,
    /// It said nothing for too long.
    Hung,
}

/// What a reader of sd-cli's output tells the loop.
enum News {
    /// A piece of the standard output as events, few or none: it says that sd-cli goes on.
    Out(Vec<Event>),
    /// A piece of the standard error.
    Err,
}

/// sd-cli while it runs. A run that is left by a panic takes sd-cli with it.
struct Running(Option<Child>);

impl Running {
    /// The child, while it runs.
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().expect("sd-cli is still running")
    }

    /// Lets the child go once it has ended, so that nothing is killed that is gone.
    fn ended(&mut self) {
        self.0 = None;
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = child.kill();
        }
    }
}

/// Follows sd-cli until it has ended, handing `sink` what it says and its preview as it comes.
fn watch(child: Child, dir: &Path, hang: Duration, sink: &mut dyn FnMut(Event), cancel: &Cancel) -> Watched {
    let mut child = Running(Some(child));
    let stdout = child.child().stdout.take().expect("the standard output is piped");
    let stderr = child.child().stderr.take().expect("the standard error is piped");
    // Two handles on the same log, one for each reader to add to it by.
    let out_log = append(dir);
    let err_log = append(dir);
    let (tx, rx) = mpsc::channel();
    let to_stderr = tx.clone();
    let out = thread::spawn(move || read_out(stdout, out_log, tx));
    let err = thread::spawn(move || read_err(stderr, err_log, to_stderr));

    let mut family = None;
    // Nothing has been read when the run starts.
    let mut last_read = Instant::now();
    let mut preview_seen: Option<(SystemTime, u64)> = None;
    let mut sent: Option<(Sent, Instant)> = None;
    let mut killed = false;
    let mut arrived = false;
    let status = loop {
        if arrived || drain(&rx, sink, &mut family) {
            last_read = Instant::now();
        }
        arrived = false;

        match child.child().try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => log::error!("gen: could not ask whether sd-cli had ended: {error}"),
        }

        preview(dir, &mut preview_seen, sink);

        if let Some((_, when)) = sent {
            // Sent SIGTERM and still there: it is killed.
            if !killed && when.elapsed() >= GRACE {
                killed = true;
                let _ = child.child().kill();
            }
        } else if cancel.asked() {
            end(child.child());
            sent = Some((Sent::Asked, Instant::now()));
        } else if last_read.elapsed() >= hang {
            log::info!("gen: sd-cli has said nothing for {} s", hang.as_secs_f64());
            end(child.child());
            sent = Some((Sent::Hung, Instant::now()));
        }

        // Woken by what a reader reads, or by the time, whichever comes first.
        match rx.recv_timeout(TICK) {
            Ok(news) => {
                take(news, sink, &mut family);
                arrived = true;
            }
            Err(RecvTimeoutError::Timeout) => {}
            // The readers are done, so nothing will wake the loop: it wakes itself, and often.
            Err(RecvTimeoutError::Disconnected) => thread::sleep(SHORT),
        }
    };
    child.ended();

    // What the readers had left when the pipes closed.
    let mut reader = joined(out).unwrap_or_default();
    let stderr = joined(err).unwrap_or_default();
    drain(&rx, sink, &mut family);
    hand(reader.finish(), sink, &mut family);
    preview(dir, &mut preview_seen, sink);

    Watched {
        status,
        sent: sent.map(|(sent, _)| sent),
        stderr,
        tail: reader.tail().to_vec(),
        stage: reader.stage(),
        family,
    }
}

/// Hands `sink` every event in the channel by now; whether sd-cli said anything since the last time.
fn drain(rx: &Receiver<News>, sink: &mut dyn FnMut(Event), family: &mut Option<String>) -> bool {
    let mut heard = false;
    while let Ok(news) = rx.try_recv() {
        heard = true;
        take(news, sink, family);
    }
    heard
}

/// Hands `sink` what one piece of the output holds.
fn take(news: News, sink: &mut dyn FnMut(Event), family: &mut Option<String>) {
    if let News::Out(events) = news {
        hand(events, sink, family);
    }
}

/// Hands `sink` the `events`, keeping the model family sd-cli reported.
fn hand(events: Vec<Event>, sink: &mut dyn FnMut(Event), family: &mut Option<String>) {
    for event in events {
        if let Event::Family(found) = &event {
            *family = Some(found.clone());
        }
        sink(event);
    }
}

/// Reads sd-cli's standard output to its end, keeping the log and turning out events; the reader, which holds what
/// it last heard.
fn read_out(mut pipe: impl Read, mut log: Option<File>, tx: Sender<News>) -> Reader {
    let mut reader = Reader::new();
    let mut chunk = [0u8; CHUNK];
    // To the end whatever the loop does: sd-cli must never wait on a pipe nobody reads.
    while let Ok(read) = pipe.read(&mut chunk)
        && read > 0
    {
        note(&mut log, &chunk[..read]);
        let _ = tx.send(News::Out(reader.feed(&chunk[..read])));
    }
    reader
}

/// Reads sd-cli's standard error to its end, keeping the log; everything that was read.
fn read_err(mut pipe: impl Read, mut log: Option<File>, tx: Sender<News>) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut chunk = [0u8; CHUNK];
    while let Ok(read) = pipe.read(&mut chunk)
        && read > 0
    {
        kept.extend_from_slice(&chunk[..read]);
        note(&mut log, &chunk[..read]);
        let _ = tx.send(News::Err);
    }
    kept
}

/// What a reader ended with; one that did not end well is said of, and taken as having found nothing.
fn joined<T>(reader: JoinHandle<T>) -> Option<T> {
    match reader.join() {
        Ok(found) => Some(found),
        Err(error) => {
            log::error!("gen: a reader of sd-cli's output {}", panic_of(error));
            None
        }
    }
}

/// What a panicking thread said, as well as it can be put.
fn panic_of(error: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = error.downcast_ref::<String>() {
        return message.clone();
    }
    error
        .downcast_ref::<&str>()
        .map(|message| (*message).to_owned())
        .unwrap_or_else(|| "nothing put into words".to_owned())
}

/// The log of `dir`, opened for adding to; `None` when it cannot be, which is said of instead.
fn append(dir: &Path) -> Option<File> {
    let path = dir.join(LOG);
    match OpenOptions::new().create(true).append(true).open(&path) {
        Ok(file) => Some(file),
        Err(error) => {
            log::warn!("gen: could not open {} for the log: {error}", path.display());
            None
        }
    }
}

/// Adds `bytes` to the log. One that cannot be written to is let go of, said of.
fn note(log: &mut Option<File>, bytes: &[u8]) {
    if let Some(file) = log
        && let Err(error) = file.write_all(bytes)
    {
        log::error!("gen: could not write the log of sd-cli: {error}");
        *log = None;
    }
}

/// Hands `sink` the preview file once it stands otherwise than when it was last read. One that is half written
/// cannot be read: its time is not taken, and it is looked at again.
fn preview(dir: &Path, seen: &mut Option<(SystemTime, u64)>, sink: &mut dyn FnMut(Event)) {
    let path = dir.join(PREVIEW);
    let Ok(file) = std::fs::metadata(&path) else {
        return;
    };
    let Ok(modified) = file.modified() else {
        return;
    };
    let stands = (modified, file.len());
    if *seen == Some(stands) {
        return;
    }
    let Ok(image) = std::fs::read(&path)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| SheetImage::from_png(&bytes))
    else {
        return;
    };
    *seen = Some(stands);
    sink(Event::Preview(Arc::new(image)));
}

/// Sends sd-cli SIGTERM, which ends it at once: it has no handler for the signal.
#[cfg(unix)]
fn end(child: &mut Child) {
    // SAFETY: kill sends a signal and does nothing else. The pid is the child's own, and no wait has let go of
    // it, so it is no other process's.
    unsafe { kill(child.id() as i32, SIGTERM) };
}

#[cfg(not(unix))]
fn end(child: &mut Child) {
    let _ = child.kill();
}

/// The pictures sd-cli wrote to `dir`: the first `count` of them, while they are there.
fn pictures(dir: &Path, count: u32) -> Result<Vec<Picture>> {
    let mut pictures = Vec::new();
    for at in 0..count as usize {
        let path = output(dir, at);
        let Ok(png) = std::fs::read(&path) else {
            break;
        };
        let image = SheetImage::from_png(&png)
            .with_context(|| format!("the picture {} it wrote cannot be read", path.display()))?;
        pictures.push(Picture { png, image });
    }
    Ok(pictures)
}

/// How a run ended, from how sd-cli went. The folder is kept when there is something in it to look into.
fn outcome(watched: Watched, count: u32, hang: Duration, dir: &Path, seconds: f64) -> Outcome {
    let failed = |message: String| Outcome::Failed {
        message,
        dir: dir.to_owned(),
    };
    if watched.status.success() {
        return match pictures(dir, count) {
            // It finished well, though it was asked to stop or taken for hung: its pictures are whole.
            Ok(pictures) if !pictures.is_empty() => {
                if pictures.len() < count as usize {
                    log::warn!(
                        "gen: sd-cli wrote {} pictures of the {} asked for",
                        pictures.len(),
                        count
                    );
                }
                log::info!("gen: sd-cli ended well in {seconds} s with {} pictures", pictures.len());
                remove(dir);
                Outcome::Done {
                    pictures,
                    family: watched.family,
                    seconds,
                }
            }
            Ok(_) => failed(no_picture(&watched.stderr, dir)),
            Err(error) => failed(format!("sd-cli ended well, but {error:#}")),
        };
    }
    if watched.sent == Some(Sent::Asked) {
        log::info!("gen: sd-cli was stopped after {seconds} s");
        remove(dir);
        return Outcome::Stopped;
    }
    let message = if watched.sent == Some(Sent::Hung) {
        format!(
            "sd-cli said nothing for {} s, and was taken for hung",
            hang.as_secs_f64()
        )
    } else {
        failure(&watched.stderr, &watched.tail, &watched.status, watched.stage)
    };
    log::warn!("gen: sd-cli failed after {seconds} s: {message}");
    failed(message)
}

/// Why a run that ended well has no picture: what sd-cli said of it, when it said anything.
fn no_picture(stderr: &[u8], dir: &Path) -> String {
    let said = error(stderr).map_or_else(String::new, |found| format!(": {found}"));
    format!("sd-cli ended well but wrote no picture to {}{said}", dir.display())
}

/// Takes the folder of a run away, nothing in it being left to look into.
fn remove(dir: &Path) {
    if let Err(error) = std::fs::remove_dir_all(dir) {
        log::warn!("gen: could not remove {}: {error}", dir.display());
    }
}

/// Why sd-cli failed, as well as can be said: the error it wrote, else that it was ended by SIGTERM, else that it
/// gave up while doing what, else the last line it said, else how it ended.
fn failure(stderr: &[u8], tail: &[String], status: &ExitStatus, stage: Stage) -> String {
    // ggml gives up by aborting when the graphics card cannot give it memory. Of why it writes three lines, each
    // passed on by sd-cli as an error and the first of them the one to show, and then a backtrace: not a failure
    // of the run's own, so it is said apart from how sd-cli otherwise ended.
    if ended_by_abort(status) {
        let why = errors(stderr).iter().chain(tail.iter())
            .find(|line| line.to_ascii_lowercase().contains("error"))
            .or_else(|| tail.last())
            .map_or_else(String::new, |line| format!(": {}", bare(line)));
        return format!("sd-cli gave up while {}{why}", doing(stage));
    }
    if let Some(found) = error(stderr) {
        return found;
    }
    if ended_by_sigterm(status) {
        return "sd-cli was ended by SIGTERM, which nothing here asked for".to_owned();
    }
    tail.last().map_or_else(|| format!("sd-cli ended with {status}"), |last| bare(last))
}

/// A line of what ggml wrote, without the `ggml:` it puts before each.
fn bare(line: &str) -> String {
    line.trim_start_matches("ggml:").trim().to_owned()
}

/// Whether a failure's message says the graphics card ran out of memory, as ggml says it either way round.
pub fn ran_out(message: &str) -> bool {
    let said = message.to_ascii_lowercase();
    said.contains("out of memory") || said.contains("out_of_memory")
}

/// What sd-cli was doing, as a line says it.
fn doing(stage: Stage) -> &'static str {
    match stage {
        Stage::Loading => "loading",
        Stage::Sampling => "sampling",
        Stage::Decoding => "decoding",
    }
}

/// Whether `status` is a death by abort: by the signal, or as a shell tells it, with the exit code 134.
fn ended_by_abort(status: &ExitStatus) -> bool {
    status.code() == Some(128 + SIGABRT) || killed_by(status) == Some(SIGABRT)
}

/// Whether `status` is a death by SIGTERM: by the signal, or as a shell tells it, with the exit code 143.
fn ended_by_sigterm(status: &ExitStatus) -> bool {
    status.code() == Some(143) || killed_by(status) == Some(SIGTERM)
}

/// The signal that ended the process, when one did.
#[cfg(unix)]
fn killed_by(status: &ExitStatus) -> Option<i32> {
    status.signal()
}

#[cfg(not(unix))]
fn killed_by(_status: &ExitStatus) -> Option<i32> {
    None
}

#[cfg(test)]
mod tests {
    use std::{process::Command, thread};

    use super::{
        Cancel, Request, Stage, Version, ended_by_sigterm, failure, killed_by, prepare, ran_out, reference,
        version_in,
    };
    use crate::request::{INIT, MASK};
    use sprite_core::{Mask, image::SheetImage};

    /// How a small program ended.
    fn ended(program: &str, args: &[&str]) -> std::process::ExitStatus {
        Command::new(program).args(args).status().expect("the program runs")
    }

    /// A picture of one colour, to be shown to sd-cli.
    fn flat(w: i32, h: i32) -> SheetImage {
        let mut image = SheetImage::new(w, h);
        for pixel in image.bgra.chunks_exact_mut(4) {
            pixel.copy_from_slice(&[10, 20, 30, 255]);
        }
        image
    }

    #[test]
    fn the_pictures_shown_are_written_where_sd_cli_is_told_to_read_them() {
        let root = std::env::temp_dir().join(format!("sprite-gen-shown-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("gen-1-0");
        std::fs::create_dir_all(&dir).expect("the folder");
        let mut mask = Mask::new(5, 5);
        mask.cover[7] = 128;
        let request = Request {
            refs: vec![flat(20, 12), flat(8, 8)],
            init: Some((flat(5, 5), 0.5)),
            mask: Some(mask),
            ..Request::default()
        };
        prepare(&request, &dir).expect("written");
        let read = |path: std::path::PathBuf| {
            let bytes = std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
            SheetImage::from_png(&bytes).expect("a PNG")
        };
        // Each where argv names it, each the picture given, pixel for pixel.
        for (at, size) in [(20, 12), (8, 8)].into_iter().enumerate() {
            let image = read(reference(&dir, at));
            assert_eq!((image.w, image.h), size, "the reference {at}");
            assert_eq!(image.bgra, flat(size.0, size.1).bgra, "the reference {at}");
        }
        let init = read(dir.join(INIT));
        assert_eq!((init.w, init.h), (5, 5));
        assert_eq!(init.bgra, flat(5, 5).bgra);
        // The mask is written as a picture of one channel: white where it covers, black elsewhere.
        let mask = read(dir.join(MASK));
        assert_eq!((mask.w, mask.h), (5, 5));
        for y in 0..5 {
            for x in 0..5 {
                let white = if (x, y) == (2, 1) { 255 } else { 0 };
                assert_eq!(mask.pixel(x, y), Some([white, white, white, 255]), "({x}, {y})");
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancel_asked_through_any_copy_is_asked_of_all() {
        let cancel = Cancel::default();
        let other = cancel.clone();
        assert!(!cancel.asked() && !other.asked());
        other.ask();
        assert!(cancel.asked(), "they ask the same run");
        assert!(other.asked());
        // Asked for good.
        other.ask();
        assert!(cancel.asked());
    }

    #[test]
    fn the_version_is_its_first_line_and_the_commit_it_names() {
        let line = "stable-diffusion.cpp version master-1127-79dc7ca-3-g82c19c8, commit 82c19c8";
        assert_eq!(
            version_in(format!("{line}\n").as_bytes(), b""),
            Some(Version {
                line: line.to_owned(),
                commit: Some("82c19c8".to_owned()),
            })
        );
        // The commit ends at a space.
        let found = version_in(b"sd version 1, commit abc123 built yesterday\n", b"").expect("a line");
        assert_eq!(found.commit.as_deref(), Some("abc123"));
        assert_eq!(version_in(b"sd version 1\n", b"").expect("a line").commit, None);
        assert_eq!(
            version_in(b"sd version 1, commit ", b"").expect("a line").commit,
            None,
            "nothing after the word"
        );
        // A line on the standard error alone, the first of those that say something.
        let found = version_in(b"\n  \n", b"sd version 2, commit deadbee\n").expect("a line");
        assert_eq!(found.line, "sd version 2, commit deadbee");
        assert_eq!(found.commit.as_deref(), Some("deadbee"));
        assert_eq!(version_in(b"", b" \n"), None);
    }

    /// The last lines of a run, as the reader keeps them.
    fn said(lines: &[&str]) -> Vec<String> {
        lines.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn a_failure_is_told_by_what_sd_cli_said_and_otherwise_by_how_it_ended() {
        let failed = ended("sh", &["-c", "exit 1"]);
        assert_eq!(
            failure(b"[E] one --- a.cpp:1\n", &said(&["last line"]), &failed, Stage::Loading),
            "one",
            "the error it wrote comes first"
        );
        assert_eq!(
            failure(b"no error here\n", &said(&["ggml: last line"]), &failed, Stage::Sampling),
            "last line"
        );
        assert_eq!(
            failure(b"", &said(&[]), &failed, Stage::Loading),
            "sd-cli ended with exit status: 1"
        );
        // As a shell tells of a death by SIGTERM.
        assert!(ended_by_sigterm(&ended("sh", &["-c", "exit 143"])));
        assert!(!ended_by_sigterm(&ended("true", &[])));
    }

    #[test]
    #[cfg(unix)]
    fn giving_up_on_the_memory_of_the_graphics_card_is_said_to_be_that() {
        // What ggml writes when the card cannot give it memory, as ggml_cuda_error does, passed on by sd-cli with
        // its own mark of an error; then it aborts. The same lines as the reader keeps them, without the mark.
        let stderr = b"[E] ggml: CUDA error: out of memory\n\
                       [E] ggml:   current device: 0, in function alloc at /src/ggml/src/ggml-cuda/ggml-cuda.cu:667\n\
                       [E] ggml:   allocation_result\n";
        let lines = [
            "ggml: CUDA error: out of memory",
            "ggml:   current device: 0, in function alloc at /src/ggml/src/ggml-cuda/ggml-cuda.cu:667",
            "ggml:   allocation_result",
        ];
        // As a shell tells of a death by SIGABRT, and by the signal itself.
        let mut child = Command::new("sh").args(["-c", "kill -ABRT $$"]).spawn().expect("sh starts");
        let by_signal = child.wait().expect("it ended");
        assert_eq!(killed_by(&by_signal), Some(super::SIGABRT));
        for status in [&ended("sh", &["-c", "exit 134"]), &by_signal] {
            // Of what it wrote to the standard error, or of what it said: the line that says why.
            assert_eq!(
                failure(stderr, &said(&[]), status, Stage::Decoding),
                "sd-cli gave up while decoding: CUDA error: out of memory",
                "{status}"
            );
            assert_eq!(
                failure(b"", &said(&lines), status, Stage::Decoding),
                "sd-cli gave up while decoding: CUDA error: out of memory",
                "{status}"
            );
        }
        // Nothing among the lines that says why: the last of them, and where it gave up all the same.
        assert_eq!(
            failure(b"", &said(&lines[2..]), &by_signal, Stage::Decoding),
            "sd-cli gave up while decoding: allocation_result"
        );
        assert_eq!(
            failure(b"", &said(&[]), &by_signal, Stage::Sampling),
            "sd-cli gave up while sampling"
        );
        // Not a death by abort: the last of the lines of error is the failure, as ever.
        assert_eq!(
            failure(stderr, &said(&[]), &ended("sh", &["-c", "exit 1"]), Stage::Decoding),
            "ggml:   allocation_result"
        );
        // The card having run out is known from either way of saying it, and from nothing else.
        assert!(ran_out("sd-cli gave up while decoding: CUDA error: out of memory"));
        assert!(ran_out("CUDA_ERROR_OUT_OF_MEMORY"));
        assert!(!ran_out("generate failed: cannot read model family from '/models/x.gguf'"));
    }

    #[test]
    #[cfg(unix)]
    fn a_death_by_sigterm_that_nothing_asked_for_is_said_to_be_one() {
        let mut child = Command::new("sleep").arg("100").spawn().expect("sleep starts");
        super::end(&mut child);
        let killed = child.wait().expect("it ended");
        assert!(ended_by_sigterm(&killed));
        assert_eq!(
            failure(b"", &said(&["last line"]), &killed, Stage::Loading),
            "sd-cli was ended by SIGTERM, which nothing here asked for"
        );
        assert_eq!(
            failure(b"[E] one\n", &said(&[]), &killed, Stage::Loading),
            "one",
            "an error it wrote is said first"
        );
    }

    #[test]
    #[cfg(unix)]
    fn a_child_ends_with_the_thread_that_started_it() {
        // The closure runs between fork and exec, for the thread that forked. Gone with that thread, the child is
        // ended by SIGTERM, and not left to run out its time.
        let child = thread::spawn(|| {
            let mut command = Command::new("sleep");
            command.arg("100");
            super::die_with_parent(&mut command);
            command.spawn()
        })
        .join()
        .expect("the thread ends well")
        .expect("sleep starts");
        let mut child = child;
        let status = child.wait().expect("it ends");
        assert_eq!(
            super::killed_by(&status),
            Some(super::SIGTERM),
            "ended by SIGTERM, and not by its own time: {status}"
        );
    }
}
