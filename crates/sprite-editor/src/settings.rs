//! What the editor remembers between runs.

use std::path::{Path, PathBuf};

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
        path::{Path, PathBuf},
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::{COLUMN, FOLDER_AFTER, Column, RECENT, Settings, labelled};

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
        };
        settings.save_to(&path).expect("save");
        assert_eq!(Settings::load_from(&path), settings);
        let _ = std::fs::remove_file(path);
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
