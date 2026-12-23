//! Rules for the hard cases of design 7.4: star fields and groups of
//! parallel hairs.

use std::collections::VecDeque;

use inverso_core::FilmType;

use super::background::FACTOR;
use super::candidates::Candidates;
use super::density::Polarity;
use super::noise::{median_of, percentile_of};
use super::output::DefectClass;
use super::params::{DetectParams, scaled_area, scaled_px};
use super::regions::Region;
use crate::components::{Run, runs_overlap};
use crate::mask::{grow, merged};

/// Percentiles of the frame background that set its density range.
const RANGE_PERCENTILES: (f32, f32) = (0.01, 0.99);

/// Cells of the frame where many small spots on a low density (dark in
/// the positive) look like stars. Dust there gets a higher bias.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StarField {
    cell_px: usize,
    columns: usize,
    suspected: Vec<bool>,
}

impl StarField {
    /// Finds the star field cells. Stars have the polarity of dust only on
    /// a negative, so a slide film has no star field.
    pub(crate) fn find(
        candidates: &Candidates,
        film_type: FilmType,
        params: &DetectParams,
        scale: f32,
    ) -> Self {
        let cell_px = scaled_px(params.star_cell_px, scale);
        let (width, height) = (candidates.d_w.width(), candidates.d_w.height());
        let (columns, rows) = (width.div_ceil(cell_px), height.div_ceil(cell_px));
        let mut field = Self {
            cell_px,
            columns,
            suspected: vec![false; columns * rows],
        };
        if film_type.is_slide() {
            return field;
        }

        let low_levels = low_density_cells(candidates, cell_px, columns, rows, params);
        let (min_area, max_area) = (
            params.scaled_min_area(scale),
            scaled_area(params.max_spot_area_px, scale),
        );
        let mut counts = vec![0usize; columns * rows];
        for spot in candidates.spots.get(Polarity::DensityUp) {
            if (min_area..=max_area).contains(&(spot.area as f32)) {
                let bounds = spot.bounding_box;
                let x = (bounds.left + bounds.right) as f32 / 2.0;
                let y = (bounds.top + bounds.bottom) as f32 / 2.0;
                counts[field.cell_of(x, y)] += 1;
            }
        }
        // The full cell area, so the smaller edge cells need more spots.
        let limit = params.star_field_density_per_mp * (cell_px * cell_px) as f32 / 1e6;
        for (index, suspected) in field.suspected.iter_mut().enumerate() {
            *suspected = low_levels[index] && counts[index] as f32 > limit;
        }
        field
    }

    fn cell_of(&self, x: f32, y: f32) -> usize {
        let rows = self.suspected.len() / self.columns;
        let column = (x as usize / self.cell_px).min(self.columns - 1);
        let row = (y as usize / self.cell_px).min(rows - 1);
        row * self.columns + column
    }

    /// Returns `true` if the center of `region` is in a star field cell.
    pub(crate) fn contains(&self, region: &Region) -> bool {
        let moments = region.moments();
        self.suspected[self.cell_of(moments.center_x, moments.center_y)]
    }

    pub(crate) fn is_empty(&self) -> bool {
        !self.suspected.contains(&true)
    }
}

/// For each cell: `true` if its median background is in the lowest part of
/// the frame density range. The background is at quarter resolution.
fn low_density_cells(
    candidates: &Candidates,
    cell_px: usize,
    columns: usize,
    rows: usize,
    params: &DetectParams,
) -> Vec<bool> {
    let median = candidates.background.median();
    let mut levels = median.data().to_vec();
    let low = percentile_of(&mut levels, RANGE_PERCENTILES.0).unwrap_or(0.0);
    let high = percentile_of(&mut levels, RANGE_PERCENTILES.1).unwrap_or(0.0);
    let limit = low + params.star_low_density_fraction * (high - low);
    let cell = cell_px.div_ceil(FACTOR);
    (0..rows * columns)
        .map(|index| {
            let (left, top) = ((index % columns) * cell, (index / columns) * cell);
            let right = (left + cell).min(median.width());
            let bottom = (top + cell).min(median.height());
            let mut values: Vec<f32> = (top..bottom)
                .flat_map(|y| median.row(y)[left..right].iter().copied())
                .collect();
            median_of(&mut values).is_some_and(|level| level < limit)
        })
        .collect()
}

/// Removes each group of parallel hairs of a similar length that are near
/// each other. A real hair of a person is often in such a group; a hair on
/// the film is alone. Short texture lines next to a long hair on the film
/// do not make a group with it.
///
/// The rule uses all hair candidates before the score, so it does not
/// change with the sensitivity.
pub(crate) fn reject_parallel_hairs(regions: &mut Vec<Region>, params: &DetectParams, scale: f32) {
    let hairs: Vec<usize> = (0..regions.len())
        .filter(|&i| regions[i].class == DefectClass::Hair)
        .collect();
    if hairs.len() < params.parallel_group_size {
        return;
    }
    let distance = scaled_px(params.parallel_distance_px, scale) as u32;
    // No image limit: the grown pixels only meet the pixels of other hairs.
    let (width, height) = (u32::MAX, u32::MAX);
    let angles: Vec<f32> = hairs
        .iter()
        .map(|&i| regions[i].moments().angle_deg())
        .collect();
    let grown: Vec<Vec<Run>> = hairs
        .iter()
        .map(|&i| {
            let runs = regions[i].runs.iter();
            merged(
                runs.flat_map(|run| grow(run, distance, width, height))
                    .collect(),
            )
        })
        .collect();
    let is_neighbor = |a: usize, b: usize| {
        let (first, second) = (&regions[hairs[a]], &regions[hairs[b]]);
        let angle = (angles[a] - angles[b]).rem_euclid(180.0);
        let lengths = (
            first.length_px.unwrap_or(0.0),
            second.length_px.unwrap_or(0.0),
        );
        let ratio = lengths.0.max(lengths.1) / lengths.0.min(lengths.1).max(1.0);
        angle.min(180.0 - angle) <= params.parallel_angle_deg
            && ratio <= params.parallel_length_ratio
            && first.bounding_box.is_near(&second.bounding_box, distance)
            && runs_overlap(&grown[a], &second.runs)
    };

    let mut group_of = vec![usize::MAX; hairs.len()];
    let mut reject = Vec::new();
    for start in 0..hairs.len() {
        if group_of[start] != usize::MAX {
            continue;
        }
        let mut members = vec![start];
        let mut queue = VecDeque::from([start]);
        group_of[start] = start;
        while let Some(current) = queue.pop_front() {
            for (other, group) in group_of.iter_mut().enumerate() {
                if *group == usize::MAX && is_neighbor(current, other) {
                    *group = start;
                    members.push(other);
                    queue.push_back(other);
                }
            }
        }
        if members.len() >= params.parallel_group_size {
            reject.extend(members.iter().map(|&member| hairs[member]));
        }
    }
    reject.sort_unstable();
    for index in reject.into_iter().rev() {
        regions.remove(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::BoundingBox;

    /// Horizontal hair of 300 × 10 px at row `top`.
    fn hair(top: u32) -> Region {
        hair_of_length(top, 300)
    }

    fn hair_of_length(top: u32, length: u32) -> Region {
        let runs: Vec<Run> = (top..top + 10)
            .map(|y| Run {
                y,
                x_start: 100,
                x_end: 100 + length,
            })
            .collect();
        Region {
            class: DefectClass::Hair,
            polarity: Polarity::DensityUp,
            area: 10 * length as usize,
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            length_px: Some(length as f32),
            fit_residual_px: 3.0,
            line_z: None,
        }
    }

    #[test]
    fn three_near_parallel_hairs_are_rejected_and_two_are_kept() {
        let params = DetectParams::default();
        let mut three = vec![hair(100), hair(125), hair(150), hair(600)];
        reject_parallel_hairs(&mut three, &params, 1.0);
        assert_eq!(three.len(), 1);
        assert_eq!(three[0].bounding_box.top, 600);

        let mut two = vec![hair(100), hair(125), hair(400)];
        reject_parallel_hairs(&mut two, &params, 1.0);
        assert_eq!(two.len(), 3);
    }

    #[test]
    fn a_long_hair_next_to_short_lines_is_kept() {
        let params = DetectParams::default();
        let mut regions = vec![
            hair_of_length(100, 1200),
            hair_of_length(125, 80),
            hair_of_length(150, 80),
        ];
        reject_parallel_hairs(&mut regions, &params, 1.0);
        assert_eq!(regions.len(), 3);
    }
}
