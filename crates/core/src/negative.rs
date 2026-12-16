//! Roll parameters of a negative conversion (C-41 color or B&W).

use serde::{Deserialize, Serialize};

use crate::channels::EndPoints;
use crate::density::DensityRange;
use crate::film_base::FilmBase;

/// Negative parameters of a roll that the analysis finds, as stored in the
/// project file. A B&W roll has a gray film base and gray end points.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NegativeParams {
    /// Value of the unexposed film.
    pub film_base: FilmBase,
    /// Density start and end point of each channel.
    pub end_points: EndPoints,
    /// Median scan exposure of the roll (exposure time × ISO / f-number²).
    /// Each scan is scaled to it, so scans made with auto exposure have the
    /// same film base level. `None` if no scan has an exposure time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_exposure: Option<f32>,
}

/// Smallest density span between the start and the end point when the end
/// points follow a manual film base. A base sample of image content can
/// otherwise put the end point at or below the start point.
const MIN_REBASED_SPAN: f32 = 0.1;

impl NegativeParams {
    /// The automatic end points `points` (found with the film base of the
    /// analysis) for the film base `base`; with `None`, `points` as they are.
    ///
    /// The unexposed film prints as black, so the start point of each
    /// channel is density 0 of `base`. A new base adds `log10(base / old
    /// base)` to every density of a channel, so the statistics with `base`
    /// give the end point plus that offset.
    pub fn rebase_end_points(&self, points: EndPoints, base: Option<FilmBase>) -> EndPoints {
        let Some(base) = base else {
            return points;
        };
        let (new, old, ends) = (
            base.channels(),
            self.film_base.channels(),
            points.channels(),
        );
        points.like(std::array::from_fn(|channel| {
            let offset = (new[channel] / old[channel]).log10();
            DensityRange::new(0.0, (ends[channel].end + offset).max(MIN_REBASED_SPAN))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> NegativeParams {
        NegativeParams {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: EndPoints::Rgb([
                DensityRange::new(0.1, 1.9),
                DensityRange::new(0.15, 2.1),
                DensityRange::new(0.2, 2.5),
            ]),
            reference_exposure: None,
        }
    }

    #[test]
    fn a_new_base_starts_at_its_density_and_moves_the_end_by_the_offset() {
        let params = params();
        // Red and green ten times the light: densities 1.0 higher.
        let base = FilmBase::try_new([8.0, 5.0, 0.3]).unwrap();

        let points = params.rebase_end_points(params.end_points, Some(base));

        assert_eq!(
            params.rebase_end_points(params.end_points, None),
            params.end_points
        );
        assert!(points.channels().iter().all(|range| range.start == 0.0));
        let ends = points.channels().map(|range| range.end);
        for (end, expected) in ends.iter().zip([2.9, 3.1, 2.5]) {
            assert!((end - expected).abs() < 1e-5, "{ends:?}");
        }
    }

    #[test]
    fn a_far_base_keeps_a_minimum_span() {
        // A thousand times less light: the end point would fall below 0.
        let base = FilmBase::try_new([0.0008, 0.5, 0.3]).unwrap();
        let params = params();
        let points = params.rebase_end_points(params.end_points, Some(base));
        assert_eq!(
            points.channels()[0],
            DensityRange::new(0.0, MIN_REBASED_SPAN)
        );
    }

    #[test]
    fn a_gray_base_rebases_gray_end_points() {
        let params = NegativeParams {
            film_base: FilmBase::try_gray(0.5).unwrap(),
            end_points: EndPoints::Gray(DensityRange::new(0.1, 1.5)),
            reference_exposure: None,
        };
        let points = params.rebase_end_points(params.end_points, FilmBase::try_gray(5.0).ok());
        let EndPoints::Gray(range) = points else {
            panic!("{points:?} is not gray");
        };
        assert_eq!(range.start, 0.0);
        assert!((range.end - 2.5).abs() < 1e-5, "{range:?}");
    }
}
