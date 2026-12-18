//! App settings: saved as TOML in the config folder of the operating system.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::Context;
use directories::ProjectDirs;
use inverso_engine::GpuMode;
use serde::{Deserialize, Serialize};

/// Format version of the settings file.
const CURRENT_VERSION: u32 = 1;
const FILE_NAME: &str = "settings.toml";
/// Maximum length of the recent projects list.
const MAX_RECENT_PROJECTS: usize = 10;

/// Settings that apply to the full app, not to one roll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
// A missing field gets its default, so a file from an older version still loads.
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Save the open project 1 s after each change of the roll.
    pub auto_save: bool,
    /// Project files that the user opened or saved, the last one first.
    pub recent_projects: Vec<PathBuf>,
    /// The roll grid shows the frames to check before the other frames.
    /// Off by default: the strips keep the roll order and the "Check"
    /// badge marks the frames.
    pub frames_to_check_first: bool,
    /// Size of the window when the app closed last time; `None` gives the
    /// default size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<WindowSize>,
    /// The folder where the file dialogs of a new roll and of "Open
    /// project" start; `None` lets the system choose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_folder: Option<PathBuf>,
    /// GPU processing: off, auto, or on.
    pub gpu: GpuMode,
}

/// Size of the window in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

impl From<WindowSize> for iced::Size {
    fn from(size: WindowSize) -> Self {
        Self::new(size.width as f32, size.height as f32)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            auto_save: true,
            recent_projects: Vec::new(),
            frames_to_check_first: false,
            window_size: None,
            default_folder: None,
            gpu: GpuMode::Auto,
        }
    }
}

impl Settings {
    /// Puts `project` first in the recent projects list. The list has no
    /// duplicates and keeps only the last [`MAX_RECENT_PROJECTS`] files.
    pub fn add_recent_project(&mut self, project: &Path) {
        self.recent_projects.retain(|recent| recent != project);
        self.recent_projects.insert(0, project.to_path_buf());
        self.recent_projects.truncate(MAX_RECENT_PROJECTS);
    }

    /// Path of the settings file in the config folder of the app ID
    /// `io.github.MedaiP90.Inverso`. `None` if the system has no home folder.
    pub fn default_path() -> Option<PathBuf> {
        config_file(FILE_NAME)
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
        let text = toml::to_string(self).context("cannot encode the settings")?;
        write_file(path, &text)
            .with_context(|| format!("cannot write the settings file {}", path.display()))
    }
}

/// Path of the file `name` in the config folder of the app ID
/// `io.github.MedaiP90.Inverso`. `None` if the system has no home folder.
pub(crate) fn config_file(name: &str) -> Option<PathBuf> {
    ProjectDirs::from("io.github", "MedaiP90", "Inverso").map(|dirs| dirs.config_dir().join(name))
}

/// Writes `text` to the TOML file `path` and makes the folder if necessary.
pub(crate) fn write_file(path: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("cannot create the folder {}", dir.display()))?;
    }
    // Write a temporary file first, so a crash cannot leave a half-written file.
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path))?;
    Ok(())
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
        assert_eq!(
            Settings::load(&path),
            Settings {
                version: 7,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn a_file_with_the_old_strength_key_loads() {
        // The load skips every unknown key, so a stand-in name tests the
        // same path as the removed default strength.
        let dir = test_dir("old-dust-key");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        std::fs::write(
            &path,
            "version = 1\nauto_save = false\nold_strength = \"medium\"\n",
        )
        .unwrap();
        assert_eq!(
            Settings::load(&path),
            Settings {
                auto_save: false,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = test_dir("round-trip").join("nested").join(FILE_NAME);
        let settings = Settings {
            version: 3,
            auto_save: false,
            recent_projects: vec![PathBuf::from("/rolls/a/roll.inverso.toml")],
            frames_to_check_first: true,
            window_size: Some(WindowSize {
                width: 1600,
                height: 900,
            }),
            default_folder: Some(PathBuf::from("/scans")),
            gpu: GpuMode::Off,
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
    }

    #[test]
    fn recent_projects_move_to_the_front_without_duplicates() {
        let mut settings = Settings::default();
        for index in 0..12 {
            settings.add_recent_project(Path::new(&format!("/rolls/{index}")));
        }
        settings.add_recent_project(Path::new("/rolls/5"));

        assert_eq!(settings.recent_projects.len(), MAX_RECENT_PROJECTS);
        assert_eq!(settings.recent_projects[0], Path::new("/rolls/5"));
        assert_eq!(settings.recent_projects[1], Path::new("/rolls/11"));
        assert!(
            !settings
                .recent_projects
                .contains(&PathBuf::from("/rolls/1"))
        );
        assert_eq!(
            settings
                .recent_projects
                .iter()
                .filter(|recent| *recent == Path::new("/rolls/5"))
                .count(),
            1
        );
    }
}
