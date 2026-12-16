//! Fast median filter on quantized values.

use rayon::prelude::*;

/// Number of quantization levels of the median filter input.
pub(crate) const LEVELS: usize = 4096;

/// Output rows that one task of [`transpose`] writes. The task reads the
/// input rows in contiguous pieces of this length.
const TRANSPOSE_BLOCK: usize = 64;

/// Approximates a square median filter with a row median and then a column
/// median, each with the window `2 * radius + 1`.
///
/// A sliding histogram gives each pass a cost that does not grow with the
/// window, so large scans can use large windows. Values outside the image
/// take the value of the nearest edge. All values must be below [`LEVELS`].
pub(crate) fn separable_median(
    values: &[u16],
    width: usize,
    height: usize,
    radius: usize,
) -> Vec<u16> {
    let rows = row_median(values, width, radius);
    let columns = row_median(&transpose(&rows, width, height), height, radius);
    transpose(&columns, height, width)
}

/// Median of each row, with the window `2 * radius + 1`.
fn row_median(values: &[u16], width: usize, radius: usize) -> Vec<u16> {
    let mut filtered = vec![0; values.len()];
    filtered
        .par_chunks_exact_mut(width)
        .zip(values.par_chunks_exact(width))
        .for_each(|(out, row)| median_of_row(row, radius, out));
    filtered
}

fn median_of_row(row: &[u16], radius: usize, out: &mut [u16]) {
    let last = row.len() as isize - 1;
    let at = |index: isize| usize::from(row[index.clamp(0, last) as usize]);
    let radius = radius as isize;
    let mut window = SlidingMedian::new(radius as usize);
    for index in -radius..=radius {
        window.add(at(index));
    }
    for (x, value) in (0..).zip(out.iter_mut()) {
        // The median is a level below `LEVELS`, so it fits in `u16`.
        *value = window.median() as u16;
        window.remove(at(x - radius));
        window.add(at(x + radius + 1));
    }
}

/// Swaps rows and columns of a `width` × `height` row-major buffer.
fn transpose(values: &[u16], width: usize, height: usize) -> Vec<u16> {
    let mut transposed = vec![0; values.len()];
    transposed
        .par_chunks_mut(height * TRANSPOSE_BLOCK)
        .enumerate()
        .for_each(|(block, out)| {
            let first_column = block * TRANSPOSE_BLOCK;
            let columns = out.len() / height;
            for y in 0..height {
                let row = &values[y * width + first_column..][..columns];
                for (column, &value) in row.iter().enumerate() {
                    out[column * height + y] = value;
                }
            }
        });
    transposed
}

/// Median of a window of levels, updated one value at a time.
struct SlidingMedian {
    histogram: Vec<u32>,
    /// Rank of the median in the sorted window (the window has `2 * rank + 1` values).
    rank: u32,
    median: usize,
    /// Number of values below `median`.
    below: u32,
}

impl SlidingMedian {
    fn new(radius: usize) -> Self {
        Self {
            histogram: vec![0; LEVELS],
            rank: radius as u32,
            median: 0,
            below: 0,
        }
    }

    fn add(&mut self, level: usize) {
        self.histogram[level] += 1;
        if level < self.median {
            self.below += 1;
        }
    }

    fn remove(&mut self, level: usize) {
        self.histogram[level] -= 1;
        if level < self.median {
            self.below -= 1;
        }
    }

    /// Moves the median to the level that holds the value of rank `rank`.
    /// Neighbor values change the median little, so the walk is short.
    fn median(&mut self) -> usize {
        while self.below > self.rank {
            self.median -= 1;
            self.below -= self.histogram[self.median];
        }
        while self.below + self.histogram[self.median] <= self.rank {
            self.below += self.histogram[self.median];
            self.median += 1;
        }
        self.median
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Square median with sorting, as the reference for one row.
    fn sorted_row_median(row: &[u16], radius: usize) -> Vec<u16> {
        let last = row.len() as isize - 1;
        (0..row.len() as isize)
            .map(|x| {
                let mut window: Vec<u16> = (x - radius as isize..=x + radius as isize)
                    .map(|i| row[i.clamp(0, last) as usize])
                    .collect();
                window.sort_unstable();
                window[radius]
            })
            .collect()
    }

    #[test]
    fn row_median_agrees_with_sorting() {
        let row: Vec<u16> = (0..200u32).map(|i| ((i * 7919) % 4001) as u16).collect();
        let mut out = vec![0; row.len()];
        median_of_row(&row, 5, &mut out);
        assert_eq!(out, sorted_row_median(&row, 5));
    }

    #[test]
    fn transpose_swaps_rows_and_columns() {
        let (width, height) = (130, 3);
        let values: Vec<u16> = (0..(width * height) as u16).collect();
        let transposed = transpose(&values, width, height);
        assert_eq!(transposed[5 * height + 2], values[2 * width + 5]);
        assert_eq!(transpose(&transposed, height, width), values);
    }

    #[test]
    fn separable_median_removes_small_spot() {
        let (width, height) = (20, 20);
        let mut values = vec![1000; width * height];
        for y in 9..12 {
            for x in 9..12 {
                values[y * width + x] = 10;
            }
        }
        let filtered = separable_median(&values, width, height, 3);
        assert!(filtered.iter().all(|&value| value == 1000));
    }
}
