//! Holder, backlight, and rebate masks of a frame, and its film base color.

use inverso_core::NormRect;
use inverso_core::image::CHANNELS;

use crate::Polarity;
use crate::mask::Mask;
use crate::params::DetectParams;
use crate::proxy::{MIN_LUMINANCE, Proxy, density, luminance};

/// Percentile of `Y` for the reference level of a negative without roll estimate.
const NEGATIVE_REFERENCE_PERCENTILE: f64 = 0.90;
/// Percentile of `Y` for the reference level of a slide (the image highlights).
const SLIDE_REFERENCE_PERCENTILE: f64 = 0.98;
/// Position of the negative holder threshold between the film base (0.0) and
/// the holder level (1.0), in density. Dense image areas (for example a sky)
/// can be 1.5 density above the film base, so the threshold stays near the holder.
const NEGATIVE_HOLDER_POSITION: f32 = 0.75;
/// Percentile of `Y` that gives the holder level (the darkest pixels).
const HOLDER_PERCENTILE: f64 = 0.005;
/// Part of the darkest pixels that holds the holder and the rebate of a slide.
const SLIDE_DARK_SHARE: f64 = 0.30;
/// Closing radius of the holder mask, in proxy pixels.
const HOLDER_CLOSING: usize = 3;
/// Percentile of `Y` that a backlight pixel must reach.
const BACKLIGHT_PERCENTILE: f64 = 0.995;
/// Largest area of a free backlight component (sprocket hole), as a share of the proxy.
const BACKLIGHT_SMALL_SHARE: f32 = 0.01;
/// Dilation of the backlight mask, in proxy pixels.
const BACKLIGHT_DILATION: usize = 3;
/// Share of the brightest free pixels that gives the film base estimate.
const FILM_BASE_BRIGHT_SHARE: f64 = 0.10;
/// Opening radius of the rebate mask, in proxy pixels.
const REBATE_OPENING: usize = 2;
/// Largest gap between the outer rebate ring and the holder, the backlight,
/// or the scan border, in proxy pixels. The soft holder edge on real scans is
/// neither holder nor rebate and is up to 7 px wide.
const RING_TOUCH_GAP: usize = 10;
/// Density difference of the rebate level to the reference level above
/// which a negative gets one refinement of the backlight and rebate masks.
const REFINEMENT_LIMIT: f32 = 0.05;

/// Roll estimates from earlier frames, for the second pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct RollEstimates<'a> {
    /// Film base color of the roll, in linear RGB.
    pub film_base: Option<[f32; CHANNELS]>,
    /// Holder mask of the roll. It is used only if it has the proxy size.
    pub holder: Option<&'a Mask>,
    /// Median crop of the roll. A weak side takes its size from it, and two
    /// opposite weak sides take their position from it.
    pub crop: Option<NormRect>,
    /// Median position of each side of the image area (in [`crate::Side::ALL`]
    /// order), as the distance from the scan border relative to the scan
    /// size across the side. The scan lines then search only a narrow window
    /// around it.
    pub edges: Option<[f32; 4]>,
}

/// Masks of one frame. Later detection steps ignore holder and backlight pixels.
#[derive(Clone, Debug)]
pub struct FrameMasks {
    pub holder: Mask,
    pub backlight: Mask,
    /// Rebate components that touch the holder, the backlight, or the scan
    /// border (the outer rebate ring).
    pub rebate: Mask,
    /// Median linear RGB color of the rebate pixels. `None` if the rebate is
    /// empty, or if the holder and the rebate of a slide are not separated.
    pub film_base: Option<[f32; CHANNELS]>,
    /// `false` if the holder and the rebate of a slide have almost the same
    /// level. Then the holder cannot limit a side on this frame.
    pub holder_separated: bool,
}

/// Holder mask and the result of the slide separation test.
struct Holder {
    mask: Mask,
    separated: bool,
}

/// Rebate mask and the frame film base color.
struct Rebate {
    mask: Mask,
    film_base: Option<[f32; CHANNELS]>,
}

/// Makes the three masks of a frame, in the order that the levels need:
/// reference level, holder, backlight, rebate, and for negatives one
/// refinement with the final rebate level.
pub fn frame_masks(
    proxy: &Proxy,
    polarity: Polarity,
    params: &DetectParams,
    roll: RollEstimates<'_>,
) -> FrameMasks {
    let reference = reference_level(proxy, polarity, roll);
    let holder = holder_mask(proxy, polarity, reference, params, roll);
    let factor = match polarity {
        Polarity::Negative => params.backlight_factor,
        Polarity::Slide => params.slide_backlight_factor,
    };
    let mut backlight = backlight_mask(proxy, &holder.mask, factor * reference);
    let mut rebate = rebate_mask(proxy, polarity, &holder, &backlight, params, roll);

    if polarity == Polarity::Negative
        && let Some(base) = rebate.film_base
    {
        let rebate_level = luminance(base);
        if (density(rebate_level) - density(reference)).abs() > REFINEMENT_LIMIT {
            backlight = backlight_mask(proxy, &holder.mask, factor * rebate_level);
            rebate = rebate_mask(proxy, polarity, &holder, &backlight, params, roll);
        }
    }

    let rebate_ring = outer_rebate_ring(&rebate.mask, &holder.mask, &backlight);
    FrameMasks {
        holder: holder.mask,
        backlight,
        rebate: rebate_ring,
        film_base: rebate.film_base,
        holder_separated: holder.separated,
    }
}

/// Keeps the rebate components that touch the holder, the backlight, or the
/// scan border, within `RING_TOUCH_GAP`. The rebate is always at the outer
/// side of the frame, so a free component in the middle of the scan (thin
/// picture content with the film base color, for example trees) is not
/// rebate. The rebate width itself has no limit, because it differs between
/// the sides.
fn outer_rebate_ring(rebate: &Mask, holder: &Mask, backlight: &Mask) -> Mask {
    let outer = Mask::from_fn(rebate.width(), rebate.height(), |index| {
        holder.contains(index) || backlight.contains(index) || rebate.is_border(index)
    })
    .dilate(RING_TOUCH_GAP);
    rebate.keep_components(|component| component.iter().any(|&index| outer.contains(index)))
}

/// Luminance level of the film base (negatives) or of the image highlights
/// (slides). A slide always uses its highlights: its roll film base is the
/// dark rebate, which would mark the highlights as backlight.
fn reference_level(proxy: &Proxy, polarity: Polarity, roll: RollEstimates<'_>) -> f32 {
    match (polarity, roll.film_base) {
        (Polarity::Negative, Some(base)) => luminance(base),
        (Polarity::Negative, None) => percentile(proxy.luminance(), NEGATIVE_REFERENCE_PERCENTILE),
        (Polarity::Slide, _) => percentile(proxy.luminance(), SLIDE_REFERENCE_PERCENTILE),
    }
}

/// Holder mask: dark, almost neutral pixels connected to the scan border.
fn holder_mask(
    proxy: &Proxy,
    polarity: Polarity,
    reference: f32,
    params: &DetectParams,
    roll: RollEstimates<'_>,
) -> Holder {
    let threshold = match polarity {
        Polarity::Negative => Some(negative_holder_threshold(proxy, reference)),
        Polarity::Slide => slide_holder_threshold(proxy, params.holder_separation),
    };
    let Some(threshold) = threshold else {
        let empty = Mask::new(proxy.width(), proxy.height());
        let mask = roll
            .holder
            .filter(|holder| holder.same_size(&empty))
            .cloned()
            .unwrap_or(empty);
        return Holder {
            mask,
            separated: false,
        };
    };

    // No saturation test: at holder levels, pixel noise gives a high saturation.
    let dark = Mask::from_fn(proxy.width(), proxy.height(), |index| {
        proxy.luminance()[index] < threshold
    });
    let mask = dark
        .keep_components(|component| component.iter().any(|&index| dark.is_border(index)))
        .close(HOLDER_CLOSING)
        .dilate(params.holder_dilation);
    Holder {
        mask,
        separated: true,
    }
}

/// Holder threshold of a negative, between the film base (`reference`) and
/// the darkest level of the scan.
fn negative_holder_threshold(proxy: &Proxy, reference: f32) -> f32 {
    let base_density = density(reference);
    let holder_density = density(percentile(proxy.luminance(), HOLDER_PERCENTILE));
    let threshold_density =
        base_density + NEGATIVE_HOLDER_POSITION * (holder_density - base_density);
    10f32.powf(-threshold_density)
}

/// Holder threshold of a slide, from Otsu's method on the darkest pixels.
/// Returns `None` if the holder and the rebate are not separated.
fn slide_holder_threshold(proxy: &Proxy, separation_limit: f32) -> Option<f32> {
    let mut densities: Vec<f32> = proxy.luminance().iter().map(|&y| density(y)).collect();
    let dark_limit = percentile(&densities, 1.0 - SLIDE_DARK_SHARE);
    densities.retain(|&d| d >= dark_limit);
    let split = otsu(&densities)?;
    if split.high_mean - split.low_mean < separation_limit {
        return None;
    }
    let holder_density = percentile(&densities, 1.0 - HOLDER_PERCENTILE / SLIDE_DARK_SHARE);
    let threshold_density = (holder_density + split.low_mean) / 2.0;
    Some(10f32.powf(-threshold_density))
}

/// Backlight mask: very bright pixels in small components (sprocket holes)
/// or in components next to the scan border or the holder (gaps). A pixel
/// must be brighter than `level_limit`.
fn backlight_mask(proxy: &Proxy, holder: &Mask, level_limit: f32) -> Mask {
    let luminance = proxy.luminance();
    let bright_limit = percentile(luminance, BACKLIGHT_PERCENTILE);
    let bright = Mask::from_fn(proxy.width(), proxy.height(), |index| {
        let y = luminance[index];
        y >= bright_limit && y > level_limit && !holder.contains(index)
    });
    let small_area = (BACKLIGHT_SMALL_SHARE * luminance.len() as f32) as usize;
    bright
        .keep_components(|component| {
            component.len() <= small_area
                || component.iter().any(|&index| {
                    bright.is_border(index) || bright.neighbors(index).any(|n| holder.contains(n))
                })
        })
        .dilate(BACKLIGHT_DILATION)
}

/// Rebate mask and frame film base color, with the rule of the polarity.
fn rebate_mask(
    proxy: &Proxy,
    polarity: Polarity,
    holder: &Holder,
    backlight: &Mask,
    params: &DetectParams,
    roll: RollEstimates<'_>,
) -> Rebate {
    let free: Vec<usize> = (0..proxy.luminance().len())
        .filter(|&index| !holder.mask.contains(index) && !backlight.contains(index))
        .collect();
    let marked = match polarity {
        Polarity::Negative => negative_rebate(proxy, &free, params.rebate_tolerance, roll),
        Polarity::Slide => slide_rebate(proxy, &free),
    };
    let mask =
        Mask::from_fn(proxy.width(), proxy.height(), |index| marked[index]).open(REBATE_OPENING);
    let rebate_pixels: Vec<usize> = free.into_iter().filter(|&i| mask.contains(i)).collect();
    let film_base =
        (holder.separated && !rebate_pixels.is_empty()).then(|| median_rgb(proxy, &rebate_pixels));
    Rebate { mask, film_base }
}

/// Marks the free pixels near the film base color in density, per channel.
fn negative_rebate(
    proxy: &Proxy,
    free: &[usize],
    tolerance: f32,
    roll: RollEstimates<'_>,
) -> Vec<bool> {
    let mut marked = vec![false; proxy.luminance().len()];
    let Some(base) = roll.film_base.or_else(|| brightest_median(proxy, free)) else {
        return marked;
    };
    // The density distance test as a linear range, so that no pixel needs a
    // logarithm: |density(v) - density(b)| < t  <=>  b / 10^t < v < b * 10^t.
    let factor = 10f32.powf(tolerance);
    let ranges = base.map(|b| {
        let b = b.max(MIN_LUMINANCE);
        (b / factor, b * factor)
    });
    for &index in free {
        let rgb = proxy.rgb(index);
        marked[index] = (0..CHANNELS).all(|c| {
            let value = rgb[c].max(MIN_LUMINANCE);
            value > ranges[c].0 && value < ranges[c].1
        });
    }
    marked
}

/// Marks the free pixels darker than the Otsu threshold of the free pixels.
fn slide_rebate(proxy: &Proxy, free: &[usize]) -> Vec<bool> {
    let mut marked = vec![false; proxy.luminance().len()];
    let densities: Vec<f32> = free
        .iter()
        .map(|&i| density(proxy.luminance()[i]))
        .collect();
    if let Some(split) = otsu(&densities) {
        for (&index, &d) in free.iter().zip(&densities) {
            marked[index] = d > split.threshold;
        }
    }
    marked
}

/// Median color of the brightest share of the `pixels`.
fn brightest_median(proxy: &Proxy, pixels: &[usize]) -> Option<[f32; CHANNELS]> {
    if pixels.is_empty() {
        return None;
    }
    let mut brightest = pixels.to_vec();
    let count = ((brightest.len() as f64 * FILM_BASE_BRIGHT_SHARE).ceil() as usize).max(1);
    let luminance = proxy.luminance();
    // Only the set of the brightest pixels matters, not their order.
    brightest.select_nth_unstable_by(count - 1, |&a, &b| luminance[b].total_cmp(&luminance[a]));
    Some(median_rgb(proxy, &brightest[..count]))
}

/// Per-channel median of the linear RGB colors of the `pixels` (not empty).
fn median_rgb(proxy: &Proxy, pixels: &[usize]) -> [f32; CHANNELS] {
    std::array::from_fn(|channel| {
        let values: Vec<f32> = pixels.iter().map(|&i| proxy.rgb(i)[channel]).collect();
        percentile(&values, 0.5)
    })
}

/// Value at `percentile` (0.0–1.0) of `values` (not empty).
fn percentile(values: &[f32], percentile: f64) -> f32 {
    let mut values = values.to_vec();
    let index = ((values.len() - 1) as f64 * percentile.clamp(0.0, 1.0)).round() as usize;
    *values.select_nth_unstable_by(index, f32::total_cmp).1
}

/// Result of Otsu's method: the threshold and the mean of each class.
#[derive(Debug)]
struct OtsuSplit {
    threshold: f32,
    low_mean: f32,
    high_mean: f32,
}

/// Number of histogram bins of Otsu's method.
const OTSU_BINS: usize = 256;

/// Otsu's method on a histogram of `values`. Returns `None` if the values
/// do not have two different levels.
fn otsu(values: &[f32]) -> Option<OtsuSplit> {
    let min = values.iter().copied().fold(f32::MAX, f32::min);
    let max = values.iter().copied().fold(f32::MIN, f32::max);
    if values.is_empty() || max - min <= f32::EPSILON {
        return None;
    }
    let bin_width = (max - min) / OTSU_BINS as f32;
    let bin = |v: f32| (((v - min) / bin_width) as usize).min(OTSU_BINS - 1);
    let mut histogram = [0usize; OTSU_BINS];
    for &value in values {
        histogram[bin(value)] += 1;
    }

    let total = values.len() as f64;
    let total_sum: f64 = (0..OTSU_BINS).map(|b| b as f64 * histogram[b] as f64).sum();
    let (mut low_count, mut low_sum) = (0.0, 0.0);
    let (mut best_bin, mut best_variance) = (0, f64::MIN);
    for (b, &count) in histogram.iter().enumerate().take(OTSU_BINS - 1) {
        low_count += count as f64;
        low_sum += b as f64 * count as f64;
        let high_count = total - low_count;
        if low_count == 0.0 || high_count == 0.0 {
            continue;
        }
        let mean_difference = low_sum / low_count - (total_sum - low_sum) / high_count;
        let variance = low_count * high_count * mean_difference * mean_difference;
        if variance > best_variance {
            (best_bin, best_variance) = (b, variance);
        }
    }

    let threshold = min + (best_bin + 1) as f32 * bin_width;
    let mean = |class: &dyn Fn(f32) -> bool| {
        let (sum, count) = values
            .iter()
            .filter(|&&v| class(v))
            .fold((0.0f64, 0usize), |(s, n), &v| (s + v as f64, n + 1));
        (sum / count.max(1) as f64) as f32
    };
    Some(OtsuSplit {
        threshold,
        low_mean: mean(&|v| v <= threshold),
        high_mean: mean(&|v| v > threshold),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_scene::{Region, Scene, SceneBuilder};

    /// Tolerance of the film base color, in density.
    const BASE_TOLERANCE: f32 = 0.02;
    /// Pixels nearer than this distance to another region can be in its mask.
    const BOUNDARY_SLACK: usize = 6;
    /// Sprocket holes and edge print marks are small, so they use a smaller slack.
    const SMALL_REGION_SLACK: usize = 2;

    fn masks_of(scene: &Scene, polarity: Polarity) -> FrameMasks {
        let proxy = Proxy::new(&scene.image, 1000, 1.5);
        frame_masks(
            &proxy,
            polarity,
            &DetectParams::default(),
            RollEstimates::default(),
        )
    }

    /// Share of the deep pixels of `region` that `mask` marks.
    fn covered_share(scene: &Scene, region: Region, mask: &Mask) -> f32 {
        let slack = match region {
            Region::Backlight | Region::EdgePrint => SMALL_REGION_SLACK,
            Region::Holder | Region::Rebate | Region::Image => BOUNDARY_SLACK,
        };
        let deep = scene.deep_pixels(region, slack);
        assert!(!deep.is_empty(), "the scene has no deep {region:?} pixels");
        let covered = deep.iter().filter(|&&i| mask.contains(i)).count();
        covered as f32 / deep.len().max(1) as f32
    }

    fn assert_film_base(found: Option<[f32; CHANNELS]>, expected: [f32; CHANNELS]) {
        let found = found.expect("the frame gives a film base color");
        for c in 0..CHANNELS {
            let error = (density(found[c]) - density(expected[c])).abs();
            assert!(error < BASE_TOLERANCE, "channel {c}: density error {error}");
        }
    }

    fn assert_rebate_is_a_ring(scene: &Scene, masks: &FrameMasks) {
        let (cx, cy) = scene.center();
        let rays: [(i32, i32); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];
        for (dx, dy) in rays {
            let reaches_rebate = (1..scene.image.width().max(scene.image.height()))
                .map(|step| (cx as i32 + dx * step as i32, cy as i32 + dy * step as i32))
                .take_while(|&(x, y)| !masks.holder.get(x as usize, y as usize))
                .any(|(x, y)| masks.rebate.get(x as usize, y as usize));
            assert!(
                reaches_rebate,
                "no rebate between image and holder in direction ({dx}, {dy})"
            );
        }
        assert_eq!(covered_share(scene, Region::Image, &masks.rebate), 0.0);
        assert!(covered_share(scene, Region::Rebate, &masks.rebate) > 0.95);
    }

    #[test]
    fn holder_mask_covers_the_holder_and_not_the_rebate() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            let scene = SceneBuilder::new(polarity)
                .frame_angle(2.0)
                .holder_angle(-1.5)
                .build();
            let masks = masks_of(&scene, polarity);
            assert!(masks.holder_separated);
            assert_eq!(covered_share(&scene, Region::Holder, &masks.holder), 1.0);
            assert_eq!(covered_share(&scene, Region::Rebate, &masks.holder), 0.0);
        }
    }

    #[test]
    fn backlight_mask_finds_the_sprocket_holes() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            let scene = SceneBuilder::new(polarity).sprocket_holes().build();
            let masks = masks_of(&scene, polarity);
            assert_eq!(
                covered_share(&scene, Region::Backlight, &masks.backlight),
                1.0
            );
            assert_eq!(covered_share(&scene, Region::Image, &masks.backlight), 0.0);
        }
    }

    #[test]
    fn rebate_mask_is_a_ring_around_the_image_area() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            let scene = SceneBuilder::new(polarity)
                .frame_angle(-3.0)
                .sprocket_holes()
                .build();
            assert_rebate_is_a_ring(&scene, &masks_of(&scene, polarity));
        }
    }

    #[test]
    fn negative_film_base_matches_the_synthetic_value() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .build();
        assert_film_base(
            masks_of(&scene, Polarity::Negative).film_base,
            scene.rebate_color,
        );
    }

    #[test]
    fn slide_film_base_matches_the_synthetic_value() {
        let scene = SceneBuilder::new(Polarity::Slide).build();
        assert_film_base(
            masks_of(&scene, Polarity::Slide).film_base,
            scene.rebate_color,
        );
    }

    #[test]
    fn five_percent_backlight_does_not_move_the_film_base() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .sprocket_holes()
            .film_gaps()
            .build();
        let share = scene.region_share(Region::Backlight);
        assert!((0.045..0.065).contains(&share), "backlight share {share}");
        let masks = masks_of(&scene, Polarity::Negative);
        assert_film_base(masks.film_base, scene.rebate_color);
        assert_eq!(
            covered_share(&scene, Region::Backlight, &masks.backlight),
            1.0
        );
    }

    #[test]
    fn slide_with_rebate_as_dark_as_the_holder_is_not_separated() {
        let scene = SceneBuilder::new(Polarity::Slide)
            .rebate_like_holder()
            .build();
        let masks = masks_of(&scene, Polarity::Slide);
        assert!(!masks.holder_separated);
        assert!(masks.holder.is_empty());
        assert_eq!(masks.film_base, None);
    }

    #[test]
    fn slide_that_is_not_separated_uses_the_roll_holder_mask() {
        let scene = SceneBuilder::new(Polarity::Slide)
            .rebate_like_holder()
            .build();
        let proxy = Proxy::new(&scene.image, 1000, 1.5);
        let roll_holder = Mask::from_fn(proxy.width(), proxy.height(), |i| i % 7 == 0);
        let roll = RollEstimates {
            holder: Some(&roll_holder),
            ..RollEstimates::default()
        };
        let masks = frame_masks(&proxy, Polarity::Slide, &DetectParams::default(), roll);
        assert_eq!(masks.holder, roll_holder);
    }

    #[test]
    fn roll_film_base_sets_the_negative_rebate() {
        let scene = SceneBuilder::new(Polarity::Negative).build();
        let proxy = Proxy::new(&scene.image, 1000, 1.5);
        let roll = RollEstimates {
            film_base: Some(scene.rebate_color),
            ..RollEstimates::default()
        };
        let masks = frame_masks(&proxy, Polarity::Negative, &DetectParams::default(), roll);
        assert!(covered_share(&scene, Region::Rebate, &masks.rebate) > 0.95);
    }

    #[test]
    fn edge_print_and_dark_shadows_keep_the_film_base() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            let scene = SceneBuilder::new(polarity)
                .edge_print()
                .dark_shadows()
                .build();
            let masks = masks_of(&scene, polarity);
            assert_film_base(masks.film_base, scene.rebate_color);
            assert_eq!(covered_share(&scene, Region::EdgePrint, &masks.rebate), 0.0);
        }
    }

    #[test]
    fn mounted_slide_masks_the_mount_as_one_dark_area() {
        let scene = SceneBuilder::new(Polarity::Slide)
            .mount()
            .frame_angle(1.0)
            .build();
        assert_eq!(scene.region_share(Region::Rebate), 0.0);
        let masks = masks_of(&scene, Polarity::Slide);
        // The mount covers more than the darkest 30% of the scan, so the
        // separation test sees only one level: the mount becomes the dark area.
        assert!(!masks.holder_separated);
        assert_eq!(covered_share(&scene, Region::Holder, &masks.rebate), 1.0);
        assert_eq!(covered_share(&scene, Region::Image, &masks.rebate), 0.0);
    }

    #[test]
    fn narrow_rebate_and_thin_image_keep_the_film_base() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .narrow_rebate()
            .thin_image()
            .build();
        let share = scene.region_share(Region::Rebate);
        assert!(share < 0.10, "rebate share {share}");
        let proxy = Proxy::new(&scene.image, 1000, 1.5);
        let reference = reference_level(&proxy, Polarity::Negative, RollEstimates::default());
        let base_density = density(luminance(scene.rebate_color));
        // The reference level falls inside the image area, so the masks need the refinement.
        assert!(density(reference) - base_density > REFINEMENT_LIMIT);
        let masks = frame_masks(
            &proxy,
            Polarity::Negative,
            &DetectParams::default(),
            RollEstimates::default(),
        );
        assert_film_base(masks.film_base, scene.rebate_color);
    }

    #[test]
    fn dense_sky_that_touches_the_holder_is_not_holder() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .holder_on_image()
            .dense_sky()
            .build();
        let masks = masks_of(&scene, Polarity::Negative);
        assert_eq!(covered_share(&scene, Region::Holder, &masks.holder), 1.0);
        assert_eq!(covered_share(&scene, Region::Image, &masks.holder), 0.0);
    }

    #[test]
    fn otsu_separates_two_levels() {
        let values: Vec<f32> = (0..100).map(|i| if i < 30 { 1.0 } else { 3.0 }).collect();
        let split = otsu(&values).unwrap();
        assert!(split.threshold > 1.0 && split.threshold < 3.0);
        assert_eq!((split.low_mean, split.high_mean), (1.0, 3.0));
        assert!(otsu(&[2.0; 5]).is_none());
    }
}
