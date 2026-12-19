//! Grayscale morphology with octagon structuring elements.
//!
//! An octagon is the Minkowski sum of four short lines. The filter runs in
//! tiles that stay in the CPU cache, and each line is a max or
//! min of shifted rows, which the compiler vectorizes. For the short lines
//! of the detector (radius 6 or less) this is faster than the
//! van Herk/Gil-Werman algorithm, which needs three full-size planes per
//! line and is limited by the memory speed. Pixels outside the image are
//! neutral: they never win a max or a min, and nothing wraps around.
//!
//! If this filter gives wrong results or is slow on another CPU, go back to
//! the van Herk/Gil-Werman line filter of commit `9c95533`.

use std::collections::VecDeque;
use std::f32::consts::FRAC_1_SQRT_2;

use inverso_core::OctagonLines;
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;

use super::plane::Plane;

/// Direction of a line structuring element. The angles are on screen
/// (y points down).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Direction {
    /// 0°.
    Horizontal,
    /// 45°: up to the right.
    Rising,
    /// 90°.
    Vertical,
    /// 135°: down to the right.
    Falling,
}

impl Direction {
    /// Change of x and y for one step along the line.
    fn unit_step(self) -> (isize, isize) {
        match self {
            Self::Horizontal => (1, 0),
            Self::Rising => (-1, 1),
            Self::Vertical => (0, 1),
            Self::Falling => (1, 1),
        }
    }
}

/// Max (dilation) or min (erosion).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Extremum {
    Max,
    Min,
}

impl Extremum {
    /// Value that never wins.
    fn neutral(self) -> f32 {
        match self {
            Self::Max => f32::NEG_INFINITY,
            Self::Min => f32::INFINITY,
        }
    }
}

/// Octagon made of four lines (0°, 45°, 90°, 135°): their Minkowski sum.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Octagon {
    straight: usize,
    diagonal: usize,
}

impl Octagon {
    /// Nearly regular octagon with the inner radius `radius`: the
    /// horizontal and vertical half lines plus two diagonal half lines
    /// reach `radius`, and the diagonal sides are at about `radius` too.
    pub(crate) fn new(radius: usize) -> Self {
        let diagonal = (radius as f32 * (1.0 - FRAC_1_SQRT_2)).round() as usize;
        Self {
            straight: radius - 2 * diagonal,
            diagonal,
        }
    }

    /// Largest offset in x or y.
    pub(crate) fn extent(self) -> usize {
        self.straight + 2 * self.diagonal
    }

    /// The octagon in the form of the filter interface of other processors.
    pub(crate) fn lines_shape(self) -> OctagonLines {
        OctagonLines {
            straight: self.straight,
            diagonal: self.diagonal,
        }
    }

    fn lines(self) -> [(Direction, usize); 4] {
        [
            (Direction::Horizontal, self.straight),
            (Direction::Vertical, self.straight),
            (Direction::Rising, self.diagonal),
            (Direction::Falling, self.diagonal),
        ]
    }
}

/// Output rows and columns of one tile of the octagon filter. A tile with
/// its border and its two work buffers stays in the CPU cache.
const OCTAGON_STRIP_ROWS: usize = 64;
const OCTAGON_TILE_COLUMNS: usize = 512;

/// Max or min over the octagon.
fn octagon_filter(plane: &Plane, octagon: Octagon, extremum: Extremum) -> Plane {
    // One copy for each extremum, so the inner loops have no branch.
    match extremum {
        Extremum::Max => octagon_filter_with(plane, octagon, extremum.neutral(), f32::max),
        Extremum::Min => octagon_filter_with(plane, octagon, extremum.neutral(), f32::min),
    }
}

/// Octagon filter with `pick` (max or min) and its `neutral` value.
///
/// Each strip copies its rows and `extent` border rows and columns into a
/// buffer with a neutral border, then applies the four lines one after the
/// other. The values outside the buffer are never needed for the output
/// rows, because the whole octagon reaches at most `extent` pixels.
fn octagon_filter_with(
    plane: &Plane,
    octagon: Octagon,
    neutral: f32,
    pick: impl Fn(f32, f32) -> f32 + Copy + Sync,
) -> Plane {
    let (width, height) = (plane.width(), plane.height());
    let pad = octagon.extent();
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(OCTAGON_STRIP_ROWS * width.max(1))
        .enumerate()
        .for_each_init(
            || (Vec::new(), Vec::new()),
            |(front, back), (index, out)| {
                let first = index * OCTAGON_STRIP_ROWS;
                let rows = out.len() / width;
                let buffer_rows = rows + 2 * pad;
                for left in (0..width).step_by(OCTAGON_TILE_COLUMNS) {
                    let columns = OCTAGON_TILE_COLUMNS.min(width - left);
                    let stride = columns + 2 * pad;
                    front.clear();
                    front.resize(buffer_rows * stride, neutral);
                    // Image columns `left - pad .. left + columns + pad`, clipped.
                    let source_start = left.saturating_sub(pad);
                    let source_end = (left + columns + pad).min(width);
                    let offset = source_start + pad - left;
                    for row in 0..buffer_rows {
                        let y = (first + row).checked_sub(pad).filter(|&y| y < height);
                        if let Some(y) = y {
                            front[row * stride + offset..][..source_end - source_start]
                                .copy_from_slice(&plane.row(y)[source_start..source_end]);
                        }
                    }
                    for (direction, radius) in octagon.lines() {
                        back.clone_from(front);
                        let (dx, dy) = direction.unit_step();
                        for t in 1..=radius as isize {
                            for sign in [1, -1] {
                                let shift = (sign * t * dx, sign * t * dy);
                                pick_shifted(back, front, stride, buffer_rows, shift, pick);
                            }
                        }
                        std::mem::swap(front, back);
                    }
                    for (row, out_row) in out.chunks_exact_mut(width).enumerate() {
                        out_row[left..left + columns]
                            .copy_from_slice(&front[(row + pad) * stride + pad..][..columns]);
                    }
                }
            },
        );
    Plane::from_data(width, height, data)
}

/// `target[r][c] = pick(target[r][c], source[r + dy][c + dx])` for each
/// position where the source pixel is inside the buffer of `rows` rows of
/// `stride` values.
fn pick_shifted(
    target: &mut [f32],
    source: &[f32],
    stride: usize,
    rows: usize,
    (dx, dy): (isize, isize),
    pick: impl Fn(f32, f32) -> f32,
) {
    let range = |shift: isize, size: usize| {
        let start = (-shift).max(0) as usize;
        let end = (size as isize - shift.max(0)).max(start as isize) as usize;
        start..end
    };
    let columns = range(dx, stride);
    for row in range(dy, rows) {
        let source_row = (row as isize + dy) as usize * stride;
        let source_start = (source_row as isize + columns.start as isize + dx) as usize;
        let target_row = &mut target[row * stride..][columns.clone()];
        let source_row = &source[source_start..][..target_row.len()];
        for (value, &other) in target_row.iter_mut().zip(source_row) {
            *value = pick(*value, other);
        }
    }
}

pub(crate) fn dilate(plane: &Plane, octagon: Octagon) -> Plane {
    octagon_filter(plane, octagon, Extremum::Max)
}

pub(crate) fn erode(plane: &Plane, octagon: Octagon) -> Plane {
    octagon_filter(plane, octagon, Extremum::Min)
}

/// Erosion then dilation: removes bright details smaller than the octagon.
pub(crate) fn opening(plane: &Plane, octagon: Octagon) -> Plane {
    dilate(&erode(plane, octagon), octagon)
}

/// Dilation then erosion: removes dark details smaller than the octagon.
pub(crate) fn closing(plane: &Plane, octagon: Octagon) -> Plane {
    erode(&dilate(plane, octagon), octagon)
}

/// White top-hat by reconstruction: `plane` minus the geodesic
/// reconstruction of `marker` under `plane`. With an erosion as the
/// marker, a bright shape that holds the octagon comes back whole, so its
/// rim leaves no residual; a smaller bright detail does not come back.
/// The dark details of a plane are the white top-hat of its negative.
pub(crate) fn white_top_hat(plane: &Plane, marker: &Plane) -> Plane {
    let rebuilt = reconstruct_by_dilation(marker, plane);
    Plane::from_fn(plane.width(), plane.height(), |x, y| {
        plane.get(x, y) - rebuilt.get(x, y)
    })
}

/// Rows and columns of one tile of the parallel reconstruction. A tile
/// stays in the CPU cache.
const RECONSTRUCTION_TILE_ROWS: usize = 256;
const RECONSTRUCTION_TILE_COLUMNS: usize = 512;

/// Exact grayscale reconstruction of `marker` under `mask` (8-connected).
/// `marker` must not be above `mask`.
///
/// The tiles run in parallel, each alone. A flood path can be long (on
/// large flat areas) and cross tiles, so a queue then floods on from the
/// tile edges over the whole plane.
fn reconstruct_by_dilation(marker: &Plane, mask: &Plane) -> Plane {
    let (width, height) = (mask.width(), mask.height());
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(RECONSTRUCTION_TILE_ROWS * width.max(1))
        .enumerate()
        .for_each(|(index, out)| {
            let first = index * RECONSTRUCTION_TILE_ROWS;
            let rows = first..first + out.len() / width;
            for left in (0..width).step_by(RECONSTRUCTION_TILE_COLUMNS) {
                let columns = left..(left + RECONSTRUCTION_TILE_COLUMNS).min(width);
                let tile = reconstruct_window(marker, mask, rows.clone(), columns.clone());
                let stride = columns.len() + 2;
                for (row, out_row) in out.chunks_exact_mut(width).enumerate() {
                    let start = (row + 1) * stride + 1;
                    out_row[columns.clone()].copy_from_slice(&tile[start..][..columns.len()]);
                }
            }
        });
    let tiled = Plane::from_data(width, height, data);
    let mut value = padded(&tiled, 0..height, 0..width);
    let mask = padded(mask, 0..height, 0..width);
    let stride = width + 2;
    let on_edge =
        |position: usize, size: usize| position.is_multiple_of(size) || position % size == size - 1;
    let queue = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            on_edge(y, RECONSTRUCTION_TILE_ROWS) || on_edge(x, RECONSTRUCTION_TILE_COLUMNS)
        })
        .map(|(x, y)| (y + 1) * stride + x + 1)
        .collect();
    flood(&mut value, &mask, stride, queue);
    let mut data = Vec::with_capacity(width * height);
    for row in 1..=height {
        data.extend_from_slice(&value[row * stride + 1..][..width]);
    }
    Plane::from_data(width, height, data)
}

/// The window `rows` × `columns` of `plane` with a border of one pixel on
/// each side at `-∞`: so no flood step needs a bounds check, and the
/// border never changes.
fn padded(
    plane: &Plane,
    rows: std::ops::Range<usize>,
    columns: std::ops::Range<usize>,
) -> Vec<f32> {
    let width = columns.len();
    let stride = width + 2;
    let mut data = vec![f32::NEG_INFINITY; stride * (rows.len() + 2)];
    for (row, y) in rows.enumerate() {
        let start = (row + 1) * stride + 1;
        data[start..start + width].copy_from_slice(&plane.row(y)[columns.clone()]);
    }
    data
}

/// Reconstruction of the window `rows` × `columns` alone, with the hybrid algorithm of
/// Vincent (1993): one raster scan, one reverse scan, then a queue for the
/// pixels that can still grow. The result has the border of [`padded`].
fn reconstruct_window(
    marker: &Plane,
    mask: &Plane,
    rows: std::ops::Range<usize>,
    columns: std::ops::Range<usize>,
) -> Vec<f32> {
    let width = columns.len();
    let stride = width + 2;
    let count = rows.len();
    let mut value = padded(marker, rows.clone(), columns.clone());
    let mask = padded(mask, rows, columns);
    let mask_row = |row: usize| &mask[row * stride..][..stride];

    for row in 1..=count {
        let (before, rest) = value.split_at_mut(row * stride);
        let previous = &before[(row - 1) * stride..];
        let current = &mut rest[..stride];
        let limit = mask_row(row);
        for x in 1..=width {
            let best = current[x]
                .max(current[x - 1])
                .max(previous[x - 1])
                .max(previous[x])
                .max(previous[x + 1]);
            current[x] = best.min(limit[x]);
        }
    }
    let mut queue = VecDeque::new();
    for row in (1..=count).rev() {
        let (head, tail) = value.split_at_mut((row + 1) * stride);
        let current = &mut head[row * stride..];
        let next = &tail[..stride];
        let (limit, next_limit) = (mask_row(row), mask_row(row + 1));
        for x in (1..=width).rev() {
            let best = current[x]
                .max(current[x + 1])
                .max(next[x - 1])
                .max(next[x])
                .max(next[x + 1]);
            let level = best.min(limit[x]);
            current[x] = level;
            let below = |v: f32, m: f32| v < level && v < m;
            let can_grow = below(current[x + 1], limit[x + 1])
                || below(next[x - 1], next_limit[x - 1])
                || below(next[x], next_limit[x])
                || below(next[x + 1], next_limit[x + 1]);
            if can_grow {
                queue.push_back(row * stride + x);
            }
        }
    }
    flood(&mut value, &mask, stride, queue);
    value
}

/// Floods `value` (padded, under the padded `mask`) from the pixels in
/// `queue` until no pixel can grow.
fn flood(value: &mut [f32], mask: &[f32], stride: usize, mut queue: VecDeque<usize>) {
    let s = stride as isize;
    let neighbors = [-s - 1, -s, -s + 1, -1, 1, s - 1, s, s + 1];
    while let Some(i) = queue.pop_front() {
        let level = value[i];
        for &offset in &neighbors {
            let n = i.wrapping_add_signed(offset);
            if value[n] < level && value[n] != mask[n] {
                value[n] = level.min(mask[n]);
                queue.push_back(n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::test_support::Random;
    use super::*;

    fn random_plane(width: usize, height: usize, seed: u64) -> Plane {
        let mut random = Random::new(seed);
        let data = (0..width * height).map(|_| random.uniform()).collect();
        Plane::from_data(width, height, data)
    }

    /// Max or min over a set of offsets, skipping pixels outside the image.
    fn brute_force(plane: &Plane, offsets: &BTreeSet<(isize, isize)>, extremum: Extremum) -> Plane {
        let (width, height) = (plane.width() as isize, plane.height() as isize);
        let pick = match extremum {
            Extremum::Max => f32::max,
            Extremum::Min => f32::min,
        };
        Plane::from_fn(plane.width(), plane.height(), |x, y| {
            offsets
                .iter()
                .map(|&(dx, dy)| (x as isize + dx, y as isize + dy))
                .filter(|&(px, py)| (0..width).contains(&px) && (0..height).contains(&py))
                .map(|(px, py)| plane.get(px as usize, py as usize))
                .fold(extremum.neutral(), pick)
        })
    }

    fn line_offsets(direction: Direction, radius: usize) -> BTreeSet<(isize, isize)> {
        let (dx, dy) = direction.unit_step();
        let radius = radius as isize;
        (-radius..=radius).map(|t| (t * dx, t * dy)).collect()
    }

    fn octagon_offsets(octagon: Octagon) -> BTreeSet<(isize, isize)> {
        let mut offsets = BTreeSet::from([(0, 0)]);
        for (direction, radius) in octagon.lines() {
            let line = line_offsets(direction, radius);
            offsets = offsets
                .iter()
                .flat_map(|&(x, y)| line.iter().map(move |&(dx, dy)| (x + dx, y + dy)))
                .collect();
        }
        offsets
    }

    #[test]
    fn octagon_dilation_and_erosion_match_brute_force() {
        // Planes with more rows than one strip, more columns than one tile,
        // and fewer pixels than the octagon.
        for (width, height, seed) in [
            (41, 29, 5),
            (23, 2 * OCTAGON_STRIP_ROWS + 9, 6),
            (2 * OCTAGON_TILE_COLUMNS + 9, 11, 8),
            (5, 3, 7),
        ] {
            let plane = random_plane(width, height, seed);
            for radius in [1, 2, 3, 5, 6, 10, 16] {
                let octagon = Octagon::new(radius);
                let offsets = octagon_offsets(octagon);
                assert_eq!(
                    dilate(&plane, octagon),
                    brute_force(&plane, &offsets, Extremum::Max),
                    "{width}x{height} radius {radius}"
                );
                assert_eq!(
                    erode(&plane, octagon),
                    brute_force(&plane, &offsets, Extremum::Min),
                    "{width}x{height} radius {radius}"
                );
            }
        }
    }

    #[test]
    fn octagon_reaches_its_radius_on_the_axes_and_the_diagonals() {
        for radius in [3, 6, 10, 16] {
            let octagon = Octagon::new(radius);
            assert_eq!(octagon.extent(), radius);
            let diagonal = (octagon.straight + octagon.diagonal) as f32 * std::f32::consts::SQRT_2;
            assert!(
                (diagonal - radius as f32).abs() <= 1.5,
                "radius {radius}: {diagonal}"
            );
        }
    }

    #[test]
    fn reconstruction_matches_repeated_geodesic_dilation() {
        let mask = random_plane(37, 23, 8);
        let marker = erode(&mask, Octagon::new(3));
        let mut expected = marker.clone();
        loop {
            // Octagon of radius 1: the 3 × 3 square.
            let dilated = dilate(&expected, Octagon::new(1));
            let next = Plane::from_fn(37, 23, |x, y| dilated.get(x, y).min(mask.get(x, y)));
            if next == expected {
                break;
            }
            expected = next;
        }
        assert_eq!(reconstruct_by_dilation(&marker, &mask), expected);
    }

    #[test]
    fn reconstruction_floods_across_the_tiles() {
        let (width, height) = (
            RECONSTRUCTION_TILE_COLUMNS + 37,
            RECONSTRUCTION_TILE_ROWS + 11,
        );
        let mask = random_plane(width, height, 9);
        // One seed only: its flood paths cross the tile edges.
        let lowest = mask.data().iter().copied().fold(f32::INFINITY, f32::min);
        let marker = Plane::from_fn(width, height, |x, y| {
            if (x, y) == (0, 0) {
                mask.get(0, 0)
            } else {
                lowest
            }
        });
        let mut expected = marker.clone();
        loop {
            let dilated = dilate(&expected, Octagon::new(1));
            let next = Plane::from_fn(width, height, |x, y| dilated.get(x, y).min(mask.get(x, y)));
            if next == expected {
                break;
            }
            expected = next;
        }
        assert_eq!(reconstruct_by_dilation(&marker, &mask), expected);
    }

    #[test]
    fn top_hat_ignores_the_rim_of_a_shape_larger_than_the_octagon() {
        let plane = Plane::from_fn(60, 60, |x, y| {
            let (dx, dy) = (x as f32 - 30.0, y as f32 - 30.0);
            if dx * dx + dy * dy <= 400.0 { 1.0 } else { 0.0 }
        });
        let white = white_top_hat(&plane, &erode(&plane, Octagon::new(16)));
        assert!(white.data().iter().all(|&value| value == 0.0));
    }

    #[test]
    fn top_hat_keeps_a_small_bright_detail_only() {
        let mut data = vec![1.0; 21 * 21];
        data[10 * 21 + 10] = 3.0;
        data[2 * 21 + 2] = 0.0;
        let plane = Plane::from_data(21, 21, data);
        let white = white_top_hat(&plane, &erode(&plane, Octagon::new(3)));
        assert_eq!(white.get(10, 10), 2.0);
        assert_eq!(white.get(2, 2), 0.0);
        assert_eq!(white.get(15, 15), 0.0);
    }
}
