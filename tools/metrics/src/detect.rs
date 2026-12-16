//! `detect`: compares the engine detection with the reference annotations
//! and checks the targets of the frame detection.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use inverso_core::NormRect;
use inverso_engine::{ConfidenceFactors, DetectionFlag, FrameGeometry, FrameMasks};
use inverso_project::FilmFormat;
use inverso_testdata::{Annotations, FrameAnnotation, Process, read_json};
use serde::Serialize;

use crate::dataset::{DatasetRoll, load_rolls};
use crate::geometry::RotatedRect;

/// A frame is bad if its rotation error is above this value, in degrees.
const BAD_ROTATION_ERROR_DEG: f64 = 0.3;
/// A frame is bad if its crop IoU is below this value.
const BAD_IOU: f64 = 0.95;
/// Rebate pixels count only if they are more than this distance (proxy
/// pixels) outside the reference crop. Where the image touches the holder,
/// the blurred transition has the film base density, and a hand crop there
/// is accurate to a few pixels only.
const REBATE_TOLERANCE_PX: f64 = 5.0;

/// Targets of the frame detection.
const ROTATION_ERROR_MEDIAN_BELOW_DEG: f64 = 0.1;
const ROTATION_ERROR_P95_BELOW_DEG: f64 = 0.3;
const IOU_MEDIAN_ABOVE: f64 = 0.97;
const HOLDER_FRAMES_AT_MOST: f64 = 0.0;
const REBATE_FRAMES_BELOW: f64 = 0.02;
const FALSE_BADGES_BELOW: f64 = 0.10;
const MISSED_BAD_FRAMES_BELOW: f64 = 0.02;

/// Frames (`<roll-id>/<frame>`) whose reference geometry is a guess, because
/// the user could not see the frame edges (for example an almost black
/// frame). The table shows them, but the targets do not count them.
const UNRELIABLE_REFERENCES: &[&str] = &["c41-35mm-portra160-01/07"];

/// Film types of the summaries, in the print order.
const FILM_TYPES: [Process; 3] = [Process::C41, Process::BlackAndWhite, Process::E6];

/// Frames whose reference crop the user cut smaller on purpose (an irregular
/// frame edge). The rebate count skips them, because there it measures the
/// cut of the user and not the detection. All other metrics count them.
const CUT_ON_PURPOSE: &[&str] = &["c41-35mm-portra160-01/01", "c41-35mm-portra160-01/09"];

/// Result of one frame.
#[derive(Clone, Debug, Serialize)]
pub struct FrameResult {
    pub roll: String,
    pub film: Process,
    pub format: FilmFormat,
    pub frame: String,
    pub rotation_error_deg: f64,
    pub angle_deg: f32,
    pub reference_angle_deg: f32,
    /// IoU of the reference crop and the detected crop without the inner
    /// margin: it measures the edges that the detection found. The margin is
    /// a fixed choice of the parameters, so it does not count.
    pub iou: f64,
    /// Holder mask pixels of the detection inside the detected crop.
    pub holder_pixels: usize,
    /// Rebate mask pixels of the detection inside the detected crop and more
    /// than the tolerance outside the reference crop: the crop goes past the
    /// image edge. The
    /// rebate mask can also mark thin image areas that have the film base
    /// density, so the pixels inside the reference do not count.
    pub rebate_pixels: usize,
    pub confidence: f32,
    pub confidence_factors: ConfidenceFactors,
    pub flags: Vec<DetectionFlag>,
    /// The UI shows the "Check" badge.
    pub check: bool,
    /// The detection is wrong: rotation error or IoU outside the limits.
    pub bad: bool,
    /// `false` if the reference is a guess. Then the targets skip the frame.
    pub reliable_reference: bool,
    /// `false` if the reference is cut smaller on purpose. Then the rebate
    /// target skips the frame.
    pub rebate_counted: bool,
}

/// How a metric value must compare with its limit.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Comparison {
    Below,
    Above,
    AtMost,
}

/// One metric of the summary and its target.
#[derive(Debug, Serialize)]
pub struct Metric {
    pub name: &'static str,
    pub value: f64,
    pub comparison: Comparison,
    pub limit: f64,
    pub passed: bool,
}

impl Metric {
    fn new(name: &'static str, value: f64, comparison: Comparison, limit: f64) -> Self {
        let passed = match comparison {
            Comparison::Below => value < limit,
            Comparison::Above => value > limit,
            Comparison::AtMost => value <= limit,
        };
        Self {
            name,
            value,
            comparison,
            limit,
            passed,
        }
    }
}

/// The summary of the frames of one film type.
#[derive(Debug, Serialize)]
pub struct FilmSummary {
    pub film: Process,
    pub metrics: Vec<Metric>,
}

/// The summary of the frames of one film format.
#[derive(Debug, Serialize)]
pub struct FormatSummary {
    pub format: FilmFormat,
    pub metrics: Vec<Metric>,
}

/// The JSON report.
#[derive(Debug, Serialize)]
pub struct Report {
    pub frames: Vec<FrameResult>,
    pub metrics: Vec<Metric>,
    pub by_film: Vec<FilmSummary>,
    pub by_format: Vec<FormatSummary>,
    pub passed: bool,
}

/// Runs the detection on all rolls, prints the tables, and writes the JSON
/// report to `report_path`. Returns `true` if all targets pass.
///
/// # Errors
///
/// Returns an error if a roll, its annotations, or a proxy cannot be used,
/// or if the report cannot be written.
pub fn run(rolls_dirs: &[PathBuf], report_path: &Path) -> anyhow::Result<bool> {
    let mut frames = Vec::new();
    for roll in load_rolls(rolls_dirs)? {
        let results = measure_roll(&roll).with_context(|| format!("roll {}", roll.id))?;
        print_roll(&roll.id, &results);
        frames.extend(results);
    }
    let metrics = summary(&frames);
    print_summary("all film types", &metrics, &frames);
    let by_film = film_summaries(&frames);
    let by_format = format_summaries(&frames);
    let passed = metrics
        .iter()
        .chain(by_film.iter().flat_map(|film| &film.metrics))
        .chain(by_format.iter().flat_map(|format| &format.metrics))
        .all(|metric| metric.passed);
    let report = Report {
        frames,
        metrics,
        by_film,
        by_format,
        passed,
    };
    write_report(report_path, &report)?;
    println!("report: {}", report_path.display());
    Ok(passed)
}

fn measure_roll(roll: &DatasetRoll) -> anyhow::Result<Vec<FrameResult>> {
    let annotations: Annotations = read_json(&roll.annotations_path())?;
    let references: BTreeMap<&str, &FrameAnnotation> = annotations
        .frames
        .iter()
        .map(|annotation| (annotation.frame.as_str(), annotation))
        .collect();
    let (detection, masks) = roll.detect()?;
    let project = roll.project_roll()?;
    let params = project.detect_params;

    (0..roll.proxies.len())
        .map(|index| {
            let name = roll.frame_name(index);
            let reference = references
                .get(name.as_str())
                .with_context(|| format!("frame {name} has no annotation"))?;
            let (Some(geometry), Some(masks)) = (&detection.frames[index], &masks[index]) else {
                bail!("frame {name}: the detection gave no result");
            };
            let mut result = measure_frame(reference, geometry, masks, params.inner_margin);
            result.roll.clone_from(&roll.id);
            result.film = roll.info.process;
            result.format = project.format;
            result.check = geometry.needs_check();
            result.bad = result.rotation_error_deg > BAD_ROTATION_ERROR_DEG || result.iou < BAD_IOU;
            let key = format!("{}/{name}", roll.id);
            result.reliable_reference = !UNRELIABLE_REFERENCES.contains(&key.as_str());
            result.rebate_counted = !CUT_ON_PURPOSE.contains(&key.as_str());
            Ok(result)
        })
        .collect()
}

/// Compares one detected frame with its reference. The masks give the
/// pixel size, because the overlap depends on the image aspect ratio.
/// The roll fields and the badge fields are set by the caller.
fn measure_frame(
    reference: &FrameAnnotation,
    geometry: &FrameGeometry,
    masks: &FrameMasks,
    inner_margin: f32,
) -> FrameResult {
    let (width, height) = (masks.holder.width(), masks.holder.height());
    let crop = reference.crop;
    let reference_rect = RotatedRect::from_normalized(
        [crop.x, crop.y, crop.width, crop.height],
        reference.rotation_deg,
        width,
        height,
    );
    let crop = geometry.crop;
    let detected_rect = RotatedRect::from_normalized(
        [crop.x, crop.y, crop.width, crop.height],
        geometry.angle_deg,
        width,
        height,
    );
    let image_area = RotatedRect::from_normalized(
        without_margin(geometry.crop, inner_margin),
        geometry.angle_deg,
        width,
        height,
    );
    FrameResult {
        roll: String::new(),
        film: Process::C41,
        format: FilmFormat::Mm35,
        frame: reference.frame.clone(),
        rotation_error_deg: f64::from((geometry.angle_deg - reference.rotation_deg).abs()),
        angle_deg: geometry.angle_deg,
        reference_angle_deg: reference.rotation_deg,
        iou: reference_rect.iou(&image_area),
        holder_pixels: detected_rect.count_marked(&masks.holder, None),
        rebate_pixels: detected_rect.count_marked(
            &masks.rebate,
            Some(&reference_rect.grown(REBATE_TOLERANCE_PX)),
        ),
        confidence: geometry.confidence,
        confidence_factors: geometry.confidence_factors,
        flags: geometry.flags.clone(),
        check: false,
        bad: false,
        reliable_reference: true,
        rebate_counted: true,
    }
}

/// Undoes the inner margin of a detected crop: the detection shrinks each
/// side by `margin` times the crop size, around the same center. The `quad`
/// of the detection is not used, because the roll consensus corrects only
/// the crop.
fn without_margin(crop: NormRect, margin: f32) -> [f32; 4] {
    let scale = 1.0 / (1.0 - 2.0 * margin);
    let (width, height) = (crop.width * scale, crop.height * scale);
    [
        crop.x + (crop.width - width) / 2.0,
        crop.y + (crop.height - height) / 2.0,
        width,
        height,
    ]
}

/// Calculates the metrics of design 11.2 on the frames with a reliable
/// reference. The false badge rate counts the good frames, the missed rate
/// counts the bad frames (0 if there is no bad frame).
fn summary(frames: &[FrameResult]) -> Vec<Metric> {
    let frames: Vec<&FrameResult> = frames.iter().filter(|f| f.reliable_reference).collect();
    let mut rotation: Vec<f64> = frames.iter().map(|f| f.rotation_error_deg).collect();
    let mut iou: Vec<f64> = frames.iter().map(|f| f.iou).collect();
    let share = |count: usize, total: usize| {
        if total == 0 {
            0.0
        } else {
            count as f64 / total as f64
        }
    };
    let count = |test: &dyn Fn(&FrameResult) -> bool| frames.iter().filter(|f| test(f)).count();
    let bad = count(&|f| f.bad);
    let good = frames.len() - bad;

    vec![
        Metric::new(
            "rotation error median (deg)",
            percentile(&mut rotation, 0.5),
            Comparison::Below,
            ROTATION_ERROR_MEDIAN_BELOW_DEG,
        ),
        Metric::new(
            "rotation error p95 (deg)",
            percentile(&mut rotation, 0.95),
            Comparison::Below,
            ROTATION_ERROR_P95_BELOW_DEG,
        ),
        Metric::new(
            "crop IoU median",
            percentile(&mut iou, 0.5),
            Comparison::Above,
            IOU_MEDIAN_ABOVE,
        ),
        Metric::new(
            "frames with holder pixels",
            share(count(&|f| f.holder_pixels > 0), frames.len()),
            Comparison::AtMost,
            HOLDER_FRAMES_AT_MOST,
        ),
        Metric::new(
            "frames with rebate pixels",
            share(
                count(&|f| f.rebate_counted && f.rebate_pixels > 0),
                count(&|f| f.rebate_counted),
            ),
            Comparison::Below,
            REBATE_FRAMES_BELOW,
        ),
        Metric::new(
            "false Check badges (of good frames)",
            share(count(&|f| f.check && !f.bad), good),
            Comparison::Below,
            FALSE_BADGES_BELOW,
        ),
        Metric::new(
            "missed bad frames (of bad frames)",
            share(count(&|f| f.bad && !f.check), bad),
            Comparison::Below,
            MISSED_BAD_FRAMES_BELOW,
        ),
    ]
}

/// One summary per film type of `frames`, printed. The targets apply to
/// each film type, so a small roll set cannot hide behind a large one.
fn film_summaries(frames: &[FrameResult]) -> Vec<FilmSummary> {
    grouped_summaries(
        frames,
        FILM_TYPES,
        |f| f.film,
        |film| film_name(film).to_owned(),
    )
    .into_iter()
    .map(|(film, metrics)| FilmSummary { film, metrics })
    .collect()
}

/// One summary per film format of `frames`, printed. As for the film
/// types, the targets apply to each format.
fn format_summaries(frames: &[FrameResult]) -> Vec<FormatSummary> {
    grouped_summaries(
        frames,
        FilmFormat::ALL,
        |f| f.format,
        |format| format.to_string(),
    )
    .into_iter()
    .map(|(format, metrics)| FormatSummary { format, metrics })
    .collect()
}

/// The printed summary of the frames of each of `keys` that has frames.
fn grouped_summaries<K: Copy + PartialEq>(
    frames: &[FrameResult],
    keys: impl IntoIterator<Item = K>,
    key_of: impl Fn(&FrameResult) -> K,
    name: impl Fn(K) -> String,
) -> Vec<(K, Vec<Metric>)> {
    keys.into_iter()
        .filter_map(|key| {
            let group: Vec<FrameResult> = frames
                .iter()
                .filter(|f| key_of(f) == key)
                .cloned()
                .collect();
            if group.is_empty() {
                return None;
            }
            let metrics = summary(&group);
            print_summary(&name(key), &metrics, &group);
            Some((key, metrics))
        })
        .collect()
}

fn film_name(film: Process) -> &'static str {
    match film {
        Process::C41 => "C-41",
        Process::BlackAndWhite => "B&W",
        Process::E6 => "E-6",
    }
}

/// Nearest-rank percentile (`fraction` in 0–1). Sorts `values`. 0 if empty.
fn percentile(values: &mut [f64], fraction: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let rank = (fraction * values.len() as f64).ceil() as usize;
    values[rank.clamp(1, values.len()) - 1]
}

fn print_roll(id: &str, frames: &[FrameResult]) {
    println!("\n{id}");
    println!(
        "  {:<6} {:>9} {:>7} {:>7} {:>7} {:>6} {:>6} {:>4}",
        "frame", "rot err", "IoU", "holder", "rebate", "conf", "check", "bad"
    );
    for f in frames {
        let note = if !f.reliable_reference {
            "  (unreliable reference, not counted)"
        } else if !f.rebate_counted {
            "  (cut on purpose, rebate not counted)"
        } else {
            ""
        };
        println!(
            "  {:<6} {:>8.3}° {:>7.4} {:>7} {:>7} {:>6.2} {:>6} {:>4}{note}",
            f.frame,
            f.rotation_error_deg,
            f.iou,
            f.holder_pixels,
            f.rebate_pixels,
            f.confidence,
            yes_no(f.check),
            yes_no(f.bad),
        );
    }
}

fn print_summary(title: &str, metrics: &[Metric], frames: &[FrameResult]) {
    let counted = frames.iter().filter(|f| f.reliable_reference).count();
    println!("\nsummary, {title} ({counted} of {} frames)", frames.len());
    for metric in metrics {
        let sign = match metric.comparison {
            Comparison::Below => "<",
            Comparison::Above => ">",
            Comparison::AtMost => "<=",
        };
        println!(
            "  {:<38} {:>8.4}  target {sign} {:<6}  {}",
            metric.name,
            metric.value,
            metric.limit,
            if metric.passed { "ok" } else { "FAIL" }
        );
    }
}

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "-" }
}

fn write_report(path: &Path, report: &Report) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    let text = serde_json::to_string_pretty(report)?;
    std::fs::write(path, text + "\n").with_context(|| format!("cannot write {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(rotation_error_deg: f64, iou: f64, check: bool) -> FrameResult {
        FrameResult {
            roll: "roll".into(),
            film: Process::C41,
            format: FilmFormat::Mm35,
            frame: "01".into(),
            rotation_error_deg,
            angle_deg: 0.0,
            reference_angle_deg: 0.0,
            iou,
            holder_pixels: 0,
            rebate_pixels: 0,
            confidence: 1.0,
            confidence_factors: ConfidenceFactors {
                edge_strength: 1.0,
                edge_coverage: 1.0,
                aspect_ratio: 1.0,
                parallel_sides: 1.0,
                holder_limited: 1.0,
                weak_sides: 1.0,
            },
            flags: Vec::new(),
            check,
            bad: rotation_error_deg > BAD_ROTATION_ERROR_DEG || iou < BAD_IOU,
            reliable_reference: true,
            rebate_counted: true,
        }
    }

    fn value(metrics: &[Metric], name: &str) -> f64 {
        metrics.iter().find(|m| m.name == name).unwrap().value
    }

    #[test]
    fn without_margin_restores_the_crop_before_the_margin() {
        // A 0.5 × 0.4 crop at (0.2, 0.3) with a 1% margin on each side.
        let shrunk = NormRect {
            x: 0.2 + 0.005,
            y: 0.3 + 0.004,
            width: 0.49,
            height: 0.392,
        };
        let restored = without_margin(shrunk, 0.01);
        for (found, expected) in restored.iter().zip([0.2, 0.3, 0.5, 0.4]) {
            assert!((found - expected).abs() < 1e-6, "{restored:?}");
        }
    }

    #[test]
    fn percentile_uses_the_nearest_rank() {
        let mut values = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&mut values, 0.5), 3.0);
        assert_eq!(percentile(&mut values, 0.95), 5.0);
        assert_eq!(percentile(&mut [], 0.5), 0.0);
    }

    #[test]
    fn badge_rates_count_good_and_bad_frames_separately() {
        let frames = [
            frame(0.05, 0.99, false),
            frame(0.05, 0.99, true),
            frame(0.5, 0.99, true),
            frame(0.05, 0.90, false),
        ];
        let metrics = summary(&frames);
        assert_eq!(value(&metrics, "false Check badges (of good frames)"), 0.5);
        assert_eq!(value(&metrics, "missed bad frames (of bad frames)"), 0.5);
    }

    #[test]
    fn unreliable_references_do_not_count() {
        let mut guess = frame(5.0, 0.5, false);
        guess.reliable_reference = false;
        let metrics = summary(&[frame(0.05, 0.99, false), guess]);
        assert!(metrics.iter().all(|m| m.passed));
    }

    #[test]
    fn frames_cut_on_purpose_skip_only_the_rebate_count() {
        let mut cut = frame(0.5, 0.99, false);
        (cut.rebate_pixels, cut.rebate_counted) = (500, false);
        let metrics = summary(&[frame(0.05, 0.99, false), cut]);
        assert_eq!(value(&metrics, "frames with rebate pixels"), 0.0);
        assert_eq!(value(&metrics, "missed bad frames (of bad frames)"), 1.0);
    }

    #[test]
    fn metric_comparisons() {
        assert!(Metric::new("a", 0.0, Comparison::AtMost, 0.0).passed);
        assert!(!Metric::new("b", 0.1, Comparison::Below, 0.1).passed);
        assert!(Metric::new("c", 0.99, Comparison::Above, 0.98).passed);
    }

    #[test]
    fn summaries_split_the_frames_by_film_type() {
        let mut slide = frame(0.5, 0.9, false);
        slide.film = Process::E6;
        let summaries = film_summaries(&[frame(0.05, 0.99, false), slide]);

        let films: Vec<Process> = summaries.iter().map(|s| s.film).collect();
        assert_eq!(films, [Process::C41, Process::E6]);
        assert!(summaries[0].metrics.iter().all(|m| m.passed));
        assert_eq!(
            value(&summaries[1].metrics, "rotation error median (deg)"),
            0.5
        );
    }

    #[test]
    fn summaries_split_the_frames_by_format() {
        let mut square = frame(0.5, 0.9, false);
        square.format = FilmFormat::Mm66;
        let summaries = format_summaries(&[frame(0.05, 0.99, false), square]);

        let formats: Vec<FilmFormat> = summaries.iter().map(|s| s.format).collect();
        assert_eq!(formats, [FilmFormat::Mm35, FilmFormat::Mm66]);
        assert_eq!(
            value(&summaries[1].metrics, "rotation error median (deg)"),
            0.5
        );
    }
}
