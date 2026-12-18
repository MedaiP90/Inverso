//! Rule-based detection of dust, hairs and scratches in the density image.

mod background;
mod candidates;
mod debug;
mod density;
mod features;
mod hard_cases;
mod lines;
mod morph;
mod noise;
mod oriented;
mod output;
mod params;
mod plane;
mod regions;
mod ridge;
mod score;
mod spots;
mod trace;

#[cfg(test)]
mod test_support;

use inverso_core::{
    ClassSettings, DefectFilters, DefectSettings, FilmBase, FilmType, FilterError, LinearImage,
};
use rayon::iter::{IntoParallelIterator, ParallelIterator};

use candidates::Candidates;
use features::{FeatureMeter, Features};
use hard_cases::{StarField, reject_parallel_hairs};
use params::{DetectParams, pixel_scale};
use regions::{Region, extract_regions};
use score::ScoreRule;

pub use debug::write_debug_images;
pub use density::Polarity;
pub use output::{CredibilityMap, DefectClass, DefectFlag, DefectMap, DefectRegion, ScratchKind};

/// Direction of the film length in the image that the detector gets.
/// Transport scratches are almost always parallel to it.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq)]
pub enum FilmAxis {
    Horizontal,
    Vertical,
}

/// Finds the dust, hairs and scratches of one frame (design sections 6, 7).
///
/// `image` is the linear frame inside its crop, before the film base
/// division. `scan_size` is the width and height of the full scan: it sets
/// the pixel scale of the parameters. A class that `settings` turns off
/// gives no region.
pub fn detect_defects(
    image: &LinearImage,
    film_base: &FilmBase,
    film_type: FilmType,
    film_axis: FilmAxis,
    scan_size: (usize, usize),
    settings: &DefectSettings,
) -> DefectMap {
    let input = Input {
        film_type,
        film_axis,
        scan_size,
        settings,
    };
    match Detection::run(image, film_base, &input, &DetectParams::default()) {
        Some(detection) => detection.into_map(),
        None => DefectMap::new(image.width(), image.height(), Vec::new(), Vec::new()),
    }
}

/// [`detect_defects`] with the filter steps (background, z-maps, spot and
/// line responses) on `filters`, such as the GPU. The other steps run on
/// the CPU.
///
/// # Errors
///
/// Returns the error of `filters`. The caller can then run
/// [`detect_defects`] on the CPU.
pub fn detect_defects_with(
    image: &LinearImage,
    film_base: &FilmBase,
    film_type: FilmType,
    film_axis: FilmAxis,
    scan_size: (usize, usize),
    settings: &DefectSettings,
    filters: &dyn DefectFilters,
) -> Result<DefectMap, FilterError> {
    let input = Input {
        film_type,
        film_axis,
        scan_size,
        settings,
    };
    let detection = Detection::run_with(
        image,
        film_base,
        &input,
        &DetectParams::default(),
        Some(filters),
    )?;
    Ok(match detection {
        Some(detection) => detection.into_map(),
        None => DefectMap::new(image.width(), image.height(), Vec::new(), Vec::new()),
    })
}

/// The candidate masks of one frame, before the regions and the score:
/// for each polarity (density up first), the pixels of the spot and of the
/// line candidates, row-major.
#[cfg(feature = "test-utils")]
#[derive(Clone, Debug, PartialEq)]
pub struct CandidateMasks {
    pub width: usize,
    pub height: usize,
    pub spots: [Vec<bool>; 2],
    pub lines: [Vec<bool>; 2],
}

/// The candidate masks of [`detect_defects`] (with the filter steps on
/// `filters`, or on the CPU), for the GPU comparison tests.
///
/// # Errors
///
/// Returns the error of `filters`.
#[cfg(feature = "test-utils")]
pub fn candidate_masks(
    image: &LinearImage,
    film_base: &FilmBase,
    film_axis: FilmAxis,
    scan_size: (usize, usize),
    filters: Option<&dyn DefectFilters>,
) -> Result<CandidateMasks, FilterError> {
    let params = DetectParams::default();
    let (scan_width, scan_height) = scan_size;
    let candidates = match filters {
        Some(filters) => Candidates::find_with(
            image,
            film_base,
            film_axis,
            scan_width,
            scan_height,
            &params,
            filters,
        )?,
        None => Candidates::find(
            image,
            film_base,
            film_axis,
            scan_width,
            scan_height,
            &params,
        ),
    };
    let (width, height) = (image.width(), image.height());
    let mask = |found: &mut dyn Iterator<Item = &crate::components::Component>| {
        let mut mask = vec![false; width * height];
        for run in found.flat_map(|component| &component.runs) {
            let row = run.y as usize * width;
            mask[row + run.x_start as usize..row + run.x_end as usize].fill(true);
        }
        mask
    };
    let spots = &candidates.spots;
    let lines = &candidates.lines;
    Ok(CandidateMasks {
        width,
        height,
        spots: [mask(&mut spots.up.iter()), mask(&mut spots.down.iter())],
        lines: [
            mask(&mut lines.up.iter().map(|line| &line.component)),
            mask(&mut lines.down.iter().map(|line| &line.component)),
        ],
    })
}

/// The inputs of the detection besides the image and the film base.
#[derive(Copy, Clone, Debug)]
struct Input<'a> {
    film_type: FilmType,
    film_axis: FilmAxis,
    scan_size: (usize, usize),
    settings: &'a DefectSettings,
}

impl Input<'_> {
    fn class_settings(&self, class: DefectClass) -> ClassSettings {
        match class {
            DefectClass::Dust => self.settings.dust,
            DefectClass::Hair => self.settings.hair,
            DefectClass::Scratch(_) => self.settings.scratch,
        }
    }
}

/// One region with its features and its score (`None`: the gate failed).
#[derive(Clone, Debug)]
struct Scored {
    region: Region,
    features: Features,
    score: Option<f32>,
    fails_by_texture: bool,
}

/// All results of one detection, also the intermediate ones for the debug
/// images.
#[derive(Clone, Debug)]
struct Detection {
    candidates: Candidates,
    scored: Vec<Scored>,
    flags: Vec<DefectFlag>,
    accept_threshold: f32,
}

impl Detection {
    /// Runs the detector on the CPU; `None` if every class is off.
    fn run(
        image: &LinearImage,
        film_base: &FilmBase,
        input: &Input,
        params: &DetectParams,
    ) -> Option<Self> {
        match Self::run_with(image, film_base, input, params, None) {
            Ok(detection) => detection,
            // Without other filters the CPU runs them, and it cannot fail.
            Err(_) => unreachable!("internal error: the CPU filter steps failed"),
        }
    }

    /// Runs the detector with the filter steps on `filters` (`None`: the
    /// CPU); `None` if every class is off.
    fn run_with(
        image: &LinearImage,
        film_base: &FilmBase,
        input: &Input,
        params: &DetectParams,
        filters: Option<&dyn DefectFilters>,
    ) -> Result<Option<Self>, FilterError> {
        let settings = input.settings;
        if ![settings.dust, settings.hair, settings.scratch]
            .iter()
            .any(|class| class.enabled)
        {
            return Ok(None);
        }
        let (scan_width, scan_height) = input.scan_size;
        let scale = pixel_scale(scan_width, scan_height);
        let film_axis = input.film_axis;
        let candidates = match filters {
            Some(filters) => Candidates::find_with(
                image,
                film_base,
                film_axis,
                scan_width,
                scan_height,
                params,
                filters,
            )?,
            None => Candidates::find(image, film_base, film_axis, scan_width, scan_height, params),
        };

        let mut regions = extract_regions(&candidates, params, scale);
        regions.retain(|region| input.class_settings(region.class).enabled);
        reject_parallel_hairs(&mut regions, params, scale);
        let star_field = StarField::find(&candidates, input.film_type, params, scale);

        let meter = FeatureMeter {
            candidates: &candidates,
            film_type: input.film_type,
            film_axis: input.film_axis,
            params,
            scale,
        };
        let threshold = params.accept_threshold;
        let scored: Vec<Scored> = regions
            .into_par_iter()
            .map(|region| {
                let rule = ScoreRule::new(
                    region.class,
                    input.film_type,
                    input.class_settings(region.class).sensitivity,
                    star_field.contains(&region),
                );
                let features = meter.measure(&region);
                let score = rule.score(&features);
                // Only an accepted line gets its faint ends: the tracer
                // makes no new defects.
                let accepted_line =
                    region.length_px.is_some() && score.is_some_and(|score| score >= threshold);
                let region = if accepted_line {
                    let z_map = candidates.z_maps.get(region.polarity);
                    trace::traced(&region, z_map, &candidates.d_w, params, scale)
                } else {
                    region
                };
                Scored {
                    score,
                    fails_by_texture: rule.fails_by_texture(&features, threshold),
                    region,
                    features,
                }
            })
            .collect();

        let mut flags = Vec::new();
        if settings.dust.enabled && !star_field.is_empty() {
            flags.push(DefectFlag::StarFieldSuspected);
        }
        let gated = scored.iter().filter(|s| s.score.is_some()).count();
        let texture_failures = scored.iter().filter(|s| s.fails_by_texture).count();
        if gated > 0 && texture_failures as f32 > params.high_texture_fraction * gated as f32 {
            flags.push(DefectFlag::HighTextureFrame);
        }
        Ok(Some(Self {
            candidates,
            scored,
            flags,
            accept_threshold: threshold,
        }))
    }

    /// The accepted regions with their scores.
    fn accepted(&self) -> impl Iterator<Item = (&Region, f32)> {
        self.scored.iter().filter_map(|scored| {
            let score = scored
                .score
                .filter(|&score| score >= self.accept_threshold)?;
            Some((&scored.region, score))
        })
    }

    fn into_map(self) -> DefectMap {
        let regions = self
            .accepted()
            .enumerate()
            .map(|(id, (region, score))| DefectRegion {
                id: id as u32,
                class: region.class,
                polarity: region.polarity,
                score,
                bbox: region.bounding_box,
                area_px: region.area as u32,
                length_px: region.length_px,
                runs: region.runs.clone(),
            })
            .collect();
        DefectMap::new(
            self.candidates.d_w.width(),
            self.candidates.d_w.height(),
            regions,
            self.flags,
        )
    }
}

#[cfg(test)]
mod tests;
