//! Export settings and the named export presets in the config folder.

use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use inverso_core::OutputColorSpace;
use inverso_io::{BitDepth, DEFAULT_JPEG_QUALITY, ExportFormat, ExportOptions, TiffCompression};
use serde::{Deserialize, Serialize};

use crate::config::{config_file, write_config_file};
use crate::file_name::FileNameTemplate;

/// Name of the preset file in the config folder.
const PRESETS_FILE_NAME: &str = "export-presets.toml";

/// File format of an export.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileFormat {
    #[default]
    Tiff,
    Png,
    Jpeg,
}

/// How the engine writes the files of an export. Each value keeps its
/// setting when the format does not use it, so a change of the format
/// back and forth loses nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
// A missing field gets its default, so a short preset file still loads.
#[serde(default)]
pub struct ExportSettings {
    pub format: FileFormat,
    /// Bits per channel of TIFF and PNG. JPEG is always 8 bits.
    pub bits: BitDepth,
    pub color_space: OutputColorSpace,
    /// JPEG quality, 1 to 100.
    pub quality: u8,
    /// TIFF compression.
    pub compression: TiffCompression,
    /// File name of each frame, without extension.
    pub template: FileNameTemplate,
    /// Long side of the files in pixels. `None` keeps the full size. A
    /// frame that is already smaller is not enlarged.
    pub long_side: Option<NonZeroU32>,
}

impl Default for ExportSettings {
    /// 16-bit TIFF in sRGB at full size, with the name of the scan.
    fn default() -> Self {
        Self {
            format: FileFormat::Tiff,
            bits: BitDepth::Sixteen,
            color_space: OutputColorSpace::Srgb,
            quality: DEFAULT_JPEG_QUALITY,
            compression: TiffCompression::Deflate,
            template: FileNameTemplate::default(),
            long_side: None,
        }
    }
}

impl ExportSettings {
    /// The file format with the settings that it uses.
    pub fn export_format(&self) -> ExportFormat {
        match self.format {
            FileFormat::Tiff => ExportFormat::Tiff {
                depth: self.bits,
                compression: self.compression,
            },
            FileFormat::Png => ExportFormat::Png { depth: self.bits },
            FileFormat::Jpeg => ExportFormat::Jpeg {
                quality: self.quality,
            },
        }
    }

    /// The settings of the file writer. `gray` writes one gray channel.
    pub(crate) fn options(&self, gray: bool) -> ExportOptions {
        ExportOptions {
            format: self.export_format(),
            color_space: self.color_space,
            gray,
        }
    }
}

/// Export settings with a name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPreset {
    pub name: String,
    #[serde(flatten)]
    pub settings: ExportSettings,
}

/// The export presets of the user, saved as TOML in the config folder, and
/// the built-in presets, which are not saved.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportPresets {
    /// The presets of the user, in the order of a list.
    #[serde(default, rename = "preset")]
    pub user: Vec<ExportPreset>,
}

impl ExportPresets {
    /// The presets that are always available: a 16-bit ProPhoto TIFF for
    /// the archive, a full-size sRGB JPEG at the highest quality, and a
    /// small sRGB JPEG for the web.
    pub fn built_in() -> [ExportPreset; 3] {
        [
            ExportPreset {
                name: "Archive TIFF".into(),
                settings: ExportSettings {
                    color_space: OutputColorSpace::ProPhoto,
                    ..ExportSettings::default()
                },
            },
            ExportPreset {
                name: "Hi-res JPEG".into(),
                settings: ExportSettings {
                    format: FileFormat::Jpeg,
                    quality: 100,
                    ..ExportSettings::default()
                },
            },
            ExportPreset {
                name: "Web JPEG".into(),
                settings: ExportSettings {
                    format: FileFormat::Jpeg,
                    quality: 85,
                    long_side: NonZeroU32::new(2048),
                    ..ExportSettings::default()
                },
            },
        ]
    }

    /// Path of the preset file in the config folder. `None` if the system
    /// has no home folder.
    pub fn default_path() -> Option<PathBuf> {
        config_file(PRESETS_FILE_NAME)
    }

    /// Reads the presets of the user from `path`. A missing file gives no
    /// presets. A bad file gives no presets too, because it must not stop
    /// the app; a copy of it is kept next to it, so the next save does not
    /// lose it.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Self::default(),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot read the export presets");
                return Self::default();
            }
        };
        toml::from_str(&text).unwrap_or_else(|error| {
            let backup = path.with_extension("toml.bad");
            let copied = std::fs::copy(path, &backup).is_ok();
            tracing::warn!(
                path = %path.display(),
                backup = %backup.display(),
                copied,
                %error,
                "invalid export presets, using none"
            );
            Self::default()
        })
    }

    /// Writes the presets of the user to `path` and makes the folder if
    /// necessary.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder or the file cannot be written.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string(self).map_err(std::io::Error::other)?;
        write_config_file(path, &text)
    }

    /// The settings of the preset `name`, without case and outer spaces. A
    /// preset of the user replaces a built-in preset with the same name.
    pub fn find(&self, name: &str) -> Option<ExportSettings> {
        let name = name.trim();
        let matches = |preset: &ExportPreset| preset.name.trim().eq_ignore_ascii_case(name);
        self.user
            .iter()
            .find(|preset| matches(preset))
            .map(|preset| preset.settings.clone())
            .or_else(|| {
                Self::built_in()
                    .into_iter()
                    .find(matches)
                    .map(|preset| preset.settings)
            })
    }

    /// The names of all presets: the built-in ones first.
    pub fn names(&self) -> Vec<String> {
        Self::built_in()
            .into_iter()
            .map(|preset| preset.name)
            .chain(self.user.iter().map(|preset| preset.name.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "inverso-export-presets-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn built_in_presets_match_the_plan() {
        let presets = ExportPresets::default();
        let archive = presets.find("archive tiff").unwrap();
        assert_eq!(
            archive.export_format(),
            ExportFormat::Tiff {
                depth: BitDepth::Sixteen,
                compression: TiffCompression::Deflate
            }
        );
        assert_eq!(archive.color_space, OutputColorSpace::ProPhoto);
        let hi_res = presets.find("hi-res jpeg").unwrap();
        assert_eq!(hi_res.export_format(), ExportFormat::Jpeg { quality: 100 });
        assert_eq!(hi_res.color_space, OutputColorSpace::Srgb);
        assert_eq!(hi_res.long_side, None);
        let web = presets.find(" Web JPEG ").unwrap();
        assert_eq!(web.export_format(), ExportFormat::Jpeg { quality: 85 });
        assert_eq!(web.color_space, OutputColorSpace::Srgb);
        assert_eq!(web.long_side, NonZeroU32::new(2048));
        assert_eq!(presets.find("missing"), None);
    }

    #[test]
    fn presets_round_trip_and_user_presets_replace_built_in_ones() {
        let path = test_dir("round-trip").join(PRESETS_FILE_NAME);
        let presets = ExportPresets {
            user: vec![ExportPreset {
                name: "Web JPEG".into(),
                settings: ExportSettings {
                    format: FileFormat::Png,
                    bits: BitDepth::Eight,
                    template: "{roll}_{number:02}".parse().unwrap(),
                    ..ExportSettings::default()
                },
            }],
        };
        presets.save(&path).unwrap();
        let loaded = ExportPresets::load(&path);
        assert_eq!(loaded, presets);
        assert_eq!(loaded.find("web jpeg").unwrap().format, FileFormat::Png);
        assert_eq!(
            loaded.names(),
            ["Archive TIFF", "Hi-res JPEG", "Web JPEG", "Web JPEG"]
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn short_preset_file_gets_the_defaults() {
        let presets: ExportPresets =
            toml::from_str("[[preset]]\nname = \"Small\"\nformat = \"jpeg\"\nbits = 8\n").unwrap();
        let settings = &presets.user[0].settings;
        assert_eq!(settings.format, FileFormat::Jpeg);
        assert_eq!(settings.template, FileNameTemplate::default());
    }

    #[test]
    fn bad_file_gives_no_presets_and_keeps_a_copy() {
        let dir = test_dir("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(PRESETS_FILE_NAME);
        std::fs::write(&path, "[[preset]]\nname = \"x\"\ntemplate = \"{lens}\"\n").unwrap();
        assert_eq!(ExportPresets::load(&path), ExportPresets::default());
        assert!(path.with_extension("toml.bad").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
