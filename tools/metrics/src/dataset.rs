//! Reads the rolls of the test dataset and runs the engine detection on them.

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use inverso_engine::{FrameMasks, RollDetection};
use inverso_project::{FilmFormat, FilmType, Frame, Roll};
use inverso_testdata::{FrameInfo, Process, RollInfo, read_json, read_proxy};

/// One roll folder of the dataset: its proxies, sorted by name.
#[derive(Debug)]
pub struct DatasetRoll {
    /// Folder name, for example "c41-35mm-portra160-01".
    pub id: String,
    pub dir: PathBuf,
    pub info: RollInfo,
    /// Proxy files (`frames/<n>.tif`), sorted by name.
    pub proxies: Vec<PathBuf>,
    /// Scan exposure of each proxy, from its sidecar.
    pub exposures: Vec<Option<f32>>,
}

impl DatasetRoll {
    /// Reads `roll.json` and lists the proxies of the roll in `dir`.
    ///
    /// # Errors
    ///
    /// Returns an error if `roll.json`, the `frames/` folder, or a sidecar
    /// cannot be read.
    pub fn load(dir: &Path) -> anyhow::Result<Self> {
        let info: RollInfo = read_json(&dir.join("roll.json"))?;
        let proxies = sorted_files(&dir.join("frames"), "tif")?;
        let exposures = proxies
            .iter()
            .map(|proxy| Ok(read_json::<FrameInfo>(&proxy.with_extension("json"))?.exposure))
            .collect::<anyhow::Result<_>>()?;
        Ok(Self {
            id: file_name(dir),
            dir: dir.to_owned(),
            info,
            proxies,
            exposures,
        })
    }

    /// Path of the reference annotations of the roll.
    pub fn annotations_path(&self) -> PathBuf {
        self.dir.join("annotations.json")
    }

    /// File stem of the proxy at `index`, for example "01".
    pub fn frame_name(&self, index: usize) -> String {
        self.proxies[index]
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Makes the project roll that the engine analysis would use for these
    /// proxies, with default settings.
    ///
    /// # Errors
    ///
    /// Returns an error if the engine does not support the film process.
    pub fn project_roll(&self) -> anyhow::Result<Roll> {
        let film = match self.info.process {
            // The engine handles B&W negatives with the C-41 settings.
            Process::C41 | Process::BlackAndWhite => FilmType::C41,
            Process::E6 => bail!("roll {}: the engine does not support E-6 yet", self.id),
        };
        let frames = self
            .proxies
            .iter()
            .zip(1..)
            .map(|(path, number)| Frame::new(number, path))
            .collect();
        Ok(Roll::new(film, self.film_format()?, frames))
    }

    /// The project format of the free-text format of `roll.json`: `35mm`,
    /// `120 6x4.5`, `120 6x6`, `120 6x7`, or `120 6x9`.
    ///
    /// # Errors
    ///
    /// Returns an error for another text.
    pub fn film_format(&self) -> anyhow::Result<FilmFormat> {
        Ok(match self.info.format.trim().to_lowercase().as_str() {
            "35mm" => FilmFormat::Mm35,
            "120 6x4.5" => FilmFormat::Mm645,
            "120 6x6" => FilmFormat::Mm66,
            "120 6x7" => FilmFormat::Mm67,
            "120 6x9" => FilmFormat::Mm69,
            other => bail!("roll {}: unknown film format {other:?}", self.id),
        })
    }

    /// Runs the roll detection of the engine analysis on the proxies. It
    /// also returns the final masks of each frame. Like the engine, it
    /// brings each proxy to the median scan exposure of the roll first.
    ///
    /// A proxy that cannot be read is logged and gets no geometry.
    ///
    /// # Errors
    ///
    /// Returns an error if the engine does not support the film process.
    pub fn detect(&self) -> anyhow::Result<(RollDetection, Vec<Option<FrameMasks>>)> {
        let reference = inverso_engine::reference_exposure(self.exposures.iter().copied());
        Ok(inverso_engine::detect_images(
            &self.project_roll()?,
            |index| {
                let path = &self.proxies[index];
                let gain = inverso_engine::exposure_gain(reference, self.exposures[index]);
                read_proxy(path)
                    .inspect_err(
                        |error| tracing::warn!(path = %path.display(), %error, "frame skipped"),
                    )
                    .ok()
                    .map(|image| image.scaled(gain))
            },
        ))
    }
}

/// Loads the roll folders of all `rolls_dirs`, sorted by name. A folder
/// that does not exist is skipped with a warning: the local rolls are not
/// in the repository, so CI does not have them.
///
/// # Errors
///
/// Returns an error if a folder or a roll cannot be read.
pub fn load_rolls(rolls_dirs: &[PathBuf]) -> anyhow::Result<Vec<DatasetRoll>> {
    let mut dirs = Vec::new();
    for rolls_dir in rolls_dirs {
        if !rolls_dir.exists() {
            tracing::warn!("{} does not exist: skipped", rolls_dir.display());
            continue;
        }
        dirs.extend(
            read_dir(rolls_dir)?
                .into_iter()
                .filter(|path| path.is_dir()),
        );
    }
    dirs.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    dirs.iter()
        .map(|dir| DatasetRoll::load(dir).with_context(|| format!("roll {}", dir.display())))
        .collect()
}

fn sorted_files(dir: &Path, extension: &str) -> anyhow::Result<Vec<PathBuf>> {
    let mut files: Vec<PathBuf> = read_dir(dir)?
        .into_iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == extension))
        .collect();
    files.sort();
    Ok(files)
}

fn read_dir(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .map(|entry| Ok(entry?.path()))
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}
