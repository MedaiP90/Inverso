//! The roll operations: analyze, render, export.

use std::collections::HashMap;
use std::fs;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use inverso_core::{
    ColorShift, DefectSettings, DensityHistogram, FilmBase, FlatField, LinearImage, Matrix3,
    NegativeParams, NormRect, ShiftStatistics, downscale, measure_patch_shifts,
};
use inverso_detect::{DetectParams, FrameFormat, FrameMasks, Polarity, RollDetection};
use inverso_io::{ExportOptions, MetadataTemplate};
use inverso_project::{FilmFormat, FilmType, Frame, Roll};
use inverso_retouch::DefectMap;
use rayon::prelude::*;

use crate::backend::{Backend, GpuNotice};
use crate::defects::DefectCache;
use crate::error::{EngineError, FrameError, FrameFailure};
use crate::export_settings::ExportSettings;
use crate::file_name::{FileNameValues, unique_names};
use crate::frame_cache::FrameCache;
use crate::params::frame_curve;
use crate::pipeline::{
    DefectScan, FrameStats, PREVIEW_SPACE, Pipeline, Process, RenderSize, Rendered, convert,
    crop_frame, frame_at, frame_negative, frame_stats, load_flat_field, orient_frame,
    reference_exposure,
};
use crate::thumbnail_cache::ThumbnailCache;
use crate::view::FrameView;

/// Long side of the frame copies that the analysis keeps for the roll
/// statistics. Enough for stable percentiles, and small enough to keep all
/// frames of a roll in memory.
const ANALYSIS_LONG_SIDE: usize = 1600;

/// Largest density difference per channel between the film base of the
/// film base area and the detected rebate color that is not reported.
const BASE_DIFFERENCE_LIMIT: f32 = 0.03;

/// Largest number of frames for the color shift. The shift is stable in a
/// roll, so more frames take time and do not change the median much.
const MAX_SHIFT_FRAMES: usize = 8;

/// Settings of the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineOptions {
    /// Largest number of frames that are decoded at the same time. Each
    /// full-size frame can need about 0.7 GB while it is decoded, so this
    /// value limits the peak memory. Values below 1 count as 1.
    pub max_parallel_frames: usize,
    /// Detect the rotation and the crop of each frame in the analysis.
    /// Without it, the frames use the manual roll crop or the full scan.
    pub detect_frames: bool,
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            max_parallel_frames: 4,
            detect_frames: true,
        }
    }
}

/// Step of a roll operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Decode the scans (analysis).
    Decode,
    /// Detect the rotation and the crop of the frames.
    Detect,
    /// Collect the density statistics of the roll (analysis).
    Statistics,
    /// Render the thumbnails of the frames (analysis).
    Thumbnails,
    /// Write the output files.
    Export,
    /// Detect the dust, hairs and scratches of one frame before its render
    /// (about 2 s at 24 MP).
    Defects,
}

/// Progress of a roll operation: `done` of `total` frames of `step` are
/// complete.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub step: Step,
    pub done: usize,
    pub total: usize,
}

/// Result of an analysis that was not stopped by a roll error.
#[derive(Debug, Default)]
pub struct Analysis {
    /// Frames that failed. They do not count in the roll parameters.
    pub failures: Vec<FrameFailure>,
    /// Thumbnail of each frame that did not fail, with its index in the
    /// roll: the final image (encoded output values in 0.0–1.0). Empty if
    /// the analysis made no thumbnails.
    pub thumbnails: Vec<(usize, LinearImage)>,
}

/// What an export writes and where.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportJob {
    pub settings: ExportSettings,
    /// Output folder. It is created if it does not exist.
    pub folder: PathBuf,
    /// Name of the roll for the `{roll}` placeholder of the file names.
    pub roll_name: String,
}

/// Result of an export that was not stopped by a roll error.
#[derive(Debug, Default)]
pub struct ExportReport {
    /// Files written, in the order of the requested frames.
    pub written: Vec<PathBuf>,
    /// Frames that failed. The other frames are exported.
    pub failures: Vec<FrameFailure>,
    /// Why the GPU failed, if the CPU made a step of an exported frame.
    pub gpu_notice: Option<GpuNotice>,
    /// `true` if the cancel flag stopped the export before all frames.
    pub cancelled: bool,
}

/// A decoded flat field and the path of its photo.
type CachedFlatField = (PathBuf, Arc<FlatField>);

/// Runs the roll operations. The command line and the app share it, so
/// both give the same result.
#[derive(Clone, Debug, Default)]
pub struct Engine {
    options: EngineOptions,
    /// The last flat field, by the path of its photo. A viewer renders many
    /// frames, and the decode of the photo takes as long as a frame.
    flat_cache: Arc<Mutex<Option<CachedFlatField>>>,
    /// The last detected defect masks, shared by all renders and exports.
    defect_cache: Arc<DefectCache>,
    /// The conversion input of the frame on screen, for a fast render after
    /// a change of a conversion setting.
    frame_cache: Arc<FrameCache>,
    /// The conversion inputs of the thumbnails, for a fast render after a
    /// change of a conversion setting.
    thumbnail_cache: ThumbnailCache,
    /// Where the pixel work runs. The CPU by default.
    backend: Backend,
}

impl Engine {
    /// Makes an engine with the given settings, on the CPU.
    pub fn new(options: EngineOptions) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    /// The same engine on `backend`.
    #[must_use]
    pub fn with_backend(mut self, backend: Backend) -> Self {
        self.backend = backend;
        // The cache can hold GPU memory of the old backend.
        self.frame_cache = Arc::default();
        self
    }

    /// The same engine with the thumbnail inputs of `cache`. Give each open
    /// roll its own cache, and drop it when the roll closes.
    #[must_use]
    pub fn with_thumbnail_cache(self, cache: ThumbnailCache) -> Self {
        Self {
            thumbnail_cache: cache,
            ..self
        }
    }

    pub fn backend(&self) -> &Backend {
        &self.backend
    }

    /// Runs the defect detection on the frame at `frame_index` of an
    /// analyzed roll with `settings`, at full resolution inside its crop,
    /// and writes the debug images of the detector to `folder`. The frame
    /// settings and the cache are not used.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if the index is out of
    /// range, if the frame or the flat field cannot be used, or if the
    /// images cannot be written.
    pub fn write_defect_debug_images(
        &self,
        roll: &Roll,
        frame_index: usize,
        settings: &DefectSettings,
        folder: &Path,
    ) -> Result<DefectMap, EngineError> {
        let pipeline = self.pipeline(roll)?;
        let frame = pipeline.frame(frame_index)?;
        Ok(pipeline.write_defect_debug_images(frame, settings, folder)?)
    }

    /// The input of the defect detection of the frame at `frame_index`:
    /// its full-resolution crop with the film base and the film axis.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if the index is out of
    /// range, or if the frame or the flat field cannot be used.
    pub fn defect_scan(&self, roll: &Roll, frame_index: usize) -> Result<DefectScan, EngineError> {
        let pipeline = self.pipeline(roll)?;
        let frame = pipeline.frame(frame_index)?;
        Ok(pipeline.defect_scan(frame)?)
    }

    /// The conversion of `roll` with its flat field and the defect cache.
    fn pipeline<'a>(&'a self, roll: &'a Roll) -> Result<Pipeline<'a>, EngineError> {
        Pipeline::new(
            roll,
            self.flat_field(roll)?,
            &self.defect_cache,
            &self.backend,
        )
    }

    /// The flat field of `roll`, if it has one: from the cache if the
    /// photo path is the same, else decoded and kept.
    fn flat_field(&self, roll: &Roll) -> Result<Option<Arc<FlatField>>, EngineError> {
        let Some(path) = &roll.flat_field else {
            return Ok(None);
        };
        // The lock stays held during the decode, so parallel renders
        // decode the photo only once. A panic during the decode leaves
        // the cache as it was, so a poisoned lock is safe to use.
        let mut cache = self
            .flat_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some((cached, flat)) = cache.as_ref()
            && cached == path
        {
            return Ok(Some(Arc::clone(flat)));
        }
        let flat = Arc::new(load_flat_field(path)?);
        *cache = Some((path.clone(), Arc::clone(&flat)));
        Ok(Some(flat))
    }

    /// Finds the roll parameters: decodes all frames, applies the flat
    /// field, detects the rotation and the crop of each frame, estimates the
    /// film base and the density end points inside the crops (of the roll
    /// and of each frame), and stores the results in the roll (`negative`, the
    /// frame geometry and end points, and the roll medians of the detection).
    ///
    /// The film base comes from the film base area of the roll if it has
    /// one, else from the detected rebate color, else from a high percentile
    /// of each frame. Frames that cannot be used do not count; they are
    /// returned. The settings of `roll` stay as they are.
    ///
    /// With `thumbnail_long_side`, the analysis also renders a thumbnail of
    /// each frame from its analysis copy, so the scans are not decoded again.
    ///
    /// The analysis checks `cancel` before each frame and between the steps.
    /// After a cancel, the frame geometry of `roll` can be new, but
    /// `negative` stays as it was.
    ///
    /// A B&W roll gets a gray film base and gray end points of the gray
    /// value of its `bw_source`.
    ///
    /// A slide roll has no film base: the same sample (the dark border of
    /// the detection, the film base area, or a low percentile) is its black
    /// point, and its end points are the black point and a high percentile
    /// of `log10` of the values.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll has no frames, if the flat field
    /// cannot be used, if all frames fail, if the statistics fail, or if
    /// `cancel` is set.
    pub fn analyze(
        &self,
        roll: &mut Roll,
        thumbnail_long_side: Option<usize>,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
    ) -> Result<Analysis, EngineError> {
        if roll.frames.is_empty() {
            return Err(EngineError::NoFrames);
        }
        let flat = self.flat_field(roll)?;
        let process = Process::of(roll);
        let indices: Vec<usize> = (0..roll.frames.len()).collect();
        let shared: &Roll = roll;
        let results = FrameQueue {
            max_parallel: self.options.max_parallel_frames,
            step: Step::Decode,
            indices: &indices,
            progress: &progress,
            cancel,
        }
        .run(|index| {
            frame_stats(
                shared.film_base_rect,
                flat.as_deref(),
                &shared.frames[index],
                ANALYSIS_LONG_SIDE,
                process,
            )
            .map(|stats| (index, stats))
        });
        check_cancel(cancel)?;
        let (mut stats, failures) = split_failures(results);
        if stats.is_empty() {
            return Err(EngineError::AllFramesFailed(failures));
        }
        roll.metadata.scanning_device = stats
            .iter()
            .find_map(|(_, frame)| frame.scanning_device.clone());
        let reference_exposure = reference_exposure(stats.iter().map(|(_, frame)| frame.exposure));
        for (_, frame) in &mut stats {
            frame.normalize_exposure(reference_exposure);
        }

        let detection = self
            .options
            .detect_frames
            .then(|| detect_proxies(roll, &stats, &progress));
        check_cancel(cancel)?;
        for (index, frame) in roll.frames.iter_mut().enumerate() {
            frame.geometry = detection
                .as_ref()
                .and_then(|detection| detection.frames.get(index).cloned().flatten());
            frame.reviewed = false;
        }
        roll.detect_medians = detection.as_ref().and_then(|detection| detection.medians);

        let camera_to_xyz = stats[0].1.camera_to_xyz;
        let rebate = detection
            .and_then(|d| d.film_base)
            .map(|rgb| process.usable_sample(rgb));
        let mut film_base = roll_film_base(roll, &stats, rebate)?;
        if let Process::Gray(source) = process {
            film_base = source.gray_base(film_base, camera_to_xyz)?;
        }
        let total = stats.len();
        let mut histogram = DensityHistogram::default();
        let mut crops = Vec::with_capacity(total);
        let mut frame_points = vec![None; roll.frames.len()];
        for (done, (index, frame)) in stats.into_iter().enumerate() {
            check_cancel(cancel)?;
            let cropped = crop_frame(roll, &roll.frames[index], frame.proxy);
            let densities = process.end_point_values(&cropped, &film_base, frame.camera_to_xyz);
            histogram.add(&densities);
            // shortcut: the frame end points are not measured again after a
            // crop edit; measure them on the new crop if the edges matter.
            let mut own = DensityHistogram::default();
            own.add(&densities);
            frame_points[index] = process
                .end_points(&film_base, &own, roll.end_point_percentiles)
                .ok();
            crops.push((index, cropped, frame.camera_to_xyz));
            progress(Progress {
                step: Step::Statistics,
                done: done + 1,
                total,
            });
        }
        let end_points = process.end_points(&film_base, &histogram, roll.end_point_percentiles)?;
        let params = NegativeParams {
            film_base,
            end_points,
            reference_exposure,
        };
        // The last cancel point: the frame end points and `negative` change together.
        check_cancel(cancel)?;
        for (frame, points) in roll.frames.iter_mut().zip(frame_points) {
            frame.auto_end_points = points;
        }
        let thumbnails = match thumbnail_long_side {
            Some(long_side) => render_thumbnails(roll, &params, crops, long_side, &progress),
            None => Vec::new(),
        };
        tracing::info!(
            frames = indices.len() - failures.len(),
            failed = failures.len(),
            ?film_base,
            ?end_points,
            ?reference_exposure,
            "roll analyzed"
        );
        roll.negative = Some(params);
        Ok(Analysis {
            failures,
            thumbnails,
        })
    }

    /// Converts one frame of an analyzed roll to the final image (encoded
    /// output values in 0.0–1.0) at the requested size.
    ///
    /// A frame with its defect detection on needs the detected mask. If the
    /// cache does not have it, `progress` gets [`Step::Defects`] with 0 of 1
    /// before the detection (or the wait for another render that detects
    /// it), and 1 of 1 after it.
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
        progress: impl Fn(Progress),
    ) -> Result<Rendered, EngineError> {
        let pipeline = self.pipeline(roll)?;
        Ok(pipeline.develop(pipeline.frame(frame_index)?, size, None, &progress, None)?)
    }

    /// Same as [`Engine::render`], and also gives the density histogram of
    /// the rendered frame (inside its crop, at the rendered size, at most
    /// 1600 pixels on the long side). The densities use the film base of the
    /// conversion, so they have the same scale as the end points.
    ///
    /// This is the render of a viewer: the engine keeps the input of the
    /// conversion of the last frame (one per size, freed when another frame
    /// renders). The next render of the same frame and size, after a change
    /// of only conversion settings, runs only the conversion. On the GPU
    /// backend the kept input stays in GPU memory.
    ///
    /// # Errors
    ///
    /// The same as [`Engine::render`].
    pub fn render_with_histogram(
        &self,
        roll: &Roll,
        frame_index: usize,
        size: RenderSize,
        progress: impl Fn(Progress),
    ) -> Result<(Rendered, DensityHistogram), EngineError> {
        let pipeline = self.pipeline(roll)?;
        let mut histogram = DensityHistogram::default();
        let rendered = pipeline.develop(
            pipeline.frame(frame_index)?,
            size,
            Some(&mut histogram),
            &progress,
            Some(&self.frame_cache),
        )?;
        Ok((rendered, histogram))
    }

    /// The frame on screen for a viewer that converts it on its own GPU
    /// device (the frame view on the window GPU): the conversion input of
    /// [`Engine::render_with_histogram`], kept in the same cache, its
    /// conversion, and the density histogram, but no conversion of the
    /// whole image. The input stays only in CPU memory: the viewer has its
    /// own copy on its device.
    ///
    /// # Errors
    ///
    /// The same as [`Engine::render`].
    pub fn view(
        &self,
        roll: &Roll,
        frame_index: usize,
        size: RenderSize,
        progress: impl Fn(Progress),
    ) -> Result<(FrameView, DensityHistogram), EngineError> {
        let pipeline = self.pipeline(roll)?;
        let mut histogram = DensityHistogram::default();
        let view = pipeline.view(
            pipeline.frame(frame_index)?,
            size,
            Some(&mut histogram),
            &progress,
            &self.frame_cache,
        )?;
        Ok((view, histogram))
    }

    /// Renders the thumbnails of the frames at `frames` (indices in the
    /// roll) of an analyzed roll, with `long_side` pixels on the long side,
    /// in parallel. They are the same images as [`Engine::render`] gives, but
    /// without the fringe removal: a fringe is not visible at this size, and
    /// its removal needs two to four times as long.
    ///
    /// The engine keeps the input of the conversion of each frame, up to a
    /// memory limit. The next render after a change of only conversion
    /// settings then decodes no scan. A scan file that changed on disk is not
    /// read again.
    ///
    /// `on_frame` gets the index and the result of each frame as soon as
    /// it is ready, so in no fixed order. A frame that fails does not stop
    /// the other frames. At most `max_parallel_frames` frames decode at the
    /// same time, and a frame does not start after `cancel` is set.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if the flat field
    /// cannot be used, or if `cancel` stopped the work before all frames.
    pub fn render_thumbnails(
        &self,
        roll: &Roll,
        frames: &[usize],
        long_side: usize,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
        on_frame: impl Fn(usize, Result<LinearImage, EngineError>) + Sync,
    ) -> Result<(), EngineError> {
        let roll = Roll {
            fringe_removal: None,
            ..roll.clone()
        };
        let pipeline = self.pipeline(&roll)?;
        let inputs = &self.thumbnail_cache.0;
        let results = FrameQueue {
            max_parallel: self.options.max_parallel_frames,
            step: Step::Thumbnails,
            indices: frames,
            progress: &progress,
            cancel,
        }
        .run(|index| {
            on_frame(index, pipeline.thumbnail(index, long_side, inputs));
        });
        if results.len() < frames.len() {
            return Err(EngineError::Cancelled);
        }
        Ok(())
    }

    /// Gives the negative of one frame as the analysis sees it: the full
    /// scan after the flat field, not cropped and not converted (linear
    /// camera RGB). The roll does not have to be analyzed.
    ///
    /// # Errors
    ///
    /// Returns an error if the index is out of range, or if the frame or the
    /// flat field cannot be used.
    pub fn render_negative(
        &self,
        roll: &Roll,
        frame_index: usize,
        size: RenderSize,
    ) -> Result<Rendered, EngineError> {
        let frame = frame_at(roll, frame_index)?;
        let flat = self.flat_field(roll)?;
        let decoded = inverso_io::decode(&frame.source).map_err(FrameError::from)?;
        // The flat field is smooth, so it is applied after the downscale.
        let mut rendered = Rendered::new(decoded.camera_image.image, size);
        if let Some(flat) = flat {
            rendered.image = flat.apply(&rendered.image).map_err(FrameError::from)?;
        }
        Ok(rendered)
    }

    /// Measures the film base in `rect` (normalized scan coordinates) of
    /// one frame, as the analysis measures it: the median of the area on the
    /// flat-fielded analysis copy, scaled to the reference exposure of the
    /// roll.
    ///
    /// # Errors
    ///
    /// Returns an error if the index is out of range, if the frame or the
    /// flat field cannot be used, or if the area gives no positive film base.
    pub fn sample_film_base(
        &self,
        roll: &Roll,
        frame_index: usize,
        rect: NormRect,
    ) -> Result<FilmBase, EngineError> {
        let frame = frame_at(roll, frame_index)?;
        let flat = self.flat_field(roll)?;
        let process = Process::of(roll);
        let mut stats = frame_stats(
            Some(rect),
            flat.as_deref(),
            frame,
            ANALYSIS_LONG_SIDE,
            process,
        )?;
        stats.normalize_exposure(roll.negative.and_then(|params| params.reference_exposure));
        let base = FilmBase::from_frame_samples(&[stats.base_sample])?;
        Ok(match process {
            Process::Gray(source) => source.gray_base(base, stats.camera_to_xyz)?,
            Process::Color | Process::Slide => base,
        })
    }

    /// Measures the color shift of the scanning lens on at most 8 scans of
    /// `roll`. The roll does not have to be analyzed. The flat field is not
    /// used: it is smooth, so it does not move an edge.
    ///
    /// The result is zero if the scans give no reliable value. A frame that
    /// cannot be read does not count.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll has no frames, if all measured frames
    /// fail, or if `cancel` is set.
    pub fn measure_color_shift(
        &self,
        roll: &Roll,
        cancel: &AtomicBool,
    ) -> Result<ColorShift, EngineError> {
        if roll.frames.is_empty() {
            return Err(EngineError::NoFrames);
        }
        let indices = shift_frames(roll.frames.len());
        let results = FrameQueue {
            max_parallel: self.options.max_parallel_frames,
            step: Step::Decode,
            indices: &indices,
            progress: &|_| {},
            cancel,
        }
        .run(|index| {
            let decoded = inverso_io::decode(&roll.frames[index].source)?;
            Ok(measure_patch_shifts(&decoded.camera_image.image))
        });
        check_cancel(cancel)?;
        let (patches, failures) = split_failures(results);
        if patches.is_empty() {
            return Err(EngineError::AllFramesFailed(failures));
        }
        let statistics = ShiftStatistics::new(&patches.concat());
        let shift = statistics.color_shift();
        tracing::info!(
            frames = patches.len(),
            patches = statistics.patches,
            red = ?statistics.red,
            blue = ?statistics.blue,
            ?shift,
            "color shift measured"
        );
        Ok(shift)
    }

    /// Exports the frames at `frames` (indices in the roll) with the
    /// settings of `job`, in parallel, with the roll metadata in each file.
    ///
    /// The file names come from the template of the settings. A name that
    /// comes again gets `_2`, `_3`, and so on, in the order of `frames`. A
    /// frame that fails does not stop the other frames. The export checks
    /// `cancel` before each frame; frames that already started are
    /// completed.
    ///
    /// # Errors
    ///
    /// Returns an error if the roll is not analyzed, if an index is out of
    /// range, if the settings cannot make a file, if the output folder
    /// cannot be created, or if the flat field cannot be used.
    pub fn export(
        &self,
        roll: &Roll,
        frames: &[usize],
        job: &ExportJob,
        progress: impl Fn(Progress) + Sync,
        cancel: &AtomicBool,
    ) -> Result<ExportReport, EngineError> {
        let pipeline = self
            .pipeline(roll)?
            .with_output_space(job.settings.color_space);
        for &index in frames {
            pipeline.frame(index)?;
        }
        let options = job.settings.options(pipeline.gray_output());
        options.validate().map_err(EngineError::ExportSettings)?;
        fs::create_dir_all(&job.folder).map_err(|source| EngineError::OutputDir {
            path: job.folder.clone(),
            source,
        })?;
        let paths = export_paths(roll, frames, job, options.format.extension());
        let frame_export = FrameExport {
            pipeline: &pipeline,
            options,
            metadata: MetadataTemplate::new(&roll.metadata, roll.film, roll.format),
            long_side: job.settings.long_side.map(|side| side.get() as usize),
        };
        let results = FrameQueue {
            max_parallel: self.options.max_parallel_frames,
            step: Step::Export,
            indices: frames,
            progress: &progress,
            cancel,
        }
        .run(|index| {
            // The indices were checked above.
            frame_export.run(&roll.frames[index], &paths[&index])
        });
        let cancelled = results.len() < frames.len();
        let (exported, failures) = split_failures(results);
        let (written, notices): (Vec<PathBuf>, Vec<Option<GpuNotice>>) =
            exported.into_iter().unzip();
        Ok(ExportReport {
            written,
            failures,
            cancelled,
            gpu_notice: notices.into_iter().flatten().next(),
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
        format: FrameFormat,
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
                format,
                &DetectParams::default(),
                debug_dir,
                |done, total| {
                    progress(Progress {
                        step: Step::Detect,
                        done,
                        total,
                    });
                },
            )
        }))
    }
}

/// The frames of one step of a roll or a session, and how to run them.
pub(crate) struct FrameQueue<'a, P> {
    /// Largest number of frames at the same time, to limit the memory. The
    /// threads of the shared pool limit it too. Values below 1 count as 1.
    pub(crate) max_parallel: usize,
    pub(crate) step: Step,
    pub(crate) indices: &'a [usize],
    /// Gets the count of the finished frames after each frame.
    pub(crate) progress: &'a P,
    /// A frame does not start after this is set.
    pub(crate) cancel: &'a AtomicBool,
}

impl<P: Fn(Progress) + Sync> FrameQueue<'_, P> {
    /// Runs `work` for each frame index and returns the results in the
    /// order of the indices. When a frame ends, the next one starts at once.
    ///
    /// # Panics
    ///
    /// Panics with the panic of a frame, after the other frames end.
    pub(crate) fn run<T: Send>(&self, work: impl Fn(usize) -> T + Sync) -> Vec<(usize, T)> {
        let total = self.indices.len();
        let next = AtomicUsize::new(0);
        let done = AtomicUsize::new(0);
        let run_queue = || {
            let mut finished = Vec::new();
            while !self.cancel.load(Ordering::Relaxed) {
                let position = next.fetch_add(1, Ordering::Relaxed);
                let Some(&index) = self.indices.get(position) else {
                    break;
                };
                let result = work(index);
                let done = done.fetch_add(1, Ordering::Relaxed) + 1;
                (self.progress)(Progress {
                    step: self.step,
                    done,
                    total,
                });
                finished.push((position, (index, result)));
            }
            finished
        };
        let thread_count = self
            .max_parallel
            .max(1)
            .min(rayon::current_num_threads())
            .min(total);
        // Not threads of the shared pool: such a thread can start another frame
        // while it waits for the steps inside its own frame, which breaks the limit.
        let mut finished: Vec<(usize, (usize, T))> = thread::scope(|scope| {
            let threads: Vec<_> = (0..thread_count).map(|_| scope.spawn(run_queue)).collect();
            threads
                .into_iter()
                .flat_map(|thread| {
                    thread
                        .join()
                        .unwrap_or_else(|payload| panic::resume_unwind(payload))
                })
                .collect()
        });
        finished.sort_unstable_by_key(|(position, _)| *position);
        finished.into_iter().map(|(_, result)| result).collect()
    }
}

/// Indices of the frames that give the color shift of a roll with `count`
/// frames: at equal steps, with the first and the last frame.
fn shift_frames(count: usize) -> Vec<usize> {
    if count <= MAX_SHIFT_FRAMES {
        return (0..count).collect();
    }
    let steps = MAX_SHIFT_FRAMES - 1;
    (0..=steps)
        .map(|step| (step * (count - 1) + steps / 2) / steps)
        .collect()
}

/// Runs the roll detection on the analysis copies of the frames. A frame
/// without a copy (it failed) gets no geometry.
fn detect_proxies(
    roll: &Roll,
    stats: &[(usize, FrameStats)],
    progress: &(impl Fn(Progress) + Sync),
) -> RollDetection {
    let (polarity, format) = detection_kind(roll);
    inverso_detect::detect_roll(
        roll.frames.len(),
        |index| {
            stats
                .iter()
                .find(|(frame, _)| *frame == index)
                .map(|(_, frame)| frame.proxy.clone())
        },
        polarity,
        format,
        &roll.detect_params,
        None,
        |done, total| {
            progress(Progress {
                step: Step::Detect,
                done,
                total,
            });
        },
    )
}

/// Renders a thumbnail of each cropped analysis copy, in parallel.
fn render_thumbnails(
    roll: &Roll,
    params: &NegativeParams,
    crops: Vec<(usize, LinearImage, Matrix3)>,
    long_side: usize,
    progress: &(impl Fn(Progress) + Sync),
) -> Vec<(usize, LinearImage)> {
    let total = crops.len();
    let done = AtomicUsize::new(0);
    crops
        .into_par_iter()
        .map(|(index, image, camera_to_xyz)| {
            let small = downscale(&image, long_side);
            let frame = &roll.frames[index];
            let params = frame_negative(roll, frame, params, Some(&small));
            let curve = frame_curve(roll, frame).lut();
            let thumbnail = convert(
                &params,
                &curve,
                &small,
                camera_to_xyz,
                Process::of(roll),
                PREVIEW_SPACE,
            );
            let done = done.fetch_add(1, Ordering::Relaxed) + 1;
            progress(Progress {
                step: Step::Thumbnails,
                done,
                total,
            });
            (index, orient_frame(roll, frame, thumbnail))
        })
        .collect()
}

/// Returns [`EngineError::Cancelled`] if `cancel` is set.
pub(crate) fn check_cancel(cancel: &AtomicBool) -> Result<(), EngineError> {
    if cancel.load(Ordering::Relaxed) {
        Err(EngineError::Cancelled)
    } else {
        Ok(())
    }
}

/// Runs the roll detection of [`Engine::analyze`] on images that are already
/// decoded, and also returns the final masks of each frame. The polarity,
/// the format, and the parameters come from `roll`, as in the analysis.
///
/// `load` gives the flat-fielded linear image of the frame at an index in
/// `roll.frames`, or `None` for a frame that cannot be used. The test
/// dataset uses it, because its proxies are linear TIFF files without an
/// ICC profile that the file decoder would read as sRGB.
pub fn detect_images(
    roll: &Roll,
    load: impl Fn(usize) -> Option<LinearImage> + Sync,
) -> (RollDetection, Vec<Option<FrameMasks>>) {
    let (polarity, format) = detection_kind(roll);
    inverso_detect::detect_roll_with_masks(
        roll.frames.len(),
        load,
        polarity,
        format,
        &roll.detect_params,
        |_, _| {},
    )
}

/// Polarity and frame format of the detection for the film of the roll.
fn detection_kind(roll: &Roll) -> (Polarity, FrameFormat) {
    let polarity = match roll.film {
        FilmType::C41 | FilmType::Bw => Polarity::Negative,
        FilmType::E6 => Polarity::Slide,
    };
    (polarity, frame_format(roll.format))
}

/// Detection format of a roll format.
pub fn frame_format(format: FilmFormat) -> FrameFormat {
    match format {
        FilmFormat::Mm35 => FrameFormat::Mm35,
        FilmFormat::Mm645 => FrameFormat::Mm645,
        FilmFormat::Mm66 => FrameFormat::Mm66,
        FilmFormat::Mm67 => FrameFormat::Mm67,
        FilmFormat::Mm69 => FrameFormat::Mm69,
    }
}

/// Ratio of the long side to the short side of the image area of `format`.
pub fn format_aspect_ratio(format: FilmFormat) -> f32 {
    frame_format(format).aspect_ratio()
}

/// Film base of the roll: from the film base area, else from the detected
/// rebate color, else from a high percentile of each frame.
fn roll_film_base(
    roll: &Roll,
    stats: &[(usize, FrameStats)],
    rebate: Option<[f32; 3]>,
) -> Result<FilmBase, EngineError> {
    let samples: Vec<[f32; 3]> = stats.iter().map(|(_, frame)| frame.base_sample).collect();
    let rebate = rebate.map(FilmBase::try_new).transpose()?;
    if roll.film_base_rect.is_some() {
        let area = FilmBase::from_frame_samples(&samples)?;
        match rebate {
            Some(rebate) => log_base_difference(&area, &rebate),
            None => tracing::warn!(
                area = ?area.values(),
                "no frame gives a rebate color to compare with the film base area"
            ),
        }
        return Ok(area);
    }
    if let Some(rebate) = rebate {
        return Ok(rebate);
    }
    tracing::warn!(
        "no frame gives a rebate color: the film base (or slide black point) comes \
         from a percentile of each frame"
    );
    Ok(FilmBase::from_frame_samples(&samples)?)
}

/// Compares the film base of the film base area with the detected rebate
/// color, so a wrong area or a wrong rebate estimate becomes visible.
fn log_base_difference(area: &FilmBase, rebate: &FilmBase) {
    let difference: Vec<f32> = area
        .channels()
        .iter()
        .zip(rebate.channels())
        .map(|(a, r)| (a / r).log10())
        .collect();
    if difference.iter().any(|d| d.abs() > BASE_DIFFERENCE_LIMIT) {
        tracing::warn!(
            area = ?area.values(),
            rebate = ?rebate.values(),
            ?difference,
            "the film base area and the detected rebate color differ (density per channel)"
        );
    } else {
        tracing::info!(
            ?difference,
            "the film base area agrees with the detected rebate color"
        );
    }
}

/// The output file of each frame at `frames`, by index: the rendered
/// template with `extension` in `job.folder`, unique in the export.
fn export_paths(
    roll: &Roll,
    frames: &[usize],
    job: &ExportJob,
    extension: &str,
) -> HashMap<usize, PathBuf> {
    let names = frames
        .iter()
        .map(|&index| {
            let values = file_name_values(roll, &roll.frames[index], &job.roll_name);
            job.settings.template.render(&values)
        })
        .collect();
    frames
        .iter()
        .zip(unique_names(names))
        .map(|(&index, name)| (index, job.folder.join(format!("{name}.{extension}"))))
        .collect()
}

/// The values of the file name template for `frame` of `roll`, with
/// `roll_name` for `{roll}`.
pub fn file_name_values(roll: &Roll, frame: &Frame, roll_name: &str) -> FileNameValues {
    let metadata = &roll.metadata;
    let camera = [metadata.camera_make.trim(), metadata.camera_model.trim()];
    let camera = match camera {
        // A model that starts with the make keeps the make only one time.
        [make, model] if model.to_lowercase().starts_with(&make.to_lowercase()) => model.to_owned(),
        [make, model] => format!("{make} {model}").trim().to_owned(),
    };
    FileNameValues {
        roll: roll_name.to_owned(),
        number: frame.number,
        film: metadata.film_stock.trim().to_owned(),
        iso: metadata.iso.map(|iso| iso.get()),
        camera,
        date: metadata
            .capture_date
            .map(|date| date.to_string())
            .unwrap_or_default(),
        original: frame
            .source
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
    }
}

/// What the export of each frame shares.
struct FrameExport<'a> {
    pipeline: &'a Pipeline<'a>,
    options: ExportOptions,
    metadata: MetadataTemplate,
    /// Long side of the files, or `None` for the full size.
    long_side: Option<usize>,
}

impl FrameExport<'_> {
    /// Renders `frame` at full size, downscales it if necessary, and writes
    /// it to `path` with its metadata.
    fn run(&self, frame: &Frame, path: &Path) -> Result<(PathBuf, Option<GpuNotice>), FrameError> {
        // The export reports its progress per frame, not per detection.
        let Rendered {
            image, gpu_notice, ..
        } = self
            .pipeline
            .develop(frame, RenderSize::Full, None, &|_| {}, None)?;
        let image = match self.long_side {
            // `downscale` copies an image that is small enough; skip that copy.
            Some(long_side) if image.width().max(image.height()) > long_side => {
                downscale(&image, long_side)
            }
            _ => image,
        };
        // The file was read for the render just now, so this read is fast.
        let scan_date = inverso_io::read_source_info(&frame.source)?.capture_date;
        let metadata = self
            .metadata
            .frame(frame.number, scan_date.as_deref())
            .map_err(FrameError::Metadata)?;
        inverso_io::export(
            &image,
            &self.options,
            Some(&metadata),
            path,
            &self.pipeline.sources(frame),
        )?;
        Ok((path.to_owned(), gpu_notice))
    }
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// A lost signal fails the test after this time, so it does not hang.
    const SIGNAL_TIMEOUT: Duration = Duration::from_secs(30);

    /// Runs a [`FrameQueue`] without progress, in a pool of `threads` threads, so a
    /// test does not depend on the cores of the computer.
    fn run_in_pool<T: Send>(
        threads: usize,
        max_parallel: usize,
        indices: &[usize],
        cancel: &AtomicBool,
        work: impl Fn(usize) -> T + Sync,
    ) -> Vec<(usize, T)> {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        pool.install(|| {
            FrameQueue {
                max_parallel,
                step: Step::Decode,
                indices,
                progress: &|_| {},
                cancel,
            }
            .run(&work)
        })
    }

    /// The largest number of frames at the same time, for 64 frames that use
    /// `rayon` inside.
    fn most_frames_at_once(threads: usize, max_parallel: usize) -> usize {
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let indices: Vec<usize> = (0..64).collect();
        let results = run_in_pool(
            threads,
            max_parallel,
            &indices,
            &AtomicBool::new(false),
            |index| {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                most.fetch_max(now, Ordering::SeqCst);
                let sum: usize = (0..20_000_usize)
                    .into_par_iter()
                    .map(|value| std::hint::black_box(value ^ index))
                    .sum();
                running.fetch_sub(1, Ordering::SeqCst);
                sum
            },
        );
        assert_eq!(results.len(), indices.len());
        most.into_inner()
    }

    #[test]
    fn frames_that_use_rayon_stay_below_the_limit() {
        assert!(most_frames_at_once(4, 2) <= 2);
    }

    #[test]
    fn a_limit_of_zero_counts_as_one() {
        assert_eq!(most_frames_at_once(4, 0), 1);
    }

    #[test]
    fn a_small_thread_pool_lowers_the_limit() {
        assert_eq!(most_frames_at_once(1, 4), 1);
    }

    #[test]
    fn a_slow_frame_does_not_stop_the_others_or_change_the_order() {
        let indices = [7, 3, 9, 1, 5];
        let (sender, receiver) = mpsc::channel();
        let receiver = Mutex::new(receiver);
        let results = run_in_pool(2, 2, &indices, &AtomicBool::new(false), |index| {
            if index == indices[0] {
                let receiver = receiver.lock().unwrap();
                for _ in &indices[1..] {
                    receiver
                        .recv_timeout(SIGNAL_TIMEOUT)
                        .expect("the other frames end during the slow frame");
                }
            } else {
                sender.send(()).unwrap();
            }
            index * 10
        });
        assert_eq!(results, [(7, 70), (3, 30), (9, 90), (1, 10), (5, 50)]);
    }

    #[test]
    fn no_frame_starts_after_the_cancel() {
        let cancel = AtomicBool::new(false);
        let results = run_in_pool(1, 1, &[0, 1, 2, 3], &cancel, |index| {
            cancel.store(index == 1, Ordering::Relaxed);
        });
        assert_eq!(results, [(0, ()), (1, ())]);
    }

    #[test]
    fn progress_counts_each_finished_frame() {
        let seen = Mutex::new(Vec::new());
        let progress = |progress: Progress| seen.lock().unwrap().push(progress.done);
        let cancel = AtomicBool::new(false);
        FrameQueue {
            max_parallel: 2,
            step: Step::Decode,
            indices: &[4, 5, 6],
            progress: &progress,
            cancel: &cancel,
        }
        .run(|_| {});
        let mut seen = seen.into_inner().unwrap();
        // Two threads can report in another order than they count.
        seen.sort_unstable();
        assert_eq!(seen, [1, 2, 3]);
    }

    #[test]
    #[should_panic(expected = "frame 2 is broken")]
    fn a_panic_of_a_frame_reaches_the_caller() {
        run_in_pool(2, 2, &[0, 1, 2, 3], &AtomicBool::new(false), |index| {
            assert!(index != 2, "frame {index} is broken");
        });
    }

    #[test]
    fn shift_frames_have_equal_steps_and_both_ends() {
        assert_eq!(shift_frames(1), [0]);
        assert_eq!(shift_frames(8), [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(shift_frames(36), [0, 5, 10, 15, 20, 25, 30, 35]);
    }
}
