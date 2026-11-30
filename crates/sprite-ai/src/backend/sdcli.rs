//! A model on this machine, run through `sd-cli`: the job made into what `sprite-gen` knows, and what `sd-cli`
//! says back into what is said here.

use std::{path::PathBuf, sync::Arc};

use anyhow::Result;
use serde_json::Value;
use sprite_gen::Seed;

use super::{Backend, Sent};
use crate::{
    Cancel, Event, Input, Kind, Outcome, Stage,
    events::Failure,
    job::{flag, list, number, param, words},
};

/// `sd-cli` at `cli` with the model's files, as the settings have them.
pub struct Sdcli {
    cli: PathBuf,
    models: sprite_gen::Models,
}

impl Sdcli {
    /// Running `models` with the `sd-cli` at `cli`.
    pub fn new(cli: PathBuf, models: sprite_gen::Models) -> Self {
        Self { cli, models }
    }

    /// What `sent` asks `sd-cli`, from its parameters: the picture that is changed, with how much of it is drawn
    /// again; the region as `sd-cli`'s own mask; the rest as the settings have them.
    pub fn request(&self, sent: &Sent) -> sprite_gen::Request {
        let params = &sent.params;
        let sigmas = list(params, param::SIGMAS).map(|said| {
            said.iter()
                .filter_map(Value::as_f64)
                .map(|sigma| sigma as f32)
                .collect::<Vec<f32>>()
        });
        let loras = list(params, param::LORAS)
            .map(|said| {
                said.iter()
                    .filter_map(Value::as_array)
                    .filter(|pair| pair.len() == 2)
                    .filter_map(|pair| Some((PathBuf::from(pair[0].as_str()?), pair[1].as_f64()? as f32)))
                    .collect()
            })
            .unwrap_or_default();
        let base = sent.images.iter().find(|input| input.is_base()).map(Input::image);
        let shown = sent
            .images
            .iter()
            .filter(|input| !input.is_base())
            .map(|input| input.image().clone())
            .collect();
        sprite_gen::Request {
            prompt: sent.prompt.clone(),
            negative: sent.negative.clone().unwrap_or_default(),
            size: sent.size,
            seed: sent.seed.map_or(Seed::Random, Seed::Fixed),
            steps: number(params, param::STEPS)
                .unwrap_or(8.0)
                .round()
                .clamp(1.0, f64::from(u32::MAX)) as u32,
            cfg: number(params, param::CFG).unwrap_or(1.0) as f32,
            method: words(params, param::METHOD).unwrap_or("euler").to_owned(),
            scheduler: words(params, "scheduler").map(str::to_owned),
            sigmas,
            preset: words(params, param::SIGMAS_PRESET).map(str::to_owned),
            count: sent.count,
            refs: shown,
            // The whole of the base picture is drawn again unless a share of it is said.
            init: base.map(|image| (image.clone(), number(params, param::STRENGTH).unwrap_or(1.0) as f32)),
            mask: sent.region.clone(),
            reserve: number(params, param::RESERVE).map(|reserve| reserve as f32),
            vae_tiling: flag(params, param::TILING).unwrap_or(false),
            loras,
        }
    }
}

impl Backend for Sdcli {
    fn name(&self) -> &'static str {
        "sd-cli"
    }

    fn send(&self, sent: &Sent, sink: &mut dyn FnMut(Event), cancel: Cancel) -> Result<Outcome> {
        let request = self.request(sent);
        let run = sprite_gen::run(
            &self.cli,
            &request,
            &self.models,
            &sent.root,
            &mut |said| {
                if let Some(event) = translated(said) {
                    sink(event);
                }
            },
            cancel,
        );
        let run = match run {
            Ok(run) => run,
            // What could not even start: no `sd-cli` there, or nowhere to write.
            Err(error) => {
                let said = format!("{error:#}");
                let kind = if ["could not start", "could not make the folder"]
                    .iter()
                    .any(|phrase| said.contains(phrase))
                {
                    Kind::Unavailable
                } else {
                    Kind::Invalid
                };
                return Ok(Outcome::Failed(Failure::here(kind, said)));
            }
        };
        Ok(match run {
            sprite_gen::Outcome::Done {
                pictures,
                family,
                seconds,
            } => {
                for (at, picture) in pictures.iter().enumerate() {
                    sink(Event::Picture {
                        at,
                        picture: Arc::new(picture.clone()),
                    });
                }
                Outcome::Done {
                    pictures,
                    layers: Vec::new(),
                    notes: family.into_iter().collect(),
                    again: false,
                    seconds,
                }
            }
            sprite_gen::Outcome::Stopped => Outcome::Stopped,
            sprite_gen::Outcome::Failed { message, dir } => Outcome::Failed(Failure {
                kind: blame(&message),
                message,
                raw: String::new(),
                request_id: None,
                dir: Some(dir),
                again: false,
            }),
        })
    }
}

/// What `sd-cli` said, as it is said here; `None` for what is no news.
fn translated(said: sprite_gen::Event) -> Option<Event> {
    use sprite_gen::{Event as Said, Stage as Doing};
    Some(match said {
        Said::Stage(Doing::Loading) => Event::Stage(Stage::Loading),
        Said::Stage(Doing::Sampling) => Event::Stage(Stage::Working),
        Said::Stage(Doing::Decoding) => Event::Stage(Stage::Decoding),
        Said::Step { done, total, eta } => Event::Step { done, total, eta },
        Said::Preview(preview) => Event::Preview(preview),
        Said::Family(family) => Event::Family(family),
        Said::Saved(_) | Said::LoraApplied(_) | Said::LoraMissing(_) => return None,
    })
}

/// Who is to blame for a failure of `sd-cli`: the card's memory, a file that is not there, or the run itself.
fn blame(message: &str) -> Kind {
    if sprite_gen::ran_out(message) {
        return Kind::OutOfMemory;
    }
    let said = message.to_ascii_lowercase();
    let missing = [
        "cannot read model family",
        "no such file",
        "failed to load image",
        "cannot be written",
    ];
    if missing.iter().any(|phrase| said.contains(phrase)) {
        Kind::Unavailable
    } else {
        Kind::Server
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::json;
    use sprite_core::Mask;
    use sprite_gen::Seed;

    use super::Sdcli;
    use crate::{
        Cancel, Event, Kind, Outcome, Stage, Task,
        backend::{Backend, Sent},
        job::{Input, param},
        testkit::{self, BLUE, PAPER, catalog, failed, local, notes, pictures, sent, stages, stand_in},
    };

    /// The model of the settings answered by the stand-in `sd-cli` called by a name that says how it is to
    /// behave, with the job it is asked.
    fn standing(mode: &str, task: Task) -> (Sdcli, Sent) {
        let cli = stand_in(mode);
        let mine = local("Qwen 2.1 Turbo", cli.to_str());
        let catalog = catalog(vec![mine.clone()], &[]);
        let sent = sent(&catalog, "Qwen 2.1 Turbo", task);
        (Sdcli::new(cli, mine.models), sent)
    }

    #[test]
    fn the_job_is_made_into_what_sd_cli_is_asked_from_its_parameters() {
        let (sdcli, mut sent) = standing("ok", Task::Inpaint);
        sent.prompt = "a blue slime".to_owned();
        sent.negative = Some("blurry".to_owned());
        sent.count = 2;
        sent.params.insert(param::STEPS.to_owned(), 4.into());
        sent.params.insert(param::CFG.to_owned(), 2.5.into());
        sent.params.insert(param::METHOD.to_owned(), "euler_a".into());
        sent.params.insert(param::SIGMAS.to_owned(), json!([1.0, 0.5]));
        sent.params.insert(
            param::LORAS.to_owned(),
            json!([["/loras/a.safetensors", 0.8], ["/loras/b.safetensors", 1.0]]),
        );
        sent.params.insert(param::RESERVE.to_owned(), 1.5.into());
        sent.params.insert(param::TILING.to_owned(), true.into());
        sent.images.push(Input::Reference(testkit::flat(8, 8, BLUE)));
        let request = sdcli.request(&sent);
        assert_eq!(
            (request.prompt.as_str(), request.negative.as_str()),
            ("a blue slime", "blurry")
        );
        assert_eq!(
            (request.size, request.seed, request.count),
            ((64, 64), Seed::Fixed(7), 2)
        );
        assert_eq!(
            (request.steps, request.cfg, request.method.as_str()),
            (4, 2.5, "euler_a")
        );
        assert_eq!(request.sigmas.as_deref(), Some([1.0_f32, 0.5].as_slice()));
        assert_eq!(request.preset, None);
        assert_eq!(
            request.loras,
            [
                (PathBuf::from("/loras/a.safetensors"), 0.8),
                (PathBuf::from("/loras/b.safetensors"), 1.0)
            ]
        );
        assert_eq!((request.reserve, request.vae_tiling), (Some(1.5), true));
        assert_eq!(request.refs.len(), 1, "the picture only shown goes to -r");
        assert_eq!(
            request
                .init
                .as_ref()
                .map(|(image, strength)| (image.w, image.h, *strength)),
            Some((64, 64, 0.75)),
            "the base picture goes to -i with the share said"
        );
        assert_eq!(
            request.mask.as_ref().map(Mask::count),
            Some(1024),
            "the quarter in the middle of 64 x 64"
        );
        // A schedule by its name stands for the sigmas when none are listed.
        sent.params.remove(param::SIGMAS);
        sent.params
            .insert(param::SIGMAS_PRESET.to_owned(), "qwen-image-2.1-turbo".into());
        let request = sdcli.request(&sent);
        assert_eq!(
            (request.sigmas, request.preset.as_deref()),
            (None, Some("qwen-image-2.1-turbo"))
        );
        // With nothing said: eight steps, no guidance beyond the text's, Euler, the whole of the base drawn again,
        // nothing kept from the card and nothing in tiles; and still the mask, for it is the job's.
        sent.params.clear();
        let request = sdcli.request(&sent);
        assert_eq!((request.steps, request.cfg, request.method.as_str()), (8, 1.0, "euler"));
        assert_eq!(request.init.as_ref().map(|(_, strength)| *strength), Some(1.0));
        assert_eq!((request.reserve, request.vae_tiling), (None, false));
        assert!(request.loras.is_empty() && request.sigmas.is_none() && request.preset.is_none());
        assert!(request.mask.is_some());
    }

    #[test]
    fn a_run_of_the_stand_in_is_followed_and_what_it_wrote_comes() {
        let (sdcli, sent) = standing("ok", Task::Edit);
        let mut events = Vec::new();
        let outcome = sdcli
            .send(&sent, &mut |event| events.push(event), Cancel::default())
            .expect("the run itself went");
        // `sd-cli` says nothing of loading, its loading bars coming and going about the others; the loading is the
        // run's first stage by the runner's word, and not the backend's.
        assert_eq!(stages(&events), [Stage::Working, Stage::Decoding]);
        // The one step asked for, a preview, the family, and the picture said as it came.
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::Step { done: 1, total: 1, .. })),
            "{events:?}"
        );
        assert!(events.iter().any(|event| matches!(event, Event::Preview(_))));
        assert!(
            events
                .iter()
                .any(|event| matches!(event, Event::Family(name) if name.contains("Fake")))
        );
        assert!(events.iter().any(|event| matches!(event, Event::Picture { at: 0, .. })));
        assert_eq!(notes(&outcome), ["Fake (sd-cli-fake)"]);
        let came = pictures(&outcome);
        assert_eq!(came.len(), 1);
        // Painted as the stand-in paints the seed 7 with its one step done: red to 7, opaque.
        assert_eq!(
            (came[0].image.w, came[0].image.h, came[0].image.pixel(0, 0)),
            (64, 64, Some([0, 0, 7, 255]))
        );
        // Nothing is left behind of a run that came.
        assert_eq!(std::fs::read_dir(&sent.root).expect("the folder").count(), 0);
    }

    #[test]
    fn the_region_is_sd_cli_s_own_mask_and_what_it_made_of_it_is_kept_and_nothing_else() {
        let (sdcli, sent) = standing("ok", Task::Inpaint);
        let outcome = sdcli
            .send(&sent, &mut |_| {}, Cancel::default())
            .expect("the run itself went");
        let came = &pictures(&outcome)[0].image;
        let region = sent.region.as_ref().expect("the region");
        // Inside the mask the picture is the model's; outside it the base picture stands.
        assert_eq!(came.pixel(32, 32), Some([0, 0, 7, 255]), "inside: drawn again");
        assert_eq!(came.pixel(2, 2), Some(PAPER), "outside: as it was");
        for y in 0..64 {
            for x in 0..64 {
                let inside = region.inside(x, y);
                let expected = if inside { [0, 0, 7, 255] } else { PAPER };
                assert_eq!(came.pixel(x, y), Some(expected), "({x}, {y})");
            }
        }
    }

    #[test]
    fn a_failure_keeps_what_was_written_and_says_whose_fault_it_is() {
        // A model that is not there.
        let (sdcli, sent) = standing("fail", Task::Generate);
        let failure = failed(
            &sdcli
                .send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went"),
        );
        assert_eq!(failure.kind, Kind::Unavailable);
        assert!(
            failure.message.contains("generate failed") && failure.message.contains("cannot read model family"),
            "{failure:?}"
        );
        let kept = failure.dir.as_ref().expect("kept for looking into");
        assert!(kept.join("sd-cli.log").is_file(), "the log is kept");
        assert!(
            kept.starts_with(&sent.root),
            "{} is under the run's folder",
            kept.display()
        );
        let _ = std::fs::remove_dir_all(kept);
        // The card, by a death by abort at the decoding.
        let (sdcli, sent) = standing("abort", Task::Generate);
        let failure = failed(
            &sdcli
                .send(&sent, &mut |_| {}, Cancel::default())
                .expect("the run itself went"),
        );
        assert_eq!(failure.kind, Kind::OutOfMemory);
        assert_eq!(
            failure.message,
            "sd-cli gave up while decoding: CUDA error: out of memory"
        );
        assert!(failure.dir.as_ref().expect("kept").join("sd-cli.log").is_file());
        let _ = std::fs::remove_dir_all(failure.dir.expect("the folder"));
        // No sd-cli there at all.
        let mine = local("Qwen", Some("/there/is/no/sd-cli-here"));
        let catalog = catalog(vec![mine.clone()], &[]);
        let asked = testkit::sent(&catalog, "Qwen", Task::Generate);
        let sdcli = Sdcli::new(PathBuf::from("/there/is/no/sd-cli-here"), mine.models);
        let failure = failed(
            &sdcli
                .send(&asked, &mut |_| {}, Cancel::default())
                .expect("the run itself went"),
        );
        assert_eq!(failure.kind, Kind::Unavailable);
        assert!(failure.message.contains("could not start"), "{failure:?}");
        assert!(failure.dir.is_none());
    }

    #[test]
    fn stopping_ends_the_run_and_leaves_nothing() {
        let (sdcli, sent) = standing("hang", Task::Generate);
        let cancel = Cancel::default();
        testkit::stop_later(cancel.clone(), std::time::Duration::from_millis(150));
        let outcome = sdcli.send(&sent, &mut |_| {}, cancel).expect("the run itself went");
        assert!(matches!(outcome, Outcome::Stopped), "{outcome:?}");
        assert_eq!(std::fs::read_dir(&sent.root).expect("the folder").count(), 0);
    }
}
