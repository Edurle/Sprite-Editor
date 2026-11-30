//! One thing asked of a model, said the same way to every model; and how the size of a picture is made what the
//! model takes, and made back what it was.
//!
//! Whoever asks only says [`Job`]: which model, what is to be done, the words, the pictures it is shown and the
//! region to be worked in. What each model makes of it is the catalogue's and the backends' business. The one thing
//! that is done here for every model is the size: a model takes pictures of certain sizes, a [`SizeRule`] says
//! which, and [`fit`] says how a picture is made one of them, by [`there`], and how what comes is made the size
//! it was, by [`back`].

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sprite_core::{
    Mask, SheetImage,
    pixelate::{self, Resample},
};

/// The names in a job's bag of parameters that every backend knows: those of the local model, and those of a
/// region painted into a picture. A model's own parameters, as the catalogue declares them, go beside them under
/// their own names.
pub mod param {
    /// How many sampling steps; the local model.
    pub const STEPS: &str = "steps";
    /// How much the words guide; the local model.
    pub const CFG: &str = "cfg";
    /// The sampling method, as `sd-cli` names it; the local model.
    pub const METHOD: &str = "method";
    /// The schedule of sigmas as a list of numbers; the local model.
    pub const SIGMAS: &str = "sigmas";
    /// The schedule of sigmas by the name `sd-cli` knows it by; the local model.
    pub const SIGMAS_PRESET: &str = "sigmas_preset";
    /// The LoRAs, each its file and its strength; the local model.
    pub const LORAS: &str = "loras";
    /// How much of the base picture is drawn again, from 0 to 1; the local model.
    pub const STRENGTH: &str = "strength";
    /// How many GiB of the graphics card are left to other programs; the local model.
    pub const RESERVE: &str = "reserve";
    /// Whether the VAE decodes in tiles; the local model.
    pub const TILING: &str = "vae_tiling";
    /// How a region is painted into the picture the model is shown: `fill` or `outline`.
    pub const CUE_STYLE: &str = "cue_style";
    /// The colour a region is painted in, as `#rrggbb`.
    pub const CUE_COLOUR: &str = "cue_colour";
    /// How wide the ring about a region is, in pixels of the picture sent.
    pub const CUE_WIDTH: &str = "cue_width";
    /// That a region is to be painted into the picture the model is shown though the model takes one as its own:
    /// `paint`. A model does not see its own mask, and a thing ringed for it to keep must be shown the ring.
    pub const REGION_WAY: &str = "region_way";
}

/// What is to be done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Task {
    /// A picture from words.
    Generate,
    /// A picture changed as the words say, from pictures it is shown.
    Edit,
    /// A region of a picture drawn again as the words say.
    Inpaint,
    /// A picture split into layers.
    Decompose,
}

impl Task {
    /// What it is, as the catalogue says it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Generate => "generate",
            Self::Edit => "edit",
            Self::Inpaint => "inpaint",
            Self::Decompose => "decompose",
        }
    }

    /// What a model does that can be asked it.
    pub const fn does(self) -> &'static str {
        match self {
            Self::Generate => "make a picture from a prompt",
            Self::Edit => "change a picture as asked",
            Self::Inpaint => "draw again in a region of a picture",
            Self::Decompose => "split a picture into layers",
        }
    }
}

/// A picture the model is shown.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// The picture that is changed: what comes stands in its place.
    Base(SheetImage),
    /// A picture the model is only shown.
    Reference(SheetImage),
}

impl Input {
    /// The picture itself.
    pub fn image(&self) -> &SheetImage {
        match self {
            Self::Base(image) | Self::Reference(image) => image,
        }
    }

    /// Whether it is the picture that is changed.
    pub fn is_base(&self) -> bool {
        matches!(self, Self::Base(_))
    }
}

/// How a region reaches a model. No model takes them all, and the catalogue says which each takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    /// The interface's own mask, `sd-cli`'s `--mask`: what the model makes of the region is kept, and the rest
    /// of the base picture stays, to a pixel. The model is not shown the mask.
    Native,
    /// A box written into the words.
    Tag,
    /// Painted into the picture the model is shown: filled with one colour, or ringed with one.
    Paint,
    /// The picture that comes is cut to the region, and the rest of the base picture is kept.
    Composite,
}

/// A job's parameters, by name.
pub type Params = serde_json::Map<String, Value>;

/// A number the bag holds under `name`.
pub fn number(params: &Params, name: &str) -> Option<f64> {
    params.get(name)?.as_f64()
}

/// Whether the bag holds `name` as on or off.
pub fn flag(params: &Params, name: &str) -> Option<bool> {
    params.get(name)?.as_bool()
}

/// The words the bag holds under `name`.
pub fn words<'a>(params: &'a Params, name: &str) -> Option<&'a str> {
    params.get(name)?.as_str()
}

/// The list the bag holds under `name`.
pub fn list<'a>(params: &'a Params, name: &str) -> Option<&'a Vec<Value>> {
    params.get(name)?.as_array()
}

/// One thing asked of a model.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    /// The model's id, as the catalogue has it.
    pub model: String,
    pub task: Task,
    pub prompt: String,
    /// What is not wanted; `None` is none asked.
    pub negative: Option<String>,
    /// The pictures the model is shown, in their order: the one that is changed among them, if one is.
    pub images: Vec<Input>,
    /// The region to be worked in, as large as the picture; [`Task::Inpaint`] needs one.
    pub region: Option<Mask>,
    /// The size of the picture asked for; `None` is the base picture's.
    pub size: Option<(i32, i32)>,
    /// How many pictures are asked for at once.
    pub count: u32,
    /// The seed; `None` is another one each time.
    pub seed: Option<i64>,
    /// Whether what shows nothing is to be clear, as far as the model can.
    pub transparent: bool,
    /// The model's parameters, those the catalogue says it takes; see [`param`].
    pub params: Params,
}

impl Job {
    /// The job of `task` asked of `model` in `prompt`: one picture, whatever seed the model picks, nothing else.
    pub fn new(model: &str, task: Task, prompt: impl Into<String>) -> Self {
        Self {
            model: model.to_owned(),
            task,
            prompt: prompt.into(),
            negative: None,
            images: Vec::new(),
            region: None,
            size: None,
            count: 1,
            seed: None,
            transparent: false,
            params: Params::new(),
        }
    }

    /// The picture that is changed, when there is one.
    pub fn base(&self) -> Option<&SheetImage> {
        self.images.iter().find(|input| input.is_base()).map(Input::image)
    }

    /// The pictures the model is only shown, in their order.
    pub fn references(&self) -> impl Iterator<Item = &SheetImage> + '_ {
        self.images.iter().filter(|input| !input.is_base()).map(Input::image)
    }

    /// The size of the picture asked for: said, else that of the picture that is changed, else none.
    pub fn canvas(&self) -> Option<(i32, i32)> {
        self.size.or_else(|| self.base().map(|image| (image.w, image.h)))
    }

    /// A number among the model's parameters, when it holds one.
    pub fn number(&self, name: &str) -> Option<f64> {
        number(&self.params, name)
    }

    /// Whether a parameter among the model's is on or off, when it holds it.
    pub fn flag(&self, name: &str) -> Option<bool> {
        flag(&self.params, name)
    }
}

/// What sizes of picture a model takes. Nothing is asked of a rule that is all zeros.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SizeRule {
    /// Each side a multiple of this; 0 or 1 asks nothing.
    pub multiple: i32,
    /// At least this many pixels in all; 0 asks nothing.
    pub min_pixels: i64,
    /// At most this many pixels in all; 0 asks nothing.
    pub max_pixels: i64,
    /// At most this many times as long as wide; 0 asks nothing.
    pub ratio: i64,
}

impl SizeRule {
    /// A rule that takes a picture any size it is.
    pub const ANY: Self = Self {
        multiple: 0,
        min_pixels: 0,
        max_pixels: 0,
        ratio: 0,
    };

    /// Whether a picture `w x h` can be sent as it stands.
    pub fn takes(&self, w: i32, h: i32) -> bool {
        if w < 1 || h < 1 || self.within_ratio(w, h).is_err() {
            return false;
        }
        let pixels = i64::from(w) * i64::from(h);
        (self.multiple <= 1 || (w % self.multiple == 0 && h % self.multiple == 0))
            && (self.min_pixels <= 0 || pixels >= self.min_pixels)
            && (self.max_pixels <= 0 || pixels <= self.max_pixels)
    }

    /// Whether a picture `w x h` is of a shape the model takes; a picture of no pixel is of none.
    pub fn within_ratio(&self, w: i32, h: i32) -> Result<()> {
        if w < 1 || h < 1 {
            bail!("a picture {w} x {h} has no pixel on each side");
        }
        if self.ratio > 0 {
            let (long, short) = (w.max(h), w.min(h));
            if i64::from(long) > i64::from(short) * self.ratio {
                bail!(
                    "a picture {w} x {h} is {:.1} times as long as it is wide, and at most {} is taken",
                    f64::from(long) / f64::from(short),
                    self.ratio
                );
            }
        }
        Ok(())
    }
}

/// How a picture the size `asked` is made one the model takes: sent at `size`, and made back after.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// The size of the picture as asked for, and as what comes is made back.
    pub asked: (i32, i32),
    /// The size the picture is sent at, and what comes should be.
    pub size: (i32, i32),
    /// The picture is grown by this whole number, each pixel a block of its own: too few pixels for the model
    /// otherwise. 1 when it is not grown.
    pub up: u32,
    /// The picture is shrunk by this much, 1 when it is not.
    pub down: f32,
    /// How many pixels are added to each side to make them multiples, half on either side of the picture.
    pub pad: (i32, i32),
}

impl Fit {
    /// The picture as asked for with its padding added: what is grown or shrunk to the size sent.
    pub fn padded(&self) -> (i32, i32) {
        (self.asked.0 + self.pad.0, self.asked.1 + self.pad.1)
    }

    /// Where the padding lies: how far the picture's top left corner is from the padded picture's.
    pub fn at(&self) -> (i32, i32) {
        (self.pad.0 / 2, self.pad.1 / 2)
    }

    /// How each pixel is taken from the picture: the one at the centre of what it covers when the picture is
    /// grown, so that blocks stay blocks; the mean of what it covers when it is shrunk.
    pub fn how(&self) -> Resample {
        if self.up > 1 { Resample::Nearest } else { Resample::Area }
    }

    /// Whether the picture is sent as it stands.
    pub fn is_plain(&self) -> bool {
        self.pad == (0, 0) && self.size == self.asked
    }
}

/// The least a side can be rounded up to, `multiple` at a time.
fn rounded_up(side: i32, multiple: i32) -> i32 {
    if multiple <= 1 {
        side
    } else {
        (side + multiple - 1) / multiple * multiple
    }
}

/// A side shrunk by `by`, to the nearest pixel and down to a multiple of `multiple`, and to at least one multiple.
fn shrunk(side: i32, by: f64, multiple: i32) -> i32 {
    let shrunk = (f64::from(side) * by).round() as i32;
    let shrunk = if multiple <= 1 {
        shrunk
    } else {
        shrunk / multiple * multiple
    };
    shrunk.max(multiple.max(1))
}

/// How a picture `w x h` is made one this rule takes, in this order: its sides are made multiples, by padding;
/// it is grown by the least whole number that makes enough pixels; it is shrunk in proportion to few enough.
/// A shape the rule does not take is refused.
pub fn fit(rule: &SizeRule, w: i32, h: i32) -> Result<Fit> {
    rule.within_ratio(w, h)?;
    let pad = (rounded_up(w, rule.multiple) - w, rounded_up(h, rule.multiple) - h);
    let (pw, ph) = (w + pad.0, h + pad.1);
    let pixels = i64::from(pw) * i64::from(ph);
    if rule.min_pixels > 0 && pixels < rule.min_pixels {
        let scale = (1u32..=1024).find(|&scale| pixels * i64::from(scale) * i64::from(scale) >= rule.min_pixels);
        let Some(scale) = scale else {
            bail!(
                "a picture {w} x {h} cannot be grown to have at least {} pixels",
                rule.min_pixels
            );
        };
        let size = (pw * scale as i32, ph * scale as i32);
        let grown = i64::from(size.0) * i64::from(size.1);
        if rule.max_pixels > 0 && grown > rule.max_pixels {
            bail!(
                "a picture {w} x {h} cannot be made to have at least {} pixels and at most {}",
                rule.min_pixels,
                rule.max_pixels
            );
        }
        return Ok(Fit {
            asked: (w, h),
            size,
            up: scale,
            down: 1.0,
            pad,
        });
    }
    if rule.max_pixels > 0 && pixels > rule.max_pixels {
        let by = (rule.max_pixels as f64 / pixels as f64).sqrt();
        let mut size = (shrunk(pw, by, rule.multiple), shrunk(ph, by, rule.multiple));
        // The rounding may leave it a few pixels over: the longer side gives.
        while i64::from(size.0) * i64::from(size.1) > rule.max_pixels {
            let step = rule.multiple.max(1);
            if size.0 >= size.1 {
                size.0 -= step;
            } else {
                size.1 -= step;
            }
        }
        return Ok(Fit {
            asked: (w, h),
            size,
            up: 1,
            down: by as f32,
            pad,
        });
    }
    Ok(Fit {
        asked: (w, h),
        size: (pw, ph),
        up: 1,
        down: 1.0,
        pad,
    })
}

/// Whether `image` is the size `size`; said of when it is not.
fn sized(image: &SheetImage, size: (i32, i32), what: &str) -> Result<()> {
    if (image.w, image.h) != size {
        bail!(
            "{what} is {} x {} and {} x {} was asked for",
            image.w,
            image.h,
            size.0,
            size.1
        );
    }
    Ok(())
}

/// `image` on a canvas `pad` larger each way, clear about it, the picture in the middle.
fn padded_with(image: &SheetImage, pad: (i32, i32)) -> SheetImage {
    if pad == (0, 0) {
        return image.clone();
    }
    let mut out = SheetImage::new(image.w + pad.0, image.h + pad.1);
    let (left, top) = (pad.0 / 2, pad.1 / 2);
    let row = image.w as usize * 4;
    for y in 0..image.h as usize {
        let from = y * row;
        let to = ((y + top as usize) * out.w as usize + left as usize) * 4;
        out.bgra[to..to + row].copy_from_slice(&image.bgra[from..from + row]);
    }
    out
}

/// The part of `image` that is `w x h` from (`x`, `y`).
fn cropped(image: &SheetImage, x: i32, y: i32, w: i32, h: i32) -> SheetImage {
    let mut out = SheetImage::new(w, h);
    let row = w as usize * 4;
    for line in 0..h as usize {
        let from = ((line + y as usize) * image.w as usize + x as usize) * 4;
        out.bgra[line * row..(line + 1) * row].copy_from_slice(&image.bgra[from..from + row]);
    }
    out
}

/// Whether two sizes are the same shape, to a hundredth.
fn same_shape(a: (i32, i32), b: (i32, i32)) -> bool {
    let (across, along) = (i64::from(a.0) * i64::from(b.1), i64::from(b.0) * i64::from(a.1));
    (across - along).abs() * 100 <= across.max(along)
}

/// `image`, the size it was asked for, as it is sent: padded to the model's multiples, grown or shrunk to the
/// size the model takes. The picture's own pixels are kept, each a block of its own when it is grown.
pub fn there(image: &SheetImage, fit: &Fit) -> Result<SheetImage> {
    sized(image, fit.asked, "the picture")?;
    let padded = padded_with(image, fit.pad);
    if (padded.w, padded.h) == fit.size {
        return Ok(padded);
    }
    Ok(pixelate::resized(&padded, fit.size.0, fit.size.1, fit.how()))
}

/// The region as it is sent, over a picture sent by [`there`] with the same `fit`.
pub fn there_region(mask: &Mask, fit: &Fit) -> Result<Mask> {
    if (mask.w, mask.h) != fit.asked {
        bail!(
            "the region is {} x {} and {} x {} was asked for",
            mask.w,
            mask.h,
            fit.asked.0,
            fit.asked.1
        );
    }
    let (pw, ph) = fit.padded();
    Ok(mask.placed(pw, ph, fit.at()).resized(fit.size.0, fit.size.1))
}

/// A picture the model gave, as the size it was asked for: the inverse of [`there`]. A picture of another size
/// than was sent is taken to that first when it is of the same shape; of another shape it is another picture, and
/// refused.
pub fn back(image: &SheetImage, fit: &Fit) -> Result<SheetImage> {
    let sent = if (image.w, image.h) == fit.size {
        image.clone()
    } else {
        if !same_shape((image.w, image.h), fit.size) {
            bail!(
                "the picture that came is {} x {}, and {} x {} was asked for: another shape",
                image.w,
                image.h,
                fit.size.0,
                fit.size.1
            );
        }
        pixelate::resized(image, fit.size.0, fit.size.1, Resample::Area)
    };
    let padded = if fit.padded() == fit.size {
        sent
    } else {
        pixelate::resized(&sent, fit.padded().0, fit.padded().1, fit.how())
    };
    let (x, y) = fit.at();
    Ok(cropped(&padded, x, y, fit.asked.0, fit.asked.1))
}

#[cfg(test)]
mod tests {
    use sprite_core::{Mask, SheetImage};

    use crate::testkit::{self, INK, KEY, PAPER};

    use super::{
        Fit, Input, Job, Resample, SizeRule, Task, Way, back, fit, flag, list, number, param, there, there_region,
        words,
    };

    /// The rules of the models the probes tried, as the catalogue has them.
    const LOCAL: SizeRule = SizeRule {
        multiple: 32,
        min_pixels: 0,
        max_pixels: 0,
        ratio: 0,
    };
    const BAILIAN: SizeRule = SizeRule {
        multiple: 0,
        min_pixels: 262_144,
        max_pixels: 4_194_304,
        ratio: 8,
    };
    const ARK: SizeRule = SizeRule {
        multiple: 0,
        min_pixels: 921_600,
        max_pixels: 8_294_400,
        ratio: 16,
    };
    const MINIMAX: SizeRule = SizeRule {
        multiple: 0,
        min_pixels: 655_360,
        max_pixels: 20_000_000,
        ratio: 3,
    };

    /// The fit of `size` under `rule`, or why there is none.
    fn fitted(rule: &SizeRule, size: (i32, i32)) -> anyhow::Result<Fit> {
        fit(rule, size.0, size.1)
    }

    /// A picture `w x h` with a colour of its own on every pixel, so that no pixel can pass for another.
    fn varied(w: i32, h: i32) -> SheetImage {
        let mut image = SheetImage::new(w, h);
        for (at, pixel) in image.bgra.chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[
                (at * 7 % 251) as u8,
                (at * 13 % 241) as u8,
                (at * 29 % 239) as u8,
                (at * 31 % 256) as u8,
            ]);
        }
        image
    }

    #[test]
    fn a_picture_the_model_takes_is_sent_as_it_stands() {
        // The side picture of the probes, to the local model: both sides multiples of 32.
        let fit = fitted(&LOCAL, (768, 1376)).expect("it fits");
        assert_eq!(
            fit,
            Fit {
                asked: (768, 1376),
                size: (768, 1376),
                up: 1,
                down: 1.0,
                pad: (0, 0)
            }
        );
        assert!(fit.is_plain());
        // Anything at all to a rule that asks nothing.
        assert!(fitted(&SizeRule::ANY, (1, 1)).expect("it fits").is_plain());
        assert!(fitted(&SizeRule::ANY, (5000, 17)).expect("it fits").is_plain());
        // What the rules take as it stands.
        assert!(LOCAL.takes(768, 1376) && !LOCAL.takes(100, 100) && !LOCAL.takes(0, 32));
        assert!(BAILIAN.takes(768, 1376) && !BAILIAN.takes(100, 100) && !BAILIAN.takes(3000, 3000));
        assert!(ARK.takes(864, 1152) && !ARK.takes(768, 1024) && !ARK.takes(96, 128));
        assert!(
            !ARK.takes(100, 2000) && ARK.within_ratio(100, 1600).is_ok(),
            "sixteen times at most"
        );
        assert!(MINIMAX.takes(832, 1536) && !MINIMAX.takes(416, 768) && !MINIMAX.takes(100, 400));
    }

    #[test]
    fn the_sides_are_made_multiples_by_padding_half_on_either_side() {
        // A frame of 10 x 8 to the local model: 32 x 32, the frame in the middle.
        let fit = fitted(&LOCAL, (10, 8)).expect("it fits");
        assert_eq!(
            fit,
            Fit {
                asked: (10, 8),
                size: (32, 32),
                up: 1,
                down: 1.0,
                pad: (22, 24)
            }
        );
        assert_eq!((fit.padded(), fit.at()), ((32, 32), (11, 12)));
        // An odd padding: the thicker side is on the right and at the bottom.
        let fit = fitted(
            &SizeRule {
                multiple: 16,
                ..SizeRule::ANY
            },
            (15, 15),
        )
        .expect("it fits");
        assert_eq!((fit.pad, fit.at(), fit.size), ((1, 1), (0, 0), (16, 16)));
        let fit = fitted(
            &SizeRule {
                multiple: 16,
                ..SizeRule::ANY
            },
            (17, 1),
        )
        .expect("it fits");
        assert_eq!((fit.pad, fit.at(), fit.size), ((15, 15), (7, 7), (32, 16)));
    }

    #[test]
    fn too_few_pixels_are_made_enough_by_growing_whole_times() {
        // 96 x 128 to the Ark models: 12,288 pixels, and 921,600 are wanted; nine times each way makes 995,328,
        // eight would make 786,432.
        let fit = fitted(&ARK, (96, 128)).expect("it fits");
        assert_eq!(
            fit,
            Fit {
                asked: (96, 128),
                size: (864, 1152),
                up: 9,
                down: 1.0,
                pad: (0, 0)
            }
        );
        assert_eq!((fit.size.0, fit.size.1), (96 * 9, 128 * 9));
        // 416 x 768 to MiniMax: 319,488 pixels of 655,360; twice makes 1,277,952.
        let fit = fitted(&MINIMAX, (416, 768)).expect("it fits");
        assert_eq!((fit.up, fit.size, fit.down), (2, (832, 1536), 1.0));
        // Exactly enough is not grown; one pixel short is grown once whole.
        let exact = fitted(&ARK, (1280, 720)).expect("it fits");
        assert_eq!(exact.up, 1);
        let short = fitted(&ARK, (1279, 720)).expect("it fits");
        assert_eq!(short.up, 2, "{} pixels", 1279 * 720);
        // Padded first, then grown: 15 x 15 with multiples of 16 is 16 x 16, and nine times that.
        let rule = SizeRule {
            multiple: 16,
            min_pixels: 16 * 16 * 75,
            ..SizeRule::ANY
        };
        let fit = fitted(&rule, (15, 15)).expect("it fits");
        assert_eq!((fit.pad, fit.up, fit.size), ((1, 1), 9, (144, 144)));
        // What no whole number makes enough is refused.
        let error = fitted(
            &SizeRule {
                min_pixels: i64::MAX / 2,
                ..SizeRule::ANY
            },
            (1, 1),
        )
        .expect_err("no size");
        assert!(error.to_string().contains("cannot be grown"), "{error}");
    }

    #[test]
    fn too_many_pixels_are_shrunk_in_proportion() {
        // 3000 x 3000 to Bailian, which takes 2048 x 2048 at most.
        let fit = fitted(&BAILIAN, (3000, 3000)).expect("it fits");
        assert_eq!((fit.size, fit.up), ((2048, 2048), 1));
        assert!((fit.down - 0.6827).abs() < 0.001, "{}", fit.down);
        assert!(BAILIAN.takes(fit.size.0, fit.size.1));
        // A long picture: both sides by the same share, the longer one still the longer.
        let fit = fitted(&BAILIAN, (5000, 1250)).expect("it fits");
        assert_eq!(fit.size, (4096, 1024));
        // The rounding may leave it a few pixels over, and then the longer side gives.
        let rule = SizeRule {
            max_pixels: 2000,
            ..SizeRule::ANY
        };
        let fit = fitted(&rule, (60, 60)).expect("it fits");
        assert_eq!(fit.size, (44, 45), "{} pixels", fit.size.0 * fit.size.1);
        // Under a rule with multiples the shrunk sides are multiples still, and never over.
        let rule = SizeRule {
            multiple: 32,
            max_pixels: 1_000_000,
            ..SizeRule::ANY
        };
        let fit = fitted(&rule, (1100, 1100)).expect("it fits");
        assert_eq!((fit.size.0 % 32, fit.size.1 % 32), (0, 0));
        assert!(i64::from(fit.size.0) * i64::from(fit.size.1) <= 1_000_000, "{fit:?}");
    }

    #[test]
    fn a_shape_the_model_takes_not_is_refused_and_said_of() {
        // MiniMax takes three times as long as wide at most.
        let error = fitted(&MINIMAX, (300, 1000)).expect_err("too long");
        assert_eq!(
            error.to_string(),
            "a picture 300 x 1000 is 3.3 times as long as it is wide, and at most 3 is taken"
        );
        assert!(fitted(&MINIMAX, (300, 900)).is_ok());
        // Exactly at the limit is taken, by the whole number: 1000 x 62 is 16.1 times, and 992 x 62 is 16.
        assert!(fitted(&ARK, (992, 62)).is_ok());
        assert!(fitted(&ARK, (1000, 62)).is_err());
        // A picture with no pixel, to any rule.
        assert!(fitted(&SizeRule::ANY, (0, 8)).is_err());
        assert!(fitted(&SizeRule::ANY, (8, -1)).is_err());
    }

    #[test]
    fn sent_and_made_back_is_the_picture_it_was_pixel_for_pixel() {
        let sizes = [(10, 8), (96, 128), (768, 1376), (33, 65), (1, 1)];
        // The small sizes are tried at twelve times too, to need a shrink under a rule with a most.
        let grown = 12;
        let rules = [
            SizeRule::ANY,
            LOCAL,
            ARK,
            SizeRule {
                multiple: 16,
                min_pixels: 40_000,
                ..SizeRule::ANY
            },
            SizeRule {
                max_pixels: 2_000,
                ..SizeRule::ANY
            },
            SizeRule {
                multiple: 8,
                max_pixels: 5_000,
                ..SizeRule::ANY
            },
        ];
        for (w, h) in sizes {
            // Small pictures are grown; a large one is shrunk: every rule both ways.
            let picture = varied(w, h);
            let big = (w * h <= 20_000).then(|| varied(w * grown, h * grown));
            for rule in &rules {
                for image in [&picture, big.as_ref().unwrap_or(&picture)] {
                    let Ok(fit) = fitted(rule, (image.w, image.h)) else {
                        continue;
                    };
                    let sent = there(image, &fit).expect("sent");
                    assert_eq!((sent.w, sent.h), fit.size, "{fit:?}");
                    let made = back(&sent, &fit).expect("made back");
                    assert_eq!((made.w, made.h), (image.w, image.h), "{fit:?}");
                    // Grown and padded, or plain: the pixels are the picture's own; shrunk, they are its mean, and
                    // only the size and the alpha of a flat picture can be held.
                    if fit.down == 1.0 {
                        assert_eq!(made, *image, "{fit:?}");
                    } else {
                        assert_eq!(made.bgra.len(), image.bgra.len(), "{fit:?}");
                    }
                }
            }
        }
        // A flat picture comes back flat under every rule, shrunk or not: the mean of one colour is that colour.
        for rule in &rules {
            let Ok(fit) = fitted(rule, (50, 70)) else { continue };
            let flat = testkit::sheet(50, 70, INK);
            let made = back(&there(&flat, &fit).expect("sent"), &fit).expect("made back");
            assert!(made.bgra.chunks_exact(4).all(|pixel| pixel == INK), "{fit:?}");
        }
    }

    #[test]
    fn sent_grown_is_the_picture_in_blocks_and_sent_padded_has_it_in_the_middle() {
        let fit = fitted(&ARK, (96, 128)).expect("it fits");
        let picture = varied(96, 128);
        let sent = there(&picture, &fit).expect("sent");
        assert_eq!((sent.w, sent.h), (864, 1152));
        for (at, pixel) in picture.bgra.chunks_exact(4).enumerate() {
            let (x, y) = (at % 96, at / 96);
            assert_eq!(
                sent.pixel((x * 9) as i32, (y * 9) as i32),
                Some(pixel.try_into().unwrap()),
                "block {at}"
            );
            assert_eq!(
                sent.pixel((x * 9 + 8) as i32, (y * 9 + 8) as i32),
                Some(pixel.try_into().unwrap())
            );
        }
        // Padded: the frame's pixels at (11, 12), clear about them.
        let fit = fitted(&LOCAL, (10, 8)).expect("it fits");
        let frame = varied(10, 8);
        let sent = there(&frame, &fit).expect("sent");
        assert_eq!((sent.w, sent.h), (32, 32));
        assert_eq!(sent.pixel(11, 12), frame.pixel(0, 0));
        assert_eq!(sent.pixel(20, 19), frame.pixel(9, 7));
        assert_eq!(sent.pixel(10, 12), Some([0, 0, 0, 0]));
        assert_eq!(sent.pixel(21, 12), Some([0, 0, 0, 0]));
        assert_eq!(sent.pixel(11, 11), Some([0, 0, 0, 0]));
        assert_eq!(sent.pixel(11, 20), Some([0, 0, 0, 0]));
    }

    #[test]
    fn a_picture_of_another_size_than_sent_is_taken_to_it_when_of_the_same_shape_and_refused_otherwise() {
        let fit = fitted(&ARK, (96, 128)).expect("it fits");
        // The service answers at a smaller size of the same shape: it is taken to the size sent, then made back.
        let came = testkit::sheet(432, 576, PAPER);
        let made = back(&came, &fit).expect("made back");
        assert_eq!((made.w, made.h), (96, 128));
        assert!(made.bgra.chunks_exact(4).all(|pixel| pixel == PAPER));
        // At a size that is nearly the same shape, to a hundredth.
        let near = back(&testkit::sheet(863, 1152, PAPER), &fit).expect("made back");
        assert_eq!((near.w, near.h), (96, 128));
        // Another shape: another picture.
        let error = back(&testkit::sheet(864, 1200, PAPER), &fit).expect_err("another shape");
        assert!(
            error.to_string().contains("864 x 1200") && error.to_string().contains("another shape"),
            "{error}"
        );
        let error = back(&testkit::sheet(1152, 864, PAPER), &fit).expect_err("turned");
        assert!(error.to_string().contains("another shape"), "{error}");
        // One of the size asked for and not sent is of the same shape: taken to the size sent, and made back.
        let same = back(&testkit::sheet(96, 128, PAPER), &fit).expect("of the same shape");
        assert_eq!((same.w, same.h), (96, 128));
        assert!(same.bgra.chunks_exact(4).all(|pixel| pixel == PAPER));
    }

    #[test]
    fn the_region_is_sent_as_the_picture_is() {
        let fit = fitted(&LOCAL, (10, 8)).expect("it fits");
        let mut mask = Mask::new(10, 8);
        mask.cover[2 * 10 + 3] = 128;
        let sent = there_region(&mask, &fit).expect("sent");
        assert_eq!((sent.w, sent.h), (32, 32));
        assert!(
            sent.inside(3 + 11, 2 + 12),
            "the pixel of the region, moved to where the picture went"
        );
        assert_eq!(sent.count(), 1);
        // Grown with the picture.
        let fit = fitted(&ARK, (96, 128)).expect("it fits");
        let mut mask = Mask::new(96, 128);
        mask.cover[0] = 255;
        let sent = there_region(&mask, &fit).expect("sent");
        assert_eq!(
            (sent.w, sent.h, sent.count()),
            (864, 1152, 81),
            "one pixel grown nine times each way"
        );
        assert!(sent.inside(8, 8) && !sent.inside(9, 8) && !sent.inside(8, 9));
        // Of another size than the picture: refused.
        let error = there_region(&Mask::new(9, 8), &fit).expect_err("another size");
        assert!(error.to_string().contains("9 x 8"), "{error}");
        // A picture of another size than asked: refused.
        let error = there(&SheetImage::new(9, 8), &fit).expect_err("another size");
        assert!(
            error.to_string().contains("9 x 8") && error.to_string().contains("96 x 128"),
            "{error}"
        );
    }

    #[test]
    fn a_job_knows_its_base_its_references_and_its_canvas() {
        let mut job = Job::new("qwen-2.1-turbo", Task::Generate, "a blue slime");
        assert_eq!(job.base(), None);
        assert_eq!(job.canvas(), None);
        assert_eq!(job.count, 1);
        assert_eq!(job.task.name(), "generate");
        // With a size said, that is the canvas.
        job.size = Some((64, 64));
        assert_eq!(job.canvas(), Some((64, 64)));
        // A reference alone is shown and is no canvas.
        job.images.push(Input::Reference(testkit::sheet(50, 70, PAPER)));
        assert_eq!(job.canvas(), Some((64, 64)), "the size said stands");
        job.size = None;
        assert_eq!(job.canvas(), None, "a reference is no canvas");
        // The base picture is the canvas when none is said, and the first of its kind when there are more.
        let base = testkit::sheet(30, 40, KEY);
        job.images.insert(0, Input::Base(base.clone()));
        job.images.push(Input::Base(testkit::sheet(1, 1, INK)));
        assert_eq!(job.canvas(), Some((30, 40)));
        assert_eq!(job.base(), Some(&base));
        let shown: Vec<(i32, i32)> = job.references().map(|image| (image.w, image.h)).collect();
        assert_eq!(shown, [(50, 70)]);
        job.size = Some((768, 1376));
        assert_eq!(job.canvas(), Some((768, 1376)), "what is said comes first");
    }

    #[test]
    fn the_bag_gives_what_it_holds_and_nothing_for_what_it_does_not() {
        let mut job = Job::new("x", Task::Edit, "a cat");
        assert_eq!(job.number(param::STEPS), None);
        job.params.insert(param::STEPS.to_owned(), 8.into());
        job.params.insert(param::TILING.to_owned(), true.into());
        job.params.insert(param::METHOD.to_owned(), "euler".into());
        job.params.insert(param::SIGMAS.to_owned(), vec![1.0_f64, 0.5].into());
        job.params.insert("prompt_extend".to_owned(), false.into());
        assert_eq!(job.number("steps"), Some(8.0));
        assert_eq!(job.number("method"), None, "words are no number");
        assert_eq!(job.flag("vae_tiling"), Some(true));
        assert_eq!(job.flag("prompt_extend"), Some(false));
        assert_eq!(job.flag("steps"), None);
        assert_eq!(words(&job.params, "method"), Some("euler"));
        assert_eq!(words(&job.params, "nothing"), None);
        assert_eq!(list(&job.params, "sigmas").map(Vec::len), Some(2));
        assert_eq!(list(&job.params, "method"), None);
        assert_eq!(number(&job.params, "nothing"), None);
        assert_eq!(flag(&job.params, "nothing"), None);
    }

    #[test]
    fn the_ways_and_the_tasks_are_written_as_the_catalogue_writes_them() {
        for (way, said) in [
            (Way::Native, "\"native\""),
            (Way::Tag, "\"tag\""),
            (Way::Paint, "\"paint\""),
            (Way::Composite, "\"composite\""),
        ] {
            assert_eq!(serde_json::to_string(&way).expect("written"), said);
            assert_eq!(serde_json::from_str::<Way>(said).expect("read"), way);
        }
        for (task, said) in [
            (Task::Generate, "\"generate\""),
            (Task::Edit, "\"edit\""),
            (Task::Inpaint, "\"inpaint\""),
            (Task::Decompose, "\"decompose\""),
        ] {
            assert_eq!(serde_json::to_string(&task).expect("written"), said);
            assert_eq!(serde_json::from_str::<Task>(said).expect("read"), task);
            assert!(!task.does().is_empty());
        }
        assert!(serde_json::from_str::<Way>("\"painting\"").is_err());
        assert!(serde_json::from_str::<Task>("\"SPLIT\"").is_err());
        // A rule is read from what is said of it, and the rest is nothing.
        let rule: SizeRule = serde_json::from_str(r#"{"min_pixels": 921600, "ratio": 16}"#).expect("read");
        assert_eq!(
            rule,
            SizeRule {
                multiple: 0,
                min_pixels: 921_600,
                max_pixels: 0,
                ratio: 16
            }
        );
        assert_eq!(
            serde_json::to_string(&SizeRule::ANY).expect("written"),
            r#"{"multiple":0,"min_pixels":0,"max_pixels":0,"ratio":0}"#
        );
        // A fit grown takes the pixel at the centre, so blocks stay blocks; any other the mean.
        assert_eq!(fitted(&ARK, (96, 128)).expect("it fits").how(), Resample::Nearest);
        assert_eq!(fitted(&LOCAL, (10, 8)).expect("it fits").how(), Resample::Area);
        assert_eq!(fitted(&BAILIAN, (3000, 3000)).expect("it fits").how(), Resample::Area);
    }
}
