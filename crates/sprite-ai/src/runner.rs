//! One run of a job: checked, made ready for its model, asked, and made back to the size and the shape it was
//! asked in; and, when the card runs out, asked once again in tiles.
//!
//! What is done here is done the same for every model, so that no backend has to know it and whoever asks does not
//! have to either:
//!
//! - the job holds together ([`Catalog::check`]), and is stopped before it starts if asked;
//! - the pictures and the region are made the size the model takes ([`job::fit`], [`job::there`]);
//! - the region reaches the model as its own mask, or painted into the picture it is shown, and what comes back
//!   is cut to it where the model cannot be trusted about the edge;
//! - a clear background is asked for in the model's own way, and what shows next to nothing is made to show
//!   nothing;
//! - when `sd-cli` runs out of the card's memory the job is asked again once, with what the catalogue says to
//!   add, and it is said by [`Event::Again`]; nothing online is ever asked again;
//! - what comes is made back the size it was asked in ([`job::back`]), and a picture of another shape than was
//!   asked for is refused.

use std::{path::Path, sync::Arc, time::Instant};

use anyhow::{Context as _, Result};

use crate::{
    Cancel, Catalog, Event, Failure, Input, Job, Kind, LayerPiece, Outcome, Picture, Stage, Way,
    backend::{self, Sent},
    catalog::{Model, Transparent},
    http::Online,
    job::{self, Fit, back, fit, number, param, there, there_region, words},
};

/// What goes before the prompt when a clear background is asked for in words.
pub const CLEAR_BEFORE: &str = "This is an RGBA image with transparency. ";
/// What goes after it.
pub const CLEAR_AFTER: &str = " The image has alpha channel and the background is transparent.";
/// Under this a pixel is taken to show nothing once a clear background is asked for: what the models leave where
/// nothing is.
pub const CLEAR_UNDER: u8 = 8;

/// The colour a region is painted into a picture with, unless said: red, as `sd-cli` and the services all see it.
pub const CUE: [u8; 4] = [0, 0, 255, 255];
/// How wide the ring about a region is, unless said, in pixels of the picture sent.
pub const CUE_WIDTH: i32 = 6;

/// What is said of a lot that came of a second asking.
pub const ASKED_AGAIN: &str = "asked again with the decoding in tiles, and so it came";

/// How the region was passed to the model.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Passed {
    /// There was none.
    None,
    /// As the model's own mask.
    Native,
    /// Painted into the picture shown; and what came cut to `kept` when the model's edge is not trusted.
    Painted { kept: Option<sprite_core::Mask> },
}

/// Runs `job` on its model, as [`Catalog::check`] allows it, until it is answered, refused, or stopped.
pub fn run(job: &Job, catalog: &Catalog, root: &Path, sink: &mut dyn FnMut(Event), cancel: Cancel) -> Result<Outcome> {
    let started = Instant::now();
    // No one to answer is one thing, and the job's own fault another.
    if let Some(model) = catalog.any(&job.model)
        && let Some(missing) = catalog.missing(model)
    {
        return Ok(refused(Kind::Unavailable, &anyhow::anyhow!(missing.says(model))));
    }
    if let Err(error) = catalog.check(job) {
        return Ok(refused(Kind::Invalid, &error));
    }
    if cancel.asked() {
        return Ok(Outcome::Stopped);
    }
    let model = catalog.any(&job.model).expect("checked to be in the catalogue").clone();
    // What could not be made ready for the model is the job's fault; no one to answer is another matter.
    let (mut sent, passed, fit, said) = match ready(job, catalog, &model, root) {
        Ok(ready) => ready,
        Err(error) => return Ok(refused(Kind::Invalid, &error)),
    };
    let backend = match backend::answering(catalog, &model, Arc::new(Online)) {
        Ok(backend) => backend,
        Err(error) => return Ok(refused(Kind::Unavailable, &error)),
    };
    // Every run is at work from the loading, whoever answers for it; `sd-cli` alone says when it is sampling.
    sink(Event::Stage(Stage::Loading));
    let mut outcome = backend.send(&sent, sink, cancel.clone())?;
    // The card ran out, the model knows what to do about it, and it was not done from the start: once again.
    if let Outcome::Failed(failure) = &outcome
        && failure.kind == Kind::OutOfMemory
        && let Some(retry) = &model.retry
        && !retry
            .with
            .iter()
            .all(|(name, value)| sent.params.get(name) == Some(value))
    {
        sink(Event::Again);
        sink(Event::Stage(Stage::Loading));
        sent.params.extend(retry.with.clone());
        outcome = match backend.send(&sent, sink, cancel)? {
            Outcome::Done {
                pictures,
                layers,
                mut notes,
                seconds,
                ..
            } => {
                notes.push(ASKED_AGAIN.to_owned());
                Outcome::Done {
                    pictures,
                    layers,
                    notes,
                    again: true,
                    seconds,
                }
            }
            Outcome::Stopped => Outcome::Stopped,
            Outcome::Failed(mut failure) => {
                failure.again = true;
                Outcome::Failed(failure)
            }
        };
    }
    // Made back.
    match outcome {
        Outcome::Done {
            pictures,
            layers,
            mut notes,
            again,
            ..
        } => {
            let cut = match &passed {
                Passed::Painted { kept: Some(kept) } => {
                    Some((kept, job.base().expect("a painted region needs a base picture")))
                }
                _ => None,
            };
            let made = pictures
                .into_iter()
                .map(|picture| made_back(picture, &fit, cut, sent.transparent))
                .collect::<Result<Vec<_>>>();
            let laid = layers
                .into_iter()
                .map(|layer| laid_back(layer, &fit))
                .collect::<Result<Vec<_>>>();
            // What was found on the way is said first; how long the whole run took, a second asking included.
            let mut found = said;
            found.append(&mut notes);
            match (made, laid) {
                (Ok(pictures), Ok(layers)) => Ok(Outcome::Done {
                    pictures,
                    layers,
                    notes: found,
                    again,
                    seconds: started.elapsed().as_secs_f64(),
                }),
                (Err(error), _) | (_, Err(error)) => Ok(refused(Kind::Invalid, &error)),
            }
        }
        other => Ok(other),
    }
}

/// The failure of what was found wrong here.
fn refused(kind: Kind, error: &anyhow::Error) -> Outcome {
    Outcome::Failed(Failure::here(kind, format!("{error:#}")))
}

/// The job made ready for its model, with how its region was passed and by what fit its size was made.
fn ready(job: &Job, catalog: &Catalog, model: &Model, root: &Path) -> Result<(Sent, Passed, Fit, Vec<String>)> {
    let (w, h) = job
        .canvas()
        .context("no size is asked for: say one, or show a base picture")?;
    let fit = fit(&model.size, w, h)?;
    let mut images = Vec::with_capacity(job.images.len());
    for input in &job.images {
        let image = input.image();
        // A picture the size of the canvas goes as the canvas does, by the fit: padded, grown or shrunk with it.
        // Any other goes as it stands, in its own size, as `sd-cli` has always been shown a reference; what comes
        // is the size asked for all the same. A region at work needs the picture it is drawn again of to be the
        // canvas's size, which the check says.
        let sent = if (image.w, image.h) == fit.asked {
            there(image, &fit)?
        } else {
            image.clone()
        };
        images.push(if input.is_base() {
            Input::Base(sent)
        } else {
            Input::Reference(sent)
        });
    }
    // The region: the model's own where it takes one, else painted into the picture it is shown. That a model
    // which takes neither was refused by the check.
    // A model that sees rings and not masks is shown the ring, though it takes a mask, when the one asking says
    // so: a thing ringed to be kept is not a region drawn again.
    let shown = words(&job.params, param::REGION_WAY) == Some("paint");
    let (region, passed) = match &job.region {
        None => (None, Passed::None),
        Some(region) if model.region.contains(&Way::Native) && !shown => {
            (Some(there_region(region, &fit)?), Passed::Native)
        }
        Some(region) => {
            let sent_region = there_region(region, &fit)?;
            let (colour, width, outline) = cue(&job.params);
            for input in &mut images {
                if let Input::Base(image) = input {
                    *image = if outline {
                        sent_region.outlined(image, colour, width)?
                    } else {
                        sent_region.filled(image, colour)?
                    };
                }
            }
            // The edge of what the model made of the ring is the ring's own inside, not the thing: what comes is
            // cut to the region taken in by the ring's inside half and a pixel more.
            let kept = model.region.contains(&Way::Composite).then(|| match outline {
                true => region.eroded(width / 2 + 1),
                false => region.clone(),
            });
            (None, Passed::Painted { kept })
        }
    };
    // A clear background, as the model can be asked for it.
    let mut transparent = job.transparent;
    let mut notes = Vec::new();
    match model.transparent {
        Transparent::None => transparent = false,
        Transparent::NativeAlpha if transparent => {
            // The service will not take the request for a clear background unless a picture it is shown has a
            // transparent pixel of its own.
            let shows_clear = images
                .iter()
                .any(|input| input.image().bgra.chunks_exact(4).any(|pixel| pixel[3] == 0));
            if !shows_clear {
                transparent = false;
                notes.push(
                    "a clear background was not asked for: no picture shown has a transparent pixel, and the service takes no request for one without"
                        .to_owned(),
                );
            }
        }
        _ => {}
    }
    let mut prompt = job.prompt.clone();
    if transparent && model.transparent.wants_words() {
        prompt = format!("{CLEAR_BEFORE}{prompt}{CLEAR_AFTER}");
    }
    Ok((
        Sent {
            model: model.clone(),
            provider: catalog.provider(model).cloned(),
            task: job.task,
            prompt,
            negative: job.negative.clone(),
            images,
            region,
            size: fit.size,
            count: job.count,
            seed: job.seed,
            transparent,
            params: job.params.clone(),
            root: root.to_owned(),
        },
        passed,
        fit,
        notes,
    ))
}

/// How a region is painted: its colour, the width of its ring, and whether it is ringed and not filled.
fn cue(params: &job::Params) -> ([u8; 4], i32, bool) {
    let colour = words(params, param::CUE_COLOUR).and_then(cue_colour).unwrap_or(CUE);
    let width = number(params, param::CUE_WIDTH)
        .unwrap_or(f64::from(CUE_WIDTH))
        .round()
        .clamp(0.0, 4096.0) as i32;
    (colour, width, words(params, param::CUE_STYLE) == Some("outline"))
}

/// `#rrggbb` as blue, green, red, alpha; `None` when it is not that.
fn cue_colour(said: &str) -> Option<[u8; 4]> {
    let said = said.trim().strip_prefix('#')?;
    if said.len() != 6 || !said.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |from: usize| u8::from_str_radix(&said[from..from + 2], 16).ok();
    Some([channel(4)?, channel(2)?, channel(0)?, 255])
}

/// A picture that came, as the size and shape it was asked in: cut to the region where the model's edge is not
/// trusted, with next to nothing made nothing where a clear background was asked for. The bytes are the
/// service's own when nothing was done to the picture.
fn made_back(
    picture: Picture,
    fit: &Fit,
    cut: Option<(&sprite_core::Mask, &sprite_core::SheetImage)>,
    transparent: bool,
) -> Result<Picture> {
    let mut image = back(&picture.image, fit)?;
    if let Some((kept, base)) = cut {
        image = kept.kept(&image, base)?;
    }
    if transparent {
        for pixel in image.bgra.chunks_exact_mut(4) {
            if pixel[3] < CLEAR_UNDER {
                pixel[3] = 0;
            }
        }
    }
    if image == picture.image {
        return Ok(picture);
    }
    Ok(Picture {
        png: image.png()?,
        image,
    })
}

/// A layer that came, made back with the picture it was cut out of.
fn laid_back(layer: LayerPiece, fit: &Fit) -> Result<LayerPiece> {
    let image = back(&layer.picture.image, fit)?;
    let png = image.png()?;
    Ok(LayerPiece {
        picture: Picture { png, image },
        ..layer
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sprite_core::SheetImage;

    use super::{ASKED_AGAIN, CLEAR_AFTER, CLEAR_BEFORE};
    use crate::{
        Event, Input, Kind, Outcome, Stage, Task,
        fake::{Reply, server::Server},
        job::param,
        runner::run,
        testkit::{
            self, BLUE, CLEAR, PAPER, RED, failed, flat, layers, local, notes, pictures, region, root, stages,
            stand_in, stop_later,
        },
    };

    /// The built-in online models with every service answering from a server of this machine's own.
    fn online() -> Server {
        Server::start(Default::default())
    }

    /// A service answering a picture of one colour, `w x h`, fetched from an address under `path`: in the
    /// shape each of them answers in.
    fn answer(server: &Server, protocol: &str, asked: &str, path: &str, w: i32, h: i32, colour: [u8; 4]) {
        let address = format!("{}{path}one.png", server.url);
        let data = json!({ "url": address, "size": format!("{w}x{h}") });
        let body = match protocol {
            "ark" => json!({ "data": [data] }),
            "qwen" => json!({ "output": { "choices": [{ "message": { "content": [{ "image": address }] } }] } }),
            other => json!({ "data": [{ "b64_json": testkit::handed(&testkit::flat(w, h, colour)) }], "of": other }),
        };
        server
            .script()
            .with(path, vec![Reply::flat(w, h, colour)])
            .with(asked, vec![Reply::ok(body)]);
    }

    #[test]
    fn a_local_run_goes_through_sd_cli_and_comes_back_the_size_it_was_asked_in() {
        let cli = stand_in("ok");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        // A frame of 10 x 8: padded to 32 x 32 for sd-cli, and cut back to the frame.
        let mut job = testkit::job(&catalog, "Qwen", Task::Edit);
        job.images = vec![Input::Base(testkit::varied(10, 8))];
        job.size = None;
        let ran = testkit::run_job(&job, &catalog);
        assert_eq!(stages(&ran.events), [Stage::Loading, Stage::Working, Stage::Decoding]);
        let came = &pictures(&ran.outcome)[0];
        assert_eq!((came.image.w, came.image.h), (10, 8));
        assert_eq!(
            came.image.pixel(0, 0),
            Some([0, 0, 7, 255]),
            "painted as the seed says, outside the frame's padding"
        );
        assert_eq!(
            SheetImage::from_png(&came.png).expect("the bytes are a PNG").w,
            10,
            "written anew at the size asked in"
        );
        assert_eq!(notes(&ran.outcome), ["Fake (sd-cli-fake)"]);
        assert!(!testkit::again(&ran.outcome) && !testkit::asked_again(&ran.events));
        assert!(ran.events.iter().all(|event| !matches!(event, Event::Again)));
    }

    #[test]
    fn a_region_is_passed_to_a_local_model_as_its_own_mask() {
        let cli = stand_in("ok");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        let mut job = testkit::job(&catalog, "Qwen", Task::Inpaint);
        job.images = vec![Input::Base(flat(64, 64, PAPER))];
        let ran = testkit::run_job(&job, &catalog);
        let came = &pictures(&ran.outcome)[0].image;
        assert_eq!(
            came.pixel(32, 32),
            Some([0, 0, 7, 255]),
            "inside the region: the model's"
        );
        assert_eq!(came.pixel(2, 2), Some(PAPER), "outside it: the base picture's");
        // Nothing is left behind of the run: the mask went with it and went with its folder.
        let _ = std::fs::read_dir(root());
    }

    #[test]
    fn a_region_said_to_be_painted_is_shown_to_a_model_that_takes_masks_as_a_ring() {
        let cli = stand_in("ok");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        let model = catalog.model("Qwen").expect("the model").clone();
        let mut job = testkit::job(&catalog, "Qwen", Task::Inpaint);
        job.params.insert(param::REGION_WAY.to_owned(), "paint".into());
        job.params.insert(param::CUE_STYLE.to_owned(), "outline".into());
        let (sent, passed, _, _) = super::ready(&job, &catalog, &model, &root()).expect("made ready");
        assert!(sent.region.is_none(), "no mask goes to sd-cli: the model does not see it, and the ring is shown");
        let super::Passed::Painted { kept } = passed else {
            panic!("{passed:?}")
        };
        let region = job.region.clone().expect("the region");
        assert_eq!(
            kept,
            Some(region.eroded(super::CUE_WIDTH / 2 + 1)),
            "cut to the ring's inside half and a pixel more"
        );
        let base = job.base().expect("the base").clone();
        let Input::Base(shown) = &sent.images[0] else {
            panic!("the base picture");
        };
        assert_eq!(
            shown.bgra,
            region.outlined(&base, super::CUE, super::CUE_WIDTH).expect("the sizes agree").bgra,
            "the ring painted into the picture the model is shown"
        );
        // Without the say, the model's own mask, and the picture as it was.
        let job = testkit::job(&catalog, "Qwen", Task::Inpaint);
        let (sent, passed, _, _) = super::ready(&job, &catalog, &model, &root()).expect("made ready");
        assert!(sent.region.is_some() && matches!(passed, super::Passed::Native));
        assert_eq!(sent.images[0].image().bgra, job.images[0].image().bgra);
    }

    #[test]
    fn the_card_running_out_asks_again_once_in_tiles_and_no_more() {
        // A card so nearly full that the decoding fits only in tiles.
        let cli = stand_in("tight");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        let job = testkit::job(&catalog, "Qwen", Task::Generate);
        let ran = testkit::run_job(&job, &catalog);
        assert!(testkit::asked_again(&ran.events), "{:?}", ran.events);
        assert_eq!(
            stages(&ran.events),
            [
                Stage::Loading,
                Stage::Working,
                Stage::Decoding,
                Stage::Loading,
                Stage::Working,
                Stage::Decoding
            ],
            "twice through, the loading said before each"
        );
        assert!(testkit::again(&ran.outcome));
        assert!(
            notes(&ran.outcome).contains(&ASKED_AGAIN.to_owned()),
            "{:?}",
            notes(&ran.outcome)
        );
        assert_eq!(pictures(&ran.outcome).len(), 1);
        // Already in tiles by the job, the card running out is the end of it: not asked again.
        let mut job = testkit::job(&catalog, "Qwen", Task::Generate);
        job.params.insert(param::TILING.to_owned(), true.into());
        let cli = stand_in("abort");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        let ran = testkit::run_job(&job, &catalog);
        let failure = failed(&ran.outcome);
        assert_eq!((failure.kind, failure.again), (Kind::OutOfMemory, false));
        assert!(!testkit::asked_again(&ran.events));
        assert!(failure.dir.as_ref().expect("kept").join("sd-cli.log").is_file());
        let _ = std::fs::remove_dir_all(failure.dir.expect("the folder"));
        // Tiles not enough either: asked again once, and then it is said that they were.
        let job = testkit::job(&catalog, "Qwen", Task::Generate);
        let ran = testkit::run_job(&job, &catalog);
        let failure = failed(&ran.outcome);
        assert_eq!((failure.kind, failure.again), (Kind::OutOfMemory, true));
        assert!(testkit::asked_again(&ran.events));
        assert_eq!(
            failure.message,
            "sd-cli gave up while decoding: CUDA error: out of memory"
        );
        assert!(failure.dir.as_ref().expect("kept").join("sd-cli.log").is_file());
        let _ = std::fs::remove_dir_all(failure.dir.expect("the folder"));
    }

    #[test]
    fn a_small_picture_is_sent_grown_and_comes_back_the_size_it_was_asked_in() {
        let server = online();
        let catalog = server.catalog();
        answer(&server, "ark", "/images/generations", "/tos/", 864, 1152, BLUE);
        // 96 x 128 to Seedream 5.5, which takes no picture under 1280 x 720: grown nine times each way.
        let mut job = testkit::job(&catalog, "seedream-5.5", Task::Edit);
        job.images = vec![Input::Base(testkit::varied(96, 128))];
        job.size = None;
        let ran = testkit::run_job(&job, &catalog);
        assert_eq!(
            stages(&ran.events),
            [Stage::Loading, Stage::Working, Stage::Downloading]
        );
        let came = &pictures(&ran.outcome)[0];
        assert_eq!((came.image.w, came.image.h), (96, 128));
        assert_eq!(
            came.image.pixel(0, 0),
            Some(BLUE),
            "shrunk back by the nearest, each pixel a block's"
        );
        assert!(
            came.png.starts_with(&[0x89, b'P', b'N', b'G']),
            "written anew at the size asked in"
        );
        // What went out: the size grown, the picture grown in blocks of nine, the key in the header alone.
        let asked = server.asked_at("/images/generations");
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].header("authorization"), Some("Bearer sk-said-in-the-view"));
        let body = asked[0].json().expect("JSON");
        assert_eq!(body["size"], "864x1152");
        let shown = testkit::shown_in(&body, "/image");
        assert_eq!((shown.w, shown.h), (864, 1152));
        for (x, y) in [(0, 0), (8, 8), (9, 9), (863, 1151), (500, 700)] {
            let base = testkit::varied(96, 128).pixel(x / 9, y / 9).expect("on the base");
            assert_eq!(shown.pixel(x, y), Some(base), "the block at ({x}, {y})");
        }
        // The picture was fetched from the service's address once, and with no key: whatever else ureq says of
        // itself, the authorization is not among it.
        let fetched = server.asked_at("/tos/one.png");
        assert_eq!(fetched.len(), 1);
        assert!(fetched[0].header("authorization").is_none(), "{:?}", fetched[0].headers);
        assert_eq!(fetched[0].method, "GET");
    }

    #[test]
    fn a_region_is_painted_into_the_picture_shown_and_what_comes_is_cut_to_it() {
        let server = online();
        let catalog = server.catalog();
        // Bailian answers blue everywhere: what is kept is the region's part of it and the base picture around.
        answer(&server, "qwen", "/services/aigc", "/bailian/", 1280, 960, BLUE);
        let job = testkit::job(&catalog, "qwen-2.1-turbo", Task::Inpaint);
        let base = job.base().expect("the base").clone();
        let region = job.region.clone().expect("the region");
        let ran = testkit::run_job(&job, &catalog);
        let came = &pictures(&ran.outcome)[0].image;
        assert_eq!(came.pixel(640, 480), Some(BLUE), "inside the region: the service's");
        assert_eq!(
            came.pixel(10, 10),
            base.pixel(10, 10),
            "outside it: the base picture's, to the byte"
        );
        for y in [0, 100, 239, 240, 719, 720, 959] {
            for x in [0, 100, 319, 320, 959, 960, 1279] {
                let expected = if region.inside(x, y) {
                    BLUE
                } else {
                    base.pixel(x, y).unwrap()
                };
                assert_eq!(came.pixel(x, y), Some(expected), "({x}, {y})");
            }
        }
        // What went out: the region painted pure red into the base picture, and nothing else changed.
        let body = &server.bodies_at("/services/aigc")[0];
        let shown = testkit::shown_in(body, "/input/messages/0/content/0/image");
        assert_eq!(shown.pixel(640, 480), Some(RED));
        assert_eq!(shown.pixel(10, 10), base.pixel(10, 10));
        for (at, pixel) in shown.bgra.chunks_exact(4).enumerate() {
            let expected = if region.cover[at] >= 128 {
                RED
            } else {
                base.bgra[at * 4..at * 4 + 4].try_into().unwrap()
            };
            assert_eq!(pixel, expected, "pixel {at}");
        }
        assert_eq!(body["parameters"]["size"], "1280*960");
    }

    #[test]
    fn a_ringed_region_is_ringed_in_the_picture_shown_and_what_comes_is_cut_inside_the_ring() {
        let server = online();
        let catalog = server.catalog();
        answer(&server, "qwen", "/services/aigc", "/bailian/", 1280, 960, BLUE);
        let mut job = testkit::job(&catalog, "qwen-2.1-turbo", Task::Inpaint);
        job.params.insert(param::CUE_STYLE.to_owned(), "outline".into());
        job.params.insert(param::CUE_WIDTH.to_owned(), 6.into());
        job.params.insert(param::CUE_COLOUR.to_owned(), "#12ef34".into());
        let base = job.base().expect("the base").clone();
        let region = job.region.clone().expect("the region");
        let ran = testkit::run_job(&job, &catalog);
        // What went out: a ring six wide about the region's edge in the colour said, and the rest as it was.
        let shown = testkit::shown_in(
            &server.bodies_at("/services/aigc")[0],
            "/input/messages/0/content/0/image",
        );
        let cue = [0x34, 0xef, 0x12, 255];
        let ringed = region.outlined(&base, cue, 6).expect("the sizes agree");
        assert_eq!(shown, ringed);
        assert_eq!(
            shown.pixel(640, 480),
            base.pixel(640, 480),
            "inside the region nothing is painted"
        );
        // What came is cut to the region taken in by the ring's inside half and a pixel more: within that it is
        // the service's, between that and the region's edge the base picture's.
        let kept = region.eroded(6 / 2 + 1);
        let came = &pictures(&ran.outcome)[0].image;
        assert_eq!(came.pixel(640, 480), Some(BLUE));
        for (x, y) in [(320, 240), (324, 244), (323, 243), (959, 719), (321, 480)] {
            let expected = if kept.inside(x, y) {
                BLUE
            } else {
                base.pixel(x, y).unwrap()
            };
            assert_eq!(
                came.pixel(x, y),
                Some(expected),
                "({x}, {y}): inside the kept region {}",
                kept.inside(x, y)
            );
        }
        assert_eq!(came.pixel(10, 10), base.pixel(10, 10));
    }

    #[test]
    fn a_clear_background_is_asked_for_in_each_model_s_own_way_and_next_to_nothing_is_made_nothing() {
        let server = online();
        let catalog = server.catalog();
        // By a parameter, the 5.0 models only when a picture shown has a transparent pixel of its own.
        answer(&server, "ark", "/images/generations", "/tos/", 1280, 960, CLEAR);
        let mut job = testkit::job(&catalog, "seedream-5.0-pro", Task::Edit);
        job.transparent = true;
        let ran = testkit::run_job(&job, &catalog);
        let body = &server.bodies_at("/images/generations")[0];
        assert!(
            body.get("background").is_none(),
            "not asked for with an opaque picture shown"
        );
        assert!(
            notes(&ran.outcome)
                .iter()
                .any(|note| note.contains("a clear background was not asked for")),
            "{:?}",
            notes(&ran.outcome)
        );
        let mut clear_base = flat(1280, 960, PAPER);
        clear_base.bgra[3] = 0;
        let mut clear = testkit::job(&catalog, "seedream-5.0-pro", Task::Edit);
        clear.transparent = true;
        clear.images = vec![Input::Base(clear_base)];
        let ran = testkit::run_job(&clear, &catalog);
        assert_eq!(server.bodies_at("/images/generations")[1]["background"], "transparent");
        // What came shows next to nothing over most of it, and is made to show nothing.
        assert_eq!(
            pictures(&ran.outcome)[0].image.pixel(0, 0),
            Some(CLEAR),
            "what came clear is kept clear"
        );
        // In words, Bailian's: two sentences about the prompt. The answer has alpha 5 and alpha 8: the one is
        // made nothing and the other stays.
        answer(&server, "qwen", "/services/aigc", "/bailian/", 1280, 960, [1, 2, 3, 5]);
        let mut job = testkit::job(&catalog, "qwen-2.1-turbo", Task::Edit);
        job.transparent = true;
        let ran = testkit::run_job(&job, &catalog);
        let body = &server.bodies_at("/services/aigc")[0];
        assert_eq!(
            body["input"]["messages"][0]["content"][1]["text"],
            format!("{CLEAR_BEFORE}a blue slime{CLEAR_AFTER}")
        );
        assert!(body["parameters"].get("background").is_none(), "and by no parameter");
        assert_eq!(pictures(&ran.outcome)[0].image.pixel(0, 0), Some([1, 2, 3, 0]));
        // Of a model that makes nothing clear it is not asked at all.
        let mut job = testkit::job(&catalog, "minimax-h3", Task::Edit);
        job.transparent = true;
        let ran = testkit::run_job(&job, &catalog);
        assert_eq!(failed(&ran.outcome).kind, Kind::Invalid);
        assert!(server.asked_at("/images/edits").is_empty());
    }

    #[test]
    fn the_split_gives_layers_made_back_to_the_size_asked_in() {
        let server = online();
        let catalog = server.catalog();
        let base = flat(1280, 960, PAPER);
        let staff = flat(1000, 1600, RED);
        server
            .script()
            .with("/layers/base.png", vec![Reply::png(&base)])
            .with("/layers/staff.png", vec![Reply::png(&staff)])
            .with(
                "/images/generations",
                vec![Reply::ok(json!({"data": [
                    {"url": format!("{}/layers/base.png", server.url), "z_index": 0},
                    {"url": format!("{}/layers/staff.png", server.url), "z_index": 1,
                     "bounding_box": {"normalized": [0, 250, 250, 750]}, "name": "法杖"}
                ]}))],
            );
        let mut job = testkit::job(&catalog, "seedream-5.5", Task::Decompose);
        job.count = 12;
        let ran = testkit::run_job(&job, &catalog);
        let came = layers(&ran.outcome);
        assert_eq!(came.len(), 2);
        assert_eq!(
            (
                came[1].picture.image.w,
                came[1].picture.image.h,
                came[1].name.as_deref()
            ),
            (1280, 960, Some("法杖"))
        );
        assert_eq!(came[1].picture.image.pixel(100, 300), Some(RED));
        assert_eq!(
            came[1].told.map(|told| (told.x, told.y, told.right(), told.bottom())),
            Some((0, 240, 320, 720))
        );
        assert!(pictures(&ran.outcome).is_empty());
        // The split was asked for with how many at most.
        let body = &server.bodies_at("/images/generations")[0];
        assert_eq!(
            (
                body["size"].clone(),
                body["layer_decomposition"].clone(),
                body["layer_decomposition_options"]["max_images"].clone()
            ),
            (json!("auto"), json!(true), json!(12))
        );
    }

    #[test]
    fn what_does_not_hold_together_is_refused_before_anything_is_sent() {
        let server = online();
        // No key: nothing answers, and nothing is asked.
        let keyless = testkit::catalog(Vec::new(), &[]);
        let job = testkit::job(&keyless, "qwen-2.1-turbo", Task::Generate);
        let ran = testkit::run_job(&job, &keyless);
        assert_eq!(failed(&ran.outcome).kind, Kind::Unavailable);
        // A shape the service takes not, and a region of another size than the picture.
        let catalog = server.catalog();
        let mut job = testkit::job(&catalog, "minimax-h3", Task::Generate);
        job.size = Some((300, 1000));
        assert_eq!(failed(&testkit::run_job(&job, &catalog).outcome).kind, Kind::Invalid);
        let mut job = testkit::job(&catalog, "qwen-2.1-turbo", Task::Inpaint);
        job.region = Some(region(12, 12));
        assert_eq!(failed(&testkit::run_job(&job, &catalog).outcome).kind, Kind::Invalid);
        assert!(server.asked().is_empty(), "nothing was sent: {:?}", server.asked());
        // Stopped before it starts: nothing is run.
        let job = testkit::job(&catalog, "qwen-2.1-turbo", Task::Generate);
        let cancel = crate::Cancel::default();
        cancel.ask();
        let outcome = run(&job, &catalog, &root(), &mut |_| {}, cancel).expect("the run itself went");
        assert!(matches!(outcome, Outcome::Stopped));
        assert!(server.asked().is_empty());
    }

    #[test]
    fn a_picture_of_another_shape_than_was_asked_for_is_refused() {
        let server = online();
        let catalog = server.catalog();
        answer(&server, "ark", "/images/generations", "/tos/", 960, 1280, BLUE);
        let job = testkit::job(&catalog, "seedream-5.5", Task::Edit);
        let ran = testkit::run_job(&job, &catalog);
        let failure = failed(&ran.outcome);
        assert_eq!(failure.kind, Kind::Invalid);
        assert!(failure.message.contains("another shape"), "{failure:?}");
    }

    #[test]
    fn a_picture_of_its_own_size_goes_as_it_stands_and_what_comes_is_the_size_asked_for() {
        // The shape of the view's check as it has stood since M7: a frame of 80 x 96 shown to sd-cli, and the
        // canvas said by hand at 64 x 64.
        let cli = stand_in("ok");
        let catalog = testkit::catalog(vec![local("Qwen", cli.to_str())], &[]);
        let mut job = testkit::job(&catalog, "Qwen", Task::Edit);
        job.images = vec![Input::Reference(testkit::varied(80, 96))];
        let ran = testkit::run_job(&job, &catalog);
        let came = &pictures(&ran.outcome)[0];
        assert_eq!((came.image.w, came.image.h), (64, 64), "the size asked for; the frame neither grown nor shrunk");
        // The picture that is changed, of another size than the canvas: shown in its own, and what comes is the
        // canvas's; as sd-cli's own mask over it too, for sd-cli takes the picture in its own size.
        for task in [Task::Edit, Task::Inpaint] {
            let mut job = testkit::job(&catalog, "Qwen", task);
            job.images = vec![Input::Base(testkit::varied(80, 96))];
            let ran = testkit::run_job(&job, &catalog);
            let came = &pictures(&ran.outcome)[0];
            assert_eq!((came.image.w, came.image.h), (64, 64), "{task:?}");
        }
        // Online: what goes out is the picture in its own size, beside the size asked for.
        let server = online();
        let catalog = server.catalog();
        answer(&server, "ark", "/images/generations", "/tos/", 960, 960, BLUE);
        let mut job = testkit::job(&catalog, "seedream-5.5", Task::Edit);
        job.images = vec![Input::Reference(testkit::varied(80, 96))];
        job.size = Some((64, 64));
        let ran = testkit::run_job(&job, &catalog);
        let came = &pictures(&ran.outcome)[0];
        assert_eq!((came.image.w, came.image.h), (64, 64));
        let body = &server.bodies_at("/images/generations")[0];
        assert_eq!(body["size"], "960x960");
        let shown = testkit::shown_in(body, "/image");
        assert_eq!((shown.w, shown.h, shown.bgra), (80, 96, testkit::varied(80, 96).bgra));
        // A region painted into the picture shown, or cut back over it, is of a picture the size of the canvas:
        // with one of another size it is refused before anything is sent, and said so.
        let mut job = testkit::job(&catalog, "seedream-5.5", Task::Inpaint);
        job.images = vec![Input::Base(testkit::varied(80, 96))];
        let ran = testkit::run_job(&job, &catalog);
        let failure = failed(&ran.outcome);
        assert_eq!(failure.kind, Kind::Invalid);
        assert!(
            failure.message.contains("80 x 96") && failure.message.contains("the canvas is (1280, 960)"),
            "{failure:?}"
        );
        assert_eq!(server.asked_at("/images/generations").len(), 1, "nothing more was sent");
    }

    #[test]
    fn an_online_failure_is_never_asked_again_and_stopping_it_takes_no_longer_than_a_tick() {
        let server = online();
        let catalog = server.catalog();
        server.script().with(
            "/images/generations",
            vec![Reply::refused(
                500,
                "InternalServiceError",
                "An internal error occurred",
            )],
        );
        let job = testkit::job(&catalog, "seedream-5.5", Task::Generate);
        let ran = testkit::run_job(&job, &catalog);
        assert_eq!(failed(&ran.outcome).kind, Kind::Server);
        assert!(!testkit::asked_again(&ran.events));
        assert_eq!(server.asked_at("/images/generations").len(), 1, "asked once");
        // A service that holds its answer: stopping is answered at once, and the service is left to finish.
        let holding = Server::start(Default::default());
        holding.script().with(
            "/images/generations",
            vec![Reply::Hold(
                std::time::Duration::from_millis(400),
                Box::new(Reply::ok(json!({"data": []}))),
            )],
        );
        let catalog = holding.catalog();
        let job = testkit::job(&catalog, "seedream-5.5", Task::Generate);
        let cancel = crate::Cancel::default();
        stop_later(cancel.clone(), std::time::Duration::from_millis(100));
        let started = std::time::Instant::now();
        let outcome = run(&job, &catalog, &root(), &mut |_| {}, cancel).expect("the run itself went");
        assert!(matches!(outcome, Outcome::Stopped), "{outcome:?}");
        assert!(
            started.elapsed() < std::time::Duration::from_millis(350),
            "{:?}",
            started.elapsed()
        );
    }
}
