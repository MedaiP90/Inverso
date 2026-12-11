//! App settings: saved as TOML in the config folder of the operating system.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

/// Format version of the settings file.
const CURRENT_VERSION: u32 = 1;
const FILE_NAME: &str = "settings.toml";

/// Settings that apply to the full app, not to one roll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// A missing field gets its default, so a file from an older version still loads.
#[serde(default)]
pub struct Settings {
    pub version: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
        }
    }
}

impl Settings {
    /// Path of the settings file in the config folder of the app ID
    /// `io.github.MedaiP90.Inverso`. `None` if the system has no home folder.
    pub fn default_path() -> Option<PathBuf> {
        ProjectDirs::from("io.github", "MedaiP90", "Inverso")
            .map(|dirs| dirs.config_dir().join(FILE_NAME))
    }

    /// Reads the settings from `path`. Gives the defaults if the file is
    /// missing or invalid, because bad settings must not stop the app.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                tracing::info!(path = %path.display(), "no settings file, using defaults");
                return Self::default();
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot read settings, using defaults");
                return Self::default();
            }
        };
        toml::from_str(&text).unwrap_or_else(|error| {
            tracing::warn!(path = %path.display(), %error, "invalid settings, using defaults");
            Self::default()
        })
    }

    /// Writes the settings to `path` and makes the folder if necessary.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder or the file cannot be written.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create the folder {}", dir.display()))?;
        }
        let text = toml::to_string(self).context("cannot encode the settings")?;
        // Write a temporary file first, so a crash cannot leave a half-written file.
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, text)
            .and_then(|()| std::fs::rename(&temporary, path))
            .with_context(|| format!("cannot write the settings file {}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("inverso-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_file_gives_defaults() {
        let path = test_dir("missing").join(FILE_NAME);
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn invalid_file_gives_defaults() {
        let dir = test_dir("invalid");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        std::fs::write(&path, "version = \"not a number\"").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn valid_file_is_read() {
        let dir = test_dir("valid");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        std::fs::write(&path, "version = 7").unwrap();
        assert_eq!(Settings::load(&path), Settings { version: 7 });
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = test_dir("round-trip").join("nested").join(FILE_NAME);
        let settings = Settings { version: 3 };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
    }
}
