//! Files in the config folder of the app, shared by the app and the command
//! line.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;
use serde::de::DeserializeOwned;

/// Path of the file `name` in the config folder of the app ID
/// `io.github.MedaiP90.Inverso`. `None` if the system has no home folder.
pub fn config_file(name: &str) -> Option<PathBuf> {
    ProjectDirs::from("io.github", "MedaiP90", "Inverso").map(|dirs| dirs.config_dir().join(name))
}

/// Reads the TOML file `path`. `what` names the file in the log messages.
///
/// Gives `None` if the file is missing, without a log, because each caller
/// has its own value for a new file. A file that cannot be read or is not
/// valid gives `T::default()` and a warning, because a bad config file must
/// not stop the app. An invalid file is copied to `<name>.toml.bad` first,
/// so the next save does not lose its content.
pub fn read_config_file<T: DeserializeOwned + Default>(path: &Path, what: &str) -> Option<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "cannot read the {what}, using the defaults");
            return Some(T::default());
        }
    };
    Some(toml::from_str(&text).unwrap_or_else(|error| {
        let backup = path.with_extension("toml.bad");
        let copied = std::fs::copy(path, &backup).is_ok();
        tracing::warn!(
            path = %path.display(),
            backup = %backup.display(),
            copied,
            %error,
            "invalid {what}, using the defaults"
        );
        T::default()
    }))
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

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Default, PartialEq, Eq, Deserialize)]
    struct Sample {
        value: u32,
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("inverso-config-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_file_gives_none() {
        let dir = test_dir("missing");
        assert_eq!(
            read_config_file::<Sample>(&dir.join("a.toml"), "sample"),
            None
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unreadable_path_gives_the_defaults() {
        let dir = test_dir("unreadable");
        assert_eq!(
            read_config_file::<Sample>(&dir, "sample"),
            Some(Sample::default())
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_file_gives_the_defaults_and_a_backup() {
        let dir = test_dir("invalid");
        let path = dir.join("a.toml");
        std::fs::write(&path, "value = [[[").unwrap();
        assert_eq!(
            read_config_file::<Sample>(&path, "sample"),
            Some(Sample::default())
        );
        let backup = std::fs::read_to_string(path.with_extension("toml.bad")).unwrap();
        assert_eq!(backup, "value = [[[");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn valid_file_is_read() {
        let dir = test_dir("valid");
        let path = dir.join("a.toml");
        std::fs::write(&path, "value = 7").unwrap();
        assert_eq!(read_config_file(&path, "sample"), Some(Sample { value: 7 }));
        assert!(!path.with_extension("toml.bad").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
