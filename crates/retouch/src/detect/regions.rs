//! Region extraction: merges the spot and line candidates, applies the
//! area limits and gives each region its first class.

use super::candidates::Candidates;
use super::density::Polarity;
use super::lines::LineCandidate;
use super::output::{DefectClass, ScratchKind};
use super::params::{DetectParams, scaled_area, scaled_length};
use crate::components::{BoundingBox, Component, Run, runs_overlap};
use crate::mask::merged;

/// Variance of the pixel position inside one pixel (uniform over 1 px). It
/// keeps the axes of thin regions above 0.
const PIXEL_VARIANCE: f64 = 1.0 / 12.0;

/// A candidate with its first class, before the features and the score.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Region {
    pub class: DefectClass,
    pub polarity: Polarity,
    /// Run-length mask, sorted by row and column, with no overlap.
    pub runs: Vec<Run>,
    pub area: usize,
    pub bounding_box: BoundingBox,
    /// Skeleton length of a line region.
    pub length_px: Option<f32>,
    /// RMS distance of the skeleton from a straight line; 0 for dust.
    pub fit_residual_px: f32,
    /// Line `z` of the center of a region from the line filter. A thin line on
    /// grain is weak in each pixel; this is its evidence over its length.
    pub line_z: Option<f32>,
}

impl Region {
    fn new(
        class: DefectClass,
        polarity: Polarity,
        runs: Vec<Run>,
        length_px: Option<f32>,
        fit_residual_px: f32,
    ) -> Self {
        let runs = merged(runs);
        let bounding_box =
            BoundingBox::of_runs(&runs).expect("internal error: a candidate region has pixels");
        Self {
            class,
            polarity,
            area: runs.iter().map(Run::len).sum(),
            runs,
            bounding_box,
            length_px,
            fit_residual_px,
            line_z: None,
        }
    }

    /// Adds the pixels of an overlapping spot to this line region.
    fn absorb(&mut self, spot: &Component) {
        let mut runs = std::mem::take(&mut self.runs);
        runs.extend_from_slice(&spot.runs);
        *self = Self {
            line_z: self.line_z,
            ..Self::new(
                self.class,
                self.polarity,
                runs,
                self.length_px,
                self.fit_residual_px,
            )
        };
    }

    /// This line region with the pixels `extra` that continue it, and its
    /// length longer by `extra_length`.
    pub(crate) fn extended(&self, extra: Vec<Run>, extra_length: f32) -> Self {
        let mut runs = self.runs.clone();
        runs.extend(extra);
        Self {
            line_z: self.line_z,
            ..Self::new(
                self.class,
                self.polarity,
                runs,
                self.length_px.map(|length| length + extra_length),
                self.fit_residual_px,
            )
        }
    }

    /// Width of the region: the line width for a line, the smaller box side
    /// for dust.
    pub(crate) fn width_px(&self) -> f32 {
        match self.length_px {
            Some(length) if length > 0.0 => self.area as f32 / length,
            _ => self.bounding_box.width().min(self.bounding_box.height()) as f32,
        }
    }

    pub(crate) fn moments(&self) -> Moments {
        Moments::of(&self.runs)
    }
}

/// Second moments of the pixel positions of a region.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Moments {
    pub center_x: f32,
    pub center_y: f32,
    xx: f64,
    yy: f64,
    xy: f64,
}

impl Moments {
    pub(crate) fn of(runs: &[Run]) -> Self {
        let pixels = || {
            runs.iter()
                .flat_map(|run| (run.x_start..run.x_end).map(move |x| (x as f64, run.y as f64)))
        };
        let count = runs.iter().map(Run::len).sum::<usize>().max(1) as f64;
        let (sum_x, sum_y) = pixels().fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
        let (mean_x, mean_y) = (sum_x / count, sum_y / count);
        let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
        for (x, y) in pixels() {
            let (dx, dy) = (x - mean_x, y - mean_y);
            xx += dx * dx;
            yy += dy * dy;
            xy += dx * dy;
        }
        Self {
            center_x: (mean_x + 0.5) as f32,
            center_y: (mean_y + 0.5) as f32,
            xx: xx / count + PIXEL_VARIANCE,
            yy: yy / count + PIXEL_VARIANCE,
            xy: xy / count,
        }
    }

    /// Variances along the main axis and across it.
    fn axes(&self) -> (f64, f64) {
        let mean = (self.xx + self.yy) / 2.0;
        let root = (((self.xx - self.yy) / 2.0).powi(2) + self.xy * self.xy).sqrt();
        (mean + root, mean - root)
    }

    /// Ratio of the main axis length to the cross axis length: 1 for a disc.
    pub(crate) fn elongation(&self) -> f32 {
        let (major, minor) = self.axes();
        (major / minor).sqrt() as f32
    }

    /// Angle of the main axis from the image x axis, in degrees, in
    /// `-90.0..=90.0`.
    pub(crate) fn angle_deg(&self) -> f32 {
        (0.5 * (2.0 * self.xy).atan2(self.xx - self.yy)).to_degrees() as f32
    }
}

/// Class limits of the region step, at the scale of the scan.
struct Limits {
    min_area: f32,
    max_spot_area: f32,
    max_dust_elongation: f32,
    hair_min_length: f32,
    scratch_min_length: f32,
    scratch_max_fit_residual: f32,
}

impl Limits {
    fn new(params: &DetectParams, scale: f32) -> Self {
        Self {
            min_area: params.scaled_min_area(scale),
            max_spot_area: scaled_area(params.max_spot_area_px, scale),
            max_dust_elongation: params.max_dust_elongation,
            hair_min_length: scaled_length(params.hair_min_length_px, scale),
            scratch_min_length: scaled_length(params.scratch_min_length_px, scale),
            scratch_max_fit_residual: scaled_length(params.scratch_max_fit_residual_px, scale),
        }
    }

    /// First class of a line candidate: a long straight line is a scratch,
    /// a long line that adds density is a hair. Hairs add density, so a
    /// `DensityDown` line can only be an emulsion scratch.
    fn line_class(&self, line: &LineCandidate, polarity: Polarity) -> Option<DefectClass> {
        let straight = line.fit_residual_px < self.scratch_max_fit_residual;
        if line.length_px >= self.scratch_min_length && straight {
            let kind = match polarity {
                Polarity::DensityDown => ScratchKind::Emulsion,
                Polarity::DensityUp => ScratchKind::Base,
            };
            return Some(DefectClass::Scratch(kind));
        }
        (polarity == Polarity::DensityUp && line.length_px >= self.hair_min_length)
            .then_some(DefectClass::Hair)
    }

    /// Dust region of a spot candidate. Dust adds density, so only the
    /// `DensityUp` spots count.
    fn dust(&self, spot: &Component, polarity: Polarity) -> Option<Region> {
        let area = spot.area as f32;
        if polarity != Polarity::DensityUp || area > self.max_spot_area || area < self.min_area {
            return None;
        }
        let region = Region::new(DefectClass::Dust, polarity, spot.runs.clone(), None, 0.0);
        (region.moments().elongation() < self.max_dust_elongation).then_some(region)
    }

    /// Region of a spot candidate that no line candidate holds: dust if it
    /// is small and round, a hair or a scratch if it is long. A thin line
    /// on grain is often too weak for the ridge filter, but the spot mask
    /// holds all its length. Without this, only its round parts stay, as
    /// dust, and the repair leaves the rest of the line.
    fn spot_region(&self, spot: &Component, polarity: Polarity) -> Option<Region> {
        if Moments::of(&spot.runs).elongation() < self.max_dust_elongation {
            return self.dust(spot, polarity);
        }
        if (spot.area as f32) < self.min_area {
            return None;
        }
        let line = LineCandidate::of_full_res(spot.clone());
        let class = self.line_class(&line, polarity)?;
        Some(Region::new(
            class,
            polarity,
            line.component.runs,
            Some(line.length_px),
            line.fit_residual_px,
        ))
    }
}

/// Regions of both polarities (design 6.7).
///
/// A line candidate too short for a hair or a scratch is dropped before the
/// merge, so a short blob in both masks stays a dust spot.
pub(crate) fn extract_regions(
    candidates: &Candidates,
    params: &DetectParams,
    scale: f32,
) -> Vec<Region> {
    let limits = Limits::new(params, scale);
    let mut regions = Vec::new();
    for polarity in [Polarity::DensityUp, Polarity::DensityDown] {
        let mut lines: Vec<Region> = candidates
            .lines
            .get(polarity)
            .iter()
            .filter_map(|line| {
                let class = limits.line_class(line, polarity)?;
                Some(Region {
                    line_z: line.center_z,
                    ..Region::new(
                        class,
                        polarity,
                        line.component.runs.clone(),
                        Some(line.length_px),
                        line.fit_residual_px,
                    )
                })
            })
            .collect();
        let mut spot_regions = Vec::new();
        for spot in candidates.spots.get(polarity) {
            let overlapping = lines.iter_mut().find(|line| {
                line.bounding_box.is_near(&spot.bounding_box, 0)
                    && runs_overlap(&line.runs, &spot.runs)
            });
            match overlapping {
                Some(line) => line.absorb(spot),
                None => spot_regions.extend(limits.spot_region(spot, polarity)),
            }
        }
        regions.extend(
            lines
                .into_iter()
                .filter(|line| line.area as f32 >= limits.min_area),
        );
        regions.extend(spot_regions);
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(left: u32, top: u32, width: u32, height: u32) -> Vec<Run> {
        (top..top + height)
            .map(|y| Run {
                y,
                x_start: left,
                x_end: left + width,
            })
            .collect()
    }

    #[test]
    fn moments_give_elongation_and_angle() {
        let square = Moments::of(&rectangle(0, 0, 6, 6));
        assert!((square.elongation() - 1.0).abs() < 1e-4);
        let bar = Moments::of(&rectangle(10, 10, 30, 3));
        assert!(bar.elongation() > 9.0, "{}", bar.elongation());
        assert!(bar.angle_deg().abs() < 1e-3);
        let column = Moments::of(&rectangle(10, 10, 3, 30));
        assert!((column.angle_deg().abs() - 90.0).abs() < 1e-3);
    }

    fn line(length_px: f32, fit_residual_px: f32) -> LineCandidate {
        let runs = rectangle(0, 0, 200, 4);
        LineCandidate {
            component: Component {
                area: 800,
                bounding_box: BoundingBox::of_runs(&runs).unwrap(),
                runs,
                peak: 10.0,
            },
            length_px,
            fit_residual_px,
            center_z: None,
        }
    }

    #[test]
    fn line_class_follows_length_straightness_and_polarity() {
        let limits = Limits::new(&DetectParams::default(), 1.0);
        let up = Polarity::DensityUp;
        let down = Polarity::DensityDown;
        assert_eq!(
            limits.line_class(&line(150.0, 0.5), down),
            Some(DefectClass::Scratch(ScratchKind::Emulsion))
        );
        assert_eq!(
            limits.line_class(&line(150.0, 0.5), up),
            Some(DefectClass::Scratch(ScratchKind::Base))
        );
        assert_eq!(
            limits.line_class(&line(150.0, 5.0), up),
            Some(DefectClass::Hair)
        );
        assert_eq!(limits.line_class(&line(150.0, 5.0), down), None);
        assert_eq!(limits.line_class(&line(40.0, 0.5), up), None);
    }

    #[test]
    fn dust_needs_size_shape_and_density_up() {
        let limits = Limits::new(&DetectParams::default(), 1.0);
        let spot = |runs: Vec<Run>| Component {
            area: runs.iter().map(Run::len).sum(),
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            peak: 10.0,
        };
        let up = Polarity::DensityUp;
        assert!(limits.dust(&spot(rectangle(5, 5, 4, 4)), up).is_some());
        assert!(
            limits
                .dust(&spot(rectangle(5, 5, 4, 4)), Polarity::DensityDown)
                .is_none()
        );
        assert!(limits.dust(&spot(rectangle(5, 5, 1, 3)), up).is_none());
        assert!(limits.dust(&spot(rectangle(5, 5, 40, 40)), up).is_none());
        assert!(limits.dust(&spot(rectangle(5, 5, 20, 3)), up).is_none());
    }

    #[test]
    fn a_long_spot_keeps_its_full_length_as_a_line() {
        let limits = Limits::new(&DetectParams::default(), 1.0);
        let spot = |runs: Vec<Run>| Component {
            area: runs.iter().map(Run::len).sum(),
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            peak: 10.0,
        };
        let up = Polarity::DensityUp;
        let scratch = limits
            .spot_region(&spot(rectangle(5, 5, 300, 3)), up)
            .expect("a long straight spot is a scratch");
        assert_eq!(scratch.class, DefectClass::Scratch(ScratchKind::Base));
        assert_eq!(scratch.area, 900);
        assert!(
            limits
                .spot_region(&spot(rectangle(5, 5, 20, 3)), up)
                .is_none()
        );
        assert!(
            limits
                .spot_region(&spot(rectangle(5, 5, 4, 4)), up)
                .is_some()
        );
    }
}
