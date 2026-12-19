//! Oriented line filter: the mean of the z-map along short segments near
//! the film axis. A thin scratch on film grain is weak in each pixel, but
//! the mean along its length lifts it far above the grain.

use inverso_core::OrientedFilter;
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;

use super::FilmAxis;
use super::density::{PerPolarity, Polarity};
use super::noise::robust_sigma;
use super::params::DetectParams;
use super::plane::Plane;

/// Number of segment angles from `-max` to `+max` around the film axis.
const ANGLES: usize = 9;
/// Half widths of the line band, in rows: thin scratches, and wider lines
/// such as hairs. Each is even, so its side bands have a center row.
const BAND_HALF_WIDTHS: [usize; 2] = [0, 2];
/// Empty rows between the line band and each side band.
const SIDE_GAP: usize = 1;
/// Rows at the image edges along the axis without a response: there the
/// background estimate is biased and gives false lines along the edge.
const EDGE_ROWS: usize = 8;
/// Columns along the axis averaged into one before the filter. A line
/// within the angle range moves less than one row across in this many
/// columns, so it keeps its contrast, and the filter does half the work.
const AXIS_STEP: usize = 2;
/// Smallest share of a segment inside the image.
const MIN_INSIDE: f32 = 0.5;
/// Largest `z` of one pixel in the means. A short strong blob, such as a
/// dust spot, then adds little to a segment mean; a long weak line adds
/// along all its length.
const CLIP_Z: f32 = 4.0;

/// Rows across the axis in which a stronger line of the other polarity
/// removes a response: a strong line pulls the background estimate, and
/// its sides then look like weak lines of the other polarity.
const OPPOSITE_REACH_ROWS: usize = 8;

/// [`oriented_line_z`] of both polarities, where a pixel keeps its response
/// only if no stronger response of the other polarity is near it across
/// the axis.
pub(crate) fn oriented_line_z_both(
    z_maps: &PerPolarity<Plane>,
    axis: FilmAxis,
    samples: &[(usize, usize)],
    params: &DetectParams,
    length_px: f32,
) -> PerPolarity<Plane> {
    let responses = PerPolarity::from_fn(|polarity| {
        oriented_line_z(z_maps.get(polarity), axis, samples, params, length_px)
    });
    let near_max = PerPolarity::from_fn(|polarity| max_across(responses.get(polarity), axis));
    PerPolarity::from_fn(|polarity| {
        let other = match polarity {
            Polarity::DensityUp => Polarity::DensityDown,
            Polarity::DensityDown => Polarity::DensityUp,
        };
        let (own, opposite) = (responses.get(polarity), near_max.get(other));
        Plane::from_fn(own.width(), own.height(), |x, y| {
            let value = own.get(x, y);
            if opposite.get(x, y) > value {
                0.0
            } else {
                value
            }
        })
    })
}

/// The maximum of `plane` within [`OPPOSITE_REACH_ROWS`] across the axis.
fn max_across(plane: &Plane, axis: FilmAxis) -> Plane {
    let reach = OPPOSITE_REACH_ROWS;
    let (width, height) = (plane.width(), plane.height());
    Plane::from_fn(width, height, |x, y| match axis {
        FilmAxis::Horizontal => (y.saturating_sub(reach)..(y + reach + 1).min(height))
            .map(|row| plane.get(x, row))
            .fold(0.0, f32::max),
        FilmAxis::Vertical => (x.saturating_sub(reach)..(x + reach + 1).min(width))
            .map(|column| plane.get(column, y))
            .fold(0.0, f32::max),
    })
}

/// Line response of `z_map` (one polarity, at the work resolution) in
/// noise units: for each pixel, the best segment angle and band width.
///
/// The response of a band is its mean `z` minus the mean `z` of the side
/// band next to it, the smaller of the two sides. An edge has one side as
/// high as the band, so it gives almost nothing; a line has both sides
/// low. Each band width is divided by its own spread on the flat noise
/// `samples` (along the axis), because the grain is clumped.
fn oriented_line_z(
    z_map: &Plane,
    axis: FilmAxis,
    samples: &[(usize, usize)],
    params: &DetectParams,
    length_px: f32,
) -> Plane {
    let clipped = z_map.map(|z| z.clamp(-CLIP_Z, CLIP_Z));
    // The filter runs along rows: a vertical axis runs on the transpose.
    let (work, samples) = match axis {
        FilmAxis::Horizontal => (clipped, samples.to_vec()),
        FilmAxis::Vertical => (
            transpose(&clipped),
            samples.iter().map(|&(x, y)| (y, x)).collect(),
        ),
    };
    let full_width = work.width();
    let work = squeeze_columns(&work);
    let samples: Vec<_> = samples.iter().map(|&(x, y)| (x / AXIS_STEP, y)).collect();
    let half_length = half_length(length_px);
    let mut best = Plane::from_fn(work.width(), work.height(), |_, _| 0.0);
    let slopes = slopes(params);
    let mut units = [f32::INFINITY; BAND_HALF_WIDTHS.len()];
    for (index, &slope) in slopes.iter().enumerate() {
        let means = SegmentMeans::new(&work, slope, half_length);
        if index == 0 {
            for (unit, &band) in units.iter_mut().zip(&BAND_HALF_WIDTHS) {
                let response = |x, y| means.response(x, means.row(x, y), band);
                *unit = noise_unit(response, &samples, &work);
            }
        }
        let responses = means.responses(&units);
        best = Plane::from_fn(work.width(), work.height(), |x, y| {
            best.get(x, y).max(responses.get(x, means.row(x, y)))
        });
    }
    let height = best.height();
    let last = best.width() - 1;
    let best = Plane::from_fn(full_width, height, |x, y| {
        let inside = (EDGE_ROWS..height.saturating_sub(EDGE_ROWS)).contains(&y);
        if inside {
            best.get((x / AXIS_STEP).min(last), y)
        } else {
            0.0
        }
    });
    match axis {
        FilmAxis::Horizontal => best,
        FilmAxis::Vertical => transpose(&best),
    }
}

/// The filter in the form of the interface of other processors, with the
/// same constants.
pub(crate) fn oriented_filter(
    axis: FilmAxis,
    params: &DetectParams,
    length_px: f32,
) -> OrientedFilter {
    OrientedFilter {
        horizontal_axis: axis == FilmAxis::Horizontal,
        axis_step: AXIS_STEP,
        half_length: half_length(length_px),
        slopes: slopes(params),
        band_half_widths: BAND_HALF_WIDTHS,
        side_gap: SIDE_GAP,
        min_inside: MIN_INSIDE,
        clip_z: CLIP_Z,
        edge_rows: EDGE_ROWS,
        opposite_reach: OPPOSITE_REACH_ROWS,
    }
}

/// Squeezed columns of each half segment of `length_px` work pixels.
fn half_length(length_px: f32) -> usize {
    ((length_px / 2.0 / AXIS_STEP as f32).round() as usize).max(1)
}

/// Segment slopes in rows across per column of the squeezed plane. The
/// slope along the axis comes first: it also gives the noise unit of each
/// band width.
fn slopes(params: &DetectParams) -> Vec<f32> {
    let max_slope = params.oriented_max_angle_deg.to_radians().tan() * AXIS_STEP as f32;
    let mut slopes = vec![0.0];
    slopes.extend(
        (0..ANGLES)
            .map(|step| max_slope * (2.0 * step as f32 / (ANGLES - 1) as f32 - 1.0))
            .filter(|&slope| slope != 0.0),
    );
    slopes
}

/// Spread of `response` on the grain samples of `plane`; infinity without
/// samples, so the filter then finds nothing.
fn noise_unit(
    response: impl Fn(usize, usize) -> f32,
    samples: &[(usize, usize)],
    plane: &Plane,
) -> f32 {
    let mut values: Vec<f32> = samples
        .iter()
        .filter(|&&(x, y)| x < plane.width() && y < plane.height())
        .map(|&(x, y)| response(x, y))
        .collect();
    robust_sigma(&mut values)
        .filter(|&unit| unit > 0.0)
        .unwrap_or(f32::INFINITY)
}

/// Means of a plane along the digital lines of one slope. Pixel (x, y)
/// lies on the sheared row `y + margin - shift(x)`; there the means of the
/// two halves of the segment around column x are stored. Each half must see
/// the line, so the response stops at the line ends and a short blob gives
/// little.
struct SegmentMeans {
    /// Row offset of each column.
    shifts: Vec<isize>,
    /// Rows above the image in the sheared plane.
    margin: isize,
    /// Means of the `length + 1` columns left of each column (itself
    /// included) and right of it; NaN where a segment is mostly outside the
    /// image.
    halves: [Plane; 2],
}

impl SegmentMeans {
    fn new(plane: &Plane, slope: f32, length: usize) -> Self {
        let (width, height) = (plane.width(), plane.height());
        let shifts: Vec<isize> = (0..width)
            .map(|x| (x as f32 * slope).round() as isize)
            .collect();
        let low = shifts.iter().copied().min().unwrap_or(0).min(0);
        let high = shifts.iter().copied().max().unwrap_or(0).max(0);
        let margin = high;
        let rows = height + (high - low) as usize;
        let min_inside = MIN_INSIDE * (length + 1) as f32;
        let mut before = vec![f32::NAN; width * rows];
        let mut after = vec![f32::NAN; width * rows];
        before
            .par_chunks_mut(width)
            .zip(after.par_chunks_mut(width))
            .enumerate()
            .for_each(|(r, (out_before, out_after))| {
                // Prefix sums of the values and of the inside count.
                let mut sums = vec![0.0f64; width + 1];
                let mut counts = vec![0u32; width + 1];
                for x in 0..width {
                    let y = r as isize - margin + shifts[x];
                    let value = (0..height as isize)
                        .contains(&y)
                        .then(|| plane.get(x, y as usize));
                    sums[x + 1] = sums[x] + value.unwrap_or(0.0) as f64;
                    counts[x + 1] = counts[x] + u32::from(value.is_some());
                }
                let mean = |start: usize, end: usize| {
                    let count = counts[end] - counts[start];
                    if count as f32 >= min_inside {
                        ((sums[end] - sums[start]) / count as f64) as f32
                    } else {
                        f32::NAN
                    }
                };
                for x in 0..width {
                    out_before[x] = mean(x.saturating_sub(length), x + 1);
                    out_after[x] = mean(x, (x + length + 1).min(width));
                }
            });
        Self {
            shifts,
            margin,
            halves: [before, after].map(|data| Plane::from_data(width, rows, data)),
        }
    }

    /// Rows of the sheared plane.
    fn rows(&self) -> usize {
        self.halves[0].height()
    }

    /// Sheared row of pixel (x, y).
    fn row(&self, x: usize, y: usize) -> usize {
        (y as isize + self.margin - self.shifts[x]) as usize
    }

    /// Line response at sheared row `row`, column x, of the band of half
    /// width `band` rows. For the noise samples only: [`Self::responses`]
    /// gives the same values for all pixels.
    fn response(&self, x: usize, row: usize, band: usize) -> f32 {
        let bands = Bands::new(band);
        if !bands.fit(row, self.rows()) {
            return 0.0;
        }
        let sums = |half: &Plane, (first, count): (usize, usize)| -> f32 {
            (first..first + count).map(|r| half.get(x, r)).sum()
        };
        self.halves
            .iter()
            .map(|half| {
                let [line, above, below] = bands.rows(row).map(|rows| sums(half, rows));
                bands.contrast(line, above, below)
            })
            .fold(f32::INFINITY, f32::min)
    }

    /// The largest line response over the band widths, each divided by its
    /// noise unit, at each pixel of the sheared plane.
    fn responses(&self, units: &[f32; BAND_HALF_WIDTHS.len()]) -> Plane {
        let (width, rows) = (self.halves[0].width(), self.rows());
        let mut data = vec![0.0f32; width * rows];
        data.par_chunks_mut(width).enumerate().for_each_init(
            || {
                [
                    vec![0.0; width],
                    vec![0.0; width],
                    vec![0.0; width],
                    vec![0.0; width],
                ]
            },
            |[line, above, below, lowest], (row, out)| {
                for (&band, unit) in BAND_HALF_WIDTHS.iter().zip(units) {
                    let bands = Bands::new(band);
                    if !bands.fit(row, rows) {
                        continue;
                    }
                    lowest.fill(f32::INFINITY);
                    for half in &self.halves {
                        let [l, a, b] = bands.rows(row);
                        sum_rows(half, l, line);
                        sum_rows(half, a, above);
                        sum_rows(half, b, below);
                        for (((low, &l), &a), &b) in
                            lowest.iter_mut().zip(&*line).zip(&*above).zip(&*below)
                        {
                            *low = low.min(bands.contrast(l, a, b));
                        }
                    }
                    for (value, &low) in out.iter_mut().zip(&*lowest) {
                        *value = value.max(low / unit);
                    }
                }
            },
        );
        Plane::from_data(width, rows, data)
    }
}

/// Rows of the line band of one half width and of its two side bands.
struct Bands {
    line_half: usize,
    side_half: usize,
    side_offset: usize,
}

impl Bands {
    /// A side band is `band + 1` rows (`band` is even), after a gap of
    /// [`SIDE_GAP`] rows.
    fn new(band: usize) -> Self {
        let side_half = band / 2;
        Self {
            line_half: band,
            side_half,
            side_offset: band + 1 + SIDE_GAP + side_half,
        }
    }

    /// True if all bands around `row` are inside `rows`.
    fn fit(&self, row: usize, rows: usize) -> bool {
        let reach = self.side_offset + self.side_half;
        row >= reach && row + reach < rows
    }

    /// First row and row count of the line band, the band above and the
    /// band below `row`; the bands must fit.
    fn rows(&self, row: usize) -> [(usize, usize); 3] {
        let side = 2 * self.side_half + 1;
        [
            (row - self.line_half, 2 * self.line_half + 1),
            (row - self.side_offset - self.side_half, side),
            (row + self.side_offset - self.side_half, side),
        ]
    }

    /// Band mean minus the larger side mean, from the row sums; 0 where a
    /// segment mean is missing (NaN).
    fn contrast(&self, line: f32, above: f32, below: f32) -> f32 {
        let line = line / (2 * self.line_half + 1) as f32;
        let side = (2 * self.side_half + 1) as f32;
        let response = (line - above / side).min(line - below / side);
        if line.is_nan() || above.is_nan() || below.is_nan() {
            0.0
        } else {
            response
        }
    }
}

/// Sum of `count` rows of `plane` from row `first`, into `out`.
fn sum_rows(plane: &Plane, (first, count): (usize, usize), out: &mut [f32]) {
    out.copy_from_slice(plane.row(first));
    for row in first + 1..first + count {
        for (sum, &value) in out.iter_mut().zip(plane.row(row)) {
            *sum += value;
        }
    }
}

/// Mean of each [`AXIS_STEP`] columns; the last one may hold fewer.
fn squeeze_columns(plane: &Plane) -> Plane {
    let width = plane.width().div_ceil(AXIS_STEP);
    Plane::from_fn(width, plane.height(), |x, y| {
        let columns = x * AXIS_STEP..((x + 1) * AXIS_STEP).min(plane.width());
        let count = columns.len() as f32;
        columns.map(|column| plane.get(column, y)).sum::<f32>() / count
    })
}

fn transpose(plane: &Plane) -> Plane {
    Plane::from_fn(plane.height(), plane.width(), |x, y| plane.get(y, x))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grain-like noise from a fixed hash, mean 0, spread about 1.
    fn grain(width: usize, height: usize) -> Plane {
        Plane::from_fn(width, height, |x, y| {
            let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
            h ^= h >> 31;
            h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
            h ^= h >> 29;
            ((h % 10_000) as f32 / 10_000.0 - 0.5) * 3.46
        })
    }

    fn samples(width: usize, height: usize) -> Vec<(usize, usize)> {
        (0..height)
            .step_by(3)
            .flat_map(|y| (0..width).step_by(3).map(move |x| (x, y)))
            .collect()
    }

    #[test]
    fn a_weak_line_along_the_axis_stands_out_of_the_grain() {
        let (width, height) = (300, 120);
        let noise = grain(width, height);
        // A line of 2.5 grain units, slightly tilted (about 3 degrees).
        let z = Plane::from_fn(width, height, |x, y| {
            let on_line = y == 60 + x / 20;
            noise.get(x, y) + if on_line { 2.5 } else { 0.0 }
        });
        let params = DetectParams::default();
        let response = oriented_line_z(
            &z,
            FilmAxis::Horizontal,
            &samples(width, height),
            &params,
            31.0,
        );
        let on_line = response.get(150, 60 + 150 / 20);
        let off_line = (0..width)
            .flat_map(|x| (0..30).map(move |y| (x, y)))
            .map(|(x, y)| response.get(x, y))
            .fold(0.0f32, f32::max);
        assert!(on_line > 5.0, "line {on_line}");
        assert!(off_line < on_line / 2.0, "grain {off_line}, line {on_line}");
    }

    #[test]
    fn an_edge_gives_no_line() {
        let (width, height) = (200, 100);
        let noise = grain(width, height);
        let z = Plane::from_fn(width, height, |x, y| {
            noise.get(x, y) + if y < 50 { 3.0 } else { 0.0 }
        });
        let params = DetectParams::default();
        let response = oriented_line_z(
            &z,
            FilmAxis::Horizontal,
            &samples(width, height),
            &params,
            31.0,
        );
        let at_edge = (40..60)
            .map(|y| response.get(100, y))
            .fold(0.0f32, f32::max);
        assert!(at_edge < 3.0, "edge {at_edge}");
    }

    #[test]
    fn a_vertical_axis_finds_a_vertical_line() {
        let (width, height) = (120, 300);
        let noise = grain(width, height);
        let z = Plane::from_fn(width, height, |x, y| {
            noise.get(x, y) + if x == 60 { 2.5 } else { 0.0 }
        });
        let params = DetectParams::default();
        let response = oriented_line_z(
            &z,
            FilmAxis::Vertical,
            &samples(width, height),
            &params,
            31.0,
        );
        assert!(response.get(60, 150) > 5.0, "{}", response.get(60, 150));
    }
}
