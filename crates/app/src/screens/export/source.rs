//! What the export dialog exports: the frames of a roll or the photos of a
//! session. The dialog has no other code for only one of them.

use std::sync::atomic::AtomicBool;

use inverso_engine::{
    Engine, EngineError, ExportJob, ExportReport, FileNameValues, LARGE_PRINT_PIXELS,
    MAX_PRINT_PIXELS, OutputColorSpace, Progress, SessionEngine, file_name_values,
    print_name_values,
};
use inverso_project::{PrintSession, Roll};

use crate::screens::{Project, SessionProject};

/// Copy of the open document with its engine. The dialog blocks the edits
/// while it is open, so the copy stays correct.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "only one value exists at a time")]
pub enum Source {
    Roll {
        roll: Roll,
        name: String,
        engine: Engine,
    },
    Session {
        session: PrintSession,
        engine: SessionEngine,
    },
}

/// The word for one image in the texts of the dialog.
#[derive(Debug, Clone, Copy)]
pub struct Noun {
    pub singular: &'static str,
    pub plural: &'static str,
    /// The plural at the start of a label.
    pub title: &'static str,
    /// The title of the list of failed images.
    pub errors_title: &'static str,
}

/// An image that needs much memory, as its size in pixels tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LargeImage {
    /// The export can fail on a computer with little memory.
    Risky { pixels: usize },
    /// The export does not start this image.
    TooLarge { pixels: usize },
}

impl Source {
    pub fn roll(project: &Project, engine: Engine) -> Self {
        Self::Roll {
            roll: project.roll.clone(),
            name: project.name(),
            engine,
        }
    }

    /// `engine` must be the one that loaded the photos: it knows their sizes.
    pub fn session(project: &SessionProject, engine: SessionEngine) -> Self {
        Self::Session {
            session: project.session.clone(),
            engine,
        }
    }

    /// The table of the last export in the project file.
    pub fn last_export(&self) -> Option<&toml::Table> {
        match self {
            Self::Roll { roll, .. } => roll.last_export.as_ref(),
            Self::Session { session, .. } => session.last_export.as_ref(),
        }
    }

    /// Number of images.
    pub fn count(&self) -> usize {
        match self {
            Self::Roll { roll, .. } => roll.frames.len(),
            Self::Session { session, .. } => session.photos.len(),
        }
    }

    pub fn noun(&self) -> Noun {
        match self {
            Self::Roll { .. } => Noun {
                singular: "Frame",
                plural: "frames",
                title: "Frames",
                errors_title: "Errors per frame",
            },
            Self::Session { .. } => Noun {
                singular: "Photo",
                plural: "photos",
                title: "Photos",
                errors_title: "Errors per photo",
            },
        }
    }

    /// The name of the image at `index` for the user.
    pub fn label(&self, index: usize) -> String {
        match self {
            Self::Roll { roll, .. } => {
                let number = roll.frames.get(index).map_or(0, |frame| frame.number);
                format!("Frame {number}")
            }
            Self::Session { session, .. } => session
                .photos
                .get(index)
                .and_then(|photo| photo.path.file_name())
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// The values of the file name template for the image at `index`.
    pub fn name_values(&self, index: usize) -> Option<FileNameValues> {
        match self {
            Self::Roll { roll, name, .. } => {
                Some(file_name_values(roll, roll.frames.get(index)?, name))
            }
            Self::Session { session, .. } => {
                let photo = session.photos.get(index)?;
                print_name_values(index, photo, &session.effective_settings(photo)).ok()
            }
        }
    }

    /// The placeholders of the file name template that have a value.
    pub fn placeholders(&self) -> &'static str {
        match self {
            Self::Roll { .. } => {
                "{roll} {number} {number:03} {film} {iso} {camera} {date} {original}"
            }
            Self::Session { .. } => "{number} {number:03} {film} {original}",
        }
    }

    /// The export can make files in `space`. The film simulation has no
    /// ProPhoto output.
    pub fn offers(&self, space: OutputColorSpace) -> bool {
        match self {
            Self::Roll { .. } => true,
            Self::Session { .. } => space != OutputColorSpace::ProPhoto,
        }
    }

    /// The images that need much memory, by index. A photo that did not load
    /// has no known size and is not in the list; its export fails.
    pub fn large_images(&self) -> Vec<(usize, LargeImage)> {
        let Self::Session { session, engine } = self else {
            return Vec::new();
        };
        let photos = session.photos.iter().enumerate();
        photos
            .filter_map(|(index, photo)| {
                let image = LargeImage::of_print(engine.print_pixels(photo)?)?;
                Some((index, image))
            })
            .collect()
    }

    /// The images are exported one after the other, in the order of the export.
    pub fn is_sequential(&self) -> bool {
        matches!(self, Self::Session { .. })
    }

    /// The image that is in work at a cancel is completed first. The GPU can stop
    /// in the middle of a digital print.
    pub fn completes_image_on_cancel(&self) -> bool {
        match self {
            Self::Roll { .. } => true,
            Self::Session { engine, .. } => engine.backend().gpu().is_none(),
        }
    }

    /// Exports the images at `indices`. This blocks the thread until the end.
    pub fn export(
        &self,
        indices: &[usize],
        job: &ExportJob,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
    ) -> Result<ExportReport, EngineError> {
        match self {
            Self::Roll { roll, engine, .. } => engine.export(roll, indices, job, progress, cancel),
            Self::Session { session, engine } => {
                engine.export(session, indices, job, progress, cancel)
            }
        }
    }

    /// The name for the `{roll}` placeholder. A session is not a roll.
    pub fn roll_name(&self) -> String {
        match self {
            Self::Roll { name, .. } => name.clone(),
            Self::Session { .. } => String::new(),
        }
    }
}

impl LargeImage {
    /// `None` for a print of a usual size.
    pub fn of_print(pixels: usize) -> Option<Self> {
        if pixels > MAX_PRINT_PIXELS {
            Some(Self::TooLarge { pixels })
        } else if pixels > LARGE_PRINT_PIXELS {
            Some(Self::Risky { pixels })
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_print_is_large_only_above_the_limits() {
        let large = LargeImage::of_print;
        assert_eq!(large(LARGE_PRINT_PIXELS), None);
        let pixels = LARGE_PRINT_PIXELS + 1;
        assert_eq!(large(pixels), Some(LargeImage::Risky { pixels }));
        let pixels = MAX_PRINT_PIXELS;
        assert_eq!(large(pixels), Some(LargeImage::Risky { pixels }));
        let pixels = MAX_PRINT_PIXELS + 1;
        assert_eq!(large(pixels), Some(LargeImage::TooLarge { pixels }));
    }
}
