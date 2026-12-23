//! Removal of purple and green fringes at strong edges of a scan. The lens
//! gives them when one color is less sharp than the others.

use std::ops::Range;

use rayon::prelude::*;

use crate::density::MIN_TRANSMISSION;
use crate::image::{CHANNELS, LinearImage};

/// Reach of the search for the two sides of an edge, in scan pixels. The
/// width of a fringe comes from the lens and the sensor, not from the film.
/// A smaller radius leaves a part of the wide fringes, and a larger one
/// removes almost nothing more.
const FRINGE_RADIUS: usize = 8;

/// Smallest green contrast of an edge (`log10`). Edges with less contrast
/// show no visible fringe.
const FRINGE_CONTRAST: f32 = 0.2;

/// Distance of a color from the colors of the two sides that is still
/// correct (`log10`): about 5%, near the grain level after the 3 × 3 mean.
const FRINGE_TOLERANCE: f32 = 0.02;

/// Radius of the 3 × 3 mean against the grain.
const MEAN_RADIUS: usize = 1;

/// Size of the tiles that the rule corrects one by one. The planes of a tile
/// stay in the CPU cache, and their memory does not depend on the image size.
/// Smaller tiles repeat more of the work at their borders.
const TILE_ROWS: usize = 64;
const TILE_COLUMNS: usize = 512;

const RED: usize = 0;
const GREEN: usize = 1;
const BLUE: usize = 2;

/// Removes the color fringes at strong edges of a scan in linear camera RGB.
///
/// Near an edge, the ratios of red and blue to green must be between their
/// values on the darkest and the brightest position around the pixel. A
/// ratio outside this range moves to its nearest limit. Green never changes.
/// The rule compares only ratios, so a gain of one channel, such as the
/// orange mask, has no effect.
///
/// `strength` is the part of the correction, from 0.0 (no change) to 1.0
/// (up to the limit).
pub fn remove_fringes(image: LinearImage, strength: f32) -> LinearImage {
    if strength <= 0.0 {
        return image;
    }
    let (width, height) = (image.width(), image.height());
    let row_values = width * CHANNELS;
    let mut data = vec![0.0; image.data().len()];
    data.par_chunks_mut(TILE_ROWS * row_values)
        .enumerate()
        .for_each(|(index, out)| {
            let first = index * TILE_ROWS;
            let rows = first..first + out.len() / row_values;
            out.copy_from_slice(&image.data()[first * row_values..][..out.len()]);
            for left in (0..width).step_by(TILE_COLUMNS) {
                let columns = left..(left + TILE_COLUMNS).min(width);
                Tile::new(&image, &rows, &columns).correct(out, strength);
            }
        });
    LinearImage::try_new(width, height, data).expect("the correction keeps the image size")
}

/// The input values that the correction of one tile needs.
struct Tile {
    /// Mean `log10` planes of the channels. They hold the pixels of the tile
    /// and the pixels around it that the search reads.
    means: [Vec<f32>; CHANNELS],
    /// Width of the planes.
    width: usize,
    /// The corrected pixels, as rows and columns of the planes.
    rows: Range<usize>,
    columns: Range<usize>,
    /// Image column of the first plane column.
    left: usize,
    image_width: usize,
}

impl Tile {
    /// Reads the tile of the image rows `rows` and columns `columns`.
    fn new(image: &LinearImage, rows: &Range<usize>, columns: &Range<usize>) -> Self {
        let search_rows = grown(rows, FRINGE_RADIUS, image.height());
        let search_columns = grown(columns, FRINGE_RADIUS, image.width());
        let (top, left) = (search_rows.start, search_columns.start);
        Self {
            means: std::array::from_fn(|channel| {
                log_means(image, channel, &search_rows, &search_columns)
            }),
            width: search_columns.len(),
            rows: rows.start - top..rows.end - top,
            columns: columns.start - left..columns.end - left,
            left,
            image_width: image.width(),
        }
    }

    /// Corrects the pixels of the tile in `out`, the interleaved image rows
    /// of the tile.
    fn correct(&self, out: &mut [f32], strength: f32) {
        let green = Candidates::new(&self.means[GREEN]);
        let darkest = green.best_in_windows(self.width, &self.rows, |new, old| new <= old);
        let brightest = green.best_in_windows(self.width, &self.rows, |new, old| new >= old);

        let out_rows = out.chunks_exact_mut(self.image_width * CHANNELS);
        for (y, out_row) in out_rows.enumerate() {
            let (dark_values, dark_positions) = darkest.row(self.width, y);
            let (bright_values, bright_positions) = brightest.row(self.width, y);
            let pixels = out_row.as_chunks_mut::<CHANNELS>().0;
            for x in self.columns.clone() {
                if bright_values[x] - dark_values[x] < FRINGE_CONTRAST {
                    continue;
                }
                let position = (self.rows.start + y) * self.width + x;
                let sides = [dark_positions[x], bright_positions[x]];
                self.correct_pixel(&mut pixels[self.left + x], position, sides, strength);
            }
        }
    }

    /// Moves red and blue of `pixel` to the range of the two `sides`.
    fn correct_pixel(
        &self,
        pixel: &mut [f32; CHANNELS],
        position: usize,
        sides: [u32; 2],
        strength: f32,
    ) {
        for channel in [RED, BLUE] {
            let [dark, bright] = sides.map(|side| self.ratio(channel, side as usize));
            let excess = excess(self.ratio(channel, position), dark, bright);
            if excess != 0.0 {
                pixel[channel] *= 10f32.powf(-strength * excess);
            }
        }
    }

    /// `log10` of the ratio of `channel` to green.
    fn ratio(&self, channel: usize, position: usize) -> f32 {
        self.means[channel][position] - self.means[GREEN][position]
    }
}

/// How far `ratio` is outside the range of the two side ratios. The sign
/// gives the direction; a ratio inside the range gives 0.0.
fn excess(ratio: f32, dark_side: f32, bright_side: f32) -> f32 {
    let low = dark_side.min(bright_side) - FRINGE_TOLERANCE;
    let high = dark_side.max(bright_side) + FRINGE_TOLERANCE;
    (ratio - high).max(0.0) + (ratio - low).min(0.0)
}

/// The range with `margin` more on each side, inside `0..len`.
fn grown(range: &Range<usize>, margin: usize, len: usize) -> Range<usize> {
    range.start.saturating_sub(margin)..(range.end + margin).min(len)
}

/// `log10` of one channel in the image rows `rows` and columns `columns`, as
/// the mean of 3 × 3 pixels. At the image border, it is the mean of the
/// pixels inside.
fn log_means(
    image: &LinearImage,
    channel: usize,
    rows: &Range<usize>,
    columns: &Range<usize>,
) -> Vec<f32> {
    let source_rows = grown(rows, MEAN_RADIUS, image.height());
    let source_columns = grown(columns, MEAN_RADIUS, image.width());
    let width = source_columns.len();
    let logs: Vec<f32> = source_rows
        .clone()
        .flat_map(|y| {
            let start = y * image.width();
            let row = start + source_columns.start..start + source_columns.end;
            &image.data().as_chunks::<CHANNELS>().0[row]
        })
        .map(|pixel| pixel[channel].max(MIN_TRANSMISSION).log10())
        .collect();

    let mut means = Vec::with_capacity(rows.len() * columns.len());
    let mut sums = vec![0.0; width];
    for y in rows.clone() {
        let window_rows = grown(&(y..y + 1), MEAN_RADIUS, image.height());
        sums.fill(0.0);
        for row in window_rows.clone() {
            let row = &logs[(row - source_rows.start) * width..][..width];
            for (sum, log) in sums.iter_mut().zip(row) {
                *sum += log;
            }
        }
        means.extend(columns.clone().map(|x| {
            let window = grown(&(x..x + 1), MEAN_RADIUS, image.width());
            let count = window.len() * window_rows.len();
            let window = window.start - source_columns.start..window.end - source_columns.start;
            sums[window].iter().sum::<f32>() / count as f32
        }));
    }
    means
}

/// For each pixel, a green value and its position in the planes of a
/// [`Tile`]. They are two planes, so the compiler can vectorize the search.
struct Candidates {
    values: Vec<f32>,
    /// `u32` has the size of the values. A tile has far fewer pixels.
    positions: Vec<u32>,
}

impl Candidates {
    /// Each pixel is its own candidate.
    fn new(values: &[f32]) -> Self {
        Self {
            values: values.to_vec(),
            positions: (0..values.len() as u32).collect(),
        }
    }

    /// The best candidate in the square window of [`FRINGE_RADIUS`] around
    /// each pixel of `rows`. The search goes along the rows, then along the
    /// columns.
    ///
    /// `replaces(new, old)` must be true for equal values. The search goes
    /// from the center out, so the outermost of equal values wins. That one
    /// is the farthest from the fringe.
    fn best_in_windows(
        &self,
        width: usize,
        rows: &Range<usize>,
        replaces: impl Fn(f32, f32) -> bool + Copy,
    ) -> Self {
        self.best_along_rows(width, replaces)
            .best_along_columns(width, rows, replaces)
    }

    fn best_along_rows(&self, width: usize, replaces: impl Fn(f32, f32) -> bool + Copy) -> Self {
        let mut best = self.rows(width, &(0..self.values.len() / width));
        for (y, (values, positions)) in best.rows_mut(width).enumerate() {
            let (row_values, row_positions) = self.row(width, y);
            for step in 1..=FRINGE_RADIUS.min(width - 1) {
                let end = width - step;
                compete(
                    (&mut values[..end], &mut positions[..end]),
                    (&row_values[step..], &row_positions[step..]),
                    replaces,
                );
                compete(
                    (&mut values[step..], &mut positions[step..]),
                    (&row_values[..end], &row_positions[..end]),
                    replaces,
                );
            }
        }
        best
    }

    /// The result has only the rows `rows`.
    fn best_along_columns(
        &self,
        width: usize,
        rows: &Range<usize>,
        replaces: impl Fn(f32, f32) -> bool + Copy,
    ) -> Self {
        let row_count = self.values.len() / width;
        let mut best = self.rows(width, rows);
        for (y, (values, positions)) in rows.clone().zip(best.rows_mut(width)) {
            for step in 1..=FRINGE_RADIUS {
                let below = Some(y + step).filter(|&below| below < row_count);
                for neighbor in [below, y.checked_sub(step)].into_iter().flatten() {
                    compete((values, positions), self.row(width, neighbor), replaces);
                }
            }
        }
        best
    }

    /// A copy of the rows `rows`.
    fn rows(&self, width: usize, rows: &Range<usize>) -> Self {
        let range = rows.start * width..rows.end * width;
        Self {
            values: self.values[range.clone()].to_vec(),
            positions: self.positions[range].to_vec(),
        }
    }

    fn row(&self, width: usize, y: usize) -> (&[f32], &[u32]) {
        let range = y * width..(y + 1) * width;
        (&self.values[range.clone()], &self.positions[range])
    }

    fn rows_mut(&mut self, width: usize) -> impl Iterator<Item = (&mut [f32], &mut [u32])> {
        self.values
            .chunks_exact_mut(width)
            .zip(self.positions.chunks_exact_mut(width))
    }
}

/// Puts each of `candidates` in the place of the value of `best` at the same
/// index if it replaces that value.
fn compete(
    best: (&mut [f32], &mut [u32]),
    candidates: (&[f32], &[u32]),
    replaces: impl Fn(f32, f32) -> bool,
) {
    let best = best.0.iter_mut().zip(best.1);
    let candidates = candidates.0.iter().zip(candidates.1);
    for ((value, position), (&new_value, &new_position)) in best.zip(candidates) {
        // Two selects without a branch, so the compiler can vectorize them.
        let wins = replaces(new_value, *value);
        *value = if wins { new_value } else { *value };
        *position = if wins { new_position } else { *position };
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::defect_filters::gaussian_weights;
    use crate::test_utils::{TextureChannel, textured_image};

    const SIZE: usize = 64;
    const DARK: [f32; CHANNELS] = [0.05; CHANNELS];
    const BRIGHT: [f32; CHANNELS] = [0.6; CHANNELS];

    /// Blur sigmas in pixels: a sharp lens, and the two sizes of a fringe.
    /// Below about 1.6 px, a fringe has detail finer than the 3 × 3 mean, and
    /// the rule removes less than [`MIN_REDUCTION`] of it.
    const SHARP: f32 = 0.7;
    const FRINGE_BLURS: [f32; 2] = [2.0, 3.0];

    /// Channel gains like those of an orange mask.
    const ORANGE_MASK: [f32; CHANNELS] = [1.4, 0.7, 0.3];

    /// Smallest part of the color error that the rule removes at an edge.
    const MIN_REDUCTION: f32 = 0.65;

    type Scene = fn(isize, isize) -> [f32; CHANNELS];

    /// Scenes with one edge through the image center. The arguments are the
    /// distances from the center in x and y.
    const EDGES: [(&str, Scene); 4] = [
        ("vertical", |x, _| if x < 0 { DARK } else { BRIGHT }),
        ("horizontal", |_, y| if y < 0 { DARK } else { BRIGHT }),
        ("diagonal", |x, y| if x + y < 0 { DARK } else { BRIGHT }),
        ("reversed", |x, _| if x < 0 { BRIGHT } else { DARK }),
    ];

    /// Image of `scene` with a Gaussian blur of one sigma for each channel,
    /// on the linear light as in a lens.
    fn photo(scene: Scene, blurs: [f32; CHANNELS]) -> LinearImage {
        let kernels = blurs.map(gaussian_weights);
        let center = (SIZE / 2) as isize;
        let value = |x: isize, y: isize, channel: usize| {
            let kernel = &kernels[channel];
            let reach = (kernel.len() / 2) as isize;
            let offsets = || (-reach..=reach).zip(kernel);
            offsets()
                .flat_map(|(dy, wy)| offsets().map(move |(dx, wx)| (dx, dy, wx * wy)))
                .map(|(dx, dy, weight)| weight * scene(x + dx - center, y + dy - center)[channel])
                .sum()
        };
        let data = (0..SIZE as isize)
            .flat_map(|y| (0..SIZE as isize).map(move |x| (x, y)))
            .flat_map(|(x, y)| [0, 1, 2].map(|channel| value(x, y, channel)))
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    /// The two kinds of fringe for each blur, in an image of `scene`.
    fn purple_fringes(scene: Scene) -> [LinearImage; 2] {
        FRINGE_BLURS.map(|blur| photo(scene, [blur, SHARP, blur]))
    }

    fn green_fringes(scene: Scene) -> [LinearImage; 2] {
        FRINGE_BLURS.map(|blur| photo(scene, [SHARP, blur, SHARP]))
    }

    fn with_gains(image: &LinearImage, gains: [f32; CHANNELS]) -> LinearImage {
        image.map_channels(|channel, value| gains[channel] * value)
    }

    /// Runs the rule and makes sure that it did not change green.
    fn corrected(image: &LinearImage, strength: f32) -> LinearImage {
        let result = remove_fringes(image.clone(), strength);
        assert_eq!(green(&result), green(image), "green changed");
        result
    }

    fn green(image: &LinearImage) -> Vec<f32> {
        let values = image.data().iter().skip(GREEN);
        values.step_by(CHANNELS).copied().collect()
    }

    /// Sum of the absolute differences of the two color ratios (`log10`).
    fn color_error(image: &LinearImage, reference: &LinearImage) -> f32 {
        let ratios = |pixel: &[f32; CHANNELS]| {
            [RED, BLUE].map(|channel| (pixel[channel] / pixel[GREEN]).log10())
        };
        let pixels = |image: &LinearImage| image.data().as_chunks::<CHANNELS>().0.to_vec();
        pixels(image)
            .iter()
            .zip(&pixels(reference))
            .flat_map(|(a, b)| {
                let (a, b) = (ratios(a), ratios(b));
                [(a[0] - b[0]).abs(), (a[1] - b[1]).abs()]
            })
            .sum()
    }

    /// The part of the color error that the rule removes from `fringed`.
    fn reduction(fringed: &LinearImage, reference: &LinearImage, strength: f32) -> f32 {
        let after = color_error(&corrected(fringed, strength), reference);
        1.0 - after / color_error(fringed, reference)
    }

    #[track_caller]
    fn assert_fringes_removed(fringes: fn(Scene) -> [LinearImage; 2], gains: [f32; CHANNELS]) {
        for (name, scene) in EDGES {
            let reference = with_gains(&photo(scene, [SHARP; CHANNELS]), gains);
            for (blur, fringed) in FRINGE_BLURS.into_iter().zip(fringes(scene)) {
                let reduction = reduction(&with_gains(&fringed, gains), &reference, 1.0);
                println!("{name} edge, blur {blur}: {reduction:.3}");
                assert!(
                    reduction >= MIN_REDUCTION,
                    "{name} edge, blur {blur}: removed only {reduction}"
                );
            }
        }
    }

    #[test]
    fn purple_fringe_is_removed() {
        assert_fringes_removed(purple_fringes, [1.0; CHANNELS]);
    }

    #[test]
    fn green_fringe_is_removed() {
        assert_fringes_removed(green_fringes, [1.0; CHANNELS]);
    }

    #[test]
    fn purple_fringe_under_an_orange_mask_is_removed() {
        assert_fringes_removed(purple_fringes, ORANGE_MASK);
    }

    #[test]
    fn green_fringe_under_an_orange_mask_is_removed() {
        assert_fringes_removed(green_fringes, ORANGE_MASK);
    }

    #[test]
    fn center_of_a_thin_colored_bar_keeps_its_color() {
        let bar: Scene = |x, _| {
            if (-3..3).contains(&x) {
                [0.12, 0.06, 0.03]
            } else {
                BRIGHT
            }
        };
        let image = photo(bar, [SHARP; CHANNELS]);
        let result = corrected(&image, 1.0);
        for x in [SIZE / 2 - 1, SIZE / 2] {
            assert_eq!(result.pixel(x, SIZE / 2), image.pixel(x, SIZE / 2));
        }
    }

    #[test]
    fn large_purple_area_next_to_a_bright_area_keeps_its_color() {
        let purple_area: Scene = |x, _| if x < 0 { [0.2, 0.05, 0.25] } else { BRIGHT };
        let data = (0..SIZE * SIZE)
            .flat_map(|index| purple_area((index % SIZE) as isize - (SIZE / 2) as isize, 0))
            .collect();
        let image = LinearImage::try_new(SIZE, SIZE, data).unwrap();
        assert_eq!(corrected(&image, 1.0), image);
    }

    #[test]
    fn flat_area_with_noise_does_not_change() {
        let flat = TextureChannel {
            contrast: 0.0,
            ..TextureChannel::default()
        };
        let image = textured_image(SIZE, SIZE, &[flat; CHANNELS], 0.03);
        assert_eq!(corrected(&image, 1.0), image);
    }

    #[test]
    fn strength_scales_the_correction() {
        let (_, scene) = EDGES[0];
        let reference = photo(scene, [SHARP; CHANNELS]);
        let [fringed, _] = purple_fringes(scene);
        assert_eq!(corrected(&fringed, 0.0), fringed);
        let half = reduction(&fringed, &reference, 0.5);
        let full = reduction(&fringed, &reference, 1.0);
        assert!(0.0 < half && half < full, "half {half}, full {full}");
    }

    #[test]
    fn tiles_give_the_same_result_as_one_window_search() {
        // The image has more than one tile on each axis, and the texture has no equal
        // values, so a direct search finds the same positions.
        let red = TextureChannel {
            blur: 2.0,
            contrast: 2.0,
            ..TextureChannel::default()
        };
        let sharp = TextureChannel {
            contrast: 2.0,
            ..TextureChannel::default()
        };
        let (width, height) = (TILE_COLUMNS + 20, TILE_ROWS + 5);
        let image = textured_image(width, height, &[red, sharp, sharp], 0.02);
        let result = corrected(&image, 1.0);

        let means =
            [RED, GREEN].map(|channel| log_means(&image, channel, &(0..height), &(0..width)));
        let ratio = |position: usize| means[0][position] - means[1][position];
        let mut changed = 0;
        for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
            let columns = grown(&(x..x + 1), FRINGE_RADIUS, width);
            let window = grown(&(y..y + 1), FRINGE_RADIUS, height)
                .flat_map(|row| columns.clone().map(move |column| row * width + column));
            let by_green = |a: &usize, b: &usize| means[1][*a].total_cmp(&means[1][*b]);
            let dark = window.clone().min_by(by_green).unwrap();
            let bright = window.max_by(by_green).unwrap();
            let mut expected = image.pixel(x, y).unwrap()[RED];
            if means[1][bright] - means[1][dark] >= FRINGE_CONTRAST {
                let excess = excess(ratio(y * width + x), ratio(dark), ratio(bright));
                expected *= 10f32.powf(-excess);
                changed += usize::from(excess != 0.0);
            }
            let actual = result.pixel(x, y).unwrap()[RED];
            assert!(
                (actual - expected).abs() <= 1e-5 * expected,
                "pixel ({x}, {y}): {actual}, expected {expected}"
            );
        }
        assert!(changed > 0, "the rule changed no pixel");
    }

    #[test]
    fn image_smaller_than_the_window_and_black_pixels_are_correct_input() {
        for (width, height) in [(1, 1), (1, 5), (5, 1), (3, 2)] {
            let mut data = vec![0.5; width * height * CHANNELS];
            data[..CHANNELS].fill(0.0);
            let image = LinearImage::try_new(width, height, data).unwrap();
            let result = corrected(&image, 1.0);
            assert!(result.data().iter().all(|value| value.is_finite()));
        }
    }

    #[test]
    #[ignore = "timing only; run with --release --ignored --nocapture"]
    fn time_26_megapixel_image() {
        let channel = |blur| TextureChannel {
            blur,
            ..TextureChannel::default()
        };
        // Repeated bands, because the texture itself is slow to make.
        let channels = [channel(2.0), channel(0.0), channel(2.0)];
        let band = textured_image(6240, 416, &channels, 0.02);
        let image = LinearImage::try_new(6240, 4160, band.data().repeat(10)).unwrap();
        for _ in 0..3 {
            let input = image.clone();
            let start = Instant::now();
            let _ = remove_fringes(input, 1.0);
            println!("remove fringes: {:?}", start.elapsed());
        }
    }
}
