//! sd-cli's standard output turned into events as it arrives.

use std::{borrow::Cow, path::PathBuf, sync::Arc, time::Duration};

use sprite_core::SheetImage;

/// What sd-cli is doing. A run is taken to be loading until it says `sampling started`, sampling until it says
/// `sampling completed`, and decoding after, until a next picture says `sampling started` again; nothing says
/// `Loading`, as loading bars come and go around the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    Loading,
    Sampling,
    Decoding,
}

/// One thing learned of a run while it goes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Stage(Stage),
    /// A sampling step: `done` of `total`, with the time left when sd-cli says it.
    Step {
        done: u32,
        total: u32,
        eta: Option<Duration>,
    },
    /// The model family sd-cli made out, with its file: `Qwen Image 2.1 (qwen-image-2.1-turbo-Q4_K_M.gguf)`.
    Family(String),
    /// Picture `n` of the batch is written.
    Saved(u32),
    /// The picture as it stands, from the preview file. [`Reader`] never makes this; `run` reads the file.
    Preview(Arc<SheetImage>),
    /// A LoRA was applied to one model part: the same LoRA comes once for each part it touches.
    LoraApplied(PathBuf),
    /// A LoRA that was asked for and not found. The run goes on without it.
    LoraMissing(PathBuf),
}

/// Turns sd-cli's standard output into events as it arrives, keeping what is not a whole piece yet.
#[derive(Clone, Debug)]
pub struct Reader {
    /// What has arrived and is not a whole piece yet.
    rest: Vec<u8>,
    /// What sd-cli was last found doing.
    stage: Stage,
    /// The last few pieces that said something, the newest last, for when the run ends without saying why.
    tail: Vec<String>,
}

impl Reader {
    /// A reader of a run that has said nothing yet.
    pub fn new() -> Self {
        Self {
            rest: Vec::new(),
            stage: Stage::Loading,
            tail: Vec::new(),
        }
    }

    /// The events in what is whole by now, after `bytes` joined the rest.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Event> {
        let Self { rest, stage, tail } = self;
        rest.extend_from_slice(bytes);
        let mut events = Vec::new();
        let mut from = 0;
        while let Some(at) = cut(&rest[from..]) {
            read(&rest[from..from + at], stage, tail, &mut events);
            // Past the piece and what cut it.
            from += at + cut_len(rest[from + at]);
        }
        rest.drain(..from);
        events
    }

    /// The events in what was left, now that the stream has ended.
    pub fn finish(&mut self) -> Vec<Event> {
        let Self { rest, stage, tail } = self;
        let mut events = Vec::new();
        if !rest.is_empty() {
            read(rest, stage, tail, &mut events);
        }
        rest.clear();
        events
    }

    /// The last piece that said something, without where it came from.
    #[cfg(test)]
    pub(crate) fn last(&self) -> Option<&str> {
        self.tail.last().map(String::as_str)
    }

    /// The last few pieces that said something, the newest last.
    pub(crate) fn tail(&self) -> &[String] {
        &self.tail
    }

    /// What sd-cli was last found doing.
    pub(crate) fn stage(&self) -> Stage {
        self.stage
    }
}

impl Default for Reader {
    fn default() -> Self {
        Self::new()
    }
}

/// Every line of what sd-cli wrote to its standard error that starts with `[E]`, in their order, without the
/// place each came from.
pub fn errors(stderr: &[u8]) -> Vec<String> {
    stderr
        .split(|&byte| byte == b'\n')
        .filter_map(|line| line.strip_prefix(b"[E]"))
        .map(|message| text(whole(spaces(message))).trim_end().to_owned())
        .collect()
}

/// The last of the lines of what sd-cli wrote to its standard error that start with `[E]`; `None` when there is
/// none.
pub fn error(stderr: &[u8]) -> Option<String> {
    errors(stderr).pop()
}

/// Where the next `\r`, `\n` or `\x1b[K` starts in `bytes`. `None` when none is whole by now: a `\x1b` or `\x1b[`
/// at the end may still grow into one, so nothing past it is whole.
fn cut(bytes: &[u8]) -> Option<usize> {
    for at in 0..bytes.len() {
        match bytes[at] {
            b'\r' | b'\n' => return Some(at),
            0x1b if bytes[at..].starts_with(b"\x1b[K") => return Some(at),
            0x1b if bytes.len() - at < 3 => return None,
            _ => {}
        }
    }
    None
}

/// How long the cut that starts with `byte` is.
fn cut_len(byte: u8) -> usize {
    if byte == 0x1b { 3 } else { 1 }
}

/// How many of the last pieces that said something are kept.
const KEPT: usize = 6;

/// Keeps `piece` among the last few that said something.
fn said(tail: &mut Vec<String>, piece: String) {
    tail.push(piece);
    if tail.len() > KEPT {
        tail.remove(0);
    }
}

/// The events in one whole `piece`, as many as it holds; `stage` is kept as sd-cli is found.
fn read(piece: &[u8], stage: &mut Stage, tail: &mut Vec<String>, events: &mut Vec<Event>) {
    if let Some(bar) = bar(piece) {
        // A loading bar says nothing and changes nothing. A sampling bar is a step of the sampling, which is
        // between a `sampling started` and its `sampling completed`. The tiles of a VAE encoding or decoding in
        // tiles are drawn as sampling bars are, and say nothing.
        if bar.sampling && *stage == Stage::Sampling {
            events.push(Event::Step {
                done: bar.done,
                total: bar.total,
                eta: bar.eta,
            });
        }
        said(tail, text(piece).trim().to_owned());
        return;
    }
    let piece = trim(piece);
    if piece.is_empty() {
        return;
    }
    said(tail, text(whole(piece)).trim_end().to_owned());
    if let Some(rest) = after(piece, b"Detected model family: ") {
        events.push(Event::Family(text(whole(rest)).trim_end().to_owned()));
    } else if let Some(rest) = after(piece, b"LoRA tensors have been applied, lora_file_path = ") {
        events.push(Event::LoraApplied(path(whole(rest))));
    } else if let Some(rest) = after(piece, b"can not found lora ") {
        events.push(Event::LoraMissing(path(whole(rest))));
    } else if holds(piece, b"sampling started") && *stage != Stage::Sampling {
        *stage = Stage::Sampling;
        events.push(Event::Stage(Stage::Sampling));
    } else if holds(piece, b"sampling completed") {
        *stage = Stage::Decoding;
        events.push(Event::Stage(Stage::Decoding));
    } else if let Some((saved, _)) = after(piece, b"save result image ").and_then(digits) {
        events.push(Event::Saved(saved));
    }
}

/// A progress bar as it stands.
struct Bar {
    done: u32,
    total: u32,
    eta: Option<Duration>,
    /// Whether it is a sampling bar, `=` and `>`, and not a loading one, `#`.
    sampling: bool,
}

/// The bar in `piece` when it holds one: a `|`, and after the last of them `done/total - speed`.
fn bar(piece: &[u8]) -> Option<Bar> {
    let at = piece.iter().rposition(|&byte| byte == b'|')?;
    let tail = spaces(&piece[at + 1..]);
    let (done, tail) = digits(tail)?;
    let tail = tail.strip_prefix(b"/")?;
    let (total, tail) = digits(tail)?;
    // The speed follows, or has not come yet.
    let tail = spaces(tail).strip_prefix(b"-")?;
    if !tail.is_empty() && !tail[0].is_ascii_whitespace() {
        return None;
    }
    Some(Bar {
        done,
        total,
        eta: after(tail, b" - ETA ").and_then(eta),
        sampling: piece[..at].iter().any(|byte| *byte == b'=' || *byte == b'>'),
    })
}

/// The number `bytes` start with, and what comes after it; `None` when they start with no digit.
fn digits(bytes: &[u8]) -> Option<(u32, &[u8])> {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit())
        .unwrap_or(bytes.len());
    let number = std::str::from_utf8(&bytes[..end]).ok()?.parse().ok()?;
    Some((number, &bytes[end..]))
}

/// The time in `mm:ss` or `h:mm:ss` at the start of `bytes`.
fn eta(bytes: &[u8]) -> Option<Duration> {
    let end = bytes
        .iter()
        .position(|byte| !byte.is_ascii_digit() && *byte != b':')
        .unwrap_or(bytes.len());
    let mut seconds = 0u64;
    for part in std::str::from_utf8(&bytes[..end]).ok()?.split(':') {
        seconds = seconds * 60 + part.parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(seconds))
}

/// What comes after the first `phrase` in `bytes`.
fn after<'a>(bytes: &'a [u8], phrase: &[u8]) -> Option<&'a [u8]> {
    let at = bytes.windows(phrase.len()).position(|window| window == phrase)?;
    Some(&bytes[at + phrase.len()..])
}

/// Whether `bytes` holds `phrase`.
fn holds(bytes: &[u8], phrase: &[u8]) -> bool {
    bytes.windows(phrase.len()).any(|window| window == phrase)
}

/// `bytes` up to where they say they came from, ` --- file:line`, when they say.
fn whole(bytes: &[u8]) -> &[u8] {
    let end = bytes
        .windows(5)
        .position(|window| window == b" --- ")
        .unwrap_or(bytes.len());
    &bytes[..end]
}

/// `bytes` without the space at their ends.
fn trim(bytes: &[u8]) -> &[u8] {
    let from = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let to = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(from, |at| at + 1);
    &bytes[from..to]
}

/// `bytes` without the space they start with.
fn spaces(bytes: &[u8]) -> &[u8] {
    let from = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[from..]
}

/// `bytes` as text, what is not UTF-8 let go of.
fn text(bytes: &[u8]) -> Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}

/// `bytes` as the path they are.
#[cfg(unix)]
fn path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;

    std::ffi::OsString::from_vec(bytes.to_vec()).into()
}

/// `bytes` as a path, read as text where the system has no other way.
#[cfg(not(unix))]
fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(text(bytes).as_ref())
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, time::Duration};

    use super::{Event, Reader, Stage, error};

    /// A fixture of what the real sd-cli wrote, as it was captured.
    fn fixture(name: &str) -> Vec<u8> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
        std::fs::read(format!("{path}{name}")).expect("the fixture is there")
    }

    /// The events in all of `bytes`, read as one piece.
    fn events(bytes: &[u8]) -> Vec<Event> {
        let mut reader = Reader::new();
        let mut events = reader.feed(bytes);
        events.extend(reader.finish());
        events
    }

    /// Among `events`, the ones a run is followed by, in their order.
    fn markers(events: &[Event]) -> Vec<Event> {
        events
            .iter()
            .filter(|event| matches!(event, Event::Family(_) | Event::Stage(_) | Event::Saved(_)))
            .cloned()
            .collect()
    }

    /// The steps among `events`: how many are done of how many, with the time left when it is said.
    fn steps(events: &[Event]) -> Vec<(u32, u32, Option<Duration>)> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Step { done, total, eta } => Some((*done, *total, *eta)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_qwen_run_is_its_family_its_steps_and_what_it_did() {
        let events = events(&fixture("qwen-stdout.txt"));
        assert_eq!(
            events.first(),
            Some(&Event::Family(
                "Qwen Image 2.1 (qwen-image-2.1-turbo-Q4_K_M.gguf)".to_owned()
            ))
        );
        let steps = steps(&events);
        assert_eq!(steps.len(), 8);
        for (at, &(done, total, _)) in steps.iter().enumerate() {
            assert_eq!((done, total), ((at + 1) as u32, 8));
        }
        // The time left is said until the last step, which has none, and shrinks all the way.
        assert_eq!(steps[0].2, Some(Duration::from_secs(33)));
        assert_eq!(steps[6].2, Some(Duration::from_secs(1)));
        assert_eq!(steps[7].2, None);
        assert!(steps.windows(2).all(|pair| pair[0].2 > pair[1].2));
        assert_eq!(
            markers(&events),
            [
                Event::Family("Qwen Image 2.1 (qwen-image-2.1-turbo-Q4_K_M.gguf)".to_owned()),
                Event::Stage(Stage::Sampling),
                Event::Stage(Stage::Decoding),
                Event::Saved(0),
            ]
        );
        // The loading bars, before, in the middle and after, say nothing.
        assert_eq!(events.len(), 12, "{events:?}");
    }

    #[test]
    fn a_batch_of_two_is_sampled_twice_and_saved_twice() {
        let events = events(&fixture("sd15-stdout-verbose.txt"));
        assert_eq!(
            events.first(),
            Some(&Event::Family("SD 1.x (v1-5-pruned-emaonly.safetensors)".to_owned()))
        );
        let steps = steps(&events);
        assert_eq!(steps.len(), 16, "eight steps for each of the two pictures");
        let mut done: Vec<u32> = (1..=8).collect();
        done.extend(1..=8);
        assert_eq!(steps.iter().map(|&(done, _, _)| done).collect::<Vec<_>>(), done);
        assert!(
            steps.iter().all(|&(_, total, eta)| total == 8 && eta.is_none()),
            "a fast run is told no time left: {steps:?}"
        );
        // The sampling stage comes back for the second picture: the decoding of the first ended the first.
        assert_eq!(
            markers(&events),
            [
                Event::Family("SD 1.x (v1-5-pruned-emaonly.safetensors)".to_owned()),
                Event::Stage(Stage::Sampling),
                Event::Stage(Stage::Decoding),
                Event::Stage(Stage::Sampling),
                Event::Stage(Stage::Decoding),
                Event::Saved(0),
                Event::Saved(1),
            ]
        );
    }

    #[test]
    fn a_decoding_in_tiles_is_not_read_as_steps() {
        // The real one draws a bar a tile, 7 by 7 of them for 1024 x 1024, as it draws a step of the sampling.
        let events = events(&fixture("qwen-stdout-tiled.txt"));
        let steps = steps(&events);
        assert_eq!(steps.len(), 8, "eight steps and no tiles: {steps:?}");
        assert!(steps.iter().all(|&(_, total, _)| total == 8));
        assert_eq!(
            markers(&events),
            [
                Event::Family("Qwen Image 2.1 (qwen-image-2.1-turbo-Q4_K_M.gguf)".to_owned()),
                Event::Stage(Stage::Sampling),
                Event::Stage(Stage::Decoding),
                Event::Saved(0),
            ]
        );
        assert_eq!(events.len(), 12, "{events:?}");
    }

    #[test]
    fn the_tiles_of_a_base_picture_encoded_in_tiles_are_not_read_as_steps_either() {
        // A base picture given to be drawn again from is encoded before the sampling: in tiles too, as many
        // bars, before a word of sampling.
        let events = events(&fixture("qwen-stdout-tiled-img2img.txt"));
        let steps = steps(&events);
        assert_eq!(steps.len(), 7, "{steps:?}");
        for (at, &(done, total, _)) in steps.iter().enumerate() {
            assert_eq!((done, total), ((at + 1) as u32, 7));
        }
        assert_eq!(
            markers(&events),
            [
                Event::Family("Qwen Image 2.1 (qwen-image-2.1-turbo-Q4_K_M.gguf)".to_owned()),
                Event::Stage(Stage::Sampling),
                Event::Stage(Stage::Decoding),
                Event::Saved(0),
            ]
        );
        assert_eq!(events.len(), 11, "{events:?}");
    }

    #[test]
    fn a_lora_is_said_applied_once_for_every_model_part_it_touches() {
        let events = events(&fixture("lora-stdout.txt"));
        let path = PathBuf::from("/home/dzj/comfyui-models/loras/简易线条小插图_v1.0.safetensors");
        let applied: Vec<&PathBuf> = events
            .iter()
            .filter_map(|event| match event {
                Event::LoraApplied(path) => Some(path),
                _ => None,
            })
            .collect();
        // The text encoder and the diffusion model, of the one LoRA: twice the same path.
        assert_eq!(applied, [&path, &path]);
        assert!(!events.iter().any(|event| matches!(event, Event::LoraMissing(_))));
        assert_eq!(events.last(), Some(&Event::Saved(0)));
    }

    #[test]
    fn a_lora_that_is_not_found_is_said_once_and_the_run_goes_on() {
        let events = events(&fixture("lora-missing-stdout.txt"));
        assert_eq!(
            events.first(),
            Some(&Event::LoraMissing(PathBuf::from(
                "/home/dzj/comfyui-models/loras/no_such_lora"
            )))
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, Event::LoraMissing(_)))
                .count(),
            1
        );
        assert_eq!(events.last(), Some(&Event::Saved(0)));
    }

    #[test]
    fn the_same_bytes_read_in_any_pieces_give_the_same_events() {
        for name in [
            "qwen-stdout.txt",
            "qwen-stdout-tiled.txt",
            "qwen-stdout-tiled-img2img.txt",
            "sd15-stdout-verbose.txt",
            "lora-stdout.txt",
            "lora-missing-stdout.txt",
        ] {
            let bytes = fixture(name);
            let whole = events(&bytes);

            // A byte at a time.
            let mut reader = Reader::new();
            let mut one = Vec::new();
            for byte in &bytes {
                one.extend(reader.feed(&[*byte]));
            }
            one.extend(reader.finish());
            assert_eq!(one, whole, "{name}, a byte at a time");

            // Pieces of lengths nothing decides, cut anywhere, `\x1b[K` among them.
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            let mut reader = Reader::new();
            let mut torn = Vec::new();
            let mut from = 0;
            while from < bytes.len() {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let to = (from + 1 + (seed % 37) as usize).min(bytes.len());
                torn.extend(reader.feed(&bytes[from..to]));
                from = to;
            }
            torn.extend(reader.finish());
            assert_eq!(torn, whole, "{name}, in pieces of any length");
        }
    }

    #[test]
    fn what_is_not_whole_stays_until_it_is() {
        let mut reader = Reader::new();
        assert!(reader.feed(b"[I] Detected model family: Qw").is_empty());
        // The bar waits for the rest of what ends it.
        let events = reader.feed(
            b"en --- generation.cpp:124\n[I] sampling started: method=euler, steps=2 --- sampling.cpp:60\n\
              \r  |======>   | 1/2 - 1.0s/it\x1b",
        );
        assert_eq!(
            events,
            [
                Event::Family("Qwen".to_owned()),
                Event::Stage(Stage::Sampling),
            ]
        );
        assert_eq!(
            reader.feed(b"[K"),
            [Event::Step {
                done: 1,
                total: 2,
                eta: None,
            }]
        );
        assert!(reader.finish().is_empty(), "nothing is left");
        assert_eq!(reader.last(), Some("|======>   | 1/2 - 1.0s/it"));

        // A stream that ends on a line that is not ended still says it.
        let mut reader = Reader::new();
        assert!(
            reader
                .feed(b"[I] save result image 3 to '/x' (success) --- main")
                .is_empty()
        );
        assert_eq!(reader.finish(), [Event::Saved(3)]);
        assert_eq!(reader.last(), Some("[I] save result image 3 to '/x' (success)"));
    }

    #[test]
    fn what_matches_no_rule_gives_nothing() {
        let text = concat!(
            "[V] System Info: \n",
            "   SSE3 = 1 |    SSSE3 = 1 |    REPACK = 1 |  --- main.cpp:603\n",
            "\r  |###                                               |  16/397 -  17.09MB/s\x1b[K",
            "\r  |##################################################| 397/397 -   4.31GB/s\x1b[K\n",
            // A bar drawn as a sampling bar is, outside a sampling: here before any says it started.
            "\r  |=>                                                |  1/49 -   2.91it/s - ETA 00:16\x1b[K",
            "\r  |==================================================| 49/49 -  29.41it/s - ETA 00:00\x1b[K\n",
            "[V] split prompt \"1/8 - a\" to tokens [] --- bpe_tokenizer.cpp:245\n",
            "[I] save result images 0 to '/x'\n",
            "[W] can not found lorax /x\n",
            "[I] Detected model genus: x\n",
        );
        let mut reader = Reader::new();
        assert!(reader.feed(text.as_bytes()).is_empty());
        assert!(reader.finish().is_empty());
        assert_eq!(reader.last(), Some("[I] Detected model genus: x"));
    }

    #[test]
    fn the_time_left_is_read_in_minutes_or_in_hours() {
        let mut reader = Reader::new();
        let events = reader.feed(
            b"[I] sampling started: method=euler, steps=100 --- sampling.cpp:60\n\
              \r  |=>      | 1/100 - 1.0s/it - ETA 1:02:03\x1b[K\r  |=>      | 2/100 - 1.0s/it - ETA 59:59\x1b[K",
        );
        assert_eq!(
            steps(&events),
            [
                (1, 100, Some(Duration::from_secs(3723))),
                (2, 100, Some(Duration::from_secs(3599))),
            ]
        );
    }

    #[test]
    fn the_error_is_the_last_of_what_went_to_the_standard_error() {
        assert_eq!(error(&fixture("qwen-stderr.txt")), None);
        assert_eq!(error(b""), None);
        assert_eq!(
            error(&fixture("missing-model-stderr.txt")).as_deref(),
            Some("generate failed: cannot read model family from '/nonexistent/model.safetensors'")
        );
        let oom = error(&fixture("oom-error.txt")).expect("the error");
        assert!(oom.starts_with("generate failed: line 60, column 14: "), "{oom}");
        assert!(oom.ends_with("unlimited budget"), "without where it came from: {oom}");
        // A line the stream ended on is said as far as it went.
        assert_eq!(
            error(b"[E] one --- a.cpp:1\n[E] two\n[E] three --- b.cpp:2"),
            Some("three".to_owned())
        );
    }
}
