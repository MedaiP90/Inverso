//! Single-channel planes and run-length candidates of the detection steps.

use rayon::iter::{
    IndexedParallelIterator, IntoParallelIterator, IntoParallelRefIterator, ParallelIterator,
};
use rayon::slice::ParallelSliceMut;

use crate::components::{Component, MarkedRun, Run, connected_components};

/// Single-channel image, row-major. The detector works on one channel
/// (the combined density), so the RGB image type does not fit here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Plane {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

impl Plane {
    /// Makes a plane with `value(x, y)` at each pixel, row by row in parallel.
    pub(crate) fn from_fn(
        width: usize,
        height: usize,
        value: impl Fn(usize, usize) -> f32 + Sync,
    ) -> Self {
        let mut data = vec![0.0; width * height];
        data.par_chunks_mut(width.max(1))
            .enumerate()
            .for_each(|(y, row)| {
                for (x, pixel) in row.iter_mut().enumerate() {
                    *pixel = value(x, y);
                }
            });
        Self {
            width,
            height,
            data,
        }
    }

    /// Makes a plane from row-major data of `width * height` values.
    pub(crate) fn from_data(width: usize, height: usize, data: Vec<f32>) -> Self {
        assert_eq!(
            data.len(),
            width * height,
            "internal error: plane {width}x{height} needs {} values",
            width * height
        );
        Self {
            width,
            height,
            data,
        }
    }

    pub(crate) fn width(&self) -> usize {
        self.width
    }

    pub(crate) fn height(&self) -> usize {
        self.height
    }

    pub(crate) fn data(&self) -> &[f32] {
        &self.data
    }

    pub(crate) fn get(&self, x: usize, y: usize) -> f32 {
        self.data[y * self.width + x]
    }

    pub(crate) fn row(&self, y: usize) -> &[f32] {
        &self.data[y * self.width..][..self.width]
    }

    /// Mean of each `factor` × `factor` block. The blocks at the right and
    /// bottom edges average only the pixels that they have.
    pub(crate) fn downscale(&self, factor: usize) -> Self {
        let width = self.width.div_ceil(factor);
        let height = self.height.div_ceil(factor);
        Self::from_fn(width, height, |x, y| {
            let (x0, y0) = (x * factor, y * factor);
            let (x1, y1) = (
                (x0 + factor).min(self.width),
                (y0 + factor).min(self.height),
            );
            let sum: f32 = (y0..y1)
                .map(|yy| self.row(yy)[x0..x1].iter().sum::<f32>())
                .sum();
            sum / ((x1 - x0) * (y1 - y0)) as f32
        })
    }

    /// Bilinear upscale of a plane that [`Self::downscale`] made with
    /// `factor`, to the full size `width` × `height`. Outside positions
    /// take the nearest edge.
    pub(crate) fn upsample(&self, factor: usize, width: usize, height: usize) -> Self {
        let taps = |size: usize, source_size: usize| -> Vec<(usize, usize, f32)> {
            (0..size)
                .map(|i| neighbors((i as f32 + 0.5) / factor as f32, source_size))
                .collect()
        };
        let columns = taps(width, self.width);
        let rows = taps(height, self.height);
        let mut data = vec![0.0; width * height];
        data.par_chunks_mut(width)
            .zip(rows.par_iter())
            .for_each(|(out, &(y0, y1, fy))| {
                let (top, bottom) = (self.row(y0), self.row(y1));
                for (value, &(x0, x1, fx)) in out.iter_mut().zip(&columns) {
                    let upper = top[x0] + (top[x1] - top[x0]) * fx;
                    let lower = bottom[x0] + (bottom[x1] - bottom[x0]) * fx;
                    *value = upper + (lower - upper) * fy;
                }
            });
        Self::from_data(width, height, data)
    }

    /// Plane with `f` applied to each value.
    pub(crate) fn map(&self, f: impl Fn(f32) -> f32 + Sync) -> Self {
        Self::from_fn(self.width, self.height, |x, y| f(self.get(x, y)))
    }

    /// Hysteresis threshold: the 8-connected groups of pixels with a value
    /// of at least `low` that have one pixel of at least `high`.
    pub(crate) fn hysteresis(&self, high: f32, low: f32) -> Vec<Component> {
        let rows: Vec<Vec<MarkedRun>> = (0..self.height)
            .into_par_iter()
            .map(|y| runs_above(self.row(y), y, low))
            .collect();
        connected_components(&rows)
            .into_iter()
            .filter(|component| component.peak >= high)
            .collect()
    }
}

/// Runs of the pixels of one row with a value of at least `low`. The peak
/// of a run is its highest value.
fn runs_above(row: &[f32], y: usize, low: f32) -> Vec<MarkedRun> {
    let mut runs = Vec::new();
    let mut x = 0;
    while x < row.len() {
        if row[x] < low {
            x += 1;
            continue;
        }
        let start = x;
        let mut peak = row[x];
        while x < row.len() && row[x] >= low {
            peak = peak.max(row[x]);
            x += 1;
        }
        let run = Run {
            y: y as u32,
            x_start: start as u32,
            x_end: x as u32,
        };
        runs.push(MarkedRun { run, peak });
    }
    runs
}

/// Two neighbor indices and the interpolation weight of a position in
/// pixels, where the center of pixel i is at i + 0.5.
fn neighbors(position: f32, size: usize) -> (usize, usize, f32) {
    let max = (size - 1) as f32;
    let center = (position - 0.5).clamp(0.0, max);
    let low = center.floor();
    let low_index = low as usize;
    (low_index, (low_index + 1).min(size - 1), center - low)
}

/// Returns `true` if `component` holds pixel (`x`, `y`).
#[cfg(test)]
pub(crate) fn contains(component: &Component, x: usize, y: usize) -> bool {
    component
        .runs
        .iter()
        .any(|run| run.y as usize == y && (run.x_start as usize..run.x_end as usize).contains(&x))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_averages_blocks_and_partial_edge_blocks() {
        let plane = Plane::from_fn(5, 3, |x, y| (x + 10 * y) as f32);
        let small = plane.downscale(2);
        assert_eq!((small.width(), small.height()), (3, 2));
        assert_eq!(small.get(0, 0), 5.5);
        assert_eq!(small.get(2, 0), 9.0);
        assert_eq!(small.get(2, 1), 24.0);
    }

    #[test]
    fn upsample_of_a_ramp_is_the_ramp() {
        let plane = Plane::from_fn(40, 4, |x, _| x as f32);
        let full = plane.downscale(4).upsample(4, 40, 4);
        for x in 2..38 {
            assert!((full.get(x, 1) - x as f32).abs() < 1e-4, "x {x}");
        }
    }

    #[test]
    fn hysteresis_keeps_only_groups_with_a_high_pixel() {
        let mut data = vec![0.0; 10 * 4];
        // Group with a high pixel, diagonal contact included.
        data[0] = 2.0;
        data[10 + 1] = 5.0;
        // Group with low pixels only.
        data[7] = 2.0;
        data[8] = 2.0;
        let components = Plane::from_data(10, 4, data).hysteresis(4.0, 1.0);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].area, 2);
        assert!(contains(&components[0], 0, 0));
    }
}
