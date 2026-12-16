//! Grayscale morphology with line and octagon structuring elements.
//!
//! The line max and min use the van Herk/Gil-Werman algorithm: three
//! operations per pixel for any line length. Pixels outside the image are
//! neutral: they never win a max or a min, and nothing wraps around.

use std::collections::VecDeque;
use std::f32::consts::FRAC_1_SQRT_2;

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
    /// Change of x for one step down along the line; `None` for horizontal.
    fn step_x(self) -> Option<isize> {
        match self {
            Self::Horizontal => None,
            Self::Rising => Some(-1),
            Self::Vertical => Some(0),
            Self::Falling => Some(1),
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
    fn apply(self, a: f32, b: f32) -> f32 {
        match self {
            Self::Max => a.max(b),
            Self::Min => a.min(b),
        }
    }

    /// Value that never wins.
    fn neutral(self) -> f32 {
        match self {
            Self::Max => f32::NEG_INFINITY,
            Self::Min => f32::INFINITY,
        }
    }
}

/// Max or min over a centered line of `2 × radius + 1` pixels.
pub(crate) fn line_filter(
    plane: &Plane,
    direction: Direction,
    radius: usize,
    extremum: Extremum,
) -> Plane {
    if radius == 0 {
        return plane.clone();
    }
    match direction.step_x() {
        None => along_rows(plane, radius, extremum),
        Some(step_x) => along_columns(plane, step_x, radius, extremum),
    }
}

/// Block number of each position for blocks of `2 × radius + 1`, made
/// once, because a division per pixel costs more than the filter itself.
fn block_numbers(count: usize, radius: usize) -> Vec<usize> {
    (0..count).map(|i| i / (2 * radius + 1)).collect()
}

/// Window extremum from the block prefix `g` and the block suffix `h`.
/// `a..=b` is the window clipped to the line, `line_start` is the first
/// pixel of the line, and `blocks` gives the block of each position.
fn window_value(
    a: usize,
    b: usize,
    line_start: usize,
    blocks: &[usize],
    extremum: Extremum,
    g: impl Fn(usize) -> f32,
    h: impl Fn(usize) -> f32,
) -> f32 {
    if blocks[a] != blocks[b] {
        return extremum.apply(h(a), g(b));
    }
    // One block: the window starts the block (or the line), or it was
    // clipped at the line end, where the suffix stops.
    if a == line_start || blocks[a] != blocks[a - 1] {
        g(b)
    } else {
        h(a)
    }
}

fn along_rows(plane: &Plane, radius: usize, extremum: Extremum) -> Plane {
    let (width, height) = (plane.width(), plane.height());
    let blocks = block_numbers(width, radius);
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(width).enumerate().for_each_init(
        || (vec![0.0; width], vec![0.0; width]),
        |(g, h), (y, out)| {
            let source = plane.row(y);
            for x in 0..width {
                g[x] = if x == 0 || blocks[x] != blocks[x - 1] {
                    source[x]
                } else {
                    extremum.apply(g[x - 1], source[x])
                };
            }
            for x in (0..width).rev() {
                h[x] = if x == width - 1 || blocks[x] != blocks[x + 1] {
                    source[x]
                } else {
                    extremum.apply(h[x + 1], source[x])
                };
            }
            for (x, value) in out.iter_mut().enumerate() {
                let (a, b) = (x.saturating_sub(radius), (x + radius).min(width - 1));
                *value = window_value(a, b, 0, &blocks, extremum, |i| g[i], |i| h[i]);
            }
        },
    );
    Plane::from_data(width, height, data)
}

/// Lines with one step down per pixel (vertical and diagonal). The blocks
/// are groups of `2 × radius + 1` rows, so each block of rows runs in
/// parallel and reads whole rows. A line that starts or ends inside a
/// block (at the left or right edge) cuts its block there.
fn along_columns(plane: &Plane, step_x: isize, radius: usize, extremum: Extremum) -> Plane {
    let (width, height) = (plane.width(), plane.height());
    let block = 2 * radius + 1;
    let blocks = block_numbers(height, radius);
    let inside = |x: isize| (0..width as isize).contains(&x);

    let mut g = vec![0.0; width * height];
    g.par_chunks_mut(block * width)
        .enumerate()
        .for_each(|(index, rows)| {
            for row in 0..rows.len() / width {
                let source = plane.row(index * block + row);
                let (done, rest) = rows.split_at_mut(row * width);
                let out = &mut rest[..width];
                if row == 0 {
                    out.copy_from_slice(source);
                    continue;
                }
                let previous = &done[(row - 1) * width..];
                for (x, value) in out.iter_mut().enumerate() {
                    let before = x as isize - step_x;
                    *value = if inside(before) {
                        extremum.apply(source[x], previous[before as usize])
                    } else {
                        source[x]
                    };
                }
            }
        });

    let mut h = vec![0.0; width * height];
    h.par_chunks_mut(block * width)
        .enumerate()
        .for_each(|(index, rows)| {
            let count = rows.len() / width;
            for row in (0..count).rev() {
                let source = plane.row(index * block + row);
                let (head, tail) = rows.split_at_mut((row + 1) * width);
                let out = &mut head[row * width..];
                if row == count - 1 {
                    out.copy_from_slice(source);
                    continue;
                }
                let next = &tail[..width];
                for (x, value) in out.iter_mut().enumerate() {
                    let after = x as isize + step_x;
                    *value = if inside(after) {
                        extremum.apply(source[x], next[after as usize])
                    } else {
                        source[x]
                    };
                }
            }
        });

    Plane::from_fn(width, height, |x, y| {
        let (start, end) = line_ends(x, y, step_x, width, height);
        let a = y.saturating_sub(radius).max(start);
        let b = (y + radius).min(end);
        let column = |row: usize| (x as isize + step_x * (row as isize - y as isize)) as usize;
        let g = |row: usize| g[row * width + column(row)];
        let h = |row: usize| h[row * width + column(row)];
        window_value(a, b, start, &blocks, extremum, g, h)
    })
}

/// First and last row of the line through (`x`, `y`).
fn line_ends(x: usize, y: usize, step_x: isize, width: usize, height: usize) -> (usize, usize) {
    let (room_back, room_forward) = match step_x {
        1 => (x, width - 1 - x),
        -1 => (width - 1 - x, x),
        _ => (usize::MAX, usize::MAX),
    };
    (
        y - y.min(room_back),
        (height - 1).min(y.saturating_add(room_forward)),
    )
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

    fn lines(self) -> [(Direction, usize); 4] {
        [
            (Direction::Horizontal, self.straight),
            (Direction::Vertical, self.straight),
            (Direction::Rising, self.diagonal),
            (Direction::Falling, self.diagonal),
        ]
    }
}

/// Max or min over the octagon. The four lines run one after the other on
/// an image with a neutral border, so a step through a pixel outside the
/// image does not cut the octagon at the edges.
fn octagon_filter(plane: &Plane, octagon: Octagon, extremum: Extremum) -> Plane {
    let pad = octagon.extent();
    let (width, height) = (plane.width(), plane.height());
    let mut work = Plane::from_fn(width + 2 * pad, height + 2 * pad, |x, y| {
        let inside = (pad..pad + width).contains(&x) && (pad..pad + height).contains(&y);
        if inside {
            plane.get(x - pad, y - pad)
        } else {
            extremum.neutral()
        }
    });
    for (direction, radius) in octagon.lines() {
        work = line_filter(&work, direction, radius, extremum);
    }
    Plane::from_fn(width, height, |x, y| work.get(x + pad, y + pad))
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

/// Rows of one strip of the parallel reconstruction.
const STRIP_ROWS: usize = 256;

/// White top-hat by reconstruction: `plane` minus the geodesic
/// reconstruction of `marker` under `plane`. With an erosion as the
/// marker, a bright shape that holds the octagon comes back whole, so its
/// rim leaves no residual; a smaller bright detail does not come back.
/// The dark details of a plane are the white top-hat of its negative.
///
/// `reach` is the longest flood path that must be exact (see
/// [`reconstruct_by_dilation`]).
pub(crate) fn white_top_hat(plane: &Plane, marker: &Plane, reach: usize) -> Plane {
    let rebuilt = reconstruct_by_dilation(marker, plane, reach);
    Plane::from_fn(plane.width(), plane.height(), |x, y| {
        plane.get(x, y) - rebuilt.get(x, y)
    })
}

/// Grayscale reconstruction of `marker` under `mask` (8-connected).
/// `marker` must not be above `mask`.
///
/// Strips of rows run in parallel, each with `reach` extra rows above and
/// below. shortcut: a flood path that leaves the strip and its extra rows
/// is cut, so a pixel can stay lower than the exact value; a path longer
/// than `reach` rows does not matter for spots smaller than the octagon.
/// Make it exact (one strip) if a step needs long flood paths.
fn reconstruct_by_dilation(marker: &Plane, mask: &Plane, reach: usize) -> Plane {
    let (width, height) = (mask.width(), mask.height());
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(STRIP_ROWS * width)
        .enumerate()
        .for_each(|(index, out)| {
            let first = index * STRIP_ROWS;
            let rows = first.saturating_sub(reach)..(first + STRIP_ROWS + reach).min(height);
            let skip = first - rows.start;
            let strip = reconstruct_rows(marker, mask, rows);
            let stride = width + 2;
            for (row, out_row) in out.chunks_exact_mut(width).enumerate() {
                let start = (skip + row + 1) * stride + 1;
                out_row.copy_from_slice(&strip[start..start + width]);
            }
        });
    Plane::from_data(width, height, data)
}

/// Reconstruction of the rows `rows` alone, with the hybrid algorithm of
/// Vincent (1993): one raster scan, one reverse scan, then a queue for the
/// pixels that can still grow. The result has a border of one pixel on
/// each side, where marker and mask are `-∞`: so no step needs a bounds
/// check, and the border never changes.
fn reconstruct_rows(marker: &Plane, mask: &Plane, rows: std::ops::Range<usize>) -> Vec<f32> {
    let width = mask.width();
    let stride = width + 2;
    let count = rows.len();
    let padded = |plane: &Plane| {
        let mut data = vec![f32::NEG_INFINITY; stride * (count + 2)];
        for (row, y) in rows.clone().enumerate() {
            let start = (row + 1) * stride + 1;
            data[start..start + width].copy_from_slice(plane.row(y));
        }
        data
    };
    let mut value = padded(marker);
    let mask = padded(mask);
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
    value
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::super::test_support::Random;
    use super::*;

    const DIRECTIONS: [Direction; 4] = [
        Direction::Horizontal,
        Direction::Rising,
        Direction::Vertical,
        Direction::Falling,
    ];

    fn random_plane(width: usize, height: usize, seed: u64) -> Plane {
        let mut random = Random::new(seed);
        let data = (0..width * height).map(|_| random.uniform()).collect();
        Plane::from_data(width, height, data)
    }

    fn unit_step(direction: Direction) -> (isize, isize) {
        match direction.step_x() {
            None => (1, 0),
            Some(step_x) => (step_x, 1),
        }
    }

    /// Max or min over a set of offsets, skipping pixels outside the image.
    fn brute_force(plane: &Plane, offsets: &BTreeSet<(isize, isize)>, extremum: Extremum) -> Plane {
        let (width, height) = (plane.width() as isize, plane.height() as isize);
        Plane::from_fn(plane.width(), plane.height(), |x, y| {
            offsets
                .iter()
                .map(|&(dx, dy)| (x as isize + dx, y as isize + dy))
                .filter(|&(px, py)| (0..width).contains(&px) && (0..height).contains(&py))
                .map(|(px, py)| plane.get(px as usize, py as usize))
                .fold(extremum.neutral(), |a, b| extremum.apply(a, b))
        })
    }

    fn line_offsets(direction: Direction, radius: usize) -> BTreeSet<(isize, isize)> {
        let (dx, dy) = unit_step(direction);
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
    fn line_filter_matches_brute_force_in_all_directions_and_at_the_edges() {
        // The second size is smaller than the longest window.
        for (width, height) in [(23, 17), (5, 3)] {
            let plane = random_plane(width, height, (width * height) as u64);
            for direction in DIRECTIONS {
                for radius in 0..7 {
                    for extremum in [Extremum::Max, Extremum::Min] {
                        let expected =
                            brute_force(&plane, &line_offsets(direction, radius), extremum);
                        let actual = line_filter(&plane, direction, radius, extremum);
                        assert_eq!(
                            actual, expected,
                            "{width}x{height} {direction:?} radius {radius} {extremum:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn octagon_dilation_and_erosion_match_brute_force() {
        let plane = random_plane(41, 29, 5);
        for radius in [1, 2, 3, 5, 6, 10] {
            let octagon = Octagon::new(radius);
            let offsets = octagon_offsets(octagon);
            assert_eq!(
                dilate(&plane, octagon),
                brute_force(&plane, &offsets, Extremum::Max)
            );
            assert_eq!(
                erode(&plane, octagon),
                brute_force(&plane, &offsets, Extremum::Min)
            );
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
            let dilated = line_filter(
                &line_filter(&expected, Direction::Horizontal, 1, Extremum::Max),
                Direction::Vertical,
                1,
                Extremum::Max,
            );
            let next = Plane::from_fn(37, 23, |x, y| dilated.get(x, y).min(mask.get(x, y)));
            if next == expected {
                break;
            }
            expected = next;
        }
        assert_eq!(reconstruct_by_dilation(&marker, &mask, 0), expected);
    }

    #[test]
    fn top_hat_ignores_the_rim_of_a_shape_larger_than_the_octagon() {
        let plane = Plane::from_fn(60, 60, |x, y| {
            let (dx, dy) = (x as f32 - 30.0, y as f32 - 30.0);
            if dx * dx + dy * dy <= 400.0 { 1.0 } else { 0.0 }
        });
        let white = white_top_hat(&plane, &erode(&plane, Octagon::new(16)), 32);
        assert!(white.data().iter().all(|&value| value == 0.0));
    }

    #[test]
    fn top_hat_keeps_a_small_bright_detail_only() {
        let mut data = vec![1.0; 21 * 21];
        data[10 * 21 + 10] = 3.0;
        data[2 * 21 + 2] = 0.0;
        let plane = Plane::from_data(21, 21, data);
        let white = white_top_hat(&plane, &erode(&plane, Octagon::new(3)), 6);
        assert_eq!(white.get(10, 10), 2.0);
        assert_eq!(white.get(2, 2), 0.0);
        assert_eq!(white.get(15, 15), 0.0);
    }
}
