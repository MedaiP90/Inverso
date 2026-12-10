//! The roll operations: analyze, render, export.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use inverso_core::{C41Params, DensityHistogram, FilmBase, LinearImage, density};
use inverso_detect::{DetectParams, FrameFormat, Polarity, RollDetection};
use inverso_io::TiffOptions;
use inverso_project::{Frame, Roll};
use rayon::prelude::*;

use crate::error::{EngineError, FrameError, FrameFailure};
use crate::pipeline::{OUTPUT_SPACE, Pipeline, RenderSize, frame_stats};

/// Long side of the frame copies that the analysis keeps for the roll
/// statistics. Enough for stable percentiles, and small enough to keep all
/// frames of a roll in memory.
const ANALYSIS_LONG_SIDE: usize = 1600;

/// Settings of the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineOptions {
    /// Largest number of frames that are decoded at the same time. Each
    /// full-size frame can need about 0.7 GB while it is decoded, so this
    /// value limits the peak memory. Values below 1 count as 1.
    pub max_parallel_frames: usize,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            max_parallel_frames: 4,
        }
    }
}

/// Progress of a roll operation: `done` of `total` frames are complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
}

/// Result of an export that was not stopped by a roll error.
#[derive(Debug, Default)]
pub struct ExportReport {
    /// Files written, in the order of the requested frames.
    pub written: Vec<PathBuf>,
    /// Frames that failed. The other frames are exported.
    pub failures: Vec<FrameFailure>,
    /// `true` if the cancel flag stopped the export before all frames.
    pub cancelled: bool,
}

/// Runs the roll operations. The command line and the app share it, so
/// both give the same result.
#[derive(Clone, Debug, Default)]
pub struct Engine {
    options: EngineOptions,
}

impl Engine {
    /// Makes an engine with the given settings.
    pub fn new(options: EngineOptions) -> Self {
        Self { options }
    }

    /// Finds the roll parameters: decodes all frames, applies the flat
    /// field, estimates the film base and the density end points, and
    /// stores them in `roll.c41`.
    ///
    /// Frames that cannot be used do not count; they are returned. Only the
    /// roll statistics change: the settings of `roll` stay as they are.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll has no frames, if the flat field
    /// cannot be used, if all frames fail, or if the statistics fail.
    pub fn analyze(
        &self,
        roll: &mut Roll,
        progress: impl Fn(Progress) + Sync,
    ) -> Result<Vec<FrameFailure>, EngineError> {
        if roll.frames.is_empty() {
            return Err(EngineError::NoFrames);
        }
        let flat = crate::pipeline::load_flat_field(roll)?;
        let indices: Vec<usize> = (0..roll.frames.len()).collect();
        let shared: &Roll = roll;
        let results = self.run_frames(&indices, &progress, &AtomicBool::new(false), |index| {
            frame_stats(
                shared,
                flat.as_ref(),
                &shared.frames[index],
                ANALYSIS_LONG_SIDE,
            )
        });

        let (stats, failures) = split_failures(results);
        if stats.is_empty() {
            return Err(EngineError::AllFramesFailed(failures));
        }
        let samples: Vec<[f32; 3]> = stats.iter().map(|s| s.base_sample).collect();
        let film_base = FilmBase::from_frame_samples(&samples)?;
        let mut histogram = DensityHistogram::default();
        for frame in &stats {
            histogram.add(&density(&frame.proxy, &film_base));
        }
        let end_points = histogram.end_points(roll.end_point_percentiles)?;
        tracing::info!(
            frames = stats.len(),
            failed = failures.len(),
            ?film_base,
            ?end_points,
            "roll analyzed"
        );
        roll.c41 = Some(C41Params {
            film_base,
            end_points,
        });
        Ok(failures)
    }

    /// Converts one frame of an analyzed roll to the final image (encoded
    /// output values in 0.0–1.0) at the requested size.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if the index is out of
    /// range, or if the frame or the flat field cannot be used.
    pub fn render(
        &self,
        roll: &Roll,
        frame_index: usize,
        size: RenderSize,
    ) -> Result<LinearImage, EngineError> {
        // shortcut: the flat field is decoded again for each call; cache it when the app renders many frames.
        let pipeline = Pipeline::new(roll)?;
        Ok(pipeline.develop(pipeline.frame(frame_index)?, size)?)
    }

    /// Exports the frames at `frames` (indices in the roll) at full
    /// resolution as 16-bit TIFF files to `out_dir`, in parallel.
    ///
    /// Each file has the name of its scan with the extension `.tif`. A
    /// frame that fails does not stop the other frames. The export checks
    /// `cancel` before each frame; frames that already started are
    /// completed.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if an index is out of
    /// range, if the output folder cannot be created, or if the flat field
    /// cannot be used.
    pub fn export(
        &self,
        roll: &Roll,
        frames: &[usize],
        out_dir: &Path,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
    ) -> Result<ExportReport, EngineError> {
        let pipeline = Pipeline::new(roll)?;
        for &index in frames {
            pipeline.frame(index)?;
        }
        fs::create_dir_all(out_dir).map_err(|source| EngineError::OutputDir {
            path: out_dir.to_owned(),
            source,
        })?;
        let results = self.run_frames(frames, &progress, cancel, |index| {
            // The indices were checked above.
            export_frame(&pipeline, &roll.frames[index], out_dir)
        });
        let cancelled = results.len() < frames.len();
        let (written, failures) = split_failures(results);
        Ok(ExportReport {
            written,
            failures,
            cancelled,
        })
    }

    /// Detects the rotation and the crop of each frame of a roll, with the
    /// default detection parameters and the 35mm format. `sources` are the
    /// frame files in roll order. A frame that cannot be decoded is logged
    /// and gets no geometry.
    ///
    /// With `debug_dir`, the detection writes the images of its steps to
    /// this folder (needs the `debug-images` feature). `progress` gets the
    /// frames of each detection pass.
    ///
    /// # Errors
    ///
    /// Returns an error if `sources` is empty or if the worker threads
    /// cannot start.
    pub fn detect_roll(
        &self,
        sources: &[PathBuf],
        polarity: Polarity,
        debug_dir: Option<&Path>,
        progress: impl Fn(Progress) + Sync,
    ) -> Result<RollDetection, EngineError> {
        if sources.is_empty() {
            return Err(EngineError::NoFrames);
        }
        let load = |index: usize| {
            let path = &sources[index];
            crate::load_frame(path)
                .inspect_err(|error| {
                    tracing::warn!(path = %path.display(), %error, "frame skipped");
                })
                .ok()
                .map(|decoded| decoded.camera_image.image)
        };
        // Each thread decodes one full-size frame, so the thread count
        // limits the memory.
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(self.options.max_parallel_frames.max(1))
            .build()?;
        Ok(pool.install(|| {
            inverso_detect::detect_roll(
                sources.len(),
                load,
                polarity,
                FrameFormat::Mm35,
                &DetectParams::default(),
                debug_dir,
                |done, total| progress(Progress { done, total }),
            )
        }))
    }

    /// Runs `work` for each frame index and returns the results in the
    /// order of `indices`. At most `max_parallel_frames` frames run at the
    /// same time, to limit the memory. The steps inside each frame still use
    /// all threads. A frame does not start after `cancel` is set.
    fn run_frames<T: Send>(
        &self,
        indices: &[usize],
        progress: &(impl Fn(Progress) + Sync),
        cancel: &AtomicBool,
        work: impl Fn(usize) -> T + Sync,
    ) -> Vec<(usize, T)> {
        let total = indices.len();
        let done = AtomicUsize::new(0);
        let mut results = Vec::with_capacity(total);
        // shortcut: each chunk waits for its slowest frame; use a work queue if mixed frame sizes make this slow.
        for chunk in indices.chunks(self.options.max_parallel_frames.max(1)) {
            results.par_extend(chunk.par_iter().filter_map(|&index| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                let result = work(index);
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                progress(Progress { done, total });
                Some((index, result))
            }));
        }
        results
    }
}

/// Writes one frame and returns the path of the file.
fn export_frame(pipeline: &Pipeline, frame: &Frame, out_dir: &Path) -> Result<PathBuf, FrameError> {
    let image = pipeline.develop(frame, RenderSize::Full)?;
    let stem = frame.source.file_stem().unwrap_or(frame.source.as_os_str());
    let path = out_dir.join(stem).with_extension("tif");
    inverso_io::export_tiff16(
        &image,
        OUTPUT_SPACE,
        &path,
        &pipeline.sources(frame),
        TiffOptions::default(),
    )?;
    Ok(path)
}

/// Separates the results of the frames from the failures, and logs them.
fn split_failures<T>(results: Vec<(usize, Result<T, FrameError>)>) -> (Vec<T>, Vec<FrameFailure>) {
    let mut values = Vec::with_capacity(results.len());
    let mut failures = Vec::new();
    for (index, result) in results {
        match result {
            Ok(value) => values.push(value),
            Err(error) => {
                tracing::warn!(index, %error, "frame failed");
                failures.push(FrameFailure { index, error });
            }
        }
    }
    (values, failures)
}
