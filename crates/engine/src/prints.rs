//! Prints of digital photos: decode, film simulation, export.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use inverso_core::{CameraImage, PrintSettings, downscale, orient};
use inverso_io::{ExportOptions, WhiteBalance};
use inverso_print::{Film, PrintOutput, Printer, auto_exposure};
use inverso_project::FilmFormat;

use crate::engine::{ExportJob, ExportReport, Progress, Step, frame_format};
use crate::error::{EngineError, FrameError, FrameFailure};
use crate::file_name::{FileNameValues, unique_names};

/// Which photos to print, how, and where to write them.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintJob {
    pub photos: Vec<PathBuf>,
    /// Indices in `photos` of the photos to print.
    pub selected: Vec<usize>,
    pub settings: PrintSettings,
    /// Size of the simulated film. It sets the size of the grain.
    pub film_format: FilmFormat,
    /// The files to write.
    pub export: ExportJob,
}

/// Prints the selected photos of `job` and writes the files.
///
/// One photo is in work at a time, because a photo of 24 megapixels needs
/// about 3 GB of memory. A photo that fails does not stop the others. The
/// function checks `cancel` before each photo.
///
/// In the file names, `{film}` is the simulated film and `{number}` is the
/// position in `photos`, from 1.
///
/// # Errors
///
/// Returns an error before the first photo if the film, the paper, or the
/// color space cannot be used, if the settings cannot make a file, if an index
/// is out of range, or if the output folder cannot be created.
pub fn export_prints(
    job: &PrintJob,
    progress: impl Fn(Progress),
    cancel: &AtomicBool,
) -> Result<ExportReport, EngineError> {
    let PrintJob {
        photos,
        selected,
        settings,
        film_format,
        export,
    } = job;
    if let Some(&index) = selected.iter().find(|&&index| index >= photos.len()) {
        let count = photos.len();
        return Err(EngineError::FrameIndex { index, count });
    }
    let options = export.settings.options(false);
    let (film_long_side_mm, _) = frame_format(*film_format).size_mm();
    let output = PrintOutput {
        color_space: options.color_space,
        film_long_side_mm,
        ..PrintOutput::default()
    };
    let photo_export = PhotoExport {
        printer: Printer::new(settings, &output)?,
        options,
        long_side: export.settings.long_side.map(|side| side.get() as usize),
        photos,
    };
    options.validate().map_err(EngineError::ExportSettings)?;
    let film = Film::by_id(&settings.film)?;
    let paths = output_paths(job, film, options.format.extension());
    fs::create_dir_all(&export.folder).map_err(|source| EngineError::OutputDir {
        path: export.folder.clone(),
        source,
    })?;

    let mut report = ExportReport::default();
    let total = selected.len();
    for (done, (&index, path)) in (1..).zip(selected.iter().zip(paths)) {
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            break;
        }
        match photo_export.run(&photos[index], &path) {
            Ok(()) => report.written.push(path),
            Err(error) => report.failures.push(FrameFailure { index, error }),
        }
        progress(Progress {
            step: Step::Export,
            done,
            total,
        });
    }
    Ok(report)
}

/// What the export of each photo shares.
struct PhotoExport<'a> {
    printer: Printer,
    options: ExportOptions,
    /// Long side of the files, or `None` for the full size.
    long_side: Option<usize>,
    photos: &'a [PathBuf],
}

impl PhotoExport<'_> {
    /// Prints `photo` at full size, downscales it if necessary, and writes it
    /// to `path`.
    fn run(&self, photo: &Path, path: &Path) -> Result<(), FrameError> {
        let start = Instant::now();
        let input = load_photo(photo)?;
        let exposure = auto_exposure(&input)?;
        let print = self.printer.print(input, exposure)?;
        let print = match self.long_side {
            // `downscale` copies an image that is small enough; skip that copy.
            Some(long_side) if print.width().max(print.height()) > long_side => {
                downscale(&print, long_side)
            }
            _ => print,
        };
        // Each photo is a source: the print of one can have the name of another.
        let sources: Vec<&Path> = self.photos.iter().map(PathBuf::as_path).collect();
        inverso_io::export(&print, &self.options, None, path, &sources)?;
        tracing::info!(
            photo = %photo.display(),
            auto_exposure = %format_args!("{exposure:+.2} stops"),
            seconds = %format_args!("{:.1}", start.elapsed().as_secs_f32()),
            "photo printed"
        );
        Ok(())
    }
}

/// Decodes a photo with the white balance of the camera and turns it upright.
fn load_photo(path: &Path) -> Result<CameraImage, FrameError> {
    let frame = inverso_io::decode_photo(path, WhiteBalance::AsShot)?;
    let CameraImage {
        image,
        camera_to_xyz,
    } = frame.camera_image;
    let orientation = frame.orientation;
    Ok(CameraImage {
        image: orient(image, orientation.mirror, orientation.quarter_turns),
        camera_to_xyz,
    })
}

/// The output file of each selected photo, unique in the export.
fn output_paths(job: &PrintJob, film: &Film, extension: &str) -> Vec<PathBuf> {
    let export = &job.export;
    let names = job.selected.iter().map(|&index| {
        let original = job.photos[index].file_stem().unwrap_or_default();
        export.settings.template.render(&FileNameValues {
            roll: export.roll_name.clone(),
            number: index as u32 + 1,
            film: film.name().to_owned(),
            original: original.to_string_lossy().into_owned(),
            ..FileNameValues::default()
        })
    });
    unique_names(names.collect())
        .into_iter()
        .map(|name| export.folder.join(format!("{name}.{extension}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs::File;

    use tiff::encoder::{TiffEncoder, colortype};
    use tiff::tags::Tag;

    use super::*;

    /// Value of the EXIF tag for a photo that needs a quarter turn clockwise.
    const TURN_CLOCKWISE: u16 = 6;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("inverso-engine-prints-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Writes a photo with 24x16 pixels: the left half is dark, the right
    /// half is bright.
    fn write_photo(path: &Path, orientation: u16) {
        let pixels: Vec<u8> = (0..24 * 16)
            .flat_map(|i| [if i % 24 < 12 { 40 } else { 200 }; 3])
            .collect();
        let mut encoder = TiffEncoder::new(File::create(path).unwrap()).unwrap();
        let mut image = encoder.new_image::<colortype::RGB8>(24, 16).unwrap();
        image
            .encoder()
            .write_tag(Tag::Orientation, orientation)
            .unwrap();
        image.write_data(&pixels).unwrap();
    }

    fn print_all(
        photos: &[PathBuf],
        folder: &Path,
        cancel: &AtomicBool,
        progress: impl Fn(Progress),
    ) -> ExportReport {
        let job = PrintJob {
            photos: photos.to_vec(),
            selected: (0..photos.len()).collect(),
            settings: PrintSettings::default(),
            film_format: FilmFormat::Mm35,
            export: ExportJob {
                folder: folder.to_owned(),
                ..ExportJob::default()
            },
        };
        export_prints(&job, progress, cancel).unwrap()
    }

    #[test]
    fn print_has_the_orientation_of_the_exif_data() {
        let dir = test_dir("orientation");
        let photo = dir.join("photo.tiff");
        write_photo(&photo, TURN_CLOCKWISE);

        let report = print_all(&[photo], &dir.join("out"), &AtomicBool::new(false), |_| {});

        let print = inverso_io::decode(&report.written[0]).unwrap();
        let print = print.camera_image.image;
        assert_eq!((print.width(), print.height()), (16, 24));
        // The left side of the stored picture is now the top.
        let (top, bottom) = (print.pixel(8, 3).unwrap(), print.pixel(8, 20).unwrap());
        assert!(top[1] < bottom[1], "{top:?} {bottom:?}");
    }

    #[test]
    fn print_does_not_replace_another_photo() {
        let dir = test_dir("sources");
        let photos = [dir.join("a.tiff"), dir.join("a.tif")];
        for photo in &photos {
            write_photo(photo, 1);
        }
        let before = fs::read(&photos[1]).unwrap();

        // The print of `a.tiff` gets the name `a.tif`.
        let report = print_all(&photos, &dir, &AtomicBool::new(false), |_| {});

        assert_eq!(report.failures[0].index, 0);
        assert_eq!(fs::read(&photos[1]).unwrap(), before);
    }

    #[test]
    fn cancel_stops_before_the_next_photo() {
        let dir = test_dir("cancel");
        let photos = [dir.join("a.tiff"), dir.join("b.tiff")];
        for photo in &photos {
            write_photo(photo, 1);
        }
        let cancel = AtomicBool::new(false);

        let report = print_all(&photos, &dir.join("out"), &cancel, |_| {
            cancel.store(true, Ordering::Relaxed);
        });

        assert!(report.cancelled);
        assert_eq!(report.written.len(), 1);
    }
}
