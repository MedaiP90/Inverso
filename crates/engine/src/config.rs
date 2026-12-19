//! Files in the config folder of the app, shared by the app and the command
//! line.

use std::path::{Path, PathBuf};

use directories::ProjectDirs;

/// Path of the file `name` in the config folder of the app ID
/// `io.github.MedaiP90.Inverso`. `None` if the system has no home folder.
pub fn config_file(name: &str) -> Option<PathBuf> {
    ProjectDirs::from("io.github", "MedaiP90", "Inverso").map(|dirs| dirs.config_dir().join(name))
}

/// Writes `text` to the TOML file `path` and makes the folder if necessary.
///
/// # Errors
///
/// Returns an error if the folder or the file cannot be written.
pub fn write_config_file(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Write a temporary file first, so a crash cannot leave a half-written file.
    let temporary = path.with_extension("toml.tmp");
    std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path))
}
