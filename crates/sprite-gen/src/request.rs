//! What one generation asks for, and the arguments sd-cli reads it from.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};

use sprite_core::{Mask, SheetImage};

/// A whole checkpoint, or the diffusion part alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Checkpoint,
    Diffusion,
}

/// A text encoder: the flag it is given to sd-cli with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    ClipL,
    ClipG,
    T5Xxl,
    Llm,
}

impl Encoder {
    /// The flag sd-cli takes the encoder's file with.
    fn flag(self) -> &'static str {
        match self {
            Self::ClipL => "--clip_l",
            Self::ClipG => "--clip_g",
            Self::T5Xxl => "--t5xxl",
            Self::Llm => "--llm",
        }
    }
}

/// The model files a generation runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Models {
    /// Whether `diffusion` is a whole checkpoint or the diffusion part alone.
    pub kind: Kind,
    /// The checkpoint, `-m`, or the diffusion model, `--diffusion-model`.
    pub diffusion: PathBuf,
    pub vae: Option<PathBuf>,
    /// The text encoders with their files, in the order they are given.
    pub text: Vec<(Encoder, PathBuf)>,
    /// The vision projector, `--llm_vision`: what lets a model see the pictures it is shown.
    pub vision: Option<PathBuf>,
}

/// How the seed of a generation is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// This seed, which makes the same picture again.
    Fixed(i64),
    /// One sd-cli picks for itself.
    Random,
}

/// One generation asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// What to draw. The LoRA tags follow it when there are any.
    pub prompt: String,
    pub negative: String,
    pub size: (i32, i32),
    pub seed: Seed,
    pub steps: u32,
    pub cfg: f32,
    /// The sampling method, `euler` among others.
    pub method: String,
    pub scheduler: Option<String>,
    pub sigmas: Option<Vec<f32>>,
    /// The name of a schedule of sigmas sd-cli knows, as `qwen-image-2.1-turbo`, given to `--sigmas` when no
    /// sigmas are listed.
    pub preset: Option<String>,
    /// How many pictures to make.
    pub count: u32,
    /// The pictures sd-cli is shown, `-r`, in order.
    pub refs: Vec<SheetImage>,
    /// A picture to start from, `-i`, and its `--strength`.
    pub init: Option<(SheetImage, f32)>,
    /// The part of the picture to start from that is drawn again, `--mask`; the rest of it stays as it is, and
    /// the model is not shown the mask. Only with [`init`](Self::init).
    pub mask: Option<Mask>,
    /// How many GiB of memory to leave to other programs: `--max-vram` is given the negative of it.
    pub reserve: Option<f32>,
    /// Whether the VAE works tile by tile, which takes less memory.
    pub vae_tiling: bool,
    /// The LoRAs with their strengths, each one a tag in the prompt.
    pub loras: Vec<(PathBuf, f32)>,
}

impl Default for Request {
    fn default() -> Self {
        Self {
            prompt: String::new(),
            negative: String::new(),
            size: (512, 512),
            seed: Seed::Fixed(42),
            steps: 8,
            cfg: 1.0,
            method: "euler".to_owned(),
            scheduler: None,
            sigmas: None,
            preset: None,
            count: 1,
            refs: Vec::new(),
            init: None,
            mask: None,
            reserve: None,
            vae_tiling: false,
            loras: Vec::new(),
        }
    }
}

/// The names of the pictures of one generation under its folder.
pub const INIT: &str = "init.png";
/// The mask, where one is asked for.
pub const MASK: &str = "mask.png";
/// What sd-cli is asked to keep up to date as it samples, for showing.
pub const PREVIEW: &str = "preview.png";
/// Everything sd-cli wrote, for looking into afterwards.
pub const LOG: &str = "sd-cli.log";

/// `dir/ref-0.png`, `dir/ref-1.png`, ...: where the reference at `at` is written for sd-cli to read.
pub fn reference(dir: &Path, at: usize) -> PathBuf {
    dir.join(format!("ref-{at}.png"))
}

/// `dir/out-000.png`, `dir/out-001.png`, ...: where sd-cli writes the picture at `at`.
pub fn output(dir: &Path, at: usize) -> PathBuf {
    dir.join(format!("out-{at:03}.png"))
}

/// Whether `request` can be asked of sd-cli at all, before any process is started. Nothing in `models` can be
/// wrong by itself; whether its files are there is left to sd-cli to say.
pub fn check(request: &Request, _models: &Models) -> Result<()> {
    for (path, strength) in &request.loras {
        let name = path.to_string_lossy();
        if name.contains(':') || name.contains('>') {
            bail!("the LoRA {name} has a ':' or a '>' in its name, which no prompt tag can hold");
        }
        if !(0.0..=1.0).contains(strength) {
            bail!("the LoRA {name} is asked at strength {strength}, and a strength lies from 0 to 1");
        }
    }
    if let Some((_, strength)) = &request.init
        && !(0.0..=1.0).contains(strength)
    {
        bail!("the picture to start from is asked at strength {strength}, and a strength lies from 0 to 1");
    }
    let (w, h) = request.size;
    if let Some(mask) = &request.mask {
        if request.init.is_none() {
            bail!("a mask is asked for with no picture to start from, and it says what is drawn again of that picture");
        }
        if (w, h) != (mask.w, mask.h) {
            bail!("the mask is {} x {} and the picture asked for {w} x {h}", mask.w, mask.h);
        }
    }
    if w <= 0 || h <= 0 {
        bail!("a {w} x {h} picture has no pixel: each side needs at least one");
    }
    if request.count == 0 {
        bail!("no picture is asked for: the count is 0");
    }
    if request.steps == 0 {
        bail!("no step is asked for: the steps are 0");
    }
    if request.method.is_empty() {
        bail!("the sampling method has no name");
    }
    Ok(())
}

/// The arguments sd-cli is given, in the order it reads them. `dir` is the folder its pictures are written to and
/// read from.
pub fn argv(request: &Request, models: &Models, dir: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    let model = match models.kind {
        Kind::Checkpoint => "-m",
        Kind::Diffusion => "--diffusion-model",
    };
    pair(&mut args, model, &models.diffusion);
    if let Some(vae) = &models.vae {
        pair(&mut args, "--vae", vae);
    }
    for (encoder, path) in &models.text {
        pair(&mut args, encoder.flag(), path);
    }
    if let Some(vision) = &models.vision {
        pair(&mut args, "--llm_vision", vision);
    }
    for at in 0..request.refs.len() {
        pair(&mut args, "-r", reference(dir, at));
    }
    if let Some((_, strength)) = &request.init {
        pair(&mut args, "-i", dir.join(INIT));
        pair(&mut args, "--strength", strength.to_string());
    }
    if request.mask.is_some() {
        pair(&mut args, "--mask", dir.join(MASK));
    }
    let (w, h) = request.size;
    pair(&mut args, "-W", w.to_string());
    pair(&mut args, "-H", h.to_string());
    // `-1` leaves the seed to sd-cli.
    let seed = match request.seed {
        Seed::Fixed(seed) => seed.to_string(),
        Seed::Random => "-1".to_owned(),
    };
    pair(&mut args, "-s", seed);
    pair(&mut args, "--steps", request.steps.to_string());
    pair(&mut args, "--cfg-scale", request.cfg.to_string());
    pair(&mut args, "--sampling-method", &request.method);
    if let Some(scheduler) = &request.scheduler {
        pair(&mut args, "--scheduler", scheduler);
    }
    if let Some(sigmas) = &request.sigmas {
        let sigmas = sigmas.iter().map(f32::to_string).collect::<Vec<_>>().join(",");
        pair(&mut args, "--sigmas", sigmas);
    } else if let Some(preset) = &request.preset {
        pair(&mut args, "--sigmas", preset);
    }
    pair(&mut args, "-b", request.count.to_string());
    // The picture as it stands, at every step.
    pair(&mut args, "--preview", "proj");
    pair(&mut args, "--preview-path", dir.join(PREVIEW));
    pair(&mut args, "--preview-interval", "1");
    // A negative number is memory kept back for other programs, a positive one a limit.
    if let Some(reserve) = request.reserve {
        pair(&mut args, "--max-vram", format!("-{reserve}"));
    }
    if request.vae_tiling {
        args.push("--vae-tiling".into());
    }
    // The LoRAs are tags in the prompt, one after it.
    let mut prompt = OsString::from(&request.prompt);
    for (path, strength) in &request.loras {
        prompt.push(" <lora:");
        prompt.push(path);
        prompt.push(format!(":{strength}>"));
    }
    args.push("-p".into());
    args.push(prompt);
    if !request.negative.is_empty() {
        pair(&mut args, "-n", &request.negative);
    }
    pair(&mut args, "-o", dir.join("out-%03d.png"));
    args
}

/// Adds `flag` and, as the argument after it, `value`.
fn pair(args: &mut Vec<OsString>, flag: &str, value: impl AsRef<OsStr>) {
    args.push(flag.into());
    args.push(value.as_ref().to_owned());
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sprite_core::SheetImage;

    use sprite_core::Mask;

    use super::{Encoder, Kind, Models, Request, Seed, argv, check};

    /// The folder of a generation, for the paths among the arguments.
    const DIR: &str = "/tmp/gen-7-0";

    /// The models with everything a run can be given.
    fn models() -> Models {
        Models {
            kind: Kind::Diffusion,
            diffusion: "/models/qwen.gguf".into(),
            vae: Some("/models/vae.safetensors".into()),
            text: vec![
                (Encoder::ClipL, "/models/clip_l.safetensors".into()),
                (Encoder::T5Xxl, "/models/t5xxl.gguf".into()),
            ],
            vision: Some("/models/mmproj.gguf".into()),
        }
    }

    /// A run with everything asked for.
    fn full() -> Request {
        Request {
            prompt: "a \"red\" cat (sitting)\n猫，第二行".to_owned(),
            negative: "blurry".to_owned(),
            size: (768, 512),
            seed: Seed::Random,
            steps: 20,
            cfg: 3.5,
            method: "euler_a".to_owned(),
            scheduler: Some("discrete".to_owned()),
            sigmas: Some(vec![0.1, 0.5, 1.0]),
            preset: None,
            count: 3,
            refs: vec![SheetImage::new(4, 4), SheetImage::new(2, 8)],
            init: Some((SheetImage::new(3, 3), 0.6)),
            mask: None,
            reserve: Some(1.5),
            vae_tiling: true,
            loras: vec![("/loras/a b.safetensors".into(), 0.8)],
        }
    }

    /// The arguments of `request` as text, to be read.
    fn text(request: &Request, models: &Models) -> Vec<String> {
        argv(request, models, Path::new(DIR))
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    /// The place of `flag` in `args`.
    fn at(args: &[String], flag: &str) -> usize {
        args.iter().position(|arg| arg == flag).expect("the flag is there")
    }

    /// Whether `arg` is a flag and no value: a dash or two, and a letter to go on with.
    fn is_flag(arg: &str) -> bool {
        let name = arg.trim_start_matches('-');
        arg != name && name.starts_with(|c: char| c.is_ascii_alphabetic())
    }

    #[test]
    fn what_is_not_asked_for_gives_no_flag() {
        let models = Models {
            kind: Kind::Checkpoint,
            diffusion: "/models/sd.safetensors".into(),
            vae: None,
            text: Vec::new(),
            vision: None,
        };
        let args = text(&Request::default(), &models);
        assert_eq!(
            args,
            [
                "-m",
                "/models/sd.safetensors",
                "-W",
                "512",
                "-H",
                "512",
                "-s",
                "42",
                "--steps",
                "8",
                "--cfg-scale",
                "1",
                "--sampling-method",
                "euler",
                "-b",
                "1",
                "--preview",
                "proj",
                "--preview-path",
                "/tmp/gen-7-0/preview.png",
                "--preview-interval",
                "1",
                "-p",
                "",
                "-o",
                "/tmp/gen-7-0/out-%03d.png",
            ]
        );
        for absent in [
            "--diffusion-model",
            "--vae",
            "--clip_l",
            "--clip_g",
            "--t5xxl",
            "--llm",
            "--llm_vision",
            "-r",
            "-i",
            "--strength",
            "--scheduler",
            "--sigmas",
            "--max-vram",
            "--vae-tiling",
            "-n",
        ] {
            assert!(!args.iter().any(|arg| arg == absent), "{absent} is not given");
        }
    }

    #[test]
    fn a_checkpoint_is_given_to_m_and_a_diffusion_model_to_its_own_flag() {
        let mut models = models();
        models.kind = Kind::Checkpoint;
        let args = text(&Request::default(), &models);
        assert_eq!(&args[..2], ["-m", "/models/qwen.gguf"]);
        assert!(!args.iter().any(|arg| arg == "--diffusion-model"));

        models.kind = Kind::Diffusion;
        let args = text(&Request::default(), &models);
        assert_eq!(&args[..2], ["--diffusion-model", "/models/qwen.gguf"]);
        assert!(!args.iter().any(|arg| arg == "-m"));
    }

    #[test]
    fn everything_asked_for_is_given_in_the_order_sd_cli_reads_it() {
        let args = text(&full(), &models());
        assert_eq!(
            args,
            [
                "--diffusion-model",
                "/models/qwen.gguf",
                "--vae",
                "/models/vae.safetensors",
                "--clip_l",
                "/models/clip_l.safetensors",
                "--t5xxl",
                "/models/t5xxl.gguf",
                "--llm_vision",
                "/models/mmproj.gguf",
                "-r",
                "/tmp/gen-7-0/ref-0.png",
                "-r",
                "/tmp/gen-7-0/ref-1.png",
                "-i",
                "/tmp/gen-7-0/init.png",
                "--strength",
                "0.6",
                "-W",
                "768",
                "-H",
                "512",
                "-s",
                "-1",
                "--steps",
                "20",
                "--cfg-scale",
                "3.5",
                "--sampling-method",
                "euler_a",
                "--scheduler",
                "discrete",
                "--sigmas",
                "0.1,0.5,1",
                "-b",
                "3",
                "--preview",
                "proj",
                "--preview-path",
                "/tmp/gen-7-0/preview.png",
                "--preview-interval",
                "1",
                "--max-vram",
                "-1.5",
                "--vae-tiling",
                "-p",
                "a \"red\" cat (sitting)\n猫，第二行 <lora:/loras/a b.safetensors:0.8>",
                "-n",
                "blurry",
                "-o",
                "/tmp/gen-7-0/out-%03d.png",
            ]
        );
    }

    #[test]
    fn every_value_is_an_argument_of_its_own() {
        let args = text(&full(), &models());
        let flags: Vec<usize> = (0..args.len()).filter(|&at| is_flag(&args[at])).collect();
        // Each flag but `--vae-tiling` has its value in the argument after it, and none carries it with an `=`.
        for &at in &flags {
            assert!(!args[at].contains('='), "{} carries its value", args[at]);
            assert!(
                args[at] == "--vae-tiling" || (at + 1 < args.len() && !is_flag(&args[at + 1])),
                "{} is not followed by a value of its own",
                args[at]
            );
        }
        assert_eq!(flags.len(), 26, "the flags of a run with everything asked for");
        // A value that begins with a dash is a number, and stands alone.
        assert_eq!(args[at(&args, "-s") + 1], "-1");
        assert_eq!(args[at(&args, "--max-vram") + 1], "-1.5");
    }

    #[test]
    fn the_references_are_given_in_their_order() {
        let request = Request {
            refs: vec![SheetImage::new(2, 2), SheetImage::new(3, 3), SheetImage::new(4, 4)],
            ..Request::default()
        };
        let args = text(&request, &models());
        let from = at(&args, "-r");
        assert_eq!(
            &args[from..from + 6],
            [
                "-r",
                "/tmp/gen-7-0/ref-0.png",
                "-r",
                "/tmp/gen-7-0/ref-1.png",
                "-r",
                "/tmp/gen-7-0/ref-2.png",
            ]
        );
        // They come after the models and before the picture to start from.
        assert_eq!(args[from - 1], "/models/mmproj.gguf");
        assert_eq!(args[from + 6], "-W");
    }

    #[test]
    fn the_prompt_stays_one_argument_and_ends_in_its_lora_tags() {
        let mut request = full();
        request.loras = vec![
            ("/loras/第一.safetensors".into(), 0.8),
            ("/loras/second.safetensors".into(), 1.0),
        ];
        let args = text(&request, &models());
        let p = at(&args, "-p");
        // Each LoRA a tag after the prompt, in its order, however the prompt is spelled.
        let tags = "<lora:/loras/第一.safetensors:0.8> <lora:/loras/second.safetensors:1>";
        assert_eq!(args[p + 1], format!("a \"red\" cat (sitting)\n猫，第二行 {tags}"));
        // What comes next is another flag: no word of it was taken for one.
        assert_eq!(args[p + 2], "-n");

        // Without any LoRA the prompt stands as it is, and it is given even when it is empty.
        request.loras.clear();
        request.prompt = "--not a flag, just words".to_owned();
        let args = text(&request, &models());
        assert_eq!(args[at(&args, "-p") + 1], "--not a flag, just words");
        let args = text(&Request::default(), &models());
        assert_eq!(args[at(&args, "-p") + 1], "");
    }

    #[test]
    fn the_batch_the_seed_and_the_output_follow_the_request() {
        let mut request = Request {
            count: 4,
            seed: Seed::Fixed(-7),
            ..Request::default()
        };
        let args = text(&request, &models());
        let b = at(&args, "-b");
        assert_eq!(&args[b..b + 2], ["-b", "4"]);
        let s = at(&args, "-s");
        assert_eq!(&args[s..s + 2], ["-s", "-7"]);
        assert_eq!(args.last().unwrap(), "/tmp/gen-7-0/out-%03d.png");

        // `-1` leaves the seed to sd-cli.
        request.seed = Seed::Random;
        let args = text(&request, &models());
        assert_eq!(args[at(&args, "-s") + 1], "-1");
    }

    #[test]
    fn a_schedule_named_is_given_to_the_sigmas_when_none_are_listed() {
        let mut request = Request {
            preset: Some("qwen-image-2.1-turbo".to_owned()),
            ..Request::default()
        };
        let args = text(&request, &models());
        let sigmas = at(&args, "--sigmas");
        assert_eq!(&args[sigmas..sigmas + 2], ["--sigmas", "qwen-image-2.1-turbo"]);
        // Sigmas listed come first: a name stands for them only when there are none.
        request.sigmas = Some(vec![1.0, 0.5, 0.0]);
        let args = text(&request, &models());
        let sigmas = at(&args, "--sigmas");
        assert_eq!(&args[sigmas..sigmas + 2], ["--sigmas", "1,0.5,0"]);
    }

    #[test]
    fn a_mask_is_given_with_the_picture_it_is_the_mask_of_and_only_with_it() {
        let mut request = Request {
            size: (768, 512),
            init: Some((SheetImage::new(768, 512), 0.8)),
            mask: Some(Mask::new(768, 512)),
            ..Request::default()
        };
        let args = text(&request, &models());
        let i = at(&args, "-i");
        assert_eq!(
            &args[i..i + 6],
            ["-i", "/tmp/gen-7-0/init.png", "--strength", "0.8", "--mask", "/tmp/gen-7-0/mask.png"]
        );
        assert!(check(&request, &models()).is_ok());
        // With no picture to start from it says what is drawn again of nothing. The flag is given as long as the
        // mask is, whether it can be asked or not.
        request.init = None;
        let error = check(&request, &models()).expect_err("no picture to mask");
        assert!(error.to_string().contains("no picture to start from"), "{error}");
        assert!(text(&request, &models()).iter().any(|arg| arg == "--mask"));
        // Of another size than the picture asked for.
        request.init = Some((SheetImage::new(768, 512), 0.8));
        request.mask = Some(Mask::new(512, 768));
        let error = check(&request, &models()).expect_err("another size");
        assert!(error.to_string().contains("512 x 768") && error.to_string().contains("768 x 512"), "{error}");
        // Asked for none, the flag is not given.
        request.mask = None;
        assert!(!text(&request, &models()).iter().any(|arg| arg == "--mask"));
    }

    #[test]
    fn check_takes_what_can_be_asked() {
        assert!(check(&Request::default(), &models()).is_ok());
        assert!(check(&full(), &models()).is_ok());
    }

    #[test]
    fn check_refuses_a_lora_that_is_no_tag_or_comes_at_no_strength() {
        let mut request = Request::default();
        for name in ["/loras/a:b.safetensors", "/loras/a>b.safetensors"] {
            request.loras = vec![(name.into(), 0.8)];
            let error = check(&request, &models()).expect_err("a tag can hold neither");
            assert!(error.to_string().contains(name), "{error}");
            assert!(error.to_string().contains("prompt tag"), "{error}");
        }
        for strength in [1.5, -0.1, f32::NAN] {
            request.loras = vec![("/loras/a.safetensors".into(), strength)];
            let error = check(&request, &models()).expect_err("a strength lies from 0 to 1");
            assert!(error.to_string().contains("/loras/a.safetensors"), "{error}");
        }
        request.loras = vec![
            ("/loras/a.safetensors".into(), 0.0),
            ("/loras/b.safetensors".into(), 1.0),
        ];
        assert!(check(&request, &models()).is_ok(), "both ends of the range are taken");
    }

    #[test]
    fn check_refuses_what_makes_no_run() {
        let mut request = Request {
            count: 0,
            ..Request::default()
        };

        let error = check(&request, &models()).expect_err("no picture");
        assert!(error.to_string().contains("count is 0"), "{error}");

        request.count = 1;
        request.steps = 0;
        let error = check(&request, &models()).expect_err("no step");
        assert!(error.to_string().contains("steps are 0"), "{error}");

        request.steps = 8;
        for size in [(0, 512), (512, 0), (-1, 512), (512, -1)] {
            request.size = size;
            let error = check(&request, &models()).expect_err("a side without a pixel");
            assert!(
                error.to_string().contains(&format!("{} x {}", size.0, size.1)),
                "{error}"
            );
        }

        request.size = (512, 512);
        request.method = String::new();
        let error = check(&request, &models()).expect_err("no method");
        assert!(error.to_string().contains("sampling method"), "{error}");

        request.method = "euler".to_owned();
        request.init = Some((SheetImage::new(2, 2), 1.1));
        let error = check(&request, &models()).expect_err("too strong");
        assert!(error.to_string().contains("strength 1.1"), "{error}");
        request.init = Some((SheetImage::new(2, 2), 0.75));
        assert!(check(&request, &models()).is_ok());
    }
}
