//! Roll consensus and second pass: all frames of a roll share one scan setup.

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use inverso_core::image::CHANNELS;
use inverso_core::{LinearImage, NormRect};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::validate::crop_ratio;
use crate::{
    DebugRun, DetectParams, DetectionFlag, FrameFormat, FrameGeometry, FrameMasks, Mask, Polarity,
    Proxy, RollEstimates, Side, detect_proxy,
};

/// Smallest roll for the consensus. With fewer frames the median is not reliable.
const MIN_CONSENSUS_FRAMES: usize = 4;
/// Smallest outlier tolerance of the rotation, in degrees. The film is
/// advanced by hand, so the true rotation changes by up to about 1° between
/// frames of a roll: a smaller value replaces correct angles of weak frames.
const MIN_ROTATION_TOLERANCE: f32 = 1.5;
/// Smallest outlier tolerance of the crop size (normalized). The camera
/// fixes the frame size.
const MIN_SIZE_TOLERANCE: f32 = 0.02;
/// Smallest outlier tolerance of the crop center (normalized). The film is
/// advanced by hand, so a frame can sit a few percent higher or lower in the
/// holder than the roll median.
const MIN_POSITION_TOLERANCE: f32 = 0.04;
/// Number of frames of the local median: about one film strip of 6 frames.
const WINDOW_FRAMES: usize = 7;
/// Frames at or above this confidence give the roll film base and skip the
/// second pass.
const RELIABLE_CONFIDENCE: f32 = 0.8;

/// Consensus values of one frame: rotation, crop width, crop height, crop
/// center x, crop center y.
type Values = [f32; 5];
const MIN_TOLERANCES: Values = [
    MIN_ROTATION_TOLERANCE,
    MIN_SIZE_TOLERANCE,
    MIN_SIZE_TOLERANCE,
    MIN_POSITION_TOLERANCE,
    MIN_POSITION_TOLERANCE,
];

/// Median geometry of the whole roll. The consensus uses local medians for
/// the rotation and the position (see [`detect_roll`]).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollMedians {
    /// Median rotation, in degrees.
    pub angle_deg: f32,
    /// Crop with the median size and the median center.
    pub crop: NormRect,
    /// Median position of each side of the image area, in [`Side::ALL`]
    /// order: the distance from the scan border relative to the scan size
    /// across the side.
    pub edges: [f32; 4],
}

/// Detection result of a roll.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RollDetection {
    /// Geometry of each frame, in frame order. `None` if the loader gave no
    /// image for the frame.
    pub frames: Vec<Option<FrameGeometry>>,
    /// Roll medians. `None` if fewer than 4 frames have a geometry: then
    /// there is no consensus.
    pub medians: Option<RollMedians>,
    /// Median film base color (linear RGB) of the frames with a high
    /// confidence. `None` if no frame reaches this confidence.
    pub film_base: Option<[f32; CHANNELS]>,
    /// Format of the roll. For [`FrameFormat::Auto120`] it is the 120 format
    /// that most frames match, or `Auto120` if no frame has a measured
    /// aspect ratio. Else it is the given format.
    pub format: FrameFormat,
}

/// Median geometry of the frames near one frame.
#[derive(Clone, Copy, Debug)]
struct LocalMedians {
    /// Local rotation and crop center, roll crop size.
    values: Values,
    /// Local side positions, as in [`RollMedians::edges`].
    edges: [f32; 4],
}

/// First-pass result of one frame: the geometry and the data of the roll
/// estimates.
struct FirstPass {
    geometry: FrameGeometry,
    film_base: Option<[f32; CHANNELS]>,
    /// Holder mask, only if the holder is separated from the rebate.
    holder: Option<Mask>,
    /// All masks of the run, only if the caller asks for them.
    masks: Option<FrameMasks>,
    /// Aspect ratio of the crop; see [`measured_ratio`].
    ratio: Option<f32>,
}

/// Detects the rotation and the crop of all frames of a roll.
///
/// The scan setup is fixed for a roll, so the frame rectangle has the same
/// orientation on all frames. The orientation of the picture content is not
/// detected: the user sets it. The frame size is fixed by the camera, so the
/// consensus uses the roll median size. The film is advanced by hand in
/// strips, so the rotation and the position change a little between frames:
/// the consensus uses the median of the nearest frames in roll order (about
/// one strip) for them.
///
/// Steps: a first pass on all frames; the roll estimates (film base color,
/// holder mask, median geometry); a second pass with these estimates on the
/// frames with a low confidence; the consensus, which replaces the values
/// that are far from the median.
///
/// `load` gives the linear RGB scan of frame `index` (after the flat-field
/// correction), or `None` if the frame cannot be used. It is called again
/// for the second pass, so the proxies do not stay in memory. `progress`
/// gets (done, total) for each pass.
///
/// With `debug_dir`, each detection run writes four PNG images of its steps
/// to this folder: `<frame>-p<pass>-<step>.png`, with the 1-based frame
/// number. This needs the `debug-images` feature; without it a warning is
/// logged and nothing is written.
pub fn detect_roll(
    frame_count: usize,
    load: impl Fn(usize) -> Option<LinearImage> + Sync,
    polarity: Polarity,
    format: FrameFormat,
    params: &DetectParams,
    debug_dir: Option<&Path>,
    progress: impl Fn(usize, usize) + Sync,
) -> RollDetection {
    run_roll(
        frame_count,
        load,
        polarity,
        format,
        params,
        debug_dir,
        progress,
        false,
    )
    .0
}

/// Runs [`detect_roll`] and also returns the masks of each frame: the masks
/// of the detection run whose geometry the frame keeps (first or second
/// pass), in proxy pixels. `None` for a frame without a geometry. The masks
/// are in memory for all frames at once, so only the dataset metrics use it.
pub fn detect_roll_with_masks(
    frame_count: usize,
    load: impl Fn(usize) -> Option<LinearImage> + Sync,
    polarity: Polarity,
    format: FrameFormat,
    params: &DetectParams,
    progress: impl Fn(usize, usize) + Sync,
) -> (RollDetection, Vec<Option<FrameMasks>>) {
    run_roll(
        frame_count,
        load,
        polarity,
        format,
        params,
        None,
        progress,
        true,
    )
}

/// Body of [`detect_roll`]. With `keep_masks`, it also returns the masks of
/// each frame; else that list has only `None`.
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of detect_roll plus one switch"
)]
fn run_roll(
    frame_count: usize,
    load: impl Fn(usize) -> Option<LinearImage> + Sync,
    polarity: Polarity,
    format: FrameFormat,
    params: &DetectParams,
    debug_dir: Option<&Path>,
    progress: impl Fn(usize, usize) + Sync,
    keep_masks: bool,
) -> (RollDetection, Vec<Option<FrameMasks>>) {
    if cfg!(not(feature = "debug-images")) && debug_dir.is_some() {
        tracing::warn!("debug images need the `debug-images` feature: none are written");
    }
    let detect = |index: usize, pass: u8, format: FrameFormat, roll: RollEstimates<'_>| {
        let image = load(index)?;
        let proxy = Proxy::new(&image, params.proxy_long_side, params.blur_sigma);
        let debug = debug_dir.map(|dir| DebugRun { dir, index, pass });
        Some(detect_proxy(&proxy, polarity, format, params, roll, debug))
    };

    let all: Vec<usize> = (0..frame_count).collect();
    let first = run_parallel(&all, &progress, |index| {
        detect(index, 1, format, RollEstimates::default()).map(|(geometry, masks)| FirstPass {
            ratio: measured_ratio(&geometry, &masks),
            geometry,
            film_base: masks.film_base,
            holder: masks.holder_separated.then(|| masks.holder.clone()),
            masks: keep_masks.then_some(masks),
        })
    });
    let film_base = roll_film_base(&first);
    let holder = roll_holder(&first);
    let mut ratios: Vec<Option<f32>> = first
        .iter()
        .map(|pass| pass.as_ref().and_then(|pass| pass.ratio))
        .collect();
    let roll_format = roll_format(format, &ratios);
    let (mut frames, mut masks): (Vec<Option<FrameGeometry>>, Vec<Option<FrameMasks>>) = first
        .into_iter()
        .map(|pass| match pass {
            Some(pass) => (Some(pass.geometry), pass.masks),
            None => (None, None),
        })
        .unzip();

    let local = local_medians(&frames);
    let estimates = |index: usize| RollEstimates {
        film_base,
        holder: holder.as_ref(),
        crop: local[index].map(|local| crop_of(local.values)),
        edges: local[index].map(|local| expected_edges(local.edges, frames[index].as_ref())),
    };
    let retry: Vec<usize> = all
        .into_iter()
        .filter(|&index| {
            frames[index]
                .as_ref()
                .is_some_and(|geometry| geometry.confidence < RELIABLE_CONFIDENCE)
        })
        .collect();
    let second = run_parallel(&retry, &progress, |index| {
        detect(index, 2, roll_format, estimates(index)).map(|(geometry, frame_masks)| {
            let ratio = measured_ratio(&geometry, &frame_masks);
            (geometry, ratio, keep_masks.then_some(frame_masks))
        })
    });
    for (index, result) in retry.into_iter().zip(second) {
        // The roll estimates can also be wrong for a frame (for example an
        // exposure change of the film base): keep the better result.
        if let (Some(old), Some((new, ratio, new_masks))) = (&mut frames[index], result)
            && new.confidence > old.confidence
        {
            *old = new;
            ratios[index] = ratio;
            masks[index] = new_masks;
        }
    }
    if roll_format != format {
        flag_other_formats(&mut frames, &ratios, roll_format, params.aspect_tolerance);
    }

    let medians = apply_consensus(&mut frames, params.outlier_mad_factor);
    tracing::info!(frames = frame_count, ?film_base, ?medians, "roll detected");
    let detection = RollDetection {
        frames,
        medians,
        film_base,
        format: roll_format,
    };
    (detection, masks)
}

/// Aspect ratio (long side / short side, in pixels) of the crop of a frame.
/// `None` if a fallback set a side: then the ratio does not come from the
/// frame.
fn measured_ratio(geometry: &FrameGeometry, masks: &FrameMasks) -> Option<f32> {
    if !geometry.fallback_sides.is_empty() {
        return None;
    }
    let crop = geometry.crop;
    Some(crop_ratio(
        crop.width * masks.holder.width() as f32,
        crop.height * masks.holder.height() as f32,
    ))
}

/// The format of the roll: for [`FrameFormat::Auto120`] the 120 format that
/// most measured `ratios` match (the camera fixes it for the whole roll),
/// else `format`. It stays `Auto120` if no frame has a measured ratio.
fn roll_format(format: FrameFormat, ratios: &[Option<f32>]) -> FrameFormat {
    if format != FrameFormat::Auto120 {
        return format;
    }
    let votes = |candidate: &FrameFormat| {
        ratios
            .iter()
            .flatten()
            .filter(|&&ratio| format.resolve(ratio) == *candidate)
            .count()
    };
    FrameFormat::MEDIUM
        .into_iter()
        .filter(|candidate| votes(candidate) > 0)
        .max_by_key(votes)
        .unwrap_or(format)
}

/// Adds [`DetectionFlag::AspectRatioMismatch`] to each frame whose measured
/// ratio is not within `tolerance` of the roll format. The first pass
/// checked each frame against its own nearest 120 format only.
fn flag_other_formats(
    frames: &mut [Option<FrameGeometry>],
    ratios: &[Option<f32>],
    roll_format: FrameFormat,
    tolerance: f32,
) {
    for (geometry, ratio) in frames.iter_mut().zip(ratios) {
        let (Some(geometry), Some(ratio)) = (geometry, ratio) else {
            continue;
        };
        let flag = DetectionFlag::AspectRatioMismatch;
        if roll_format.ratio_error(*ratio) > tolerance && !geometry.flags.contains(&flag) {
            geometry.flags.push(flag);
        }
    }
}

/// Runs `work` on each index in parallel and reports the progress.
fn run_parallel<T: Send>(
    indices: &[usize],
    progress: &(impl Fn(usize, usize) + Sync),
    work: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let done = AtomicUsize::new(0);
    indices
        .par_iter()
        .map(|&index| {
            let result = work(index);
            progress(done.fetch_add(1, Ordering::Relaxed) + 1, indices.len());
            result
        })
        .collect()
}

/// Median film base color of the frames with a high confidence.
fn roll_film_base(first: &[Option<FirstPass>]) -> Option<[f32; CHANNELS]> {
    let colors: Vec<[f32; CHANNELS]> = first
        .iter()
        .flatten()
        .filter(|pass| pass.geometry.confidence >= RELIABLE_CONFIDENCE)
        .filter_map(|pass| pass.film_base)
        .collect();
    (!colors.is_empty()).then(|| column_medians(&colors))
}

/// Pixel-wise median of the holder masks: a pixel is marked if more than
/// half of the masks mark it. `None` if no frame has a separated holder, or
/// if the proxies have different sizes.
fn roll_holder(first: &[Option<FirstPass>]) -> Option<Mask> {
    let masks: Vec<&Mask> = first
        .iter()
        .flatten()
        .filter_map(|pass| pass.holder.as_ref())
        .collect();
    let reference = masks.first()?;
    if !masks.iter().all(|mask| mask.same_size(reference)) {
        tracing::info!("the proxies of the roll have different sizes: no roll holder mask");
        return None;
    }
    Some(Mask::from_fn(
        reference.width(),
        reference.height(),
        |index| masks.iter().filter(|mask| mask.contains(index)).count() * 2 > masks.len(),
    ))
}

/// Roll medians of the frames that have a geometry. `None` if fewer than
/// `MIN_CONSENSUS_FRAMES` frames have one.
fn roll_medians(frames: &[Option<FrameGeometry>]) -> Option<RollMedians> {
    let geometries: Vec<&FrameGeometry> = frames.iter().flatten().collect();
    if geometries.len() < MIN_CONSENSUS_FRAMES {
        return None;
    }
    let values: Vec<Values> = geometries.iter().map(|g| values(g)).collect();
    let edges: Vec<[f32; 4]> = geometries.iter().map(|g| edge_depths(g.quad)).collect();
    let center = column_medians(&values);
    Some(RollMedians {
        angle_deg: center[0],
        crop: crop_of(center),
        edges: column_medians(&edges),
    })
}

/// Local medians of each frame, in frame order: the rotation, the crop
/// center, and the side positions of the `WINDOW_FRAMES` nearest frames, and
/// the crop size of the whole roll. All `None` if fewer than
/// `MIN_CONSENSUS_FRAMES` frames have a geometry.
fn local_medians(frames: &[Option<FrameGeometry>]) -> Vec<Option<LocalMedians>> {
    let mut local = vec![None; frames.len()];
    let geometries: Vec<(usize, &FrameGeometry)> = frames
        .iter()
        .enumerate()
        .filter_map(|(index, frame)| Some((index, frame.as_ref()?)))
        .collect();
    if geometries.len() < MIN_CONSENSUS_FRAMES {
        return local;
    }
    let values: Vec<Values> = geometries.iter().map(|(_, g)| values(g)).collect();
    let edges: Vec<[f32; 4]> = geometries
        .iter()
        .map(|(_, g)| edge_depths(g.quad))
        .collect();
    let [_, width, height, ..] = column_medians(&values);
    for (position, &(index, _)) in geometries.iter().enumerate() {
        let window = window(position, geometries.len());
        let [angle, _, _, center_x, center_y] = column_medians(&values[window.clone()]);
        local[index] = Some(LocalMedians {
            values: [angle, width, height, center_x, center_y],
            edges: column_medians(&edges[window]),
        });
    }
    local
}

/// The `WINDOW_FRAMES` positions nearest to `position` among `count` frames
/// (all of them if there are fewer).
fn window(position: usize, count: usize) -> Range<usize> {
    let size = WINDOW_FRAMES.min(count);
    let start = position.saturating_sub(WINDOW_FRAMES / 2).min(count - size);
    start..start + size
}

/// Replaces each value that is far from its local median with the median,
/// and flags the frame. Values that agree with the median stay. Returns the
/// roll medians, or `None` (and changes nothing) for a short roll.
///
/// A value is far from the median if the distance is more than
/// `mad_factor` × the median absolute deviation of the roll, with a minimum
/// tolerance. The quad stays as detected: it shows the edges that the frame
/// found.
fn apply_consensus(frames: &mut [Option<FrameGeometry>], mad_factor: f32) -> Option<RollMedians> {
    let medians = roll_medians(frames)?;
    let local = local_medians(frames);
    let deviations: Vec<Values> = frames
        .iter()
        .zip(&local)
        .filter_map(|(frame, local)| {
            let (frame, center) = (values(frame.as_ref()?), local.as_ref()?.values);
            Some(std::array::from_fn(|k| (frame[k] - center[k]).abs()))
        })
        .collect();
    let mad = column_medians(&deviations);
    let tolerance: Values = std::array::from_fn(|k| (mad_factor * mad[k]).max(MIN_TOLERANCES[k]));

    for (geometry, local) in frames.iter_mut().zip(local) {
        let (Some(geometry), Some(local)) = (geometry, local) else {
            continue;
        };
        let mut frame_values = values(geometry);
        let mut replaced = false;
        for k in 0..frame_values.len() {
            let unmeasured = k == 0 && !geometry.angle_is_measured();
            if unmeasured || (frame_values[k] - local.values[k]).abs() > tolerance[k] {
                frame_values[k] = local.values[k];
                replaced = true;
            }
        }
        if replaced {
            geometry.angle_deg = frame_values[0];
            geometry.crop = crop_of(frame_values);
            geometry.flags.push(DetectionFlag::FarFromRollMedian);
        }
    }
    Some(medians)
}

/// Consensus values of a frame.
fn values(geometry: &FrameGeometry) -> Values {
    let crop = geometry.crop;
    [
        geometry.angle_deg,
        crop.width,
        crop.height,
        crop.x + crop.width / 2.0,
        crop.y + crop.height / 2.0,
    ]
}

/// Crop with the size and the center of `values`.
fn crop_of(values: Values) -> NormRect {
    let [_, width, height, center_x, center_y] = values;
    NormRect {
        x: center_x - width / 2.0,
        y: center_y - height / 2.0,
        width,
        height,
    }
}

/// Position of each side of the image area (mean of its two corners), in
/// [`Side::ALL`] order, as the distance from the scan border.
fn edge_depths(quad: [[f32; 2]; 4]) -> [f32; 4] {
    let [top_left, top_right, bottom_right, bottom_left] = quad;
    Side::ALL.map(|side| match side {
        Side::Top => (top_left[1] + top_right[1]) / 2.0,
        Side::Bottom => 1.0 - (bottom_left[1] + bottom_right[1]) / 2.0,
        Side::Left => (top_left[0] + bottom_left[0]) / 2.0,
        Side::Right => 1.0 - (top_right[0] + bottom_right[0]) / 2.0,
    })
}

/// Expected side positions of the second pass, as in [`RollMedians::edges`].
/// A side that the first pass found (not weak) keeps its own position, so
/// the narrow search window stays on it: the film is advanced by hand, so a
/// frame can sit a little higher or lower in the holder than the roll
/// median. A weak side takes the local median position.
fn expected_edges(local: [f32; 4], first_pass: Option<&FrameGeometry>) -> [f32; 4] {
    let Some(geometry) = first_pass else {
        return local;
    };
    let own = edge_depths(geometry.quad);
    std::array::from_fn(|k| {
        let weak = geometry
            .flags
            .contains(&DetectionFlag::WeakEdge(Side::ALL[k]));
        if weak { local[k] } else { own[k] }
    })
}

/// Median of each column of `rows`. `rows` must not be empty.
fn column_medians<const N: usize>(rows: &[[f32; N]]) -> [f32; N] {
    std::array::from_fn(|k| median(rows.iter().map(|row| row[k]).collect()))
}

/// Median of `values` (mean of the two middle values for an even count).
/// `values` must not be empty.
fn median(mut values: Vec<f32>) -> f32 {
    values.sort_by(f32::total_cmp);
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_scene::SceneBuilder;
    use crate::{ConfidenceFactors, detect_frame};

    const CROP: NormRect = NormRect {
        x: 0.15,
        y: 0.2,
        width: 0.7,
        height: 0.6,
    };

    fn frame(angle_deg: f32, crop: NormRect) -> Option<FrameGeometry> {
        let (left, top) = (crop.x, crop.y);
        let (right, bottom) = (crop.x + crop.width, crop.y + crop.height);
        Some(FrameGeometry {
            angle_deg,
            quad: [[left, top], [right, top], [right, bottom], [left, bottom]],
            crop,
            confidence: 0.9,
            confidence_factors: ConfidenceFactors {
                edge_strength: 1.0,
                edge_coverage: 1.0,
                aspect_ratio: 1.0,
                parallel_sides: 1.0,
                holder_limited: 1.0,
                weak_sides: 1.0,
            },
            flags: Vec::new(),
            fallback_sides: Vec::new(),
        })
    }

    /// Ten frames with a small jitter around 1° and `CROP`.
    fn roll() -> Vec<Option<FrameGeometry>> {
        (0..10)
            .map(|i| {
                let jitter = (i % 3) as f32 - 1.0;
                let crop = NormRect {
                    x: CROP.x + 0.002 * jitter,
                    width: CROP.width + 0.001 * jitter,
                    ..CROP
                };
                frame(1.0 + 0.02 * jitter, crop)
            })
            .collect()
    }

    fn crop_center(crop: NormRect) -> (f32, f32) {
        (crop.x + crop.width / 2.0, crop.y + crop.height / 2.0)
    }

    #[test]
    fn bad_crops_take_the_roll_median() {
        let mut frames = roll();
        let good = frames.clone();
        frames[3].as_mut().unwrap().crop.width = 0.55;
        frames[7].as_mut().unwrap().crop.y = 0.3;

        let medians = apply_consensus(&mut frames, 3.0).unwrap();

        let fixed = frames[3].as_ref().unwrap();
        assert_eq!(fixed.crop.width, medians.crop.width);
        assert_eq!(fixed.flags, [DetectionFlag::FarFromRollMedian]);
        let fixed = frames[7].as_ref().unwrap();
        assert_eq!(crop_center(fixed.crop).1, crop_center(medians.crop).1);
        assert_eq!(fixed.flags, [DetectionFlag::FarFromRollMedian]);
        for i in [0, 1, 2, 4, 5, 6, 8, 9] {
            assert_eq!(frames[i], good[i], "frame {i} changed");
        }
    }

    #[test]
    fn a_good_rotation_stays_with_a_bad_crop_size() {
        let mut frames = roll();
        let bad = frames[2].as_mut().unwrap();
        bad.crop.height = 0.45;
        let angle = bad.angle_deg;
        let medians = apply_consensus(&mut frames, 3.0).unwrap();

        let fixed = frames[2].as_ref().unwrap();
        assert_ne!(angle, medians.angle_deg);
        assert_eq!(fixed.angle_deg, angle);
        assert_eq!(fixed.crop.height, medians.crop.height);
    }

    #[test]
    fn a_bad_rotation_takes_the_roll_median() {
        let mut frames = roll();
        frames[5].as_mut().unwrap().angle_deg = 3.0;
        apply_consensus(&mut frames, 3.0).unwrap();
        let fixed = frames[5].as_ref().unwrap();
        assert!((fixed.angle_deg - 1.0).abs() < 0.03, "{}", fixed.angle_deg);
        assert_eq!(fixed.flags, [DetectionFlag::FarFromRollMedian]);
    }

    #[test]
    fn a_new_strip_keeps_its_own_rotation_and_position() {
        // Two strips of 6 frames: the second strip is turned and moved.
        let mut frames: Vec<_> = (0..12)
            .map(|i| {
                let strip = (i / 6) as f32;
                let crop = NormRect {
                    x: CROP.x + 0.05 * strip,
                    ..CROP
                };
                frame(0.2 + 0.8 * strip, crop)
            })
            .collect();
        let before = frames.clone();
        let medians = apply_consensus(&mut frames, 3.0).unwrap();
        assert_eq!(frames, before);
        assert_eq!(medians.crop.width, CROP.width);
    }

    #[test]
    fn window_is_centered_and_clamped() {
        assert_eq!(window(0, 12), 0..7);
        assert_eq!(window(6, 12), 3..10);
        assert_eq!(window(11, 12), 5..12);
        assert_eq!(window(2, 5), 0..5);
    }

    #[test]
    fn three_frames_give_no_consensus() {
        let mut frames = roll()[..3].to_vec();
        frames[1].as_mut().unwrap().crop.width = 0.4;
        let before = frames.clone();
        assert_eq!(apply_consensus(&mut frames, 3.0), None);
        assert_eq!(frames, before);
    }

    #[test]
    fn second_pass_keeps_the_own_position_of_good_sides() {
        let local = [0.05, 0.06, 0.07, 0.08];
        let mut first = frame(0.0, CROP).unwrap();
        first.flags = vec![DetectionFlag::WeakEdge(Side::Bottom)];
        let own = edge_depths(first.quad);

        let expected = expected_edges(local, Some(&first));

        assert_eq!(expected, [own[0], local[1], own[2], own[3]]);
        assert_eq!(expected_edges(local, None), local);
    }

    #[test]
    fn a_shifted_frame_keeps_its_position_but_not_a_wrong_size() {
        let mut frames = roll();
        let good = frames.clone();
        // A frame 3% lower in the holder: inside the position tolerance.
        frames[4].as_mut().unwrap().crop.y += 0.03;
        let shifted = frames[4].clone();
        // A crop 3% too wide: outside the size tolerance.
        frames[6].as_mut().unwrap().crop.width += 0.03;

        let medians = apply_consensus(&mut frames, 3.0).unwrap();

        assert_eq!(frames[4], shifted);
        assert_eq!(frames[6].as_ref().unwrap().crop.width, medians.crop.width);
        assert_ne!(frames[6], good[6]);
    }

    #[test]
    fn a_frame_without_a_measured_angle_takes_the_median_angle() {
        let mut frames = roll();
        let guess = frames[5].as_mut().unwrap();
        guess.angle_deg = 0.0;
        guess.flags = Side::ALL.map(DetectionFlag::WeakEdge).to_vec();

        let medians = apply_consensus(&mut frames, 3.0).unwrap();

        let fixed = frames[5].as_ref().unwrap();
        assert!(
            (fixed.angle_deg - medians.angle_deg).abs() < 0.1,
            "{fixed:?}"
        );
        assert!(fixed.flags.contains(&DetectionFlag::FarFromRollMedian));
    }

    #[test]
    fn edge_depths_measure_from_each_scan_border() {
        let depths = edge_depths(frame(0.0, CROP).unwrap().quad);
        let expected = [0.2, 0.2, 0.15, 0.15];
        for (depth, expected) in depths.iter().zip(expected) {
            assert!((depth - expected).abs() < 1e-6, "{depths:?}");
        }
    }

    #[test]
    fn roll_holder_is_the_majority_of_the_masks() {
        let pass = |marked: &'static [usize]| {
            Some(FirstPass {
                geometry: frame(0.0, CROP).unwrap(),
                film_base: None,
                holder: Some(Mask::from_fn(2, 2, |index| marked.contains(&index))),
                masks: None,
                ratio: None,
            })
        };
        let first = [pass(&[0, 1]), pass(&[0]), pass(&[0, 2])];
        let holder = roll_holder(&first).unwrap();
        assert_eq!(holder, Mask::from_fn(2, 2, |index| index == 0));
    }

    #[test]
    fn proxies_of_different_sizes_give_no_roll_holder() {
        let pass = |width| {
            Some(FirstPass {
                geometry: frame(0.0, CROP).unwrap(),
                film_base: None,
                holder: Some(Mask::new(width, 2)),
                masks: None,
                ratio: None,
            })
        };
        assert_eq!(roll_holder(&[pass(2), pass(3)]), None);
    }

    #[test]
    fn roll_film_base_improves_an_underexposed_frame() {
        // A thin negative with only a 6 px rebate strip: the brightest
        // pixels of the frame are mostly image, so its own film base is wrong.
        let underexposed = SceneBuilder::new(Polarity::Negative)
            .thin_image()
            .opening((216.0, 146.0), (0.0, 0.0))
            .frame_angle(1.0)
            .build();
        let good = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .build();
        let mut images = vec![good.image; 5];
        images.push(underexposed.image);
        let params = DetectParams::default();
        let first_pass = detect_frame(
            &images[5],
            Polarity::Negative,
            FrameFormat::Mm35,
            &params,
            RollEstimates::default(),
        );

        let roll = detect_roll(
            images.len(),
            |index| Some(images[index].clone()),
            Polarity::Negative,
            FrameFormat::Mm35,
            &params,
            None,
            |_, _| {},
        );

        let base = roll.film_base.unwrap();
        for (found, expected) in base.iter().zip(good.rebate_color) {
            assert!((found - expected).abs() < 0.005, "{base:?}");
        }
        let second_pass = roll.frames[5].as_ref().unwrap();
        assert!(first_pass.confidence < RELIABLE_CONFIDENCE);
        assert!(
            second_pass.confidence >= RELIABLE_CONFIDENCE,
            "{} -> {}",
            first_pass.confidence,
            second_pass.confidence
        );
        assert!(roll.medians.is_some());
    }

    #[test]
    fn frames_without_an_image_are_skipped() {
        let image = SceneBuilder::new(Polarity::Negative).build().image;
        let roll = detect_roll(
            2,
            |index| (index == 0).then(|| image.clone()),
            Polarity::Negative,
            FrameFormat::Mm35,
            &DetectParams::default(),
            None,
            |_, _| {},
        );
        assert!(roll.frames[0].is_some());
        assert!(roll.frames[1].is_none());
        assert_eq!(roll.medians, None);
    }

    #[test]
    fn masks_come_with_the_geometry_of_each_frame() {
        let image = SceneBuilder::new(Polarity::Negative).build().image;
        let load = |index| (index == 0).then(|| image.clone());
        let params = DetectParams::default();
        let plain = detect_roll(
            2,
            load,
            Polarity::Negative,
            FrameFormat::Mm35,
            &params,
            None,
            |_, _| {},
        );

        let (roll, masks) = detect_roll_with_masks(
            2,
            load,
            Polarity::Negative,
            FrameFormat::Mm35,
            &params,
            |_, _| {},
        );

        assert_eq!(roll, plain);
        let first = masks[0].as_ref().unwrap();
        assert!(first.rebate.count() > 0);
        assert!(first.rebate.same_size(&first.holder));
        assert!(masks[1].is_none());
    }

    /// Half size of the image area of each 120 format on the synthetic scan.
    const MEDIUM_AREAS: [(FrameFormat, (f32, f32)); 4] = [
        (FrameFormat::Mm645, (189.0, 140.0)),
        (FrameFormat::Mm66, (140.0, 140.0)),
        (FrameFormat::Mm67, (174.0, 140.0)),
        (FrameFormat::Mm69, (210.0, 140.0)),
    ];

    /// Detects a roll of `images` with the automatic 120 format.
    fn detect_auto(images: &[LinearImage]) -> RollDetection {
        detect_roll(
            images.len(),
            |index| Some(images[index].clone()),
            Polarity::Negative,
            FrameFormat::Auto120,
            &DetectParams::default(),
            None,
            |_, _| {},
        )
    }

    fn medium_image(half: (f32, f32)) -> LinearImage {
        SceneBuilder::new(Polarity::Negative)
            .image_area(half)
            .build()
            .image
    }

    #[test]
    fn auto_mode_selects_each_120_format() {
        for (format, half) in MEDIUM_AREAS {
            let roll = detect_auto(&vec![medium_image(half); 4]);
            assert_eq!(roll.format, format);
            for geometry in roll.frames.iter().flatten() {
                assert!(!geometry.needs_check(), "{format:?}: {:?}", geometry.flags);
            }
        }
    }

    #[test]
    fn a_frame_of_another_format_than_the_roll_needs_a_check() {
        let square = medium_image((140.0, 140.0));
        let mut images = vec![square; 4];
        images.insert(2, medium_image((210.0, 140.0)));
        let roll = detect_auto(&images);
        assert_eq!(roll.format, FrameFormat::Mm66);
        let odd = roll.frames[2].as_ref().unwrap();
        assert!(odd.flags.contains(&DetectionFlag::AspectRatioMismatch));
    }

    #[test]
    fn roll_format_is_the_majority_of_the_frames() {
        let ratios = [Some(1.0), Some(1.24), Some(1.02), None];
        assert_eq!(
            roll_format(FrameFormat::Auto120, &ratios),
            FrameFormat::Mm66
        );
        assert_eq!(
            roll_format(FrameFormat::Auto120, &[None]),
            FrameFormat::Auto120
        );
        assert_eq!(roll_format(FrameFormat::Mm67, &ratios), FrameFormat::Mm67);
    }
}
