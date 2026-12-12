//! Roll parameters of the C-41 color negative conversion.

use serde::{Deserialize, Serialize};

use crate::density::DensityRange;
use crate::film_base::FilmBase;
use crate::image::CHANNELS;

/// C-41 parameters of a roll that the analysis finds, as stored in the
/// project file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct C41Params {
    /// Color of the unexposed film.
    pub film_base: FilmBase,
    /// Density start and end point of each channel.
    pub end_points: [DensityRange; CHANNELS],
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

impl C41Params {
    /// The automatic end points `points` (found with the film base of the
    /// analysis) for the film base `base`; with `None`, `points` as they are.
    ///
    /// The unexposed film prints as black, so the start point of each
    /// channel is density 0 of `base`. A new base adds `log10(base / old
    /// base)` to every density of a channel, so the statistics with `base`
    /// give the end point plus that offset.
    pub fn rebase_end_points(
        &self,
        points: [DensityRange; CHANNELS],
        base: Option<FilmBase>,
    ) -> [DensityRange; CHANNELS] {
        let Some(base) = base else {
            return points;
        };
        let (new, old) = (base.rgb(), self.film_base.rgb());
        std::array::from_fn(|channel| {
            let offset = (new[channel] / old[channel]).log10();
            DensityRange::new(0.0, (points[channel].end + offset).max(MIN_REBASED_SPAN))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> C41Params {
        C41Params {
            film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
            end_points: [
                DensityRange::new(0.1, 1.9),
                DensityRange::new(0.15, 2.1),
                DensityRange::new(0.2, 2.5),
            ],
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
        assert!(points.iter().all(|range| range.start == 0.0));
        let ends = points.map(|range| range.end);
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
        assert_eq!(points[0], DensityRange::new(0.0, MIN_REBASED_SPAN));
    }
}
