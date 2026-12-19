//! Local preset library: the cameras, lenses, films, and labs that the user
//! entered before. The metadata form suggests them. Saved as TOML in the
//! config folder of the operating system.

use std::io::ErrorKind;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use anyhow::Context;
use inverso_project::RollMetadata;
use serde::{Deserialize, Serialize};

use crate::settings::{config_file, write_file};

const FILE_NAME: &str = "presets.toml";

/// Common films that a new library starts with, as (name, ISO).
const SEED_FILMS: [(&str, u32); 26] = [
    ("Kodak Portra 160", 160),
    ("Kodak Portra 400", 400),
    ("Kodak Portra 800", 800),
    ("Kodak Ektar 100", 100),
    ("Kodak Gold 200", 200),
    ("Kodak Ultramax 400", 400),
    ("Kodak ColorPlus 200", 200),
    ("Kodak Tri-X 400", 400),
    ("Kodak T-Max 100", 100),
    ("Kodak T-Max 400", 400),
    ("Kodak Ektachrome E100", 100),
    ("Ilford HP5 Plus", 400),
    ("Ilford FP4 Plus", 125),
    ("Ilford Pan F Plus", 50),
    ("Ilford Delta 100", 100),
    ("Ilford Delta 400", 400),
    ("Ilford Delta 3200", 3200),
    ("Ilford XP2 Super", 400),
    ("Fujifilm Velvia 50", 50),
    ("Fujifilm Velvia 100", 100),
    ("Fujifilm Provia 100F", 100),
    ("Fujicolor C200", 200),
    ("Fujifilm Superia X-TRA 400", 400),
    ("Fujifilm Neopan Acros 100 II", 100),
    ("CineStill 800T", 800),
    ("Lomography Color Negative 400", 400),
];

/// A camera or a lens.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equipment {
    pub make: String,
    pub model: String,
}

/// A film stock. The film type is not kept: the same name can be on
/// films of different formats, and the type belongs to the roll.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Film {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<NonZeroU32>,
}

/// The four lists of the library. Names match without case.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
// A missing list is empty, so a file with fewer lists still loads.
#[serde(default)]
pub struct Presets {
    pub cameras: Vec<Equipment>,
    pub lenses: Vec<Equipment>,
    pub films: Vec<Film>,
    pub labs: Vec<String>,
}

impl Presets {
    /// A library with the common films only.
    pub fn seeded() -> Self {
        let films = SEED_FILMS
            .iter()
            .map(|&(name, iso)| Film {
                name: name.to_owned(),
                iso: NonZeroU32::new(iso),
            })
            .collect();
        Self {
            films,
            ..Self::default()
        }
    }

    /// Path of the library file in the config folder. `None` if the system
    /// has no home folder.
    pub fn default_path() -> Option<PathBuf> {
        config_file(FILE_NAME)
    }

    /// Reads the library from `path`. A missing file gives the seed films.
    /// A bad file gives an empty library, because it must not stop the app;
    /// a copy of it is kept next to it, so the next save does not lose it.
    pub fn load(path: &Path) -> Self {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                tracing::info!(path = %path.display(), "no preset library, using the seed films");
                return Self::seeded();
            }
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "cannot read the preset library, using an empty one");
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
                "invalid preset library, using an empty one"
            );
            Self::default()
        })
    }

    /// Writes the library to `path` and makes the folder if necessary.
    ///
    /// # Errors
    ///
    /// Returns an error if the folder or the file cannot be written.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        let text = toml::to_string(self).context("cannot encode the preset library")?;
        write_file(path, &text)
            .with_context(|| format!("cannot write the preset library {}", path.display()))
    }

    /// Adds the camera, lens, film, and lab of `metadata` that are not in
    /// the library yet. A known film without ISO gets the ISO of
    /// `metadata`. Gives `true` if the library changed.
    pub fn add_roll(&mut self, metadata: &RollMetadata) -> bool {
        let camera = add_equipment(
            &mut self.cameras,
            &metadata.camera_make,
            &metadata.camera_model,
        );
        let lens = add_equipment(&mut self.lenses, &metadata.lens_make, &metadata.lens_model);
        let film = self.add_film(&metadata.film_stock, metadata.iso);
        let lab = add_name(&mut self.labs, &metadata.lab);
        camera | lens | film | lab
    }

    /// Removes the entries without a name: a camera or lens without make
    /// and model, a film without name, an empty lab.
    pub fn drop_empty(&mut self) {
        let named =
            |item: &Equipment| !item.make.trim().is_empty() || !item.model.trim().is_empty();
        self.cameras.retain(named);
        self.lenses.retain(named);
        self.films.retain(|film| !film.name.trim().is_empty());
        self.labs.retain(|lab| !lab.trim().is_empty());
    }

    /// The film with the name `name`, without case.
    pub fn film(&self, name: &str) -> Option<&Film> {
        self.films.iter().find(|film| same(&film.name, name))
    }

    fn add_film(&mut self, name: &str, iso: Option<NonZeroU32>) -> bool {
        if name.is_empty() {
            return false;
        }
        match self.films.iter_mut().find(|film| same(&film.name, name)) {
            Some(film) if film.iso.is_none() && iso.is_some() => film.iso = iso,
            Some(_) => return false,
            None => self.films.push(Film {
                name: name.to_owned(),
                iso,
            }),
        }
        true
    }
}

/// The makes of `items`, without duplicates, in alphabetical order.
pub fn makes(items: &[Equipment]) -> Vec<String> {
    distinct(items.iter().map(|item| item.make.as_str()))
}

/// The models of `items` with the make `make`, or all models if `make` is
/// empty. Without duplicates, in alphabetical order.
pub fn models(items: &[Equipment], make: &str) -> Vec<String> {
    let make = make.trim();
    distinct(
        items
            .iter()
            .filter(|item| make.is_empty() || same(&item.make, make))
            .map(|item| item.model.as_str()),
    )
}

/// The make of the first item with the model `model`.
pub fn make_of<'a>(items: &'a [Equipment], model: &str) -> Option<&'a str> {
    items
        .iter()
        .find(|item| same(&item.model, model))
        .map(|item| item.make.as_str())
}

/// The non-empty `values`, without duplicates (the first spelling stays),
/// in alphabetical order.
pub fn distinct<'a>(values: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    for value in values.map(str::trim).filter(|value| !value.is_empty()) {
        if !result.iter().any(|known| same(known, value)) {
            result.push(value.to_owned());
        }
    }
    result.sort_by_key(|value| value.to_lowercase());
    result
}

fn add_equipment(items: &mut Vec<Equipment>, make: &str, model: &str) -> bool {
    let known = items
        .iter()
        .any(|item| same(&item.make, make) && same(&item.model, model));
    if known || (make.is_empty() && model.is_empty()) {
        return false;
    }
    items.push(Equipment {
        make: make.to_owned(),
        model: model.to_owned(),
    });
    true
}

fn add_name(names: &mut Vec<String>, name: &str) -> bool {
    if name.is_empty() || names.iter().any(|known| same(known, name)) {
        return false;
    }
    names.push(name.to_owned());
    true
}

/// Two names are the same without case and outer spaces.
fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("inverso-presets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn metadata() -> RollMetadata {
        RollMetadata {
            camera_make: "Nikon".to_owned(),
            camera_model: "FM2".to_owned(),
            lens_make: "Nikon".to_owned(),
            lens_model: "50mm f/1.4".to_owned(),
            iso: NonZeroU32::new(400),
            film_stock: "Kodak Portra 400".to_owned(),
            lab: "Local lab".to_owned(),
            ..RollMetadata::default()
        }
    }

    #[test]
    fn a_roll_adds_its_entries_once_without_case() {
        let mut presets = Presets::default();
        assert!(presets.add_roll(&metadata()));
        let mut shouted = metadata();
        shouted.camera_make = "NIKON".to_owned();
        shouted.film_stock = "kodak portra 400".to_owned();
        shouted.lab = "LOCAL LAB".to_owned();
        assert!(!presets.add_roll(&shouted));
        assert_eq!(presets.cameras.len(), 1);
        assert_eq!(presets.lenses.len(), 1);
        assert_eq!(presets.films.len(), 1);
        assert_eq!(presets.labs, ["Local lab"]);
    }

    #[test]
    fn empty_metadata_adds_nothing() {
        let mut presets = Presets::default();
        assert!(!presets.add_roll(&RollMetadata::default()));
        assert_eq!(presets, Presets::default());
    }

    #[test]
    fn a_known_film_without_iso_gets_the_iso() {
        let mut presets = Presets::default();
        let mut no_iso = metadata();
        no_iso.iso = None;
        presets.add_roll(&no_iso);
        assert!(presets.add_roll(&metadata()));
        assert_eq!(
            presets.film("KODAK PORTRA 400").unwrap().iso,
            NonZeroU32::new(400)
        );
    }

    #[test]
    fn drop_empty_keeps_named_entries() {
        let mut presets = Presets::default();
        presets.add_roll(&metadata());
        presets.cameras.push(Equipment::default());
        presets.films.push(Film {
            name: " ".into(),
            iso: NonZeroU32::new(100),
        });
        presets.labs.push(String::new());
        presets.drop_empty();
        let mut expected = Presets::default();
        expected.add_roll(&metadata());
        assert_eq!(presets, expected);
    }

    #[test]
    fn models_follow_the_make() {
        let items = [
            Equipment {
                make: "Nikon".into(),
                model: "FM2".into(),
            },
            Equipment {
                make: "Canon".into(),
                model: "AE-1".into(),
            },
            Equipment {
                make: "nikon".into(),
                model: "F3".into(),
            },
        ];
        assert_eq!(makes(&items), ["Canon", "Nikon"]);
        assert_eq!(models(&items, "NIKON"), ["F3", "FM2"]);
        assert_eq!(models(&items, ""), ["AE-1", "F3", "FM2"]);
        assert_eq!(make_of(&items, "ae-1"), Some("Canon"));
    }

    #[test]
    fn missing_file_gives_the_seed_films() {
        let presets = Presets::load(&test_dir("missing").join(FILE_NAME));
        assert_eq!(presets, Presets::seeded());
        assert_eq!(
            presets.film("Ilford HP5 Plus").unwrap().iso,
            NonZeroU32::new(400)
        );
    }

    #[test]
    fn corrupt_file_gives_an_empty_library_and_a_backup() {
        let dir = test_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE_NAME);
        std::fs::write(&path, "films = 3 [[[").unwrap();
        assert_eq!(Presets::load(&path), Presets::default());
        assert!(path.with_extension("toml.bad").exists());
    }

    #[test]
    fn save_and_load_round_trip() {
        let path = test_dir("round-trip").join("nested").join(FILE_NAME);
        let mut presets = Presets::seeded();
        presets.add_roll(&metadata());
        presets.add_roll(&RollMetadata {
            film_stock: "Home-rolled".to_owned(),
            ..RollMetadata::default()
        });
        presets.save(&path).unwrap();
        assert_eq!(Presets::load(&path), presets);
    }
}
