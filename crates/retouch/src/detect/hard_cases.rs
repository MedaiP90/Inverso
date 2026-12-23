//! Rules for the hard cases of design 7.4: star fields, patterns of
//! repeated spots and groups of parallel hairs.

use std::collections::{HashMap, VecDeque};
use std::iter;

use inverso_core::FilmType;
use rayon::iter::{IntoParallelIterator, ParallelIterator};

use super::background::FACTOR;
use super::candidates::Candidates;
use super::density::Polarity;
use super::noise::{median_of, percentile_of};
use super::output::DefectClass;
use super::params::{DetectParams, scaled_area, scaled_length, scaled_px};
use super::regions::Region;
use crate::components::{BoundingBox, Component, Run, runs_overlap};
use crate::mask::{grow, merged};

/// Percentiles of the frame background that set its density range.
const RANGE_PERCENTILES: (f32, f32) = (0.01, 0.99);

/// The spots with an area that dust can have, with their index in `spots`.
fn dust_sized_spots<'a>(
    spots: &'a [Component],
    params: &DetectParams,
    scale: f32,
) -> impl Iterator<Item = (usize, &'a Component)> {
    let areas = params.scaled_min_area(scale)..=scaled_area(params.max_spot_area_px, scale);
    spots
        .iter()
        .enumerate()
        .filter(move |(_, spot)| areas.contains(&(spot.area as f32)))
}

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
        let mut counts = vec![0usize; columns * rows];
        let spots = candidates.spots.get(Polarity::DensityUp);
        for (_, spot) in dust_sized_spots(spots, params, scale) {
            let (x, y) = spot.bounding_box.center();
            counts[field.cell_of(x, y)] += 1;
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

/// Spots that repeat with the same size, contrast and spacing, as in polka
/// dots, fabric or a mesh. Dust is random, so it does not make a pattern.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpotPattern {
    /// Index of each member in the spot candidates, by its box. A dust
    /// region has the pixels of its spot, so the box finds it again.
    members: HashMap<BoundingBox, usize>,
}

impl SpotPattern {
    /// Finds the pattern members in the `DensityUp` spot candidates.
    ///
    /// The rule uses all candidates before the score, so it does not change
    /// with the sensitivity.
    pub(crate) fn find(spots: &[Component], params: &DetectParams, scale: f32) -> Self {
        let grid = SpotGrid::new(spots, params, scale);
        let nearest: Vec<Option<f32>> = (0..grid.spots.len())
            .into_par_iter()
            .map(|spot| {
                let distances = grid.similar_neighbors(spot).map(|(_, distance)| distance);
                distances.min_by(f32::total_cmp)
            })
            .collect();
        let regular_groups: Vec<Vec<usize>> = (0..grid.spots.len())
            .into_par_iter()
            .filter_map(|spot| {
                let neighbors = grid.similar_neighbors(spot).map(|(other, _)| other);
                let group: Vec<usize> = iter::once(spot).chain(neighbors).collect();
                if group.len() <= params.pattern_min_neighbors {
                    return None;
                }
                regular_members(&group, &nearest, params)
            })
            .collect();
        let members = regular_groups
            .into_iter()
            .flatten()
            .map(|member| {
                let (index, spot) = grid.spots[member];
                (spot.bounding_box, index)
            })
            .collect();
        Self { members }
    }

    /// Returns `true` if `region` is a spot of a pattern.
    pub(crate) fn contains(&self, region: &Region) -> bool {
        self.members.contains_key(&region.bounding_box)
    }
}

/// Dust-sized spots in square cells with the side of the search radius, so
/// all neighbors of a spot are in its cell and the 8 cells around it.
struct SpotGrid<'a> {
    /// The spots with their index in the spot candidates.
    spots: Vec<(usize, &'a Component)>,
    /// Positions in `spots`, by cell column and row.
    cells: HashMap<(i32, i32), Vec<usize>>,
    params: &'a DetectParams,
    radius: f32,
    min_gap: f32,
}

impl<'a> SpotGrid<'a> {
    fn new(spots: &'a [Component], params: &'a DetectParams, scale: f32) -> Self {
        let mut grid = Self {
            spots: dust_sized_spots(spots, params, scale).collect(),
            cells: HashMap::new(),
            params,
            radius: scaled_length(params.pattern_radius_px, scale),
            min_gap: scaled_length(params.pattern_min_gap_px, scale),
        };
        for (position, (_, spot)) in grid.spots.iter().enumerate() {
            let cell = grid.cell_of(spot);
            grid.cells.entry(cell).or_default().push(position);
        }
        grid
    }

    fn cell_of(&self, spot: &Component) -> (i32, i32) {
        let (x, y) = spot.bounding_box.center();
        ((x / self.radius) as i32, (y / self.radius) as i32)
    }

    /// The neighbors of the spot at `position` with a similar area and
    /// peak: their positions and distances.
    fn similar_neighbors(&self, position: usize) -> impl Iterator<Item = (usize, f32)> {
        let (_, spot) = self.spots[position];
        let (x, y) = spot.bounding_box.center();
        let (column, row) = self.cell_of(spot);
        (row - 1..=row + 1)
            .flat_map(move |row| (column - 1..=column + 1).map(move |column| (column, row)))
            .filter_map(|cell| self.cells.get(&cell))
            .flatten()
            .filter_map(move |&other_position| {
                let (_, other) = self.spots[other_position];
                let (other_x, other_y) = other.bounding_box.center();
                let distance = (other_x - x).hypot(other_y - y);
                let area_ratio = other.area as f32 / spot.area as f32;
                let similar = other_position != position
                    && distance > self.min_gap
                    && distance <= self.radius
                    && self.params.pattern_area_ratio.contains(&area_ratio)
                    && self
                        .params
                        .pattern_peak_ratio
                        .contains(&(other.peak / spot.peak));
                similar.then_some((other_position, distance))
            })
    }
}

/// The spots of `group` with about the median spacing of the group, or
/// `None` if they are too few for a pattern. `nearest` has the distance of
/// each spot to its nearest similar neighbor.
///
/// Dust on a pattern joins the groups of the spots around it. The median
/// keeps such a group regular, and the dust itself has another spacing, so
/// it does not become a member.
fn regular_members(
    group: &[usize],
    nearest: &[Option<f32>],
    params: &DetectParams,
) -> Option<Vec<usize>> {
    let spacing: Option<Vec<f32>> = group.iter().map(|&member| nearest[member]).collect();
    let spacing = spacing?;
    let median = median_of(&mut spacing.clone())?;
    let tolerance = params.pattern_spacing_tolerance * median;
    let regular: Vec<usize> = group
        .iter()
        .zip(&spacing)
        .filter(|(_, distance)| (*distance - median).abs() <= tolerance)
        .map(|(member, _)| *member)
        .collect();
    let needed = params.pattern_regular_share * group.len() as f32;
    (regular.len() as f32 >= needed).then_some(regular)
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
    use super::super::test_support::Random;
    use super::*;

    const DOT_SIDE: u32 = 8;

    /// Dot of `width` × `height` px with its top left pixel at (`left`, `top`).
    fn dot(left: u32, top: u32, width: u32, height: u32) -> Component {
        let runs: Vec<Run> = (top..top + height)
            .map(|y| Run {
                y,
                x_start: left,
                x_end: left + width,
            })
            .collect();
        Component {
            area: (width * height) as usize,
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            peak: 10.0,
        }
    }

    /// Grid of equal dots with `spacing` px between their centers.
    fn dot_grid(columns: u32, rows: u32, spacing: u32) -> Vec<Component> {
        (0..columns * rows)
            .map(|k| {
                let (left, top) = (k % columns * spacing, k / columns * spacing);
                dot(left, top, DOT_SIDE, DOT_SIDE)
            })
            .collect()
    }

    fn members_of(spots: &[Component]) -> Vec<usize> {
        let pattern = SpotPattern::find(spots, &DetectParams::default(), 1.0);
        let mut members: Vec<usize> = pattern.members.into_values().collect();
        members.sort_unstable();
        members
    }

    #[test]
    fn all_dots_of_a_regular_grid_are_pattern_members() {
        let all: Vec<usize> = (0..25).collect();
        assert_eq!(members_of(&dot_grid(5, 5, 60)), all);
    }

    #[test]
    fn dots_at_random_positions_are_not_a_pattern() {
        // Some random sets are regular by chance, but not this seed.
        let mut random = Random::new(7);
        let mut position = || (random.uniform() * 240.0) as u32;
        let spots: Vec<Component> = (0..25)
            .map(|_| dot(position(), position(), DOT_SIDE, DOT_SIDE))
            .collect();
        assert_eq!(members_of(&spots), []);
    }

    #[test]
    fn dots_of_another_size_are_not_similar_neighbors() {
        // Dots of the same size also make a regular grid, on the diagonals.
        // At this spacing, too few of them are in the search radius.
        let spacing = 105;
        let mut spots = dot_grid(5, 5, spacing);
        assert_eq!(members_of(&spots).len(), 25);
        for (k, spot) in spots.iter_mut().enumerate().skip(1).step_by(2) {
            let bounds = dot_grid(5, 5, spacing)[k].bounding_box;
            *spot = dot(bounds.left, bounds.top, 2 * DOT_SIDE, DOT_SIDE);
        }
        assert_eq!(members_of(&spots), []);
    }

    #[test]
    fn dots_with_two_similar_neighbors_are_not_a_pattern() {
        // Only the next dot on each side is in the search radius.
        assert_eq!(members_of(&dot_grid(10, 1, 120)), []);
    }

    #[test]
    fn dots_nearer_than_the_smallest_gap_are_not_counted() {
        let fragments = |spacing: u32| -> Vec<Component> {
            (0..9u32)
                .map(|k| dot(k % 3 * spacing, k / 3 * spacing, 4, 4))
                .collect()
        };
        assert_eq!(members_of(&fragments(8)), []);
        assert_eq!(members_of(&fragments(60)), (0..9).collect::<Vec<_>>());
    }

    #[test]
    fn a_similar_speck_between_the_dots_is_not_a_pattern_member() {
        let mut spots = dot_grid(6, 6, 60);
        spots.push(dot(150, 150, DOT_SIDE, DOT_SIDE));
        let members = members_of(&spots);
        assert!(!members.contains(&36), "{members:?}");
        // The four dots around the speck lose their regular spacing.
        assert_eq!(members.len(), 32);
    }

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
