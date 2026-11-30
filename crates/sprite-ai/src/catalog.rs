//! The catalogue: which models there are, what each can do, and who answers for it.
//!
//! The models and what they can do are said in a JSON file, [`File`]: one the program is built with, and one the
//! user may put in the configuration folder under the same name, [`FILE`], whose models replace the built-in ones
//! of the same id. The models the settings have for `sd-cli` join them by their names. A [`Catalog`] is all of
//! that together with what it takes to run them: where `sd-cli` is, and the keys, from wherever they come first.
//!
//! The catalogue answers the questions asked before anything is sent: which models can do a thing ([`Self::models_for`]),
//! whether one can be asked now ([`Self::missing`]), and whether a job holds together ([`Self::check`]). What each
//! service is then told is the backends' business.

use std::{collections::BTreeMap, path::PathBuf, sync::OnceLock};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::job::{Job, Task, Way, fit};

/// The name of the file in the configuration folder that says the models as the user would have them.
pub const FILE: &str = "models.json";

/// The backend that runs a model on this machine, through `sd-cli`.
pub const SDCLI: &str = "sd-cli";

/// The protocols the online services speak, as a provider says which it does.
pub const PROTOCOLS: [&str; 3] = ["qwen", "ark", "minimax"];

/// The models file: who answers, and the models.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct File {
    pub providers: BTreeMap<String, Provider>,
    pub models: Vec<Model>,
}

/// A service that answers for models online.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Provider {
    /// Which of [`PROTOCOLS`] it speaks.
    pub protocol: String,
    pub base_url: String,
    /// The key to ask with: the name of an environment variable that holds it, or the key itself. `None` when
    /// the service is asked without one.
    pub api_key: Option<String>,
    /// How long to wait for an answer, in seconds.
    pub timeout: u64,
    /// Whatever else is said of the provider here goes into every request to it.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Provider {
    fn default() -> Self {
        Self {
            protocol: String::new(),
            base_url: String::new(),
            api_key: None,
            timeout: 300,
            extra: Map::new(),
        }
    }
}

impl Provider {
    /// The service's address for the path `rest`: the base without its slash, and the path.
    pub fn url(&self, rest: &str) -> String {
        format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            rest.trim_start_matches('/')
        )
    }
}

/// How a model makes what shows nothing clear.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transparent {
    /// A parameter asks for it.
    Native,
    /// A parameter asks for it, but only when a picture the service is shown has a transparent pixel of its
    /// own: without one the service refuses the request.
    NativeAlpha,
    /// Two sentences at the end of the prompt ask for it.
    Prompt,
    /// The sentences are added, and the service decides.
    Auto,
    /// Nothing shows clear, whatever is asked.
    #[default]
    None,
}

impl Transparent {
    /// Whether the two sentences asking for a clear background go with the prompt.
    pub fn wants_words(self) -> bool {
        matches!(self, Self::Prompt | Self::Auto)
    }
}

/// What a model does when asked to split a picture into layers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Decompose {
    /// How many layers at most may be asked for, from and to; `(0, 0)` when the service takes no such say.
    pub max_images: (u32, u32),
}

/// What is done when a run of the model runs out of the graphics card's memory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Retry {
    /// The parameters the run is asked again with, by name.
    pub with: BTreeMap<String, Value>,
}

/// What kind of control a parameter is shown as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ParamKind {
    #[default]
    Switch,
    Number,
}

/// A parameter of a model the one who asks may set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Param {
    pub name: String,
    /// What it is, as the catalogue says it, for whoever has no words of its own for it.
    pub label: String,
    #[serde(rename = "type")]
    pub kind: ParamKind,
    /// What it is when nothing is said: a switch's on or off, or a number.
    pub default: Value,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
}

impl Default for Param {
    fn default() -> Self {
        Self {
            name: String::new(),
            label: String::new(),
            kind: ParamKind::Switch,
            default: Value::Bool(false),
            min: None,
            max: None,
            step: None,
        }
    }
}

impl Param {
    /// Whether the parameter is on when nothing is said of it.
    pub fn on_by_default(&self) -> bool {
        self.default.as_bool().unwrap_or(false)
    }

    /// What the parameter is when nothing is said of it, as a number; 0 when it is no number.
    pub fn number_by_default(&self) -> f64 {
        self.default.as_f64().unwrap_or(0.0)
    }

    /// The parameter set as a switch is.
    pub fn switched(&self, on: bool) -> Value {
        Value::Bool(on)
    }
}

/// The names every model's parameters go under, that the catalogue declares for the ones it is built with. A
/// catalogue of the user's own may declare others, by any name.
pub mod param_name {
    /// Whether the service rewrites the prompt before it makes the picture; Bailian's models.
    pub const PROMPT_EXTEND: &str = "prompt_extend";
}

fn switched_on() -> bool {
    true
}

fn one_each() -> (u32, u32) {
    (1, 1)
}

/// One model, and what it can do.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Model {
    /// What a job names it by.
    pub id: String,
    pub name: String,
    /// `false` takes it off every list.
    #[serde(default = "switched_on")]
    pub enabled: bool,
    /// The backend it runs on when it is on this machine: [`SDCLI`]; `None` when a provider answers for it.
    pub backend: Option<String>,
    /// The model's name among the settings' models, for one that runs on this machine.
    pub profile: Option<String>,
    /// The provider that answers for it, by its name in the file.
    pub provider: Option<String>,
    /// The service's own name for the model; the [`id`](Self::id) when none is said.
    pub model: Option<String>,
    /// What it can be asked for.
    pub ops: Vec<Task>,
    /// The ways it takes a region.
    pub region: Vec<Way>,
    pub transparent: Transparent,
    /// Whether what it draws stays where it was in the picture shown; some services move it to the middle.
    pub keeps_place: bool,
    /// Whether a seed makes the same picture again.
    pub seed: bool,
    /// Whether it takes a negative prompt.
    pub negative: bool,
    /// How many pictures at once, from and to.
    #[serde(default = "one_each")]
    pub count: (u32, u32),
    /// The sizes of picture it takes.
    pub size: crate::job::SizeRule,
    pub decompose: Option<Decompose>,
    /// About how long one picture takes, in seconds; 0 when it is not said.
    pub typical: u32,
    /// The parameters it takes beyond the job's own, for whoever asks to set.
    pub params: Vec<Param>,
    /// Ways of saying things to this model, by name, for whoever asks to draw on.
    pub prompts: BTreeMap<String, String>,
    pub retry: Option<Retry>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            backend: None,
            profile: None,
            provider: None,
            model: None,
            ops: Vec::new(),
            region: Vec::new(),
            transparent: Transparent::None,
            keeps_place: false,
            seed: false,
            negative: false,
            count: (1, 1),
            size: crate::job::SizeRule::ANY,
            decompose: None,
            typical: 0,
            params: Vec::new(),
            prompts: BTreeMap::new(),
            retry: None,
        }
    }
}

impl Model {
    /// A model of this machine, run through `sd-cli`, by the name it has among the settings' models: it does
    /// what `sd-cli` does, and asks again in tiles when the card runs out.
    pub fn local(profile: &str) -> Self {
        Self {
            id: profile.to_owned(),
            name: profile.to_owned(),
            enabled: true,
            backend: Some(SDCLI.to_owned()),
            profile: Some(profile.to_owned()),
            provider: None,
            model: None,
            ops: vec![Task::Generate, Task::Edit, Task::Inpaint],
            region: vec![Way::Native, Way::Paint, Way::Composite],
            transparent: Transparent::Prompt,
            keeps_place: true,
            seed: true,
            negative: true,
            count: (1, 4),
            size: crate::job::SizeRule {
                multiple: 32,
                ..crate::job::SizeRule::ANY
            },
            decompose: None,
            typical: 25,
            params: Vec::new(),
            prompts: BTreeMap::new(),
            retry: Some(Retry {
                with: BTreeMap::from([(crate::job::param::TILING.to_owned(), Value::Bool(true))]),
            }),
        }
    }

    /// Whether it runs on this machine.
    pub fn is_local(&self) -> bool {
        self.backend.is_some()
    }

    /// Whether it can be asked for `task`.
    pub fn does(&self, task: Task) -> bool {
        self.ops.contains(&task)
    }

    /// The service's name for the model, or the catalogue's.
    pub fn called(&self) -> &str {
        self.model.as_deref().unwrap_or(&self.id)
    }

    /// The parameter called `name`, if it is one of the model's.
    pub fn param(&self, name: &str) -> Option<&Param> {
        self.params.iter().find(|param| param.name == name)
    }

    /// What a model can be asked for, as a line: "can make a picture from a prompt and change a picture as
    /// asked".
    pub fn can(&self) -> String {
        match self.ops.as_slice() {
            [] => "can do nothing".to_owned(),
            [one] => format!("can {}", one.does()),
            [all @ .., last] => {
                let said: Vec<&str> = all.iter().map(|task| task.does()).collect();
                format!("can {} and {}", said.join(", "), last.does())
            }
        }
    }
}

/// A model of this machine as the settings have it, for the catalogue to run it.
#[derive(Clone, Debug, PartialEq)]
pub struct Local {
    /// The model's name among the settings' models, and its id in the catalogue.
    pub profile: String,
    /// Where `sd-cli` is; `None` until it is said, and then nothing is run.
    pub cli: Option<PathBuf>,
    pub models: sprite_gen::Models,
}

/// The models file from its text. A file that cannot be read is an error saying where it goes wrong.
pub fn read(text: &str) -> Result<File> {
    serde_json::from_str(text).map_err(|error| anyhow::anyhow!("{FILE}: {error}"))
}

/// The models the program is built with.
pub fn built_in() -> &'static File {
    static BUILT: OnceLock<File> = OnceLock::new();
    BUILT.get_or_init(|| {
        read(include_str!("../models.json")).unwrap_or_else(|error| {
            log::error!("models: the ones the program is built with cannot be read: {error:#}");
            File::default()
        })
    })
}

/// What keeps a model from being asked now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Missing {
    /// It runs on this machine and `sd-cli` has not been said where it is.
    Cli,
    /// A service answers for it and there is no key for the service: which one, and the environment variable
    /// it asks the key by when it asks by one.
    Key { provider: String, variable: Option<String> },
}

impl Missing {
    /// What is missing, as a line.
    pub fn says(&self, model: &Model) -> String {
        match self {
            Self::Cli => format!(
                "{} runs through sd-cli, and where sd-cli is has not been said",
                model.name
            ),
            Self::Key { provider, variable } => match variable {
                Some(variable) => format!(
                    "{} is asked of {provider}, and there is no key: set the environment variable {variable}, or say the key in the view",
                    model.name
                ),
                None => format!(
                    "{} is asked of {provider}, and there is no key for it in the view",
                    model.name
                ),
            },
        }
    }
}

/// Every model there is, with what it takes to run each.
#[derive(Clone, Debug, PartialEq)]
pub struct Catalog {
    providers: BTreeMap<String, Provider>,
    models: Vec<Model>,
    locals: BTreeMap<String, Local>,
    /// For each provider, the key it is asked with, when there is one; and the variable it came by.
    keys: BTreeMap<String, Option<String>>,
    variables: BTreeMap<String, String>,
    /// What was wrong in what was read, a line each; what was wrong was left out.
    problems: Vec<String>,
}

impl Catalog {
    /// The catalogue over the built-in file, the user's as its text when there is one, the settings' models and
    /// the keys said in the view. What was wrong in the user's file is said in the second thing back, and what
    /// was wrong is left out; a user's file that cannot be read at all changes nothing.
    pub fn new(
        built: &File,
        user: Option<&str>,
        local: Vec<Local>,
        keys: BTreeMap<String, String>,
    ) -> (Self, Vec<String>) {
        let mut file = built.clone();
        let mut problems = Vec::new();
        if let Some(text) = user {
            match user_file(built, text) {
                Ok(mine) => file = mine,
                Err(error) => problems.push(format!("{error:#}")),
            }
        }
        Self::of(file, local, keys, problems)
    }
    /// The catalogue over one file, with what was read wrong already known, which is said again with the rest.
    fn of(
        file: File,
        local: Vec<Local>,
        keys: BTreeMap<String, String>,
        mut problems: Vec<String>,
    ) -> (Self, Vec<String>) {
        let File { providers, models } = file;
        let mut providers_kept = BTreeMap::new();
        for (id, mut provider) in providers {
            // What is for people is not for the service.
            provider.extra.retain(|key, _| !key.starts_with("//"));
            let fault = if provider.protocol.is_empty() {
                Some("says no protocol".to_owned())
            } else if !PROTOCOLS.contains(&provider.protocol.as_str()) {
                Some(format!(
                    "speaks {}, and the protocols here are {}",
                    quote(&provider.protocol),
                    PROTOCOLS.join(", ")
                ))
            } else if provider.base_url.trim().is_empty() {
                Some("says no base_url".to_owned())
            } else {
                None
            };
            match fault {
                Some(fault) => problems.push(format!("{FILE}: the provider {} {fault}", quote(&id))),
                None => {
                    providers_kept.insert(id, provider);
                }
            }
        }
        // The settings' models, the first of one name standing.
        let mut locals = BTreeMap::new();
        for one in local {
            if one.profile.trim().is_empty() {
                problems.push(format!("{FILE}: a model of the settings has no name"));
                continue;
            }
            locals.entry(one.profile.clone()).or_insert(one);
        }
        // The same id takes the earlier one's place, whole, here too.
        let mut models_kept: Vec<Model> = Vec::new();
        for model in models {
            if model.id.trim().is_empty() {
                problems.push(format!("{FILE}: a model has no id: {}", quote(&model.name)));
                continue;
            }
            match models_kept.iter_mut().find(|other| other.id == model.id) {
                Some(other) => *other = model,
                None => models_kept.push(model),
            }
        }
        // Each is held against what it says it is.
        models_kept.retain(|model| {
            let fault = match model.backend.as_deref() {
                Some(SDCLI) if model.profile.as_deref().is_none_or(str::is_empty) => {
                    Some("is of sd-cli and says no profile".to_owned())
                }
                Some(SDCLI) => match &model.provider {
                    // One or the other answers for a model, and the file says both do.
                    Some(provider) => Some(format!(
                        "is of sd-cli and of the provider {}, and a model is asked of one or the other",
                        quote(provider)
                    )),
                    None => None,
                },
                Some(other) => Some(format!(
                    "is of backend {}, and the backend here is {SDCLI}",
                    quote(other)
                )),
                None => {
                    let provider = model.provider.as_deref().unwrap_or_default();
                    if provider.is_empty() {
                        Some("says neither a backend nor a provider".to_owned())
                    } else if !providers_kept.contains_key(provider) {
                        Some(format!("is of the provider {}, which is not here", quote(provider)))
                    } else {
                        None
                    }
                }
            };
            match fault {
                Some(fault) => {
                    problems.push(format!("{FILE}: the model {} {fault}", quote(&model.id)));
                    false
                }
                None => true,
            }
        });
        // Every model of the settings that the file says nothing of is one by itself, and they come first.
        let mut every: Vec<Model> = locals
            .keys()
            .filter(|name| !models_kept.iter().any(|model| &model.id == *name))
            .map(|name| Model::local(name))
            .collect();
        every.extend(models_kept);
        // The keys: the view's first, then what the provider says, which is the user's file's or the built-in's.
        let mut resolved = BTreeMap::new();
        let mut variables = BTreeMap::new();
        for (id, provider) in &providers_kept {
            let said = keys.get(id).map(String::as_str).or(provider.api_key.as_deref());
            let (key, variable) = match said.and_then(resolve) {
                Some(Key::Value(key)) => (Some(key), None),
                Some(Key::Variable { value, name }) => (Some(value), Some(name)),
                None => (None, None),
            };
            resolved.insert(id.clone(), key);
            variables.insert(id.clone(), variable.unwrap_or_else(|| String::new()));
        }
        let said = problems.clone();
        (
            Self {
                providers: providers_kept,
                models: every,
                locals,
                keys: resolved,
                variables,
                problems,
            },
            said,
        )
    }

    /// What was wrong in what was read, a line each.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Every model that is not switched off, the settings' first and then as the file lists them.
    pub fn models(&self) -> impl Iterator<Item = &Model> {
        self.models.iter().filter(|model| model.enabled)
    }

    /// The model called `id`, when it is not switched off.
    pub fn model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.enabled && model.id == id)
    }

    /// The model called `id`, switched off or not.
    pub fn any(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }

    /// The models that can be asked for `task`, in the order [`Self::models`] has them.
    pub fn models_for(&self, task: Task) -> Vec<&Model> {
        self.models().filter(|model| model.does(task)).collect()
    }

    /// The provider that answers for `model`.
    pub fn provider(&self, model: &Model) -> Option<&Provider> {
        model.provider.as_deref().and_then(|id| self.providers.get(id))
    }

    /// Every provider, by name.
    pub fn providers(&self) -> &BTreeMap<String, Provider> {
        &self.providers
    }

    /// What it takes to run `model` on this machine.
    pub fn local(&self, id: &str) -> Option<&Local> {
        self.locals.get(id)
    }

    /// The key `provider` is asked with, when there is one.
    pub fn key(&self, provider: &str) -> Option<&str> {
        self.keys.get(provider).and_then(|key| key.as_deref())
    }

    /// The environment variable `provider` asks its key by, when it asks by one: whether or not that is set.
    pub fn variable_of(&self, provider: &str) -> Option<&str> {
        self.providers
            .get(provider)
            .and_then(|provider| provider.api_key.as_deref())
            .filter(|said| looks_like_name(said))
    }

    /// What keeps `model` from being asked now; `None` when nothing does.
    pub fn missing(&self, model: &Model) -> Option<Missing> {
        if model.is_local() {
            return self
                .locals
                .get(&model.id)
                .filter(|local| local.cli.is_none())
                .map(|_| Missing::Cli);
        }
        let provider = model.provider.as_deref()?;
        if self.key(provider).is_some() {
            return None;
        }
        Some(Missing::Key {
            provider: provider.to_owned(),
            variable: self.variable_of(provider).map(str::to_owned),
        })
    }

    /// Whether `job` holds together, before anything is sent: whether its model is there and can be asked now,
    /// whether it does what is asked, and whether what is asked makes sense. What does not hold is said in a line.
    pub fn check(&self, job: &Job) -> Result<()> {
        let Some(model) = self.any(&job.model) else {
            bail!("the model {} is not among the models", quote(&job.model));
        };
        if !model.enabled {
            bail!("the model {} is switched off", quote(&job.model));
        }
        if let Some(missing) = self.missing(model) {
            bail!("{}", missing.says(model));
        }
        if !model.does(job.task) {
            bail!(
                "{} does not {}: it {}",
                quote(&model.name),
                job.task.does(),
                model.can()
            );
        }
        if job.prompt.trim().is_empty() {
            bail!("the prompt is empty");
        }
        let shown = job.images.len();
        let bases = job.images.iter().filter(|input| input.is_base()).count();
        match job.task {
            Task::Generate if shown > 0 => {
                bail!("{shown} pictures are shown, and a picture from a prompt is asked of none")
            }
            Task::Decompose if shown != 1 || bases != 1 => bail!(
                "a picture is split into layers alone: one base picture is asked for, and {shown} are shown, {bases} of them base pictures"
            ),
            Task::Edit | Task::Inpaint if shown == 0 => {
                bail!("no picture is shown, and to {} needs one", job.task.does())
            }
            Task::Inpaint if bases == 0 => {
                bail!("a region is drawn again of a base picture, and none of the pictures shown is one")
            }
            _ => {}
        }
        let canvas = job
            .canvas()
            .context("no size is asked for: say one, or show a base picture")?;
        match &job.region {
            Some(region) => {
                if (region.w, region.h) != canvas {
                    bail!("the region is {} x {} and the canvas is {canvas:?}", region.w, region.h);
                }
                if region.is_empty() {
                    bail!("the region has not a pixel in it");
                }
                if !model.region.iter().any(|way| matches!(way, Way::Native | Way::Paint)) {
                    if model.region.contains(&Way::Tag) {
                        bail!(
                            "{} takes a region as a box written into the prompt, and that is not asked here",
                            quote(&model.name)
                        );
                    }
                    bail!("{} takes no region", quote(&model.name));
                }
                // Painted into the picture shown, or cut back over it, the region is of a picture the size of the
                // canvas; a picture of another size is shown in its own, and cannot have it.
                if !model.region.contains(&Way::Native)
                    && job.base().is_some_and(|base| (base.w, base.h) != canvas)
                {
                    let base = job.base().expect("a base picture");
                    bail!(
                        "the picture to change is {} x {}, the canvas is {canvas:?}, and a region of the canvas is drawn again of a picture its size",
                        base.w, base.h
                    );
                }
            }
            None if job.task == Task::Inpaint => bail!("a region is asked of, and none is given"),
            None => {}
        }
        if job.seed.is_some() && !model.seed {
            bail!("{} takes no seed", quote(&model.name));
        }
        if job.negative.as_deref().is_some_and(|words| !words.trim().is_empty()) && !model.negative {
            bail!("{} takes no negative prompt", quote(&model.name));
        }
        if job.task != Task::Decompose && (job.count < model.count.0 || job.count > model.count.1) {
            bail!(
                "{} pictures are asked for at once, and {} makes from {} to {}",
                job.count,
                quote(&model.name),
                model.count.0,
                model.count.1
            );
        }
        if job.transparent && model.transparent == Transparent::None {
            bail!("{} makes nothing that shows clear", quote(&model.name));
        }
        // The size is settled here, so that a size that cannot be sent is said before anything is.
        fit(&model.size, canvas.0, canvas.1)?;
        Ok(())
    }
}

/// A name as a line quotes it.
fn quote(said: &str) -> String {
    format!("\"{said}\"")
}

/// What a key was said by.
enum Key {
    /// The key itself was said.
    Value(String),
    /// The name of an environment variable that is set, and what it holds.
    Variable { value: String, name: String },
}

/// Whether `said` is shaped as the name of an environment variable: capitals, digits and the underline, and
/// not a digit first.
fn looks_like_name(said: &str) -> bool {
    !said.is_empty()
        && said.len() <= 64
        && said.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && said
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// The key `said` stands for: the value of the environment variable it names, when it names one that is set and
/// holds something; else what was said, when that is something.
fn resolve(said: &str) -> Option<Key> {
    let said = said.trim();
    if said.is_empty() {
        return None;
    }
    // A name shaped as a variable's is one: what it holds when it is set, and no key when it is not.
    if looks_like_name(said) {
        let Some(value) = std::env::var_os(said) else {
            return None;
        };
        let value = value.to_string_lossy().trim().to_owned();
        return (!value.is_empty()).then_some(Key::Variable {
            value,
            name: said.to_owned(),
        });
    }
    Some(Key::Value(said.to_owned()))
}

/// The built-in file as the user's `text` would have it: what the user says of a provider or a model of the same
/// id is laid over what is built in, key by key, so that a word said of one thing leaves the rest as it was; and
/// a model of another id joins them. A file that cannot be read is an error saying the line it went wrong on.
fn user_file(built: &File, text: &str) -> Result<File> {
    let mine: Value = serde_json::from_str(text).map_err(|error| anyhow::anyhow!("{FILE}: {error}"))?;
    // The file is held against what a file of models is before any of it is laid over another.
    serde_json::from_value::<File>(mine.clone()).map_err(|error| anyhow::anyhow!("{FILE}: {error}"))?;
    let mut merged = serde_json::to_value(built)?;
    let built_providers = merged["providers"]
        .as_object_mut()
        .expect("the built-in file has providers");
    for (id, provider) in mine["providers"].as_object().into_iter().flatten() {
        lay(built_providers.entry(id.clone()).or_insert(Value::Null), provider);
    }
    if let Some(models) = mine["models"].as_array() {
        let built_models = merged["models"].as_array_mut().expect("the built-in file has models");
        for model in models {
            let id = model["id"].as_str().unwrap_or_default();
            match built_models.iter_mut().find(|other| other["id"].as_str() == Some(id)) {
                Some(other) => lay(other, model),
                None => built_models.push(model.clone()),
            }
        }
    }
    serde_json::from_value(merged).map_err(|error| anyhow::anyhow!("{FILE}: {error}"))
}

/// `over` laid on `under`: an object on an object key by key, and anything else in its place.
fn lay(under: &mut Value, over: &Value) {
    match (under, over) {
        (Value::Object(under), Value::Object(over)) => {
            for (key, value) in over {
                lay(under.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (under, over) => *under = over.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, path::PathBuf};

    use serde_json::Value;
    use sprite_core::{Mask, SheetImage};
    use sprite_gen::{Encoder, Kind, Models};

    use super::{
        Catalog, Decompose, FILE, Local, Missing, Model, PROTOCOLS, Param, ParamKind, Provider, Retry, SDCLI,
        Transparent, built_in, param_name, read,
    };
    use crate::{
        job::{Input, Job, SizeRule, Task, Way, param},
        testkit,
    };

    /// A model of the settings with its files said, and `sd-cli` where `cli` says.
    fn local(profile: &str, cli: Option<&str>) -> Local {
        Local {
            profile: profile.to_owned(),
            cli: cli.map(PathBuf::from),
            models: Models {
                kind: Kind::Diffusion,
                diffusion: "/models/qwen.gguf".into(),
                vae: None,
                text: vec![(Encoder::Llm, "/models/llm.gguf".into())],
                vision: None,
            },
        }
    }

    /// A picture of no consequence.
    fn picture(w: i32, h: i32) -> SheetImage {
        testkit::sheet(w, h, testkit::PAPER)
    }

    /// The catalogue over the built-in models with `user` in the configuration folder, and with nothing of this
    /// machine.
    fn over(user: Option<&str>) -> Catalog {
        Catalog::new(built_in(), user, Vec::new(), BTreeMap::new()).0
    }

    /// A region over a `w x h` picture with one pixel in it.
    fn region(w: i32, h: i32) -> Mask {
        let mut mask = Mask::new(w, h);
        mask.cover[0] = 255;
        mask
    }

    /// The environment variable `name` set to `value` until `done` is dropped: a name of its own each time, so
    /// that tests at once do not get in each other's way.
    fn set(name: &str, value: &str) -> DropEnv {
        // SAFETY: the name is one no other test uses.
        unsafe { std::env::set_var(name, value) };
        DropEnv(name.to_owned())
    }

    struct DropEnv(String);

    impl Drop for DropEnv {
        fn drop(&mut self) {
            // SAFETY: the name is one no other test uses.
            unsafe { std::env::remove_var(&self.0) };
        }
    }

    /// A job that holds together for the model: its base picture is the size the model takes.
    fn job_for(model: &str, task: Task) -> Job {
        let mut job = Job::new(model, task, "a blue slime");
        if task != Task::Generate {
            job.images.push(Input::Base(picture(1280, 960)));
        } else {
            job.size = Some((1280, 960));
        }
        if task == Task::Inpaint {
            job.region = Some(region(1280, 960));
        }
        job
    }

    #[test]
    fn the_models_the_program_is_built_with_read_and_say_what_the_probes_found() {
        let file = built_in();
        let ids: Vec<&str> = file.models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "qwen-2.1-turbo",
                "qwen-2.1-pro",
                "qwen-3.0-pro",
                "seedream-5.5",
                "seedream-5.0-pro",
                "seedream-5.0-flash",
                "minimax-h3",
            ]
        );
        let model = |id: &str| file.models.iter().find(|model| model.id == id).expect(id);
        assert!(file.models.iter().all(|model| model.enabled && !model.is_local()));
        // The transparent ways, as the probes found them: the Ark 5.5 by a parameter, the 5.0 by a parameter
        // that needs a transparent pixel shown, Bailian 2.1 on its own, and nothing from 3.0-pro and MiniMax.
        assert_eq!(model("seedream-5.5").transparent, Transparent::Native);
        assert_eq!(model("seedream-5.0-pro").transparent, Transparent::NativeAlpha);
        assert_eq!(model("seedream-5.0-flash").transparent, Transparent::NativeAlpha);
        assert_eq!(model("qwen-2.1-turbo").transparent, Transparent::Auto);
        assert_eq!(model("qwen-3.0-pro").transparent, Transparent::None);
        assert_eq!(model("minimax-h3").transparent, Transparent::None);
        // Who keeps the place of what it draws.
        for id in ["minimax-h3", "qwen-3.0-pro"] {
            assert!(!model(id).keeps_place, "{id}");
        }
        for id in [
            "qwen-2.1-turbo",
            "qwen-2.1-pro",
            "seedream-5.5",
            "seedream-5.0-pro",
            "seedream-5.0-flash",
        ] {
            assert!(model(id).keeps_place, "{id}");
        }
        // Seeds, negative prompts and counts.
        for id in ["qwen-2.1-turbo", "qwen-2.1-pro", "qwen-3.0-pro"] {
            assert!(
                model(id).seed && model(id).count == (1, 6) && !model(id).negative,
                "{id}"
            );
        }
        for id in ["seedream-5.5", "seedream-5.0-pro", "seedream-5.0-flash", "minimax-h3"] {
            assert!(!model(id).seed && !model(id).negative, "{id}");
        }
        assert_eq!(model("minimax-h3").count, (1, 10));
        assert_eq!(model("seedream-5.5").count, (1, 1));
        // Only the Ark models split a picture into layers, and take a region as a box in the prompt; and they
        // draw again in a region with it painted in, as the hole-fill probe had the 5.5 do.
        for id in ["seedream-5.5", "seedream-5.0-pro", "seedream-5.0-flash"] {
            assert!(
                model(id).does(Task::Decompose) && model(id).region.contains(&Way::Tag),
                "{id}"
            );
            assert!(model(id).does(Task::Inpaint), "{id}");
        }
        for id in ["qwen-2.1-turbo", "qwen-2.1-pro", "qwen-3.0-pro", "minimax-h3"] {
            assert!(
                !model(id).does(Task::Decompose) && !model(id).region.contains(&Way::Tag),
                "{id}"
            );
        }
        assert_eq!(
            model("seedream-5.5").decompose,
            Some(Decompose { max_images: (2, 100) })
        );
        // The sizes, as the services document them: the Ark models no picture under 1280 x 720 and none over
        // 2880 x 2880, and sixteen times as long as wide at most.
        let ark = SizeRule {
            multiple: 0,
            min_pixels: 921_600,
            max_pixels: 8_294_400,
            ratio: 16,
        };
        assert_eq!(model("seedream-5.5").size, ark);
        assert_eq!(
            model("seedream-5.5").model.as_deref(),
            Some("doubao-seedream-5-5-261028")
        );
        assert_eq!(model("minimax-h3").model.as_deref(), Some("MiniMax-H3-Image"));
        // The one switch there is: whether Bailian rewrites the prompt.
        let switch = model("qwen-2.1-turbo")
            .param(param_name::PROMPT_EXTEND)
            .expect("the switch");
        assert_eq!((switch.kind, switch.on_by_default()), (ParamKind::Switch, false));
        assert!(model("seedream-5.5").params.is_empty());
        assert!(model("qwen-2.1-turbo").retry.is_none(), "nothing is asked again online");
        // The providers.
        let bailian = file.providers.get("bailian").expect("Bailian");
        assert_eq!((bailian.protocol.as_str(), bailian.timeout), ("qwen", 300));
        assert_eq!(bailian.api_key.as_deref(), Some("BAILIAN_API_KEY"));
        assert_eq!(
            file.providers.get("volcengine").expect("Ark").api_key.as_deref(),
            Some("ARK_API_KEY")
        );
        assert_eq!(file.providers.get("minimax").expect("MiniMax").timeout, 600);
        for provider in file.providers.values() {
            assert!(PROTOCOLS.contains(&provider.protocol.as_str()));
            assert!(provider.extra.is_empty(), "what is for people is not sent");
        }
        assert_eq!(
            file.providers["bailian"].url("/services/aigc/multimodal-generation/generation"),
            "https://dashscope.aliyuncs.com/api/v1/services/aigc/multimodal-generation/generation"
        );
    }

    #[test]
    fn the_users_file_takes_the_place_of_a_model_by_its_id_and_can_switch_one_off() {
        let user = r#"{
            "models": [
                { "id": "qwen-3.0-pro", "name": "Qwen Image 3.0 Pro", "provider": "bailian", "model": "qwen-image-3.0-pro",
                  "ops": ["generate"], "transparent": "auto", "keeps_place": true, "count": [1, 2] },
                { "id": "seedream-5.0-flash", "enabled": false },
                { "id": "my-endpoint", "name": "My Seedream", "provider": "volcengine", "model": "ep-20261130-abcdef",
                  "ops": ["generate", "edit"], "region": ["paint", "composite"], "transparent": "native",
                  "keeps_place": true, "size": { "min_pixels": 921600, "max_pixels": 8294400, "ratio": 16 } }
            ]
        }"#;
        let (catalog, problems) = Catalog::new(built_in(), Some(user), Vec::new(), BTreeMap::new());
        assert!(problems.is_empty(), "{problems:?}");
        let ids: Vec<&str> = catalog.models().map(|model| model.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "qwen-2.1-turbo",
                "qwen-2.1-pro",
                "qwen-3.0-pro",
                "seedream-5.5",
                "seedream-5.0-pro",
                "minimax-h3",
                "my-endpoint",
            ],
            "the flash one is off, the new one is at the end"
        );
        // The same id: what the user says is laid over what is built in, key by key. A list is one thing, and
        // takes the built-in one's place whole.
        let replaced = catalog.model("qwen-3.0-pro").expect("laid over");
        assert!(replaced.keeps_place && replaced.transparent == Transparent::Auto);
        assert_eq!(replaced.count, (1, 2));
        assert_eq!(
            replaced.ops,
            [Task::Generate],
            "as the user says it, and not as it was built"
        );
        // What the user said nothing of stays as it was built.
        assert!(replaced.seed, "the seed it takes");
        assert_eq!(replaced.model.as_deref(), Some("qwen-image-3.0-pro"));
        assert_eq!(replaced.params.len(), 1, "the switch it still takes");
        assert_eq!(replaced.typical, 14);
        assert_eq!(replaced.provider.as_deref(), Some("bailian"));
        // The flash one is switched off and nothing else is changed.
        let flash = catalog.any("seedream-5.0-flash").expect("still there");
        assert!(!flash.enabled && flash.does(Task::Decompose) && flash.transparent == Transparent::NativeAlpha);
        assert_eq!(catalog.provider(flash).expect("its provider").protocol, "ark");
        assert_eq!(catalog.any("seedream-5.0-flash").expect("still there").enabled, false);
        assert!(
            !catalog
                .models_for(Task::Generate)
                .iter()
                .any(|model| model.id == "seedream-5.0-flash")
        );
        assert_eq!(
            catalog.models_for(Task::Decompose).len(),
            2,
            "5.5 and 5.0-pro: the flash one is off"
        );
        // A switched-off model is refused by name, and so is one that is not there.
        let error = catalog
            .check(&job_for("seedream-5.0-flash", Task::Generate))
            .expect_err("off");
        assert_eq!(error.to_string(), "the model \"seedream-5.0-flash\" is switched off");
        let error = catalog
            .check(&job_for("no-such", Task::Generate))
            .expect_err("not there");
        assert_eq!(error.to_string(), "the model \"no-such\" is not among the models");
        // What is written can be read back.
        let again = read(&serde_json::to_string_pretty(built_in()).expect("written")).expect("read");
        assert_eq!(again, *built_in());
    }

    #[test]
    fn a_file_that_cannot_be_read_changes_nothing_and_says_what_line_it_went_wrong_on() {
        let (catalog, problems) = Catalog::new(
            built_in(),
            Some("{\n  \"models\": [\n    { \"id\": \"x\",,\n  ]\n}"),
            Vec::new(),
            BTreeMap::new(),
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("models.json: "), "{}", problems[0]);
        assert!(problems[0].contains("line 3"), "{}", problems[0]);
        assert_eq!(catalog.models().count(), 7, "the built-in ones stand");
        // A word where a thing is wanted, and a thing that is not one of the ways.
        let (_, problems) = Catalog::new(built_in(), Some(r#"{"models": "none"}"#), Vec::new(), BTreeMap::new());
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("models.json"), "{}", problems[0]);
        let (_, problems) = Catalog::new(
            built_in(),
            Some(r#"{"models": [{"id": "x", "provider": "bailian", "region": ["spray"]}]}"#),
            Vec::new(),
            BTreeMap::new(),
        );
        assert!(problems[0].contains("spray"), "{}", problems[0]);
        assert_eq!(problems.len(), 1);
        // An empty file is no file: the built-in ones stand.
        let (catalog, problems) = Catalog::new(built_in(), Some("{}"), Vec::new(), BTreeMap::new());
        assert!(problems.is_empty());
        assert_eq!(catalog.models().count(), 7);
        assert!(catalog.problems().is_empty());
        // No file at all.
        let (catalog, problems) = Catalog::new(built_in(), None, Vec::new(), BTreeMap::new());
        assert!(problems.is_empty());
        assert_eq!(catalog.models().count(), 7);
    }

    #[test]
    fn what_does_not_hold_together_in_the_file_is_left_out_and_said() {
        let user = r#"{
            "providers": {
                "nowhere": { "protocol": "carrier-pigeon", "base_url": "https://nowhere.example" },
                "speechless": { "base_url": "https://speechless.example" },
                "rootless": { "protocol": "ark" },
                "mine": { "protocol": "ark", "base_url": "https://mine.example/v1", "api_key": "MINE_API_KEY", "//": "a note", "watermark": false }
            },
            "models": [
                { "id": "of-nowhere", "name": "Nowhere", "provider": "nowhere" },
                { "id": "no-one", "name": "No one" },
                { "id": "of-none", "name": "Of none", "provider": "none" },
                { "id": "of-sd", "name": "Of sd", "backend": "sd-cli" },
                { "id": "of-other", "name": "Of other", "backend": "comfyui" },
                { "id": "", "name": "Nameless", "provider": "bailian" },
                { "id": "mine-5", "name": "Mine 5", "provider": "mine", "ops": ["generate"], "region": ["paint"] }
            ]
        }"#;
        let (catalog, problems) = Catalog::new(built_in(), Some(user), Vec::new(), BTreeMap::new());
        let said = problems.join("\n");
        assert_eq!(problems.len(), 9, "{said}");
        assert!(said.contains("models.json: the provider \"nowhere\" speaks \"carrier-pigeon\", and the protocols here are qwen, ark, minimax"), "{said}");
        assert!(said.contains("the provider \"speechless\" says no protocol"), "{said}");
        assert!(said.contains("the provider \"rootless\" says no base_url"), "{said}");
        assert!(
            said.contains("the model \"of-nowhere\" is of the provider \"nowhere\", which is not here"),
            "{said}"
        );
        assert!(
            said.contains("the model \"no-one\" says neither a backend nor a provider"),
            "{said}"
        );
        assert!(
            said.contains("the model \"of-none\" is of the provider \"none\", which is not here"),
            "{said}"
        );
        assert!(
            said.contains("the model \"of-sd\" is of sd-cli and says no profile"),
            "{said}"
        );
        assert!(
            said.contains("the model \"of-other\" is of backend \"comfyui\", and the backend here is sd-cli"),
            "{said}"
        );
        assert!(said.contains("a model has no id: \"Nameless\""), "{said}");
        // What holds is kept: the new provider and its model, and the built-in ones.
        for gone in ["of-nowhere", "no-one", "of-none", "of-sd", "of-other", ""] {
            assert!(catalog.any(gone).is_none(), "{gone}");
        }
        assert_eq!(catalog.models().count(), 8);
        let mine = catalog
            .provider(catalog.model("mine-5").expect("kept"))
            .expect("the provider");
        assert_eq!(
            mine.url("images/generations"),
            "https://mine.example/v1/images/generations"
        );
        assert_eq!(
            mine.extra,
            serde_json::Map::from_iter([("watermark".to_owned(), Value::Bool(false))])
        );
        // A provider's address keeps its path and loses its last slash.
        assert_eq!(Provider::default().url("x"), "/x");
        // Within one file the later of one id stands.
        let (catalog, problems) = Catalog::new(
            built_in(),
            Some(
                r#"{"models": [{"id": "a", "name": "One", "provider": "bailian"}, {"id": "a", "name": "Two", "provider": "bailian"}]}"#,
            ),
            Vec::new(),
            BTreeMap::new(),
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(catalog.model("a").expect("one").name, "Two");
    }

    #[test]
    fn every_model_of_the_settings_is_one_of_the_catalogue_when_the_file_says_nothing_of_it() {
        let mine = vec![
            local("Qwen 2.1 Turbo", Some("/opt/sd.cpp/bin/sd-cli")),
            local("SD 1.5", None),
        ];
        let (catalog, problems) = Catalog::new(built_in(), None, mine, BTreeMap::new());
        assert!(problems.is_empty(), "{problems:?}");
        let ids: Vec<&str> = catalog.models().map(|model| model.id.as_str()).collect();
        assert_eq!(ids[..2], ["Qwen 2.1 Turbo", "SD 1.5"], "the settings' come first");
        assert_eq!(ids.len(), 9);
        let qwen = catalog.model("Qwen 2.1 Turbo").expect("it");
        assert!(qwen.is_local() && qwen.enabled);
        assert_eq!(qwen.name, "Qwen 2.1 Turbo");
        assert_eq!(qwen.ops, [Task::Generate, Task::Edit, Task::Inpaint]);
        assert_eq!(qwen.region, [Way::Native, Way::Paint, Way::Composite]);
        assert_eq!(qwen.transparent, Transparent::Prompt);
        assert_eq!(
            (qwen.keeps_place, qwen.seed, qwen.negative, qwen.count),
            (true, true, true, (1, 4))
        );
        assert_eq!(qwen.size.multiple, 32);
        assert_eq!(qwen.typical, 25);
        // It asks again in tiles when the card runs out; nothing else of the catalogue does.
        let again = qwen.retry.as_ref().expect("asks again");
        assert_eq!(again.with.get(param::TILING), Some(&Value::Bool(true)));
        assert!(catalog.model("seedream-5.5").expect("online").retry.is_none());
        // The files and where sd-cli is, as the settings have them.
        let files = catalog.local("Qwen 2.1 Turbo").expect("its files");
        assert_eq!(
            files.cli.as_deref(),
            Some(std::path::Path::new("/opt/sd.cpp/bin/sd-cli"))
        );
        assert_eq!(files.models.diffusion, PathBuf::from("/models/qwen.gguf"));
        // It does everything `sd-cli` does, the split alone excepted.
        assert!(
            catalog
                .models_for(Task::Inpaint)
                .iter()
                .any(|model| model.id == "Qwen 2.1 Turbo")
        );
        assert!(!catalog.models_for(Task::Decompose).iter().any(|model| model.is_local()));
        assert_eq!(
            qwen.can(),
            "can make a picture from a prompt, change a picture as asked and draw again in a region of a picture"
        );
        assert_eq!(
            catalog.model("minimax-h3").expect("it").can(),
            "can make a picture from a prompt and change a picture as asked"
        );
        assert_eq!(Model::default().can(), "can do nothing");
        assert_eq!(catalog.model("minimax-h3").expect("it").called(), "MiniMax-H3-Image");
        assert_eq!(Model::default().called(), "");

        // A file that says something of a model of the settings has it as it says it.
        let user = r#"{"models": [{"id": "SD 1.5", "backend": "sd-cli", "profile": "SD 1.5", "ops": ["generate"], "enabled": false}]}"#;
        let (catalog, _) = Catalog::new(
            built_in(),
            Some(user),
            vec![local("SD 1.5", Some("x"))],
            BTreeMap::new(),
        );
        let sd = catalog.any("SD 1.5").expect("there");
        assert!(!sd.enabled && sd.ops == [Task::Generate]);
        assert!(catalog.model("SD 1.5").is_none(), "switched off");
        // Said to be of a provider as well as of sd-cli: one or the other, and it is left out.
        let user = r#"{"models": [{"id": "SD 1.5", "backend": "sd-cli", "profile": "SD 1.5", "provider": "bailian"}]}"#;
        let (catalog, problems) = Catalog::new(
            built_in(),
            Some(user),
            vec![local("SD 1.5", Some("x"))],
            BTreeMap::new(),
        );
        assert!(problems[0].contains("asked of one or the other"), "{}", problems[0]);
        // What the file said is left out, and the settings' model stands as its own.
        let sd = catalog
            .model("SD 1.5")
            .expect("the settings' model, as it is without the file");
        assert!(sd.is_local() && sd.provider.is_none());
        // A name with nothing in it is said of, and two of one name are one.
        let (catalog, problems) = Catalog::new(
            built_in(),
            None,
            vec![local("", None), local("A", None), local("A", Some("/other"))],
            BTreeMap::new(),
        );
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("has no name"));
        assert_eq!(catalog.local("A").expect("the first stands").cli, None);
    }

    #[test]
    fn a_key_comes_from_the_view_first_then_the_file_and_the_built_in_and_a_variable_s_name_stands_for_it() {
        // Nothing in the environment and nothing said: no key, and the provider says which variable it wants.
        let catalog = over(None);
        for provider in ["bailian", "volcengine", "minimax"] {
            assert_eq!(catalog.key(provider), None, "{provider}");
        }
        assert_eq!(catalog.variable_of("bailian"), Some("BAILIAN_API_KEY"));
        assert_eq!(catalog.variable_of("volcengine"), Some("ARK_API_KEY"));
        assert_eq!(
            catalog.missing(catalog.model("qwen-2.1-turbo").expect("it")),
            Some(Missing::Key {
                provider: "bailian".to_owned(),
                variable: Some("BAILIAN_API_KEY".to_owned())
            })
        );
        // The variable set to what it does not hold here, by a name of the test's own.
        let _env = set("SPRITE_AI_TEST_KEY_ONE", "  sk-from-the-environment  ");
        let user = r#"{"providers": {"minimax": {"protocol": "minimax", "base_url": "https://api.minimax.cn/v1", "api_key": "SPRITE_AI_TEST_KEY_ONE"}}}"#;
        let catalog = over(Some(user));
        assert_eq!(
            catalog.key("minimax"),
            Some("sk-from-the-environment"),
            "trimmed as a key is"
        );
        // A name of a variable that is not set is no key, and the provider is said to ask by it.
        let user = r#"{"providers": {"minimax": {"protocol": "minimax", "base_url": "https://api.minimax.cn/v1", "api_key": "SPRITE_AI_TEST_KEY_UNSET"}}}"#;
        let catalog = over(Some(user));
        assert_eq!(catalog.key("minimax"), None, "a name that names nothing set is no key");
        assert_eq!(catalog.variable_of("minimax"), Some("SPRITE_AI_TEST_KEY_UNSET"));
        assert_eq!(
            catalog.missing(catalog.model("minimax-h3").expect("it")),
            Some(Missing::Key {
                provider: "minimax".to_owned(),
                variable: Some("SPRITE_AI_TEST_KEY_UNSET".to_owned())
            })
        );
        // The view's say comes first, over both files.
        let keys = BTreeMap::from([("bailian".to_owned(), "sk-said-in-the-view".to_owned())]);
        let (catalog, _) = Catalog::new(built_in(), None, Vec::new(), keys);
        assert_eq!(catalog.key("bailian"), Some("sk-said-in-the-view"));
        assert_eq!(catalog.key("volcengine"), None);
        // And what the view says may be a variable's name.
        let _env = set("SPRITE_AI_TEST_KEY_TWO", "sk-by-way-of-the-view");
        let keys = BTreeMap::from([("volcengine".to_owned(), "SPRITE_AI_TEST_KEY_TWO".to_owned())]);
        let (catalog, _) = Catalog::new(built_in(), None, Vec::new(), keys);
        assert_eq!(catalog.key("volcengine"), Some("sk-by-way-of-the-view"));
    }

    #[test]
    fn a_model_that_cannot_be_asked_now_says_what_it_is_waiting_for() {
        // A model of this machine with no sd-cli said.
        let (catalog, _) = Catalog::new(built_in(), None, vec![local("Qwen", None)], BTreeMap::new());
        let model = catalog.model("Qwen").expect("it");
        assert_eq!(catalog.missing(model), Some(Missing::Cli));
        assert_eq!(
            Missing::Cli.says(model),
            "Qwen runs through sd-cli, and where sd-cli is has not been said"
        );
        // Said, it can be asked.
        let (catalog, _) = Catalog::new(
            built_in(),
            None,
            vec![local("Qwen", Some("/bin/sd-cli"))],
            BTreeMap::new(),
        );
        assert_eq!(catalog.missing(catalog.model("Qwen").expect("it")), None);
        // Online: waiting for a key, and the variable is named when the provider asks by one.
        let catalog = over(None);
        let model = catalog.model("qwen-2.1-turbo").expect("it");
        assert_eq!(
            Missing::Key {
                provider: "bailian".to_owned(),
                variable: Some("BAILIAN_API_KEY".to_owned())
            }
            .says(model),
            "Qwen Image 2.1 Turbo is asked of bailian, and there is no key: set the environment variable BAILIAN_API_KEY, or say the key in the view"
        );
        assert_eq!(
            Missing::Key {
                provider: "mine".to_owned(),
                variable: None
            }
            .says(model),
            "Qwen Image 2.1 Turbo is asked of mine, and there is no key for it in the view"
        );
        // A provider whose file says a key itself, not a variable's name.
        let user = r#"{"providers": {"minimax": {"protocol": "minimax", "base_url": "https://api.minimax.cn/v1", "api_key": "sk-written-in-the-file"}}}"#;
        let catalog = over(Some(user));
        assert_eq!(catalog.key("minimax"), Some("sk-written-in-the-file"));
        assert_eq!(catalog.variable_of("minimax"), None);
        assert_eq!(catalog.missing(catalog.model("minimax-h3").expect("it")), None);
    }

    #[test]
    fn check_says_each_thing_that_does_not_hold_together() {
        // The built-in models, with keys for the three of them said in the view.
        let keys = BTreeMap::from([
            ("bailian".to_owned(), "sk-b".to_owned()),
            ("volcengine".to_owned(), "sk-v".to_owned()),
            ("minimax".to_owned(), "sk-m".to_owned()),
        ]);
        let (catalog, _) = Catalog::new(built_in(), None, Vec::new(), keys.clone());
        // Everything that holds, holds.
        for (model, task) in [
            ("qwen-2.1-turbo", Task::Generate),
            ("qwen-2.1-turbo", Task::Edit),
            ("qwen-2.1-turbo", Task::Inpaint),
            ("seedream-5.5", Task::Edit),
            ("minimax-h3", Task::Generate),
        ] {
            assert!(catalog.check(&job_for(model, task)).is_ok(), "{model} {task:?}");
        }
        // Without a key nothing is asked of the service.
        let (keyless, _) = Catalog::new(built_in(), None, Vec::new(), BTreeMap::new());
        let error = keyless
            .check(&job_for("qwen-2.1-turbo", Task::Generate))
            .expect_err("no key");
        assert!(
            error.to_string().contains("no key") && error.to_string().contains("BAILIAN_API_KEY"),
            "{error}"
        );

        // A thing the model does not do.
        let error = catalog
            .check(&job_for("minimax-h3", Task::Inpaint))
            .expect_err("no region");
        assert_eq!(
            error.to_string(),
            "\"MiniMax H3-Image\" does not draw again in a region of a picture: it can make a picture from a prompt and change a picture as asked"
        );
        let error = catalog
            .check(&job_for("qwen-2.1-turbo", Task::Decompose))
            .expect_err("no split");
        assert!(
            error
                .to_string()
                .starts_with("\"Qwen Image 2.1 Turbo\" does not split a picture into layers"),
            "{error}"
        );
        // No prompt.
        let mut job = job_for("qwen-2.1-turbo", Task::Generate);
        job.prompt = "  \n".to_owned();
        assert_eq!(
            catalog.check(&job).expect_err("no prompt").to_string(),
            "the prompt is empty"
        );
        // Pictures shown to a model asked for a picture from words alone.
        let mut job = job_for("qwen-2.1-turbo", Task::Generate);
        job.images.push(Input::Reference(picture(1280, 960)));
        assert_eq!(
            catalog.check(&job).expect_err("shown").to_string(),
            "1 pictures are shown, and a picture from a prompt is asked of none"
        );
        // None shown to one asked to change a picture, and a reference alone to one asked to draw again in a region.
        let mut job = job_for("qwen-2.1-turbo", Task::Edit);
        job.images.clear();
        assert_eq!(
            catalog.check(&job).expect_err("none").to_string(),
            "no picture is shown, and to change a picture as asked needs one"
        );
        let mut job = job_for("qwen-2.1-turbo", Task::Inpaint);
        job.images = vec![Input::Reference(picture(1280, 960))];
        assert_eq!(
            catalog.check(&job).expect_err("a reference").to_string(),
            "a region is drawn again of a base picture, and none of the pictures shown is one"
        );
        // Inpaint with no region, an empty region, and one of another size than the canvas.
        let mut job = job_for("qwen-2.1-turbo", Task::Inpaint);
        job.region = None;
        assert_eq!(
            catalog.check(&job).expect_err("no region").to_string(),
            "a region is asked of, and none is given"
        );
        job.region = Some(Mask::new(1280, 960));
        assert_eq!(
            catalog.check(&job).expect_err("empty").to_string(),
            "the region has not a pixel in it"
        );
        job.region = Some(region(1279, 960));
        let error = catalog.check(&job).expect_err("another size");
        assert_eq!(
            error.to_string(),
            "the region is 1279 x 960 and the canvas is (1280, 960)"
        );
        // A model that takes a region only as a box in the prompt: not asked here.
        let mut job = Job::new("seedream-5.5", Task::Inpaint, "x");
        job.images.push(Input::Base(picture(1280, 960)));
        job.region = Some(region(1280, 960));
        assert!(catalog.check(&job).is_ok(), "the Ark models paint a region in");
        // A model that takes a region only as a box in the prompt, and one that takes none at all.
        let user = r#"{"models": [
            {"id": "boxed", "name": "Boxed", "provider": "bailian", "ops": ["generate", "edit", "inpaint"], "region": ["tag"]},
            {"id": "nowhere", "name": "Nowhere", "provider": "bailian", "ops": ["generate", "edit", "inpaint"]}
        ]}"#;
        let (catalog2, _) = Catalog::new(built_in(), Some(user), Vec::new(), keys.clone());
        let mut job = Job::new("boxed", Task::Edit, "x");
        job.images.push(Input::Base(picture(1280, 960)));
        job.region = Some(region(1280, 960));
        assert_eq!(
            catalog2.check(&job).expect_err("only a box").to_string(),
            "\"Boxed\" takes a region as a box written into the prompt, and that is not asked here"
        );
        let mut job = Job::new("nowhere", Task::Edit, "x");
        job.images.push(Input::Base(picture(1280, 960)));
        job.region = Some(region(1280, 960));
        assert_eq!(
            catalog2.check(&job).expect_err("no way").to_string(),
            "\"Nowhere\" takes no region"
        );
        // The split: one base picture alone.
        let mut job = Job::new("seedream-5.5", Task::Decompose, "x");
        assert!(catalog.check(&job).is_err(), "none shown");
        job.images.push(Input::Base(picture(1280, 960)));
        assert!(catalog.check(&job).is_ok());
        job.images.push(Input::Base(picture(1280, 960)));
        assert!(
            catalog
                .check(&job)
                .expect_err("two")
                .to_string()
                .contains("2 are shown, 2 of them base pictures")
        );
        job.images = vec![Input::Base(picture(1280, 960)), Input::Reference(picture(10, 10))];
        assert!(
            catalog
                .check(&job)
                .expect_err("a reference too")
                .to_string()
                .contains("2 are shown, 1 of them base pictures")
        );
        job.images = vec![Input::Reference(picture(1280, 960))];
        assert!(
            catalog
                .check(&job)
                .expect_err("a reference alone")
                .to_string()
                .contains("1 are shown, 0 of them base pictures")
        );
        // A seed, a negative prompt, a count and transparency asked of models that take them not.
        let mut job = job_for("seedream-5.5", Task::Generate);
        job.seed = Some(7);
        assert_eq!(
            catalog.check(&job).expect_err("no seed").to_string(),
            "\"Seedream 5.5\" takes no seed"
        );
        job.seed = None;
        job.negative = Some("blurry".to_owned());
        assert_eq!(
            catalog.check(&job).expect_err("no negative").to_string(),
            "\"Seedream 5.5\" takes no negative prompt"
        );
        job.negative = None;
        job.count = 2;
        assert_eq!(
            catalog.check(&job).expect_err("one at a time").to_string(),
            "2 pictures are asked for at once, and \"Seedream 5.5\" makes from 1 to 1"
        );
        job.count = 1;
        job.transparent = true;
        assert!(catalog.check(&job).is_ok(), "5.5 makes what shows nothing clear");
        let mut job = job_for("minimax-h3", Task::Generate);
        job.transparent = true;
        assert_eq!(
            catalog.check(&job).expect_err("no transparency").to_string(),
            "\"MiniMax H3-Image\" makes nothing that shows clear"
        );
        // A negative prompt of nothing but space is no negative prompt.
        let mut job = job_for("seedream-5.5", Task::Generate);
        job.negative = Some("  ".to_owned());
        assert!(catalog.check(&job).is_ok());
        // No size to ask for.
        let job = Job::new("qwen-2.1-turbo", Task::Generate, "x");
        assert!(
            catalog
                .check(&job)
                .expect_err("no size")
                .to_string()
                .contains("no size is asked for")
        );
        // A shape the service takes not: MiniMax three times as long at most, and a size no whole number makes enough.
        let mut job = job_for("minimax-h3", Task::Generate);
        job.size = Some((300, 1000));
        assert!(
            catalog
                .check(&job)
                .expect_err("too long")
                .to_string()
                .contains("at most 3 is taken")
        );
        let mut job = job_for("seedream-5.5", Task::Generate);
        job.size = Some((1, 1));
        assert!(catalog.check(&job).is_ok(), "grown, 960 times, to what it takes");
        // A model of this machine with no sd-cli said.
        let (keyless_local, _) = Catalog::new(built_in(), None, vec![local("Qwen", None)], BTreeMap::new());
        let mut job = Job::new("Qwen", Task::Generate, "x");
        job.size = Some((64, 64));
        assert_eq!(
            keyless_local.check(&job).expect_err("no sd-cli").to_string(),
            "Qwen runs through sd-cli, and where sd-cli is has not been said"
        );
        assert_eq!(job.base(), None);
        assert_eq!(job.references().count(), 0);
        assert!(catalog.check(&job_for("qwen-2.1-turbo", Task::Generate)).is_ok());
    }

    #[test]
    fn the_ways_a_model_makes_things_clear_are_written_as_the_file_writes_them() {
        for (way, said) in [
            (Transparent::Native, "\"native\""),
            (Transparent::NativeAlpha, "\"native_alpha\""),
            (Transparent::Prompt, "\"prompt\""),
            (Transparent::Auto, "\"auto\""),
            (Transparent::None, "\"none\""),
        ] {
            assert_eq!(serde_json::to_string(&way).expect("written"), said);
            assert_eq!(serde_json::from_str::<Transparent>(said).expect("read"), way);
        }
        assert!(Transparent::Prompt.wants_words() && Transparent::Auto.wants_words());
        assert!(!Transparent::Native.wants_words() && !Transparent::None.wants_words());
        // A parameter is read as the file says it, in either kind, and says what it is by default.
        let switch: Param =
            serde_json::from_str(r#"{"name": "prompt_extend", "label": "Rewrite", "type": "switch", "default": true}"#)
                .expect("read");
        assert_eq!((switch.kind, switch.on_by_default()), (ParamKind::Switch, true));
        assert_eq!(switch.switched(false), Value::Bool(false));
        let number: Param = serde_json::from_str(r#"{"name": "n", "label": "How many", "type": "number", "default": 3, "min": 1.0, "max": 9.0, "step": 2.0}"#).expect("read");
        assert_eq!(
            (
                number.kind,
                number.number_by_default(),
                number.min,
                number.max,
                number.step
            ),
            (ParamKind::Number, 3.0, Some(1.0), Some(9.0), Some(2.0))
        );
        assert_eq!(
            Param {
                name: "x".to_owned(),
                ..Param::default()
            },
            serde_json::from_str::<Param>(r#"{"name": "x", "label": ""}"#).expect("read")
        );
        assert!(serde_json::from_str::<Param>(r#"{"name": "x", "type": "slider"}"#).is_err());
        // A retry and a split, as the file says them.
        let retry: Retry = serde_json::from_str(r#"{"with": {"vae_tiling": true, "steps": 4}}"#).expect("read");
        assert_eq!(retry.with.get("steps"), Some(&Value::from(4)));
        assert_eq!(serde_json::from_str::<Retry>("{}").expect("read"), Retry::default());
        let split: Decompose = serde_json::from_str(r#"{"max_images": [2, 100]}"#).expect("read");
        assert_eq!(split.max_images, (2, 100));
        // What is left out of a model is nothing, switched on and making one picture at a time.
        let bare: Model = serde_json::from_str(r#"{"id": "x", "name": "X"}"#).expect("read");
        assert_eq!(
            (bare.enabled, bare.count, bare.ops.as_slice(), bare.params.len()),
            (true, (1, 1), [].as_slice(), 0)
        );
        assert_eq!(bare.called(), "x");
        assert!(serde_json::from_str::<Model>(r#"{"id": "x", "ops": ["levitate"]}"#).is_err());
        assert_eq!(SDCLI, "sd-cli");
        assert_eq!(FILE, "models.json");
    }
}
