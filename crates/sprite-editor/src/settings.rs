//! What the editor remembers between runs.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::i18n;

/// The settings file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The language to show, `zh-CN` or `en-US`; the system's when `None`.
    pub locale: Option<String>,
    /// The folder the last sheet came from.
    pub last_dir: Option<PathBuf>,
    /// The last window size, width and height in points.
    pub window: Option<(f32, f32)>,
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
        path::PathBuf,
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::Settings;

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
    fn an_empty_object_keeps_the_defaults() {
        let path = scratch();
        std::fs::write(&path, "{}").expect("write");
        assert_eq!(Settings::load_from(&path), Settings::default());
        let _ = std::fs::remove_file(path);
    }
}
