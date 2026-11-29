//! The generating view: pictures asked of `sd-cli` from a prompt, shown on the canvas in place of the document,
//! and made into frames of it. The editor only says whether the view is open and hands the canvas what is to show;
//! everything asked and answered is here.

pub mod left;
pub mod pictures;
pub mod right;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Context as _;
use ely_core::forms::{InputEvent, TextInput};
use gpui::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, SharedString, Task, WeakEntity, Window,
};
use sprite_core::{Document, SheetImage, pixelate::{self, Pixelate, Resample}};
use sprite_gen::{Cancel, Event, Outcome, Picture, Stage};

use crate::{
    app::Editor,
    i18n,
    settings::{Edit, Encoder, Generator, Kind, Profile},
};

/// The sizes the canvas can be asked for as they stand.
pub const PRESETS: [(i32, i32); 4] = [(1024, 1024), (768, 1024), (1024, 768), (1536, 640)];

/// What `sd-cli` wants a side of the canvas to be a multiple of: Qwen Image 2.1 asks for 32.
pub(super) const MULTIPLE: i32 = 32;

/// A side of the canvas past this is not asked for.
const LARGEST: i32 = 2048;

/// How often what `sd-cli` said is looked at, and whether it has ended.
const FOLLOWED: Duration = Duration::from_millis(40);

/// A picture asked of the model from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reference {
    /// A frame of the document, by its place and as it stood when it was taken: changed since, and what was taken
    /// is what is asked of still.
    Frame { index: usize, version: u64 },
    File(PathBuf),
}

/// Which picture the canvas is the size of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Canvas {
    Reference,
    Frame,
    Preset(usize),
    Custom,
}

/// A place among the files of the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Model,
    Vae,
    Encoder(usize),
    Vision,
}

/// A picture that came back, and what it shows once pixelated as asked.
struct Made {
    picture: Picture,
    shown: Arc<SheetImage>,
}

/// How far a generation has come.
pub struct Progress {
    pub stage: Stage,
    /// The steps done of those there are, and how long the rest is expected to take.
    pub step: Option<(u32, u32, Option<Duration>)>,
    pub since: Instant,
    /// The size asked for; a preview is stretched to it.
    pub size: (i32, i32),
}

/// What the view knows of `sd-cli`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tool {
    /// Not looked for yet.
    Asking,
    /// It answered; `other` when it is not the commit the view was tried against.
    Ready { line: String, other: bool },
    /// Why it cannot be run.
    Missing(String),
}

/// The generating view. The editor opens and closes it; it shows pictures on the editor's canvas and asks the
/// editor to take one into the document.
pub struct Studio {
    doc: Entity<Document>,
    /// The editor, which shows the canvas and keeps the settings; held weakly.
    editor: WeakEntity<Editor>,
    prompt: Entity<TextInput>,
    negative: Entity<TextInput>,
    /// Where `sd-cli` is and what else is remembered, as the settings have it.
    pub(super) generator: Generator,
    /// The model whose files and defaults stand in the view.
    pub(super) profile: Profile,
    /// Whether the model's files are laid out.
    pub(super) files: bool,
    /// Whether the negative prompt is laid out.
    negative_open: bool,
    pub(super) canvas: Canvas,
    pub(super) size: (i32, i32),
    /// How many times the frame's size the canvas is, when it follows the frame.
    pub(super) scale: u32,
    /// The seed; `None` is another one each time.
    pub(super) seed: Option<i64>,
    pub(super) steps: u32,
    pub(super) cfg: f32,
    /// How much of the base picture is drawn again, when a picture is changed from one.
    pub(super) strength: f32,
    pub(super) count: u32,
    /// The pictures asked of the model from, in their order, with their pixels as they stood when taken.
    pub(super) references: Vec<(Reference, Arc<SheetImage>)>,
    made: Vec<Made>,
    /// The result on show, by its place among them.
    pub(super) shown: Option<usize>,
    /// What the canvas shows over what it showed before: the result on show or the last preview.
    over: Option<Arc<SheetImage>>,
    pub(super) pixelate: Pixelate,
    /// The task that follows what `sd-cli` says until it has ended, and holds the one that waits for it; let go
    /// of, and the generation is not followed any more.
    working: Option<Task<()>>,
    /// How the generation under way is asked to stop.
    stopping: Option<Cancel>,
    pub(super) progress: Option<Progress>,
    pub(super) tool: Tool,
    /// Why the last generation did not come, or the last thing asked of the view could not be done.
    pub(super) problem: Option<SharedString>,
    /// The folder of the generation that failed, kept for looking into.
    failed: Option<PathBuf>,
    /// What the generation under way, or the one that ended last, was asked: kept so that it can be asked again
    /// as it was.
    asked: Option<(sprite_gen::Request, sprite_gen::Models)>,
    /// Whether the generation under way, or the one that ended last, was asked again with the decoding in tiles,
    /// the card having run out.
    again_tiled: bool,
    /// Something said of the generation that is no failure: that it is asked again, or how the pictures came.
    note: Option<SharedString>,
    /// The family `sd-cli` reported the model to be of.
    pub(super) family: Option<String>,
    /// How far the generation that ended last was read to have come: the last step it said and those there are.
    reached: Option<(u32, u32)>,
    /// Small pictures of the references and the results, kept while they are up to date.
    pub(super) thumbs: pictures::Thumbs,
    /// Where a generation's folder is made.
    root: PathBuf,
    /// The frame that was on show when the editor last opened the view, with its size: the one the canvas can
    /// follow, a result can go in, and a picture can be taken from.
    frame: Option<(usize, (i32, i32))>,
}

impl Studio {
    /// A view over `doc`, asking the models `generator` has. `window` is for the text fields.
    pub fn new(
        doc: Entity<Document>,
        editor: WeakEntity<Editor>,
        generator: Generator,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let prompt = cx.new(|cx| {
            TextInput::new(window, cx)
                .multi_line(3, 10)
                .placeholder_key("gen.prompt_placeholder")
        });
        let negative = cx.new(|cx| {
            TextInput::new(window, cx)
                .multi_line(1, 4)
                .placeholder_key("gen.negative_placeholder")
        });
        // Ctrl+Enter in the prompt asks for a picture.
        cx.subscribe_in(&prompt, window, |this, _, event: &InputEvent, _window, cx| {
            if *event == InputEvent::Submit {
                this.generate(cx);
            }
        })
        .detach();
        let mut studio = Self {
            doc,
            editor,
            prompt,
            negative,
            generator,
            profile: Profile::default(),
            files: false,
            negative_open: false,
            canvas: Canvas::Preset(0),
            size: (1024, 1024),
            scale: 1,
            seed: Some(42),
            steps: 8,
            cfg: 1.0,
            strength: 0.75,
            count: 1,
            references: Vec::new(),
            made: Vec::new(),
            shown: None,
            over: None,
            pixelate: Pixelate::default(),
            working: None,
            stopping: None,
            progress: None,
            tool: Tool::Asking,
            problem: None,
            failed: None,
            asked: None,
            again_tiled: false,
            note: None,
            family: None,
            reached: None,
            thumbs: pictures::Thumbs::default(),
            root: std::env::temp_dir().join("sprite-editor"),
            frame: None,
        };
        // Nothing is kept: the view is made while the editor is being updated, and the settings have it as it is.
        studio.profile_called(None, cx);
        studio.look_for_tool(cx);
        studio
    }

    /// The left column: the model, the prompt, the canvas and how it is asked, and the way to ask.
    pub fn left(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        left::view(self, window, cx)
    }

    /// The right column: the pictures asked of the model from, what came, and what is done to it before it is used.
    pub fn right(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        right::view(self, window, cx)
    }

    /// The prompt field.
    pub fn prompt(&self) -> &Entity<TextInput> {
        &self.prompt
    }

    /// The negative prompt field.
    pub fn negative(&self) -> &Entity<TextInput> {
        &self.negative
    }

    /// Whether the negative prompt is laid out.
    pub fn negative_open(&self) -> bool {
        self.negative_open
    }

    /// Lays out the negative prompt, or folds it away.
    pub fn toggle_negative(&mut self, cx: &mut Context<Self>) {
        self.negative_open = !self.negative_open;
        cx.notify();
    }

    /// The folder of the generation that failed last, kept for looking into.
    pub fn failed(&self) -> Option<&PathBuf> {
        self.failed.as_ref()
    }

    /// Whether a generation is under way.
    pub fn generating(&self) -> bool {
        self.working.is_some()
    }

    /// How far the generation under way has come, as the status bar says it: the steps done and those there are.
    pub fn steps_done(&self) -> Option<(u32, u32)> {
        self.progress
            .as_ref()
            .and_then(|progress| progress.step)
            .map(|(done, total, _)| (done, total))
    }

    /// What the canvas shows over what it showed before the view was opened, when something does.
    pub fn over(&self) -> Option<&Arc<SheetImage>> {
        self.over.as_ref()
    }

    /// What is known of `sd-cli`.
    pub fn tool(&self) -> &Tool {
        &self.tool
    }

    /// Why the last generation did not come, or the last thing asked of the view could not be done.
    pub fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    /// Something said of the generation that is no failure: that it is asked again, or how the pictures came.
    pub fn note(&self) -> Option<SharedString> {
        self.note.clone()
    }

    /// Whether the generation under way, or the one that ended last, was asked again with the decoding in tiles,
    /// the card having run out.
    pub fn asked_again(&self) -> bool {
        self.again_tiled
    }

    /// How far the generation that ended last was read to have come: the last step it said and those there are.
    pub fn reached(&self) -> Option<(u32, u32)> {
        self.reached
    }

    /// Says where `sd-cli` is, and looks what it is.
    pub fn set_cli(&mut self, cli: PathBuf, cx: &mut Context<Self>) {
        self.generator.cli = Some(cli);
        self.keep(cx);
        self.look_for_tool(cx);
        cx.notify();
    }

    /// Opens the file dialog for `sd-cli`, and takes what it picks.
    pub fn pick_cli(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(i18n::text(cx, "gen.choose_cli")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(path) = picked {
                let _ = this.update(cx, |studio, cx| studio.set_cli(path, cx));
            }
        })
        .detach();
    }

    // The model.

    /// Asks with the profile called `name`, or the one asked last, or the first; its files and its defaults stand
    /// in the view from now on, and are kept as the settings.
    pub fn choose_profile(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        self.profile_called(name, cx);
        self.keep(cx);
        cx.notify();
    }

    /// The same, keeping nothing: for a view that is being made.
    fn profile_called(&mut self, name: Option<&str>, cx: &Context<Self>) {
        if self.generator.profiles.is_empty() {
            // Nothing was ever said: one profile to say it in.
            self.generator.profiles.push(Profile {
                name: i18n::text(cx, "gen.profile_first").to_string(),
                ..Profile::default()
            });
        }
        let at = name
            .and_then(|name| {
                self.generator
                    .profiles
                    .iter()
                    .position(|profile| profile.name == name)
            })
            .or_else(|| {
                self.generator
                    .chosen
                    .as_ref()
                    .and_then(|chosen| {
                        self.generator
                            .profiles
                            .iter()
                            .position(|profile| &profile.name == chosen)
                    })
            })
            .unwrap_or(0);
        let profile = self.generator.profiles[at].clone();
        self.generator.chosen = Some(profile.name.clone());
        self.steps = profile.steps;
        self.cfg = profile.cfg;
        self.profile = profile;
    }

    /// Adds a profile with no file, and asks with it.
    pub fn add_profile(&mut self, cx: &mut Context<Self>) {
        let n = self.generator.profiles.len() + 1;
        let name = i18n::text_with(cx, "gen.profile_n", &[("n", &n.to_string())]).to_string();
        self.generator.profiles.push(Profile {
            name: name.clone(),
            ..Profile::default()
        });
        self.files = true;
        self.choose_profile(Some(&name), cx);
    }

    /// Asks with `profile` from now on: its files and its defaults stand in the view, and it is kept among the
    /// settings' models in place of one of its name, or added.
    pub fn set_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        self.steps = profile.steps;
        self.cfg = profile.cfg;
        self.family = None;
        self.profile = profile;
        self.keep(cx);
        cx.notify();
    }

    /// Lays out the model's files, or folds them away.
    pub fn toggle_files(&mut self, cx: &mut Context<Self>) {
        self.files = !self.files;
        cx.notify();
    }

    /// How much of the graphics card is left to other programs, in GiB; none when 0, and at most 4.
    pub fn set_reserve(&mut self, reserve: f64, cx: &mut Context<Self>) {
        let reserve = if reserve.is_finite() {
            reserve.clamp(0.0, 4.0) as f32
        } else {
            0.0
        };
        if self.generator.reserve != reserve {
            self.generator.reserve = reserve;
            self.changed(cx);
        }
    }

    /// How much of the graphics card is left to other programs, in GiB.
    pub fn reserve(&self) -> f32 {
        self.generator.reserve
    }

    /// Whether the VAE decodes in tiles: far less of the card at once, a few seconds more, the pixels slightly
    /// other. For when the card runs out.
    pub fn set_tiling(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.generator.vae_tiling != on {
            self.generator.vae_tiling = on;
            self.changed(cx);
        }
    }

    /// Whether the VAE decodes in tiles.
    pub fn tiling(&self) -> bool {
        self.generator.vae_tiling
    }

    /// Says the model is a whole checkpoint or the diffusion part alone.
    pub fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        self.profile.kind = kind;
        self.changed(cx);
    }

    /// Says how a picture is changed: by a reference and an instruction, or from a base picture.
    pub fn set_edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.profile.edit = edit;
        self.changed(cx);
    }

    /// Whether a picture is changed from a base picture, and not by references.
    pub fn is_img2img(&self) -> bool {
        self.profile.edit == Edit::Img2Img
    }

    /// Adds a text encoder to the model.
    pub fn add_encoder(&mut self, cx: &mut Context<Self>) {
        self.profile
            .text
            .push((Encoder::Llm, PathBuf::new()));
        self.changed(cx);
    }

    /// Takes the text encoder at `at` from the model.
    pub fn remove_encoder(&mut self, at: usize, cx: &mut Context<Self>) {
        if at < self.profile.text.len() {
            self.profile.text.remove(at);
            self.changed(cx);
        }
    }

    /// Says which kind of text encoder the one at `at` is.
    pub fn set_encoder(&mut self, (at, encoder): (usize, Encoder), cx: &mut Context<Self>) {
        if let Some(slot) = self.profile.text.get_mut(at) {
            slot.0 = encoder;
            self.changed(cx);
        }
    }

    /// A file of the model, by its place: the model, the VAE, an encoder, the vision projector.
    pub fn set_file(&mut self, (slot, path): (Slot, PathBuf), cx: &mut Context<Self>) {
        match slot {
            Slot::Model => self.profile.diffusion = path,
            Slot::Vae => self.profile.vae = Some(path),
            Slot::Encoder(at) => {
                if let Some(encoder) = self.profile.text.get_mut(at) {
                    encoder.1 = path;
                }
            }
            Slot::Vision => self.profile.vision = Some(path),
        }
        self.changed(cx);
    }

    /// Opens the file dialog for the file at `slot` of the model, and takes what it picks.
    pub fn pick_file_slot(&mut self, slot: Slot, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(i18n::text(cx, "gen.choose_file")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(path) = picked {
                let _ = this.update(cx, |studio, cx| studio.set_file((slot, path), cx));
            }
        })
        .detach();
    }

    // How it is asked.

    /// Says which picture the canvas is the size of.
    pub fn set_canvas(&mut self, canvas: Canvas, cx: &mut Context<Self>) {
        self.canvas = match canvas {
            // A preset named by its place, with none to stand for it: the first.
            Canvas::Preset(at) if at >= PRESETS.len() => Canvas::Preset(0),
            other => other,
        };
        if self.canvas == Canvas::Frame && !self.scales().contains(&self.scale) {
            self.scale = self.scale_for();
        }
        cx.notify();
    }

    /// The canvas asked for now.
    pub fn canvas(&self) -> Canvas {
        self.canvas
    }

    /// The size said by hand.
    pub fn size(&self) -> (i32, i32) {
        self.size
    }

    /// Says how wide the canvas is, when it is said by hand: rounded to the multiple `sd-cli` wants.
    pub fn set_width(&mut self, width: f64, cx: &mut Context<Self>) {
        self.size.0 = multiple_of(width, LARGEST);
        cx.notify();
    }

    /// Says how high the canvas is, when it is said by hand: rounded to the multiple `sd-cli` wants.
    pub fn set_height(&mut self, height: f64, cx: &mut Context<Self>) {
        self.size.1 = multiple_of(height, LARGEST);
        cx.notify();
    }

    /// Says how many times the frame's size the canvas is.
    pub fn set_scale(&mut self, scale: f64, cx: &mut Context<Self>) {
        let scale = scale.round().clamp(1.0, 32.0) as u32;
        self.scale = scale;
        cx.notify();
    }

    /// The seed as it stands; `None` is another one each time.
    pub fn seed(&self) -> Option<i64> {
        self.seed
    }

    /// Says the seed.
    pub fn set_seed(&mut self, seed: f64, cx: &mut Context<Self>) {
        let seed = seed.round();
        // A seed is a whole number that fits in the NumberInput's double and in what `sd-cli` parses: 32 bits.
        if seed.abs() <= f64::from(u32::MAX) {
            self.seed = Some(seed as i64);
        }
        cx.notify();
    }

    /// Whether the seed is another one each time; fixed again, it is the one it was, or 42.
    pub fn set_random(&mut self, random: bool, cx: &mut Context<Self>) {
        self.seed = if random {
            None
        } else {
            Some(self.seed.unwrap_or(42))
        };
        cx.notify();
    }

    /// The steps asked for.
    pub fn steps(&self) -> u32 {
        self.steps
    }

    /// Says how many steps are taken.
    pub fn set_steps(&mut self, steps: f64, cx: &mut Context<Self>) {
        self.steps = (steps.round() as u32).clamp(1, 150);
        self.changed(cx);
    }

    /// How much the text guides.
    pub fn cfg(&self) -> f32 {
        self.cfg
    }

    /// Says how much the text guides.
    pub fn set_cfg(&mut self, cfg: f64, cx: &mut Context<Self>) {
        self.cfg = (cfg as f32).clamp(0.0, 30.0);
        self.changed(cx);
    }

    /// How much of the base picture is drawn again.
    pub fn strength(&self) -> f32 {
        self.strength
    }

    /// Says how much of the base picture is drawn again.
    pub fn set_strength(&mut self, strength: f64, cx: &mut Context<Self>) {
        self.strength = (strength as f32).clamp(0.0, 1.0);
        cx.notify();
    }

    /// How many pictures come of one generation.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// Says how many pictures come of one generation.
    pub fn set_count(&mut self, count: f64, cx: &mut Context<Self>) {
        self.count = (count.round() as u32).clamp(1, 4);
        cx.notify();
    }

    /// The size of the canvas as it is asked for now, when there is one to ask for.
    pub fn canvas_size(&self) -> Option<(i32, i32)> {
        let size = match self.canvas {
            Canvas::Reference => self.references.first().map(|(_, image)| (image.w, image.h))?,
            Canvas::Frame => {
                let (w, h) = self.frame_size()?;
                (w * self.scale as i32, h * self.scale as i32)
            }
            Canvas::Preset(at) => PRESETS.get(at).copied()?,
            Canvas::Custom => self.size,
        };
        (size.0 > 0 && size.1 > 0).then_some(size)
    }

    /// Says which frame was on show when the editor opened the view, with its size; `None` when none was.
    pub fn entered(&mut self, frame: Option<(usize, (i32, i32))>, cx: &mut Context<Self>) {
        self.frame = frame;
        if self.canvas == Canvas::Frame && !self.scales().contains(&self.scale) {
            self.scale = self.scale_for();
        }
        cx.notify();
    }

    /// The size of the frame that was on show when the view was entered, when one was.
    pub fn frame_size(&self) -> Option<(i32, i32)> {
        self.frame.map(|(_, size)| size)
    }

    /// The frame's width, when there is one; for saying how large the canvas would be.
    pub fn frame_width(&self) -> i32 {
        self.frame_size().map_or(0, |size| size.0)
    }

    /// The frame's height, when there is one.
    pub fn frame_height(&self) -> i32 {
        self.frame_size().map_or(0, |size| size.1)
    }

    /// Whether there is a frame the canvas could follow, and a picture could be taken from.
    pub fn can_add_frame(&self) -> bool {
        self.frame.is_some()
    }

    /// How many times the frame's size the canvas can be: only such that both sides are multiples `sd-cli`
    /// wants, and neither past [`LARGEST`].
    pub fn scales(&self) -> Vec<u32> {
        let Some((w, h)) = self.frame_size() else {
            return Vec::new();
        };
        (1u32..=32)
            .filter(|scale| {
                let (w, h) = (w * *scale as i32, h * *scale as i32);
                w % MULTIPLE == 0 && h % MULTIPLE == 0 && w <= LARGEST && h <= LARGEST
            })
            .collect()
    }

    /// The multiple to open with: the largest whose longer side is 1024 at most, else the smallest.
    fn scale_for(&self) -> u32 {
        let Some((w, h)) = self.frame_size() else {
            return 1;
        };
        let scales = self.scales();
        scales
            .iter()
            .copied()
            .rev()
            .find(|scale| (w * *scale as i32).max(h * *scale as i32) <= 1024)
            .or_else(|| scales.first().copied())
            .unwrap_or(1)
    }

    /// How many times the frame's size the canvas is.
    pub fn scale(&self) -> u32 {
        self.scale
    }

    // The pictures asked of the model from.

    /// Takes the frame that was on show when the view was entered as a picture to ask of the model from.
    pub fn add_frame(&mut self, cx: &mut Context<Self>) {
        // The frame as it stands now, which may be other than it stood when the view was entered.
        let taken = self.frame.and_then(|(index, _)| {
            let doc = self.doc.read(cx);
            let frame = doc.frames.get(index)?;
            let picture = doc.frame_picture(index)?;
            let image = SheetImage::from_bgra(picture.w, picture.h, picture.bgra).ok()?;
            Some((
                Reference::Frame {
                    index,
                    version: frame.version,
                },
                Arc::new(image),
            ))
        });
        self.add_reference(taken, cx);
    }

    /// Takes the picture in `path` as one to ask of the model from.
    pub fn add_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let taken = SheetImage::load(&path)
            .ok()
            .map(|image| (Reference::File(path), Arc::new(image)));
        self.add_reference(taken, cx);
    }

    /// Opens the file dialog for a picture to ask of the model from, and takes what it picks.
    pub fn pick_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(i18n::text(cx, "gen.add_file")),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match prompt.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            if let Some(path) = picked {
                let _ = this.update(cx, |studio, cx| studio.add_file(path, cx));
            }
        })
        .detach();
    }

    fn add_reference(&mut self, taken: Option<(Reference, Arc<SheetImage>)>, cx: &mut Context<Self>) {
        match taken {
            Some(reference) => {
                self.references.push(reference);
                self.problem = None;
            }
            None => self.problem = Some(i18n::text(cx, "gen.no_frame")),
        }
        cx.notify();
    }

    /// How many pictures are asked of the model from.
    pub fn references_len(&self) -> usize {
        self.references.len()
    }

    /// The picture at `at` of those asked of the model from.
    pub fn reference(&self, at: usize) -> Option<Arc<SheetImage>> {
        self.references.get(at).map(|(_, image)| image.clone())
    }

    /// What the picture at `at` is, as a line says it: a frame by its number, a file by its name; and that the
    /// frame changed since, when it did.
    pub fn reference_name(&self, at: usize, cx: &gpui::App) -> SharedString {
        let Some((reference, _)) = self.references.get(at) else {
            return SharedString::default();
        };
        match reference {
            Reference::File(path) => path
                .file_name()
                .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
                .into(),
            Reference::Frame { index, version } => {
                let doc = self.doc.read(cx);
                let said = i18n::text_with(cx, "gen.reference_frame", &[("n", &(index + 1).to_string())]);
                let stands = doc
                    .frames
                    .get(*index)
                    .is_none_or(|frame| frame.version == *version);
                if stands {
                    said
                } else {
                    format!("{said}{}", i18n::text(cx, "gen.reference_stale")).into()
                }
            }
        }
    }

    /// Takes the picture at `at` away from those asked of the model from.
    pub fn remove_reference(&mut self, at: usize, _: &mut Window, cx: &mut Context<Self>) {
        if at < self.references.len() {
            self.references.remove(at);
            cx.notify();
        }
    }

    // Asking.

    /// What is asked of `sd-cli` as the view stands; what keeps it from being asked, as a line for the view.
    fn request(&self, cx: &gpui::App) -> Result<(sprite_gen::Request, sprite_gen::Models), SharedString> {
        if !self.profile.whole() {
            return Err(i18n::text(cx, "gen.needs_model"));
        }
        let prompt = self.prompt.read(cx).text().trim().to_string();
        if prompt.is_empty() {
            return Err(i18n::text(cx, "gen.needs_prompt"));
        }
        let Some(size) = self.canvas_size() else {
            return Err(i18n::text(cx, "gen.needs_size"));
        };
        let profile = &self.profile;
        let models = sprite_gen::Models {
            kind: match profile.kind {
                Kind::Checkpoint => sprite_gen::Kind::Checkpoint,
                Kind::Diffusion => sprite_gen::Kind::Diffusion,
            },
            diffusion: profile.diffusion.clone(),
            vae: profile.vae.clone(),
            text: profile
                .text
                .iter()
                .map(|(encoder, path)| {
                    let flag = match encoder {
                        Encoder::ClipL => sprite_gen::Encoder::ClipL,
                        Encoder::ClipG => sprite_gen::Encoder::ClipG,
                        Encoder::T5Xxl => sprite_gen::Encoder::T5Xxl,
                        Encoder::Llm => sprite_gen::Encoder::Llm,
                    };
                    (flag, path.clone())
                })
                .collect(),
            vision: profile.vision.clone(),
        };
        let pictures: Vec<SheetImage> = self
            .references
            .iter()
            .map(|(_, image)| (**image).clone())
            .collect();
        let (refs, init) = match self.profile.edit {
            Edit::Reference => (pictures, None),
            // Only the first picture is the base; the rest are not asked of.
            Edit::Img2Img => match pictures.into_iter().next() {
                Some(base) => (Vec::new(), Some((base, self.strength))),
                None => (Vec::new(), None),
            },
        };
        let request = sprite_gen::Request {
            prompt,
            negative: self.negative.read(cx).text().to_string(),
            size,
            seed: self
                .seed
                .map_or(sprite_gen::Seed::Random, sprite_gen::Seed::Fixed),
            steps: self.steps,
            cfg: self.cfg,
            method: self.profile.method.clone(),
            scheduler: None,
            sigmas: self.profile.sigmas.as_deref().and_then(parse_sigmas),
            preset: self
                .profile
                .sigmas
                .as_deref()
                .filter(|sigmas| parse_sigmas(sigmas).is_none())
                .map(str::to_owned),
            count: self.count,
            refs,
            init,
            reserve: (self.generator.reserve > 0.0).then_some(self.generator.reserve),
            vae_tiling: self.generator.vae_tiling,
            loras: self.profile.loras.clone(),
        };
        Ok((request, models))
    }

    /// For the screenshot check: the view set to ask `cli` for a picture from the seed 7 as `model` says, its size
    /// and its steps, and asked. Without a model a made-up one is asked for, which only the stand-in beside the
    /// editor takes for one, with the frame as the reference, 64 x 64 in one step. The size asked for.
    ///
    /// Said in an update of the view's own, not within the editor's: asking keeps the settings in the editor.
    pub fn check_setup(&mut self, cli: PathBuf, model: Option<Profile>, cx: &mut Context<Self>) -> anyhow::Result<(i32, i32)> {
        self.set_cli(cli, cx);
        match model {
            Some(model) => {
                self.set_profile(model, cx);
                self.set_canvas(Canvas::Preset(0), cx);
            }
            // A made-up model, which only the stand-in takes for one: a whole checkpoint, so no encoder is
            // asked for.
            None => {
                self.set_file((Slot::Model, PathBuf::from("/models/stand-in.safetensors")), cx);
                // The frame is the reference, and the canvas is said by hand, small enough to be whole on the
                // screen.
                self.add_frame(cx);
                self.set_canvas(Canvas::Custom, cx);
                self.set_width(64.0, cx);
                self.set_height(64.0, cx);
                self.set_steps(1.0, cx);
            }
        }
        self.set_seed(7.0, cx);
        let prompt = self.prompt().clone();
        prompt.update(cx, |input, cx| input.set_text("a blue slime", cx));
        let size = self
            .canvas_size()
            .context("the canvas has no size")?;
        self.generate(cx);
        Ok(size)
    }

    /// Asks `sd-cli` for pictures as the view stands. Nothing comes of it while a generation is under way.
    pub fn generate(&mut self, cx: &mut Context<Self>) {
        if self.working.is_some() {
            return;
        }
        self.problem = None;
        self.note = None;
        self.again_tiled = false;
        // What the failure before left for looking into goes now that it is asked again.
        if let Some(dir) = self.failed.take() {
            take_away(&dir);
        }
        let Some(cli) = self.generator.cli.clone() else {
            self.problem = Some(i18n::text(cx, "gen.no_cli"));
            cx.notify();
            return;
        };
        let (request, models) = match self.request(cx) {
            Ok(asked) => asked,
            Err(problem) => {
                self.problem = Some(problem);
                cx.notify();
                return;
            }
        };
        self.ask(cli, request, models, cx);
    }

    /// Asks `cli` for `request`, and follows it to its end.
    fn ask(
        &mut self,
        cli: PathBuf,
        request: sprite_gen::Request,
        models: sprite_gen::Models,
        cx: &mut Context<Self>,
    ) {
        let size = request.size;
        self.asked = Some((request.clone(), models.clone()));
        let cancel = Cancel::default();
        let stopping = cancel.clone();
        // What sd-cli says is put here by the thread that waits for it, and taken by the one that follows.
        let events: Arc<Shared<Vec<Event>>> = Shared::new(Vec::new());
        let ended = Arc::new(AtomicBool::new(false));
        let worked = cx.background_spawn({
            let (root, cancel, events, ended) = (
                self.root.clone(),
                cancel.clone(),
                events.clone(),
                ended.clone(),
            );
            async move {
                let mut sink = |event: Event| events.lock().push(event);
                let came = sprite_gen::run(&cli, &request, &models, &root, &mut sink, cancel);
                ended.store(true, Ordering::Release);
                came
            }
        });
        // The following holds the waiting, so that both live as long as the generation.
        let followed = cx.spawn(async move |this, cx| {
            loop {
                let taken = std::mem::take(&mut *events.lock());
                let again = this.update(cx, |studio, cx| studio.said(taken, cx));
                if !matches!(again, Ok(true)) {
                    // The view is gone: the generation is not left to run on for nobody.
                    if again.is_err() {
                        stopping.ask();
                    }
                    break;
                }
                if ended.load(Ordering::Acquire) {
                    break;
                }
                cx.background_executor().timer(FOLLOWED).await;
            }
            // The end of it, once sd-cli has ended.
            let came = worked.await;
            let _ = this.update(cx, |studio, cx| studio.ended(came, cx));
        });
        self.progress = Some(Progress {
            stage: Stage::Loading,
            since: cx.background_executor().now(),
            step: None,
            size,
        });
        self.working = Some(followed);
        self.stopping = Some(cancel);
        self.tell(cx);
        cx.notify();
    }

    /// Stops the generation under way.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(stopping) = &self.stopping {
            stopping.ask();
        }
        let _ = cx;
    }

    /// What `sd-cli` said since last time; whether it is still to be followed.
    fn said(&mut self, events: Vec<Event>, cx: &mut Context<Self>) -> bool {
        for event in events {
            self.event(event, cx);
        }
        self.working.is_some()
    }

    /// The end of the generation: what came, or why nothing did. When the card has run out at the decoding, of
    /// which the decoding in tiles makes room, the same pictures are asked for again at once, in tiles, and it is
    /// said; once, for the asking again may fail too.
    fn ended(&mut self, came: anyhow::Result<Outcome>, cx: &mut Context<Self>) {
        self.working = None;
        self.stopping = None;
        self.progress = None;
        self.note = None;
        let asked = self.asked.take();
        // Whether the decoding was already in tiles: by the settings, or by an asking again.
        let tiled = self.again_tiled || asked.as_ref().is_some_and(|(request, _)| request.vae_tiling);
        match came {
            Ok(Outcome::Done { pictures, family, .. }) => {
                if let Some(family) = family {
                    self.family = Some(family);
                }
                // A preview stood for the picture on the canvas; the pictures stand in their place.
                self.over = None;
                let first = self.made.len();
                for picture in pictures {
                    let shown = Arc::new(picture.image.clone());
                    self.made.push(Made { picture, shown });
                }
                if first < self.made.len() {
                    self.pixelate_again(cx);
                    self.show_made_at(self.made.len() - 1, cx);
                    // Pictures asked for again are not quite those the first asking would have made.
                    if self.again_tiled {
                        self.note = Some(i18n::text(cx, "gen.came_tiled"));
                    }
                } else {
                    self.problem = Some(i18n::text(cx, "gen.came_nothing"));
                }
            }
            Ok(Outcome::Stopped) => self.problem = Some(i18n::text(cx, "gen.stopped")),
            Ok(Outcome::Failed { message, dir }) => {
                if !tiled
                    && sprite_gen::ran_out(&message)
                    && let (Some(cli), Some((mut request, models))) =
                        (self.generator.cli.clone(), asked)
                {
                    // What the failure left goes, as at any asking again.
                    take_away(&dir);
                    request.vae_tiling = true;
                    self.again_tiled = true;
                    self.note = Some(i18n::text(cx, "gen.again_tiled"));
                    self.ask(cli, request, models, cx);
                    cx.notify();
                    return;
                }
                // The card having run out is the one failure the view can say what to do about.
                self.problem = Some(
                    if !sprite_gen::ran_out(&message) {
                        message
                    } else if tiled {
                        i18n::text_with(cx, "gen.card_full_tiled", &[("message", &message)]).to_string()
                    } else {
                        i18n::text_with(cx, "gen.card_full", &[("message", &message)]).to_string()
                    }
                    .into(),
                );
                self.failed = Some(dir);
            }
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        self.tell(cx);
        cx.notify();
    }

    /// One thing `sd-cli` said.
    fn event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Stage(stage) => {
                if let Some(progress) = &mut self.progress {
                    progress.stage = stage;
                }
            }
            Event::Step { done, total, eta } => {
                self.reached = Some((done, total));
                if let Some(progress) = &mut self.progress {
                    progress.step = Some((done, total, eta));
                }
            }
            Event::Preview(preview) => {
                let size = self.progress.as_ref().map(|progress| progress.size);
                if let Some(size) = size {
                    let stretched = Arc::new(pictures::stretched(&preview, size));
                    self.hold(stretched, cx);
                }
            }
            Event::Family(family) => self.family = Some(family),
            Event::Saved(_) | Event::LoraApplied(_) | Event::LoraMissing(_) => {}
        }
        self.tell(cx);
        cx.notify();
    }

    /// Tells the editor how far the generation is, for the status bar.
    fn tell(&self, cx: &mut Context<Self>) {
        let steps = self.steps_done();
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.generating(steps, cx));
        }
    }

    /// Shows `picture` on the canvas over what it showed before the view was opened.
    fn hold(&mut self, picture: Arc<SheetImage>, cx: &mut Context<Self>) {
        self.over = Some(picture.clone());
        if let Some(editor) = self.editor.upgrade() {
            editor.update(cx, |editor, cx| editor.studio_hold(picture, cx));
        }
    }

    /// Says what `sd-cli` is, on a thread of its own: it may be slow to answer, or not there at all.
    fn look_for_tool(&mut self, cx: &mut Context<Self>) {
        let Some(cli) = self.generator.cli.clone() else {
            self.tool = Tool::Missing(i18n::text(cx, "gen.no_cli").to_string());
            return;
        };
        self.tool = Tool::Asking;
        let looked = cx.background_spawn(async move { sprite_gen::version(&cli) });
        cx.spawn(async move |this, cx| {
            let found = match looked.await {
                Ok(found) => Tool::Ready {
                    line: found.line,
                    other: found.commit.as_deref() != Some(sprite_gen::PINNED),
                },
                Err(error) => Tool::Missing(format!("{error:#}")),
            };
            let _ = this.update(cx, |studio, cx| {
                studio.tool = found;
                cx.notify();
            });
        })
        .detach();
    }

    // What came.

    /// How many results this session brought.
    pub fn results_len(&self) -> usize {
        self.made.len()
    }

    /// The result at `at` as it shows once pixelated as asked.
    pub fn result(&self, at: usize) -> Option<Arc<SheetImage>> {
        self.made.get(at).map(|made| made.shown.clone())
    }

    /// The result on show, by its place among them.
    pub fn shown(&self) -> Option<usize> {
        self.shown
    }

    /// The family `sd-cli` reported the model to be of.
    pub fn family(&self) -> Option<&str> {
        self.family.as_deref()
    }

    /// The result at `at` as `sd-cli` wrote it: the bytes of its file.
    pub fn result_png(&self, at: usize) -> Option<Vec<u8>> {
        self.made.get(at).map(|made| made.picture.png.clone())
    }

    /// Shows the result at `at` on the canvas.
    pub fn show_made(&mut self, at: usize, _: &mut Window, cx: &mut Context<Self>) {
        self.show_made_at(at, cx);
    }

    fn show_made_at(&mut self, at: usize, cx: &mut Context<Self>) {
        if at >= self.made.len() {
            return;
        }
        self.shown = Some(at);
        let picture = self.made[at].shown.clone();
        self.hold(picture, cx);
        cx.notify();
    }

    /// What is done to a result before it is used.
    pub fn pixelate(&self) -> Pixelate {
        self.pixelate
    }

    /// Says what is done to a result before it is used.
    pub fn set_pixelate(&mut self, how: Pixelate, cx: &mut Context<Self>) {
        self.pixelate = how;
        self.pixelate_again(cx);
        cx.notify();
    }

    /// Switches what is done to a result on, as it was last or as pixel art short of the size, or off.
    pub fn switch_pixelate(&mut self, on: bool, cx: &mut Context<Self>) {
        if !on {
            self.set_pixelate(Pixelate::default(), cx);
        } else if self.pixelate.is_off() {
            self.set_pixelate(Pixelate::pixel_art(None), cx);
        }
    }

    /// Asks for a result as pixel art: the frame's size when there is one, one bit of alpha, the fringe cleared,
    /// sixteen colours.
    pub fn pixel_art(&mut self, cx: &mut Context<Self>) {
        let size = self.frame_size();
        self.set_pixelate(Pixelate::pixel_art(size), cx);
    }

    /// Says whether a result is shrunk.
    pub fn pixel_shrink(&mut self, shrink: bool, cx: &mut Context<Self>) {
        let size = shrink.then(|| (self.size.0, self.size.1));
        let how = Pixelate { size, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says how wide a result is shrunk.
    pub fn pixel_width(&mut self, width: f64, cx: &mut Context<Self>) {
        let width = (width.round() as i32).clamp(1, 4096);
        let size = self.pixelate.size.map_or(Some((width, width)), |(_, h)| Some((width, h)));
        let how = Pixelate { size, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says how high a result is shrunk.
    pub fn pixel_height(&mut self, height: f64, cx: &mut Context<Self>) {
        let height = (height.round() as i32).clamp(1, 4096);
        let size = self
            .pixelate
            .size
            .map_or(Some((height, height)), |(w, _)| Some((w, height)));
        let how = Pixelate { size, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says how a result is shrunk.
    pub fn pixel_resample(&mut self, resample: Resample, cx: &mut Context<Self>) {
        let how = Pixelate { resample, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says whether a result keeps one bit of alpha, at the threshold it had or 128.
    pub fn pixel_alpha(&mut self, on: bool, cx: &mut Context<Self>) {
        let alpha = on.then_some(self.pixelate.alpha.unwrap_or(128));
        let how = Pixelate { alpha, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says under what alpha a result's pixel is clear.
    pub fn pixel_threshold(&mut self, threshold: f64, cx: &mut Context<Self>) {
        let alpha = Some((threshold.round() as i32).clamp(1, 255) as u8);
        let how = Pixelate { alpha, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says whether the colour under a result's clear pixels is cleared.
    pub fn pixel_defringe(&mut self, defringe: bool, cx: &mut Context<Self>) {
        let how = Pixelate { defringe, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says whether a result's colours are kept to a number, the number it had or sixteen.
    pub fn pixel_colours(&mut self, on: bool, cx: &mut Context<Self>) {
        let colours = on.then_some(self.pixelate.colours.unwrap_or(16));
        let how = Pixelate { colours, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says how many colours a result is kept to.
    pub fn pixel_count(&mut self, count: f64, cx: &mut Context<Self>) {
        let colours = Some((count.round() as i32).clamp(2, 255) as u16);
        let how = Pixelate { colours, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Says whether a result's colours are the document's palette's.
    pub fn pixel_palette(&mut self, to_palette: bool, cx: &mut Context<Self>) {
        let how = Pixelate { to_palette, ..self.pixelate };
        self.set_pixelate(how, cx);
    }

    /// Whether the document has a palette a result could be snapped to.
    pub fn has_palette(&self, cx: &gpui::App) -> bool {
        self.doc.read(cx).palette.is_some()
    }

    /// Works out what each result shows under what is asked now, and shows it.
    fn pixelate_again(&mut self, cx: &mut Context<Self>) {
        let palette = self
            .pixelate
            .to_palette
            .then(|| self.doc.read(cx).palette.clone())
            .flatten();
        for made in &mut self.made {
            made.shown = Arc::new(pixelate::pixelate(&made.picture.image, &self.pixelate, palette.as_ref())
                .unwrap_or_else(|_| made.picture.image.clone()));
        }
        let shown = self.shown.map(|at| self.made[at].shown.clone());
        if let Some(picture) = shown {
            self.hold(picture, cx);
        }
    }

    // Using what came.

    /// The picture on show as it is to be used: the result on show once pixelated as asked.
    pub fn to_use(&self) -> Option<Arc<SheetImage>> {
        self.shown.map(|at| self.made[at].shown.clone())
    }

    /// Whether the frame that was on show when the view was entered is still there to put a result in.
    pub fn can_show_replace(&self) -> bool {
        self.frame.is_some()
    }

    /// Whether the result on show can be put in the frame that was on show when the view was entered: it is as
    /// large as that frame.
    pub fn can_replace(&self) -> bool {
        let Some(picture) = self.to_use() else {
            return false;
        };
        self.frame_size() == Some((picture.w, picture.h))
    }

    /// Makes a frame of the result on show, shows it in place of the view, and leaves the view. One step. The
    /// picture goes along, and the editor does not look back here: the view is being updated while this runs.
    pub fn make_frame(&mut self, cx: &mut Context<Self>) {
        let Some(picture) = self.to_use() else {
            return;
        };
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let made = editor.update(cx, |editor, cx| editor.generated_frame(&picture, cx));
        match made {
            Ok(_) => self.problem = None,
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    /// Puts the result on show in place of the pixels of the frame that was on show when the view was entered,
    /// when it is as large as that frame. One step.
    pub fn replace_frame(&mut self, cx: &mut Context<Self>) {
        let Some(picture) = self.to_use() else {
            return;
        };
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let replaced: anyhow::Result<bool> =
            editor.update(cx, |editor, cx| editor.replaced_frame(&picture, cx));
        match replaced {
            Ok(true) => self.problem = None,
            Ok(false) => self.problem = Some(i18n::text(cx, "gen.other_size")),
            Err(error) => self.problem = Some(format!("{error:#}").into()),
        }
        cx.notify();
    }

    /// Opens the dialog for where to write the result on show as `sd-cli` wrote it, and writes it there.
    pub fn save_as(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.shown else {
            return;
        };
        let png = self.made[at].picture.png.clone();
        let start = self
            .editor
            .upgrade()
            .and_then(|editor| editor.read_with(cx, |editor, _| editor.last_dir().map(PathBuf::from)));
        let suggested = i18n::text_with(cx, "gen.save_name", &[("n", &(at + 1).to_string())]).to_string();
        let prompt = cx.prompt_for_new_path(start.as_deref().unwrap_or(std::path::Path::new("")), Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = prompt.await else {
                return;
            };
            let written = std::fs::write(&path, png);
            let _ = this.update(cx, |studio, cx| {
                if let Err(error) = written {
                    studio.problem = Some(i18n::text_with(
                        cx,
                        "gen.not_written",
                        &[("message", &format!("{error:#}"))],
                    ));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // Keeping what was changed.

    /// The model's files and defaults as they stand now are kept in the settings.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.keep(cx);
        cx.notify();
    }

    fn keep(&mut self, cx: &mut Context<Self>) {
        // The steps and the guidance asked for in the view are the model's from now on.
        self.profile.steps = self.steps;
        self.profile.cfg = self.cfg;
        let kept = self.profile.clone();
        let profiles = &mut self.generator.profiles;
        match profiles.iter_mut().find(|other| other.name == kept.name) {
            Some(other) => *other = kept,
            None => profiles.push(kept),
        }
        self.generator.chosen = Some(self.profile.name.clone());
        if let Some(editor) = self.editor.upgrade() {
            let generator = self.generator.clone();
            editor.update(cx, |editor, cx| editor.generator_kept(generator, cx));
        }
    }
}

/// A handler for a control that hands over a value and nothing but the window and the app. It reaches the studio
/// through a weak handle, so a control never keeps the studio alive.
pub(super) fn to_studio<T: Copy + 'static, F: Fn(&mut Studio, T, &mut Context<Studio>) + 'static>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |value, _, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, value, cx));
    }
}

/// The same for a control that reports a choice by its value.
pub(super) fn chosen<F: Fn(&mut Studio, &str, &mut Context<Studio>) + 'static>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(&SharedString, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |value, _, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, value.as_ref(), cx));
    }
}

/// The same for a control that reports a click.
pub(super) fn clicked<F: Fn(&mut Studio, &mut Context<Studio>) + 'static>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |_, _, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, cx));
    }
}

/// The same for a control whose click needs the window, as one that opens a dialog does.
pub(super) fn clicked_in<
    F: Fn(&mut Studio, &mut Window, &mut Context<Studio>) + 'static,
>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |_, window, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, window, cx));
    }
}

/// The same for a control that reports a click and carries a value.
pub(super) fn clicked_value<
    T: Copy + 'static,
    F: Fn(&mut Studio, T, &mut Window, &mut Context<Studio>) + 'static,
>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(T, &ClickEvent, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |value, _, window, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, value, window, cx));
    }
}

/// The same for a button that reports a click and carries a value, and needs no click event.
pub(super) fn tapped_value<
    T: Copy + 'static,
    F: Fn(&mut Studio, T, &mut Context<Studio>) + 'static,
>(
    cx: &mut Context<Studio>,
    what: F,
) -> impl Fn(T, &mut Window, &mut App) + 'static {
    let studio = cx.weak_entity();
    move |value, _, cx| {
        let _ = studio.update(cx, |studio, cx| what(studio, value, cx));
    }
}

impl Drop for Studio {
    /// A generation under way is asked to stop: the view is gone, and nobody waits for its picture. What a
    /// failed one left for looking into goes with the view.
    fn drop(&mut self) {
        if let Some(stopping) = &self.stopping {
            stopping.ask();
        }
        if let Some(dir) = &self.failed {
            take_away(dir);
        }
    }
}

/// Takes away the folder a failed generation left for looking into; one already gone is nothing.
fn take_away(dir: &std::path::Path) {
    if let Err(error) = std::fs::remove_dir_all(dir)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("generating: {} could not be taken away: {error}", dir.display());
    }
}

/// A value behind a lock that only this view reads and writes, from a few threads; a panic while it is held is
/// not one of this view's, so the lock is taken back rather than given up on.
struct Shared<T>(Mutex<T>);

impl<T> Shared<T> {
    fn new(value: T) -> Arc<Self> {
        Arc::new(Self(Mutex::new(value)))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A number of pixels rounded to the multiple `sd-cli` wants a side of the canvas to be, and kept under `largest`.
fn multiple_of(pixels: f64, largest: i32) -> i32 {
    let pixels = pixels.round().clamp(1.0, f64::from(largest)) as i32;
    ((pixels + MULTIPLE - 1) / MULTIPLE * MULTIPLE).min(largest)
}

/// A list of numbers, as `sd-cli` takes its sigmas; a preset's name stays a name, and is `None` here.
fn parse_sigmas(sigmas: &str) -> Option<Vec<f32>> {
    let numbers: Vec<f32> = sigmas
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    (!numbers.is_empty()).then_some(numbers)
}

#[cfg(test)]
mod tests {
    use super::{LARGEST, MULTIPLE, multiple_of, parse_sigmas};

    #[test]
    fn a_side_of_the_canvas_is_rounded_up_to_the_multiple_sd_cli_wants() {
        assert_eq!(multiple_of(1.0, LARGEST), MULTIPLE);
        assert_eq!(multiple_of(100.0, LARGEST), 128);
        assert_eq!(multiple_of(96.0, LARGEST), 96);
        // Past the largest side it stops there, and the largest side is a multiple.
        assert_eq!(multiple_of(5000.0, LARGEST), LARGEST);
        assert_eq!(LARGEST % MULTIPLE, 0);
    }

    #[test]
    fn sigmas_are_a_list_of_numbers_or_nothing() {
        assert_eq!(
            parse_sigmas("1.0, 0.978453, 0.0"),
            Some(vec![1.0, 0.978453, 0.0])
        );
        assert_eq!(parse_sigmas("qwen-image-2.1-turbo"), None, "a preset's name");
        assert_eq!(parse_sigmas(""), None);
        assert_eq!(parse_sigmas("1, x"), None);
        assert_eq!(MULTIPLE, 32);
    }
}
