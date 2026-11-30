//! A stand-in for `sd-cli` for the tests: the same arguments, the same kind of output and pictures, in
//! milliseconds, with no model and no GPU.
//!
//! What it does is chosen by the name it is started by, so that tests on parallel threads cannot get in each
//! other's way, as they would by an environment variable a child inherits whole. A test links the binary into a
//! scratch folder under a name holding a word, and hands that path to `run`. The first of these words in the
//! name of the file decides, and, the file saying nothing, the first in the rest of the path (a test may keep
//! the word in a folder):
//!
//! A `--mask` is honoured as the real one honours it: where it is white the picture is drawn again, and the rest
//! of the picture to start from stays as it is. One given with no picture to start from ends the run, as the real
//! one refuses it.
//!
//! - `hang`: the opening lines, then nothing for ten minutes. `stubborn`: the same, ignoring SIGTERM.
//! - `fail`: the errors of a model that is not there, and exit 1. `oom`: the error of too little memory, and
//!   exit 1.
//! - `sigterm`: the opening lines, then an end by SIGTERM of its own.
//! - `silent`: nothing for a while, then the pictures, and exit 0.
//! - `chatty`: 200 KB of lines that mean nothing, then a normal run.
//! - `garbage`: output that matches no rule, then the pictures, and exit 0.
//! - `nofile`: all a normal run says, but no picture, and exit 0.
//! - `tight`: a card that is nearly full. Asked to decode in tiles (`--vae-tiling`), a normal run; without it, as
//!   `abort`.
//! - anything else: a normal run.
//!
//! A name holding `other` has `--version` tell of another commit, `deadbee`.
//!
//! `SD_CLI_FAKE` and `SD_CLI_FAKE_VERSION` stand in when the name says nothing. `SD_CLI_FAKE_STEP_MS` is how long
//! a sampling step takes, 30 ms unless it says, and `SD_CLI_FAKE_SILENT_MS` how long `silent` is, 1500 ms.

use std::{
    ffi::OsString,
    io::{self, Write},
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use sprite_core::{Mask, SheetImage, mask, pixelate::{self, Resample}};

/// What `--version` says of the build the crate was tried against.
const VERSION: &str = "stable-diffusion.cpp version master-1127-79dc7ca-3-g82c19c8, commit 82c19c8";

/// What `--version` says to a name holding `other`: another commit.
const OTHER_VERSION: &str = "stable-diffusion.cpp version master-1127-79dc7ca-3-gdeadbee, commit deadbee";

const SIGTERM: i32 = 15;
const SIGABRT: i32 = 6;

/// What the fake does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Normal,
    Fail,
    Oom,
    /// Up to the decoding, where ggml gives up on the memory of the graphics card.
    Abort,
    /// The card nearly full: `Abort` unless the decoding is asked to be in tiles, else a normal run.
    Tight,
    Hang,
    Stubborn,
    Sigterm,
    Silent,
    Chatty,
    Garbage,
    Nofile,
}

impl Mode {
    /// From the name the fake was started by: the first of the words in the name of its file, then the first in
    /// the whole path (a test may keep the word in the folder), else what `SD_CLI_FAKE` says, else a normal run.
    fn of(name: &str) -> Self {
        const WORDS: [(&str, Mode); 11] = [
            ("hang", Mode::Hang),
            ("abort", Mode::Abort),
            ("tight", Mode::Tight),
            ("stubborn", Mode::Stubborn),
            ("fail", Mode::Fail),
            ("oom", Mode::Oom),
            ("silent", Mode::Silent),
            ("chatty", Mode::Chatty),
            ("garbage", Mode::Garbage),
            ("nofile", Mode::Nofile),
            ("sigterm", Mode::Sigterm),
        ];
        let file = std::path::Path::new(name)
            .file_name()
            .map_or_else(String::new, |file| file.to_string_lossy().into_owned());
        for part in [file, name.to_owned()] {
            for (word, mode) in WORDS {
                if part.contains(word) {
                    return mode;
                }
            }
        }
        match std::env::var("SD_CLI_FAKE").as_deref() {
            Ok("fail") => Self::Fail,
            Ok("oom") => Self::Oom,
            Ok("hang") => Self::Hang,
            Ok("stubborn") => Self::Stubborn,
            Ok("sigterm") => Self::Sigterm,
            Ok("silent") => Self::Silent,
            Ok("chatty") => Self::Chatty,
            Ok("garbage") => Self::Garbage,
            Ok("nofile") => Self::Nofile,
            Ok("abort") => Self::Abort,
            Ok("tight") => Self::Tight,
            _ => Self::Normal,
        }
    }
}

/// What the fake was asked, as far as it reads.
struct Asked {
    width: Option<i32>,
    height: Option<i32>,
    seed: i64,
    steps: u32,
    count: u32,
    method: String,
    out: Option<OsString>,
    preview: Option<PathBuf>,
    /// Every `-r`, in order.
    refs: Vec<PathBuf>,
    init: Option<PathBuf>,
    /// `--vae-tiling` was given.
    tiled: bool,
    mask: Option<PathBuf>,
}

impl Asked {
    /// Reads the arguments, each value being the argument after its flag.
    fn read() -> Self {
        let mut asked = Self {
            width: None,
            height: None,
            seed: -1,
            steps: 8,
            count: 1,
            method: "euler".to_owned(),
            out: None,
            preview: None,
            refs: Vec::new(),
            init: None,
            tiled: false,
            mask: None,
        };
        let mut args = std::env::args_os().skip(1);
        while let Some(arg) = args.next() {
            let mut value = || args.next();
            match arg.as_encoded_bytes() {
                b"-W" => asked.width = value().and_then(number),
                b"-H" => asked.height = value().and_then(number),
                b"-s" => asked.seed = value().and_then(number).unwrap_or(-1),
                b"--steps" => asked.steps = value().and_then(number).unwrap_or(8),
                b"-b" => asked.count = value().and_then(number).unwrap_or(1),
                b"--sampling-method" => {
                    asked.method = value().map_or("euler".to_owned(), |found| found.to_string_lossy().into_owned());
                }
                b"-o" => asked.out = value(),
                b"--preview-path" => asked.preview = value().map(PathBuf::from),
                // Read, and nothing done with it: the real one has its LoRAs from the tags in it.
                b"-p" => {
                    let _ = value();
                }
                b"-r" => asked.refs.extend(value().map(PathBuf::from)),
                b"-i" => asked.init = value().map(PathBuf::from),
                b"--vae-tiling" => asked.tiled = true,
                b"--mask" => asked.mask = value().map(PathBuf::from),
                _ => {}
            }
        }
        asked
    }
}

/// The number in `value`, when it is one.
fn number<T: std::str::FromStr>(value: OsString) -> Option<T> {
    value.to_str().and_then(|text| text.parse().ok())
}

/// What the fake does with what it was asked, saying what the real one says as it goes.
struct Run<'a> {
    asked: &'a Asked,
    /// The size of the pictures: what was asked, or that of the first picture shown.
    width: i32,
    height: i32,
    /// The seed the colour comes from: one of the moment when none was given.
    seed: i64,
    step: Duration,
    /// The picture to start from and the mask over it, where both are given: the mask's part of every picture is
    /// drawn again, and the rest stays.
    masked: Option<(SheetImage, Mask)>,
}

impl<'a> Run<'a> {
    fn of(asked: &'a Asked) -> Self {
        let read = |path: &PathBuf| std::fs::read(path).ok().and_then(|bytes| SheetImage::from_png(&bytes).ok());
        let shown = asked
            .refs
            .first()
            .or(asked.init.as_ref())
            .and_then(|path| read(path));
        // As the real one: a size asked for by both sides is the size written, and without one the canvas
        // follows the first picture shown, or is 512 square.
        let (width, height) = match (asked.width, asked.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => (width, height),
            _ => match shown {
                Some(image) => (image.w, image.h),
                None => (asked.width.unwrap_or(512), asked.height.unwrap_or(512)),
            },
        };
        let seed = if asked.seed < 0 {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |since| i64::from(since.subsec_nanos()))
        } else {
            asked.seed
        };
        let masked = match (&asked.mask, &asked.init) {
            (Some(mask), Some(init)) => match (read(mask), read(init)) {
                // The mask is a picture of one channel, white where it covers: read by its light.
                (Some(mask), Some(init)) => Some((init, Mask::of_light(&mask))),
                // A mask it cannot read ends it, as a picture it cannot read does.
                _ => {
                    eprintln!("[E] load image from '{}' failed", mask.display());
                    std::process::exit(1);
                }
            },
            _ => None,
        };
        Self {
            asked,
            width,
            height,
            seed,
            step: Duration::from_millis(step_ms()),
            masked,
        }
    }

    /// A normal run, from its first line to its last. `pictures` says whether any is written.
    fn going(&self, pictures: bool) {
        cuda();
        self.opening();
        for batch in 0..self.asked.count {
            self.sample(batch, pictures);
        }
        line(format!(
            "[I] {}/{} images saved --- main.cpp:484",
            self.asked.count, self.asked.count
        ));
    }

    /// As a normal run up to the decoding of the first picture, where ggml gives up on the memory of the
    /// graphics card: the three lines it writes of why, then a death by abort, as the real one's.
    fn gives_up(&self) -> ! {
        cuda();
        self.opening();
        self.started();
        let steps = self.asked.steps;
        for done in 1..=steps {
            pause(self.step);
            out(&bar(true, done as usize, steps as usize, &speed(self.step), None));
        }
        out("\n");
        line(format!(
            "[I] sampling completed, taking {:.2}s --- sampling.cpp:99",
            (self.step * steps).as_secs_f64()
        ));
        loading(&[16, 50, 69, 128], 128, "12.09MB/s");
        // On the standard error, each marked as an error, as the real one passes ggml's lines on.
        eprintln!("[E] ggml: CUDA error: out of memory");
        eprintln!("[E] ggml:   current device: 0, in function alloc at /src/ggml/src/ggml-cuda/ggml-cuda.cu:667");
        eprintln!("[E] ggml:   allocation_result");
        io::stdout().flush().expect("said to the end");
        end_by(SIGABRT)
    }

    /// The opening lines, up to the sampling that may not come.
    fn opening(&self) {
        line("[I] Detected model family: Fake (sd-cli-fake) --- generation.cpp:124");
        loading(&[16, 65, 152, 209, 296, 397], 397, "17.09MB/s");
        line(
            "[I] loading tensors completed, taking 1.00s (read: 0.94s, memcpy: 0.00s, convert: 0.00s, \
             copy_to_backend: 0.00s) --- model_loader.cpp:1451",
        );
        line("[I] computing condition graph completed, taking 2209 ms --- conditioner.hpp:3420");
        // The diffusion model loads late, as the real one's does.
        loading(&[15, 51, 85, 118, 150, 189, 221, 257, 265], 265, "1.64GB/s");
        line(
            "[I] loading tensors completed, taking 1.60s (read: 1.53s, memcpy: 0.00s, convert: 0.00s, \
             copy_to_backend: 0.00s) --- model_loader.cpp:1451",
        );
    }

    /// That the sampling has started, said once for each picture of the batch, as the real one says it.
    fn started(&self) {
        line(format!(
            "[I] sampling started: method={}, steps={} --- sampling.cpp:60",
            self.asked.method, self.asked.steps
        ));
    }

    /// Picture `batch` of the batch sampled, decoded and saved, the preview rewritten before each step.
    fn sample(&self, batch: u32, pictures: bool) {
        let steps = self.asked.steps;
        self.started();
        // The time left is told when the whole job should take a while, as the real one tells it.
        let long = self.step * (steps * self.asked.count) > Duration::from_secs(15);
        for done in 1..=steps {
            if pictures && let Some(path) = &self.asked.preview {
                let _ = std::fs::write(path, self.preview(batch, done).png().expect("the preview as a PNG"));
            }
            pause(self.step);
            let eta = long.then(|| self.step * (steps - done));
            out(&bar(true, done as usize, steps as usize, &speed(self.step), eta));
        }
        out("\n");
        line(format!(
            "[I] sampling completed, taking {:.2}s --- sampling.cpp:99",
            (self.step * steps).as_secs_f64()
        ));
        // The VAE.
        loading(&[16, 50, 69, 128], 128, "12.09MB/s");
        line(
            "[I] loading tensors completed, taking 0.60s (read: 0.14s, memcpy: 0.00s, convert: 0.19s, \
             copy_to_backend: 0.10s) --- model_loader.cpp:1451",
        );
        // Asked to decode in tiles, the real one draws a bar a tile, 7 by 7 of them for a 1024 x 1024 canvas,
        // as it draws a step of the sampling.
        if self.asked.tiled {
            for tile in 1..=49 {
                out(&bar(true, tile, 49, "7.10it/s", None));
            }
            out("\n");
        }
        line("[I] computing vae decode graph completed, taking 2.88s --- vae.hpp:372");
        let path = self.out_file(batch);
        if pictures {
            std::fs::write(&path, self.picture(batch).png().expect("the picture as a PNG"))
                .expect("the picture is written");
        }
        line(format!(
            "[I] save result image {batch} to '{}' (success) --- main.cpp:451",
            path.display()
        ));
    }

    /// Every picture of the batch written, and nothing said.
    fn write_all(&self) {
        for batch in 0..self.asked.count {
            let path = self.out_file(batch);
            std::fs::write(&path, self.picture(batch).png().expect("the picture as a PNG"))
                .expect("the picture is written");
        }
    }

    /// Where picture `batch` goes: `-o`, with its `%03d` taken by the number.
    fn out_file(&self, batch: u32) -> PathBuf {
        self.asked.out.as_ref().map_or_else(
            || PathBuf::from(format!("out-{batch:03}.png")),
            |out| PathBuf::from(out.to_string_lossy().replace("%03d", &format!("{batch:03}"))),
        )
    }

    /// A picture of the canvas: red, green and blue from the seed, and red the further along by the batch.
    fn picture(&self, batch: u32) -> SheetImage {
        self.shaded(self.width, self.height, batch, self.asked.steps)
    }

    /// The preview: a sixteenth of the canvas each way and at least a pixel, `done` of the way up to the colour.
    fn preview(&self, batch: u32, done: u32) -> SheetImage {
        self.shaded((self.width / 16).max(1), (self.height / 16).max(1), batch, done)
    }

    /// A `w x h` picture in the colour of the seed, `done` of the steps of the way up from black.
    fn shaded(&self, w: i32, h: i32, batch: u32, done: u32) -> SheetImage {
        let steps = i64::from(self.asked.steps.max(1));
        let up = |channel: i64| (channel * i64::from(done) / steps) as u8;
        // Blue, green, red, alpha.
        let pixel = [
            up((self.seed >> 16) & 0xff),
            up((self.seed >> 8) & 0xff),
            up(self.seed & 0xff).wrapping_add(batch as u8),
            255,
        ];
        let mut image = SheetImage::new(w.max(1), h.max(1));
        for at in image.bgra.chunks_exact_mut(4) {
            at.copy_from_slice(&pixel);
        }
        if let Some((init, mask)) = &self.masked {
            // Outside the mask the picture to start from stays: as it is over the canvas, and at another size each
            // of them taken to that size.
            let (init, mask) = if (image.w, image.h) == (init.w, init.h) {
                (init.clone(), mask.clone())
            } else {
                (
                    pixelate::resized(init, image.w, image.h, Resample::Nearest),
                    mask.resized(image.w, image.h),
                )
            };
            for (at, at_mut) in image.bgra.chunks_exact_mut(4).enumerate() {
                if mask.cover[at] < mask::SOLID {
                    at_mut.copy_from_slice(&init.bgra[at * 4..at * 4 + 4]);
                }
            }
        }
        image
    }
}

/// The name the fake was started by. The first argument says it: a link to the binary keeps its own name there,
/// where the file it leads to would not.
fn name() -> String {
    std::env::args_os()
        .next()
        .or_else(|| std::env::current_exe().ok().map(PathBuf::into_os_string))
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What `--version` says: another commit to a name holding `other`, else what `SD_CLI_FAKE_VERSION` says, else
/// the build the crate was tried against.
fn version(name: &str) -> String {
    if name.contains("other") {
        return OTHER_VERSION.to_owned();
    }
    std::env::var("SD_CLI_FAKE_VERSION").unwrap_or_else(|_| VERSION.to_owned())
}

/// How long a sampling step takes.
fn step_ms() -> u64 {
    std::env::var("SD_CLI_FAKE_STEP_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(30)
}

/// How long `silent` says nothing.
fn silent() -> Duration {
    let ms = std::env::var("SD_CLI_FAKE_SILENT_MS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1500);
    Duration::from_millis(ms)
}

/// A bar as the real one draws it: fifty places, then how far and how fast, and the time left when it is said.
fn bar(sampling: bool, done: usize, total: usize, speed: &str, eta: Option<Duration>) -> String {
    let places = 50 * done / total.max(1);
    let mut bar = String::from("\r  |");
    if sampling && places > 0 {
        // A head of `>`, which is `=` like the rest once the end is reached.
        bar.push_str(&"=".repeat(places - 1));
        bar.push(if done >= total { '=' } else { '>' });
    } else {
        bar.push_str(&"#".repeat(places));
    }
    bar.push_str(&" ".repeat(50 - places));
    bar.push_str(&format!("| {done}/{total} - {speed}"));
    if let Some(eta) = eta {
        bar.push_str(&format!(" - ETA {:02}:{:02}", eta.as_secs() / 60, eta.as_secs() % 60));
    }
    bar.push_str("\x1b[K");
    bar
}

/// A loading bar as it grows, and the end of its line, as the real one leaves it.
fn loading(done: &[usize], total: usize, speed: &str) {
    for done in done {
        out(&bar(false, *done, total, speed, None));
    }
    out("\n");
}

/// The speed of a step, as the real one writes it.
fn speed(step: Duration) -> String {
    format!("{:.2}s/it", step.as_secs_f64())
}

/// A line of the standard output, ended.
fn line(text: impl AsRef<str>) {
    println!("{}", text.as_ref());
}

/// A piece of the standard output, not ended: written at once, as a bar must be to be seen.
fn out(text: &str) {
    print!("{text}");
    let _ = io::stdout().flush();
}

/// The two lines the real one writes to its standard error as it starts.
fn cuda() {
    eprintln!("ggml_cuda_init: found 1 CUDA devices (Total VRAM: 7704 MiB):");
    eprintln!("  Device 0: NVIDIA GeForce RTX 5060, compute capability 12.0, VMM: yes, VRAM: 7704 MiB");
}

/// What the real one says of a model that is not there. The run ends with 1.
fn fail() -> ! {
    cuda();
    eprintln!(
        "[E] cannot inspect model source '/nonexistent/model.safetensors': No such file or directory \
               --- model_loader_files.cpp:32"
    );
    eprintln!(
        "[E] generate failed: cannot read model family from '/nonexistent/model.safetensors' \
               --- main.cpp:815"
    );
    std::process::exit(1);
}

/// What the real one says when the model does not fit in memory. The run ends with 1.
fn oom() -> ! {
    cuda();
    eprintln!(
        "[E] generate failed: line 60, column 14: qwen_image_2_1 segment 3/34 \
               (qwen_image_2_1.transformer_blocks.1) failed during weight preparation: execution engine \
               cannot make enough memory available on CUDA0: need 1450.36 MB device / 1003.09 MB budget, \
               available 1393.86 MB device / unlimited budget --- main.cpp:815"
    );
    std::process::exit(1);
}

/// Output that matches no rule of the reader, with `\r` and `\x1b[K` in it, the last line left unended.
fn garbage() {
    let text = concat!(
        "neither a bar nor a message\r\n",
        "  |=== 1/x - y ===|\x1b[K\r",
        "Detected model genus: Fake (not a family) --- generation.cpp:1\n",
        "\x1b[K\r  |#####| 16/397 - 17.09MB/s\x1b[K\n",
        "[I] LoRA tensors have been ignored, lora_file_path = /nowhere --- lora.hpp:1\n",
        "[W] can not found lorax /nowhere --- common.cpp:1\n",
        "[I] save result images 0 to '/nowhere' (success) --- main.cpp:1\n",
        "[I] sampling initiated: method=euler, steps=8 --- sampling.cpp:60\n",
        "unterminated tail"
    );
    out(text);
}

/// 200 KB of lines that mean nothing, more than a pipe holds: a run that did not read would wait on it.
fn fillers() {
    let mut written = 0;
    for n in 0.. {
        let line = format!("[V] {} --- filler.cpp:{n}", "filler ".repeat(9));
        println!("{line}");
        written += line.len() + 1;
        if written >= 200 * 1024 {
            return;
        }
    }
}

/// Has the fake ignore the signal `number`, as a program with a handler for it holds out.
fn ignore(number: i32) {
    unsafe extern "C" {
        fn signal(signum: i32, handler: usize) -> usize;
    }
    // SAFETY: signal says what a signal does, and no more; SIG_IGN, 1, is to ignore it.
    unsafe { signal(number, 1) };
}

/// Ends the fake by the signal `number` of its own, as a process dying of it does.
fn end_by(number: i32) -> ! {
    unsafe extern "C" {
        fn raise(sig: i32) -> i32;
    }
    // SAFETY: raise sends a signal to this process itself, and touches nothing else.
    unsafe { raise(number) };
    // Not reached, the signal having no handler: should it be, the end is the same as a shell would tell it.
    std::process::exit(128 + number);
}

fn pause(time: Duration) {
    std::thread::sleep(time);
}

fn main() {
    let name = name();
    if std::env::args_os().skip(1).any(|arg| arg == "--version") {
        println!("{}", version(&name));
        return;
    }
    let asked = Asked::read();
    // As the real one: a mask says what is drawn again of a picture to start from, so there has to be one.
    if asked.mask.is_some() && asked.init.is_none() {
        eprintln!("[E] mask_image requires init_image --- generation_image.cpp:135");
        std::process::exit(1);
    }
    // As the real one: a picture it is shown that it cannot read ends it at once.
    for path in asked.refs.iter().chain(asked.init.iter()) {
        let read = std::fs::read(path).is_ok_and(|bytes| SheetImage::from_png(&bytes).is_ok());
        if !read {
            eprintln!("[E] failed to load image '{}': it is not there as a PNG", path.display());
            std::process::exit(1);
        }
    }
    let mode = Mode::of(&name);
    let run = Run::of(&asked);
    match mode {
        Mode::Fail => fail(),
        Mode::Oom => oom(),
        Mode::Hang | Mode::Stubborn => {
            if mode == Mode::Stubborn {
                ignore(SIGTERM);
            }
            cuda();
            run.opening();
            pause(Duration::from_secs(600));
        }
        Mode::Sigterm => {
            cuda();
            run.opening();
            end_by(SIGTERM);
        }
        Mode::Silent => {
            pause(silent());
            run.write_all();
        }
        Mode::Chatty => {
            fillers();
            run.going(true);
        }
        Mode::Garbage => {
            cuda();
            garbage();
            run.write_all();
        }
        Mode::Nofile => run.going(false),
        // On a card that is nearly full the decoding fits only in tiles.
        Mode::Tight if !asked.tiled => run.gives_up(),
        Mode::Tight => run.going(true),
        Mode::Abort => run.gives_up(),
        Mode::Normal => run.going(true),
    }
    let _ = io::stdout().flush();
}
