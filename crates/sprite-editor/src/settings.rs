//! What the editor remembers between runs.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::i18n;

/// How many files are remembered as recently open.
pub const RECENT: usize = 10;

/// How wide a column beside the canvas is until the user drags it.
pub const COLUMN: f32 = 280.0;

/// A column beside the canvas: whether it is open, and how wide it is in points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Column {
    pub open: bool,
    pub width: f32,
}

impl Default for Column {
    /// Open, and as wide as a column is until the user drags it.
    fn default() -> Self {
        Self {
            open: true,
            width: COLUMN,
        }
    }
}

/// Whether the model asked for pictures is a whole checkpoint or the diffusion part alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Checkpoint,
    Diffusion,
}

/// A text encoder, by the flag `sd-cli` is given it with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Encoder {
    #[default]
    ClipL,
    ClipG,
    T5Xxl,
    Llm,
}

/// How a picture is changed: by a reference picture and an instruction, or from a base picture and how much of it
/// is drawn again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    #[default]
    Reference,
    Img2Img,
}

/// A model that can be asked for pictures: the files it is made of, and how it is asked by default.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// The model's weights.
    pub diffusion: PathBuf,
    pub kind: Kind,
    pub vae: Option<PathBuf>,
    /// The text encoders, each with its flag.
    pub text: Vec<(Encoder, PathBuf)>,
    /// The vision projector, the file still called mmproj; for changing a picture with a GGUF text encoder.
    pub vision: Option<PathBuf>,
    pub edit: Edit,
    pub steps: u32,
    pub cfg: f32,
    /// The sampling method, as `sd-cli` names it.
    pub method: String,
    /// The sigmas asked for, as `sd-cli` takes them: a preset's name or a list of numbers.
    pub sigmas: Option<String>,
    /// The LoRAs in use, with their strengths.
    pub loras: Vec<(PathBuf, f32)>,
}

impl Default for Profile {
    /// Eight steps, no guidance beyond the text's, Euler, and no file.
    fn default() -> Self {
        Self {
            name: String::new(),
            diffusion: PathBuf::new(),
            kind: Kind::Checkpoint,
            vae: None,
            text: Vec::new(),
            vision: None,
            edit: Edit::Reference,
            steps: 8,
            cfg: 1.0,
            method: "euler".into(),
            sigmas: None,
            loras: Vec::new(),
        }
    }
}

impl Profile {
    /// Whether the files are said that `sd-cli` needs: the model's, and a text encoder when the model is the
    /// diffusion part alone.
    pub fn whole(&self) -> bool {
        !self.diffusion.as_os_str().is_empty()
            && (self.kind == Kind::Checkpoint || !self.text.is_empty())
    }
}

/// Asking `sd-cli` for pictures: where it is, the models, and what is left to other programs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Generator {
    /// `sd-cli`, of stable-diffusion.cpp. `None` until it is said where it is, and then nothing is generated.
    pub cli: Option<PathBuf>,
    /// The models that can be asked.
    pub profiles: Vec<Profile>,
    /// The one asked last, by its name.
    pub chosen: Option<String>,
    /// How much of the graphics card's memory is left to other programs, in GiB.
    pub reserve: f32,
    /// Whether the VAE decodes in tiles: a third of the memory, some seconds more, and not quite the same pixels.
    pub vae_tiling: bool,
    /// The folder the LoRAs are listed from.
    pub lora_dir: Option<PathBuf>,
}

impl Default for Generator {
    fn default() -> Self {
        Self {
            cli: None,
            profiles: Vec::new(),
            chosen: None,
            reserve: 0.0,
            vae_tiling: false,
            lora_dir: None,
        }
    }
}

impl Generator {
    /// The profile asked last, when it is still there; else the first.
    pub fn profile(&self) -> Option<&Profile> {
        let named = self
            .chosen
            .as_ref()
            .and_then(|chosen| self.profiles.iter().find(|profile| &profile.name == chosen));
        named.or_else(|| self.profiles.first())
    }
}

/// The name of the file in the configuration folder that says the models as the user would have them.
pub const MODELS: &str = "models.json";
/// The name of the file in the configuration folder that keeps the keys said in the generating view.
pub const KEYS: &str = "keys.json";

/// What the configuration folder says that the generating view cannot know by itself: its models file as text,
/// and the keys said in the view. Nothing here is ever written except by saying a key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    /// The text of the models file, when there is one; what it says is laid over what the program is built with.
    pub models: Option<String>,
    /// For each service, by name, the key said in the view: the key itself, or the name of an environment
    /// variable that holds it.
    pub keys: BTreeMap<String, String>,
}

impl Source {
    /// Both from the configuration folder.
    pub fn load() -> Self {
        Self::load_from(&folder())
    }

    /// Both from `folder`. A models file that is not there is none; keys that are not there are none.
    pub fn load_from(folder: &Path) -> Self {
        Self {
            models: std::fs::read_to_string(folder.join(MODELS)).ok(),
            keys: load_keys_from(&folder.join(KEYS)),
        }
    }

    /// Says the key of `provider` in `folder`: `key` when it is something, and none when it is `None` or
    /// nothing but space.
    pub fn keep_key_in(folder: &Path, provider: &str, key: Option<&str>) -> Result<()> {
        let mut keys = load_keys_from(&folder.join(KEYS));
        match key.map(str::trim).filter(|key| !key.is_empty()) {
            Some(key) => {
                keys.insert(provider.to_owned(), key.to_owned());
            }
            None => {
                keys.remove(provider);
            }
        }
        save_keys_to(&folder.join(KEYS), &keys)
    }
}

/// The keys said in the view, from `path`: for its owner alone to read, and none when there is none.
pub fn load_keys_from(path: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Writes the keys to `path`, making its folder: a file for its owner alone to read, as it is written and as it
/// is written over.
pub fn save_keys_to(path: &Path, keys: &BTreeMap<String, String>) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        // A file written over keeps the rights it had: said again, for one written by anything else.
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    use std::io::Write as _;
    file.write_all(serde_json::to_string_pretty(keys)?.as_bytes())?;
    Ok(())
}

/// The configuration folder: `SPRITE_EDITOR_CONFIG_DIR`, else `sprite-editor` in the XDG config folder.
pub fn folder() -> PathBuf {
    path()
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .map_or_else(std::env::temp_dir, Path::to_path_buf)
}

/// The settings file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The language to show, `zh-CN` or `en-US`; the system's when `None`.
    pub locale: Option<String>,
    /// The folder the last sheet came from.
    pub last_dir: Option<PathBuf>,
    /// The last size of the window, width and height in points, while it was an ordinary window and not
    /// maximized or full screen.
    pub window: Option<(f32, f32)>,
    /// The files opened last, sheets and projects alike, the most recent first; [`RECENT`] at most.
    pub recent: Vec<PathBuf>,
    /// The column of tools left of the canvas, and the column of slices right of it.
    pub left: Column,
    pub right: Column,
    /// Asking `sd-cli` for pictures.
    pub generator: Generator,
}

/// What stands between a file's name and its folder in a list of the files opened last.
const FOLDER_AFTER: &str = " — ";

/// How many names of a folder are said at most; deeper than that, only its last ones are.
const NAMED: usize = 3;

/// How a file is called in a list of those opened last: its name, and its folder after it, so that two of one
/// name in different folders are told apart. The home folder is `~`; a folder deeper than [`NAMED`] names
/// keeps its last ones, with `…` for what is above them.
pub fn labelled(path: &Path) -> String {
    let name = path
        .file_name()
        .map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) else {
        return name;
    };
    // Whether the folder is the home folder or under it, and the names that make it up from there.
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute());
    let (under_home, names) = match home.as_ref().and_then(|home| folder.strip_prefix(home).ok()) {
        Some(rest) => (true, rest.components().collect::<Vec<_>>()),
        None => (false, folder.components().collect::<Vec<_>>()),
    };
    let shown: Vec<&std::ffi::OsStr> = names
        .iter()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(*name),
            _ => None,
        })
        .collect();
    let said = match shown.len() {
        // The home folder itself, or a root: nothing more to say.
        0 if under_home => "~".to_string(),
        0 => folder.display().to_string(),
        _ => {
            let last: Vec<String> = shown
                .iter()
                .rev()
                .take(NAMED)
                .rev()
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            let mut said = last.join("/");
            if shown.len() > last.len() {
                said = format!("…/{said}");
            }
            match under_home {
                true => format!("~/{said}"),
                // A folder from the root: the root's own sign, unless only its tail is shown.
                false if folder.is_absolute() && shown.len() == last.len() => format!("/{said}"),
                false => said,
            }
        }
    };
    format!("{name}{FOLDER_AFTER}{said}")
}

impl Settings {
    /// Puts `path` first among the recent files, wherever it stood among them, and lets the oldest go past
    /// [`RECENT`].
    pub fn remember(&mut self, path: &Path) {
        self.recent.retain(|seen| seen != path);
        self.recent.insert(0, path.to_path_buf());
        self.recent.truncate(RECENT);
    }
}

impl Settings {
    /// The settings at `path`, or the defaults when the file is missing or damaged.
    pub fn load_from(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("settings: {} cannot be read: {error}", path.display());
                }
                return Self::default();
            }
        };
        serde_json::from_str(&text).unwrap_or_else(|error| {
            log::warn!("settings: {} is damaged ({error}); starting fresh", path.display());
            Self::default()
        })
    }

    /// Writes the settings to `path`, creating its folder.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// The settings the editor uses.
    pub fn load() -> Self {
        Self::load_from(&path())
    }
}

/// Where the settings live: `settings.json` under `SPRITE_EDITOR_CONFIG_DIR`, else under `sprite-editor` in the XDG config folder.
pub fn path() -> PathBuf {
    if let Some(folder) = std::env::var_os("SPRITE_EDITOR_CONFIG_DIR") {
        return PathBuf::from(folder).join("settings.json");
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(std::env::temp_dir);
    base.join("sprite-editor").join("settings.json")
}

/// The language the system seems to use: Chinese when one of its locale variables says so, else English.
pub fn system_locale() -> &'static str {
    let speak = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok())
        .unwrap_or_default();
    i18n::locale_of(&speak)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::{
        COLUMN, Column, Edit, Encoder, FOLDER_AFTER, Generator, Kind, Profile, RECENT, Settings, labelled,
    };

    /// A path for a scratch file; each call gives a new name.
    fn scratch() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("sprite-editor-{}-{n}", std::process::id()))
    }

    #[test]
    fn settings_survive_a_round_trip_through_the_file() {
        let path = scratch();
        let settings = Settings {
            locale: Some("zh-CN".into()),
            last_dir: Some(PathBuf::from("/tmp/sheets")),
            window: Some((1280.0, 800.0)),
            recent: vec![PathBuf::from("/tmp/sheets/one.sprite"), PathBuf::from("/tmp/a.png")],
            left: Column {
                open: false,
                width: 280.0,
            },
            right: Column {
                open: true,
                width: 360.0,
            },
            generator: Generator {
                cli: Some(PathBuf::from("/opt/sd.cpp/bin/sd-cli")),
                chosen: Some("Qwen 2.1 Turbo".into()),
                reserve: 1.5,
                vae_tiling: true,
                lora_dir: Some(PathBuf::from("/models/loras")),
                profiles: vec![Profile {
                    name: "Qwen 2.1 Turbo".into(),
                    diffusion: PathBuf::from("/models/qwen-image-2.1-turbo-Q4_K_M.gguf"),
                    kind: Kind::Diffusion,
                    vae: Some(PathBuf::from("/models/qwen_image_2.1_vae_bf16.safetensors")),
                    text: vec![(Encoder::Llm, PathBuf::from("/models/Qwen3-VL-8B-Instruct.gguf"))],
                    vision: Some(PathBuf::from("/models/mmproj-Qwen3VL-8B-Instruct-F16.gguf")),
                    edit: Edit::Img2Img,
                    steps: 8,
                    cfg: 1.0,
                    method: "euler".into(),
                    sigmas: Some("qwen-image-2.1-turbo".into()),
                    loras: vec![(PathBuf::from("/models/loras/a.safetensors"), 0.8)],
                }],
                ..Generator::default()
            },
        };
        settings.save_to(&path).expect("save");
        assert_eq!(Settings::load_from(&path), settings);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_settings_file_from_before_there_was_generating_reads_with_nothing_to_generate() {
        let path = scratch();
        std::fs::write(&path, r#"{"locale": "en-US"}"#).expect("write");
        let read = Settings::load_from(&path);
        assert_eq!(read.generator, Generator::default());
        let profile = Profile::default();
        assert!(!profile.whole(), "no file is said yet");
        assert_eq!(
            (profile.steps, profile.cfg, profile.method.as_str()),
            (8, 1.0, "euler")
        );
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_profile_asked_last_is_the_one_asked_again_and_the_first_one_otherwise() {
        let mut generator = Generator::default();
        assert!(generator.profile().is_none(), "nothing to ask with no model");
        let model = |name: &str, steps: u32| Profile {
            name: name.into(),
            diffusion: PathBuf::from("/models/one.gguf"),
            kind: Kind::Diffusion,
            text: vec![(Encoder::Llm, PathBuf::from("/models/llm.gguf"))],
            steps,
            ..Profile::default()
        };
        generator.profiles = vec![model("one", 8), model("two", 20)];
        assert_eq!(generator.profile().map(|profile| profile.name.as_str()), Some("one"));
        generator.chosen = Some("two".into());
        assert_eq!(generator.profile().map(|profile| profile.steps), Some(20));
        // Named one that is gone: the first stands in.
        generator.chosen = Some("gone".into());
        assert_eq!(generator.profile().map(|profile| profile.name.as_str()), Some("one"));
    }

    #[test]
    fn a_model_whose_files_are_not_whole_is_said_so() {
        let mut profile = Profile::default();
        assert!(!profile.whole(), "no file at all");
        profile.diffusion = PathBuf::from("/models/sd15.safetensors");
        assert!(profile.whole(), "a whole checkpoint carries its encoders");
        profile.kind = Kind::Diffusion;
        assert!(!profile.whole(), "the diffusion part alone needs a text encoder");
        profile.text = vec![(Encoder::ClipL, PathBuf::from("/models/clip_l.safetensors"))];
        assert!(profile.whole());
    }

    #[test]
    fn a_missing_or_damaged_file_gives_the_defaults() {
        let path = scratch();
        assert_eq!(Settings::load_from(&path), Settings::default());
        std::fs::write(&path, "{\"locale\": 42,").expect("write");
        assert_eq!(Settings::load_from(&path), Settings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_recent_files_are_the_newest_first_once_each_and_ten_at_most() {
        let mut settings = Settings::default();
        let file = |n: usize| PathBuf::from(format!("/tmp/sheets/{n}.png"));
        for n in 0..12 {
            settings.remember(&file(n));
        }
        assert_eq!(settings.recent.len(), RECENT);
        assert_eq!(settings.recent[0], file(11), "the newest first");
        assert_eq!(settings.recent[RECENT - 1], file(2), "the two oldest are let go");
        // Opened again, a file comes to the front and stands there once.
        settings.remember(&file(4));
        assert_eq!(settings.recent[0], file(4));
        assert_eq!(settings.recent.iter().filter(|seen| **seen == file(4)).count(), 1);
        assert_eq!(settings.recent.len(), RECENT);
        // A file written before there were recent files still reads.
        let path = scratch();
        std::fs::write(&path, r#"{"locale": "en-US"}"#).expect("write");
        let read = Settings::load_from(&path);
        assert_eq!(read.locale.as_deref(), Some("en-US"));
        assert!(read.recent.is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_key_said_in_the_view_is_kept_for_its_owner_alone_to_read() {
        use super::{KEYS, MODELS, Source, folder, load_keys_from, save_keys_to};
        let dir = scratch();
        std::fs::create_dir_all(&dir).expect("a folder of its own");
        // Nothing there: no models file and no keys.
        let empty = Source::load_from(&dir);
        assert_eq!((empty.models, empty.keys), (None, BTreeMap::new()));
        // A key said: kept, under the service's name, and with no one else let in.
        Source::keep_key_in(&dir, "volcengine", Some("  sk-said  ")).expect("kept");
        let path = dir.join(KEYS);
        assert_eq!(load_keys_from(&path).get("volcengine").map(String::as_str), Some("sk-said"), "trimmed");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let rights = std::fs::metadata(&path).expect("the file").permissions().mode() & 0o777;
            assert_eq!(rights, 0o600, "for its owner alone");
        }
        // Said again with nothing, the key is taken away; the others stay.
        Source::keep_key_in(&dir, "bailian", Some("sk-b")).expect("kept");
        Source::keep_key_in(&dir, "volcengine", Some("   ")).expect("kept");
        let keys = load_keys_from(&path);
        assert_eq!(keys.keys().map(String::as_str).collect::<Vec<_>>(), ["bailian"]);
        // Over a file anything else wrote, with the whole world let in: written for the owner alone again.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("opened up");
            save_keys_to(&path, &keys).expect("written");
            assert_eq!(std::fs::metadata(&path).expect("the file").permissions().mode() & 0o777, 0o600);
        }
        // A damaged file is no keys, and not a failure to start.
        std::fs::write(&path, "{not json").expect("written");
        assert!(load_keys_from(&path).is_empty());
        // The models file is read as it stands, or is none.
        assert!(Source::load_from(&dir).models.is_none());
        std::fs::write(dir.join(MODELS), "{\"models\": []}").expect("written");
        assert_eq!(Source::load_from(&dir).models.as_deref(), Some("{\"models\": []}"));
        let _ = std::fs::remove_dir_all(&dir);
        // The folder of the settings file is the configuration folder.
        assert_eq!(folder(), super::path().parent().expect("a folder").to_path_buf());
    }

    #[test]
    fn an_empty_object_keeps_the_defaults() {
        let path = scratch();
        std::fs::write(&path, "{}").expect("write");
        assert_eq!(Settings::load_from(&path), Settings::default());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_file_is_called_by_its_name_and_its_folder() {
        let home = std::env::var("HOME").expect("a home folder");
        let under: PathBuf = [home.as_str(), "a", "b"].iter().collect();
        assert_eq!(labelled(&under.join("one.png")), format!("one.png{FOLDER_AFTER}~/a/b"));
        assert_eq!(
            labelled(&under.join("c").join("d").join("e").join("one.png")),
            format!("one.png{FOLDER_AFTER}~/…/c/d/e"),
            "four names deep: the last three, and what is above them unsaid"
        );
        assert_eq!(
            labelled(&Path::new(&home).join("one.png")),
            format!("one.png{FOLDER_AFTER}~")
        );
        // Not under the home folder: from the root, and deep down only its last two names.
        assert_eq!(labelled(Path::new("/tmp/one.png")), format!("one.png{FOLDER_AFTER}/tmp"));
        assert_eq!(labelled(Path::new("/tmp/a/b/one.png")), format!("one.png{FOLDER_AFTER}/tmp/a/b"));
        assert_eq!(labelled(Path::new("/tmp/a/b/c/one.png")), format!("one.png{FOLDER_AFTER}…/a/b/c"));
        assert_eq!(labelled(Path::new("/one.png")), format!("one.png{FOLDER_AFTER}/"), "the root itself");
        // Two of one name are told apart; a file said by its name alone is as it was.
        assert_ne!(labelled(Path::new("/tmp/a/one.png")), labelled(Path::new("/tmp/b/one.png")));
        assert_eq!(labelled(Path::new("one.png")), "one.png");
        assert_eq!(labelled(Path::new("")), "");
    }

    #[test]
    fn a_file_from_before_the_columns_were_kept_reads_with_them_as_they_open() {
        let path = scratch();
        std::fs::write(&path, r#"{"locale": "en-US", "window": [1100.0, 700.0]}"#).expect("write");
        let read = Settings::load_from(&path);
        assert_eq!(read.window, Some((1100.0, 700.0)));
        assert_eq!((read.left, read.right), (Column::default(), Column::default()));
        // A column half said: the half that is not said is as it opens.
        std::fs::write(&path, r#"{"right": {"open": false}}"#).expect("write");
        let read = Settings::load_from(&path);
        assert_eq!(read.right, Column { open: false, width: COLUMN });
        let _ = std::fs::remove_file(path);
    }
}
