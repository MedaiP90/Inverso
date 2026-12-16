//! Filling of masked pixels from the pixels around them.
//!
//! Holes get the exemplar-based fill of Criminisi, Pérez, and Toyama (2004):
//! from the edge inward, each small square of the hole gets a copy of the
//! best-matching square of the image near it. The fill thus copies real
//! film grain; a smooth fill stretches the grain at the edge into streaks
//! that meet at the center of the hole. Only holes with no complete square
//! of the image near them get the fast marching
//! method of Telea (2004): each new pixel is a weighted mean of the known
//! pixels near it, extrapolated along their gradient. Both work on each
//! channel of the linear data.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use inverso_core::{CHANNELS, LinearImage};
use rayon::prelude::*;

use crate::components::{BoundingBox, Component, MarkedRun, Run, connected_components};

/// Long side of a 24 MP 3:2 scan. The fill sizes are set for it and scale
/// with the long side, so 24 MP and 60 MP scans give similar results.
const REFERENCE_LONG_SIDE: f32 = 6000.0;

/// Radius in pixels of the known pixels that give the value of a new pixel.
const TELEA_RADIUS: usize = 5;

/// Half the side of the copied square at the reference size: 9 × 9 pixels,
/// a few grain clumps. It scales with the long side.
const REFERENCE_PATCH_HALF: f32 = 4.0;

/// Smallest half side of the copied square: 5 × 5 pixels.
const MIN_PATCH_HALF: usize = 2;

/// Search distance of the copied square at the reference size. It scales
/// with the long side.
const REFERENCE_SEARCH: f32 = 60.0;

/// Smallest search distance of the copied square.
const MIN_SEARCH: usize = 12;

/// Fills the pixels of `mask` from the pixels around them.
///
/// `mask` holds runs in row order with no overlap, as
/// [`DustMask::corrected`](crate::DustMask::corrected) gives them. Pixels
/// outside the mask do not change.
pub fn inpaint(image: LinearImage, mask: &[Run]) -> LinearImage {
    let (width, height) = (image.width(), image.height());
    if mask.is_empty() {
        return image;
    }
    debug_assert!(mask.is_sorted_by_key(|run| (run.y, run.x_start)));
    let map = MaskMap::new(width, height, mask);
    let long_side = width.max(height) as f32;
    let scale = long_side / REFERENCE_LONG_SIDE;
    let patch = Patch {
        half: ((REFERENCE_PATCH_HALF * scale).round() as usize).max(MIN_PATCH_HALF),
        search: ((REFERENCE_SEARCH * scale) as usize).max(MIN_SEARCH),
    };

    let mut data = image.into_data();
    let scan = Scan { data: &data, width };
    let fills: Vec<Vec<(usize, [f32; CHANNELS])>> = map
        .holes()
        .par_iter()
        .map(|hole| {
            exemplar_fill(&scan, &map, hole, patch).unwrap_or_else(|| telea_fill(&scan, &map, hole))
        })
        .collect();
    for (index, value) in fills.into_iter().flatten() {
        data[index * CHANNELS..(index + 1) * CHANNELS].copy_from_slice(&value);
    }
    // The data keeps its length, so the size stays valid.
    LinearImage::try_new(width, height, data).expect("inpainting keeps the image size")
}

/// Read-only view of the interleaved image data.
struct Scan<'a> {
    data: &'a [f32],
    width: usize,
}

impl Scan<'_> {
    fn pixel(&self, x: usize, y: usize) -> [f32; CHANNELS] {
        let start = (y * self.width + x) * CHANNELS;
        let mut value = [0.0; CHANNELS];
        value.copy_from_slice(&self.data[start..start + CHANNELS]);
        value
    }
}

/// The mask runs with an index of the first run of each row.
struct MaskMap<'a> {
    width: usize,
    height: usize,
    runs: &'a [Run],
    /// Runs of row `y` are `runs[row_start[y]..row_start[y + 1]]`.
    row_start: Vec<usize>,
}

impl<'a> MaskMap<'a> {
    fn new(width: usize, height: usize, runs: &'a [Run]) -> Self {
        let row_start = (0..=height)
            .map(|y| runs.partition_point(|run| (run.y as usize) < y))
            .collect();
        Self {
            width,
            height,
            runs,
            row_start,
        }
    }

    fn row(&self, y: usize) -> &[Run] {
        &self.runs[self.row_start[y]..self.row_start[y + 1]]
    }

    /// The 8-connected holes of the mask.
    fn holes(&self) -> Vec<Component> {
        let rows: Vec<Vec<MarkedRun>> = (0..self.height)
            .map(|y| {
                self.row(y)
                    .iter()
                    .map(|&run| MarkedRun { run, peak: 0.0 })
                    .collect()
            })
            .collect();
        connected_components(&rows)
    }
}

/// Rectangle of the image with the mask of its pixels.
struct Window {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    masked: Vec<bool>,
}

impl Window {
    /// The window of `bounds` grown by `margin` pixels, clipped to the image.
    fn around(map: &MaskMap, bounds: BoundingBox, margin: usize) -> Self {
        let left = (bounds.left as usize).saturating_sub(margin);
        let top = (bounds.top as usize).saturating_sub(margin);
        let right = (bounds.right as usize + margin).min(map.width);
        let bottom = (bounds.bottom as usize + margin).min(map.height);
        let (width, height) = (right - left, bottom - top);
        let mut masked = vec![false; width * height];
        for y in top..bottom {
            for run in map.row(y) {
                let start = (run.x_start as usize).max(left);
                let end = (run.x_end as usize).min(right);
                // A run of another hole in the same row can be outside the window.
                if start >= end {
                    continue;
                }
                let row = (y - top) * width;
                masked[row + start - left..row + end - left].fill(true);
            }
        }
        Self {
            left,
            top,
            width,
            height,
            masked,
        }
    }

    fn index(&self, x: usize, y: usize) -> usize {
        (y - self.top) * self.width + (x - self.left)
    }

    /// Index of the pixel at (`dx`, `dy`) from the pixel `index`, if it is
    /// in the window.
    fn neighbor(&self, index: usize, dx: isize, dy: isize) -> Option<usize> {
        let x = (index % self.width).checked_add_signed(dx)?;
        let y = (index / self.width).checked_add_signed(dy)?;
        (x < self.width && y < self.height).then_some(y * self.width + x)
    }
}

/// State of a pixel in the fast marching method.
#[derive(Copy, Clone, PartialEq, Eq)]
enum State {
    /// Original or filled pixel with its final arrival time.
    Known,
    /// Original or filled pixel at the moving edge of the fill.
    Band,
    /// Pixel to fill.
    Inside,
}

/// Pixel in the queue of the fast marching method, smallest time first.
struct Queued {
    time: f32,
    index: usize,
}

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        other.time.total_cmp(&self.time)
    }
}

/// Fast marching fill of one hole in a window around it.
struct Telea {
    window: Window,
    values: Vec<[f32; CHANNELS]>,
    state: Vec<State>,
    /// Distance from the edge of the hole, in pixels.
    time: Vec<f32>,
}

/// The four direct neighbors.
const NEIGHBORS: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

impl Telea {
    fn new(scan: &Scan, window: Window) -> Self {
        let values = (0..window.height)
            .flat_map(|y| (0..window.width).map(move |x| (x, y)))
            .map(|(x, y)| scan.pixel(window.left + x, window.top + y))
            .collect();
        let state: Vec<State> = window
            .masked
            .iter()
            .map(|&masked| if masked { State::Inside } else { State::Known })
            .collect();
        let time = window
            .masked
            .iter()
            .map(|&masked| if masked { f32::INFINITY } else { 0.0 })
            .collect();
        Self {
            window,
            values,
            state,
            time,
        }
    }

    fn usable(&self, index: Option<usize>) -> Option<usize> {
        index.filter(|&index| self.state[index] != State::Inside)
    }

    /// Fills all masked pixels of the window that the edge can reach.
    fn run(&mut self) {
        let mut queue = BinaryHeap::new();
        for index in 0..self.state.len() {
            let at_edge = NEIGHBORS.iter().any(|&(dx, dy)| {
                self.window
                    .neighbor(index, dx, dy)
                    .is_some_and(|n| self.state[n] == State::Inside)
            });
            if self.state[index] == State::Known && at_edge {
                self.state[index] = State::Band;
                queue.push(Queued { time: 0.0, index });
            }
        }
        while let Some(Queued { index, .. }) = queue.pop() {
            self.state[index] = State::Known;
            for (dx, dy) in NEIGHBORS {
                let Some(next) = self.window.neighbor(index, dx, dy) else {
                    continue;
                };
                if self.state[next] != State::Inside {
                    continue;
                }
                self.time[next] = self.arrival(next);
                self.values[next] = self.fill_value(next);
                self.state[next] = State::Band;
                queue.push(Queued {
                    time: self.time[next],
                    index: next,
                });
            }
        }
    }

    /// Arrival time of the edge at `index`: the smallest solution of the
    /// eikonal equation over the four pairs of neighbors.
    fn arrival(&self, index: usize) -> f32 {
        let at = |dx, dy| self.usable(self.window.neighbor(index, dx, dy));
        [(0, -1), (0, 1)]
            .into_iter()
            .flat_map(|(_, dy)| [(at(-1, 0), at(0, dy)), (at(1, 0), at(0, dy))])
            .map(|(a, b)| self.solve(a, b))
            .fold(f32::INFINITY, f32::min)
    }

    fn solve(&self, a: Option<usize>, b: Option<usize>) -> f32 {
        match (a.map(|a| self.time[a]), b.map(|b| self.time[b])) {
            (Some(t1), Some(t2)) if (t1 - t2).abs() < 1.0 => {
                (t1 + t2 + (2.0 - (t1 - t2).powi(2)).sqrt()) / 2.0
            }
            (Some(t1), Some(t2)) => 1.0 + t1.min(t2),
            (Some(t), None) | (None, Some(t)) => 1.0 + t,
            (None, None) => f32::INFINITY,
        }
    }

    /// Finite-difference gradient of `value` at `index`, from the usable
    /// neighbors: central if both are usable, else one-sided, else zero.
    fn gradient(&self, index: usize, value: impl Fn(usize) -> f32) -> [f32; 2] {
        let along = |dx: isize, dy: isize| {
            let before = self.usable(self.window.neighbor(index, -dx, -dy));
            let after = self.usable(self.window.neighbor(index, dx, dy));
            match (before, after) {
                (Some(b), Some(a)) => (value(a) - value(b)) / 2.0,
                (None, Some(a)) => value(a) - value(index),
                (Some(b), None) => value(index) - value(b),
                (None, None) => 0.0,
            }
        };
        [along(1, 0), along(0, 1)]
    }

    /// Weighted mean of the known pixels near `index`, each one extrapolated
    /// to `index` along its gradient. The weight is higher for pixels that
    /// are near, on the normal of the edge, and at the same edge distance.
    /// The result stays in the range of these pixels: on film grain the
    /// gradient is mostly noise, and an extrapolation past the range grows
    /// from pixel to pixel into colored rays to the center of the hole.
    fn fill_value(&self, index: usize) -> [f32; CHANNELS] {
        let radius = TELEA_RADIUS as isize;
        let time_gradient = self.gradient(index, |i| self.time[i]);
        let mut sum = [0.0; CHANNELS];
        let mut low = [f32::INFINITY; CHANNELS];
        let mut high = [f32::NEG_INFINITY; CHANNELS];
        let mut weight_sum = 0.0;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let length_squared = (dx * dx + dy * dy) as f32;
                if length_squared == 0.0 || length_squared > (radius * radius) as f32 {
                    continue;
                }
                let Some(near) = self.usable(self.window.neighbor(index, dx, dy)) else {
                    continue;
                };
                // Vector from the known pixel to the new pixel.
                let r = [-dx as f32, -dy as f32];
                let mut direction = r[0] * time_gradient[0] + r[1] * time_gradient[1];
                if direction.abs() <= 0.01 {
                    direction = 1e-6;
                }
                let distance = 1.0 / (length_squared * length_squared.sqrt());
                let level = 1.0 / (1.0 + (self.time[near] - self.time[index]).abs());
                let weight = (direction * distance * level).abs();
                for (channel, total) in sum.iter_mut().enumerate() {
                    let known = self.values[near][channel];
                    low[channel] = low[channel].min(known);
                    high[channel] = high[channel].max(known);
                    let slope = self.gradient(near, |i| self.values[i][channel]);
                    *total += weight * (known + slope[0] * r[0] + slope[1] * r[1]);
                }
                weight_sum += weight;
            }
        }
        if weight_sum == 0.0 {
            return self.values[index];
        }
        std::array::from_fn(|channel| {
            (sum[channel] / weight_sum).clamp(low[channel], high[channel])
        })
    }
}

/// Fills `hole` with the fast marching method.
fn telea_fill(scan: &Scan, map: &MaskMap, hole: &Component) -> Vec<(usize, [f32; CHANNELS])> {
    let mut telea = Telea::new(
        scan,
        Window::around(map, hole.bounding_box, TELEA_RADIUS + 2),
    );
    telea.run();
    hole_pixels(hole)
        .map(|(x, y)| {
            let value = telea.values[telea.window.index(x, y)];
            (y * scan.width + x, value)
        })
        .collect()
}

/// Size of the copied squares of the exemplar fill.
#[derive(Copy, Clone, Debug)]
struct Patch {
    /// Half the side: the square is `2 * half + 1` pixels wide.
    half: usize,
    /// Largest distance between a square and its copy.
    search: usize,
}

/// Fills `hole` from its edge inward, one square at a time. Each step
/// takes the edge pixel whose square holds the most reliable pixels, finds
/// the square of the image within the search distance that best matches
/// the known pixels of that square, and copies its pixels to the unknown
/// ones. Returns `None` if a step finds no square without masked pixels.
///
/// A copy moves with the level of the plane that fits all known pixels of
/// the window, so a gradient or vignetting leaves no step. A level match
/// per square measures the level from a few grainy pixels, and the next
/// squares take the filled pixels as known: the errors then add up from
/// the edge to the center, in each channel apart, into colored streaks.
///
/// The priority is the confidence term of Criminisi alone: on film grain
/// the data term (the strength of the edges that reach the hole) is noise.
fn exemplar_fill(
    scan: &Scan,
    map: &MaskMap,
    hole: &Component,
    patch: Patch,
) -> Option<Vec<(usize, [f32; CHANNELS])>> {
    let window = Window::around(map, hole.bounding_box, patch.search + patch.half);
    let table = MaskedTable::new(&window);
    let mut fill = ExemplarFill::new(scan, &window, hole);
    let mut todo: Vec<usize> = hole_pixels(hole).map(|(x, y)| window.index(x, y)).collect();
    while !todo.is_empty() {
        let (target, confidence) = fill.next_target(&todo, patch.half)?;
        let source = fill.best_source(target, patch, &table)?;
        fill.copy(target, source, confidence, patch.half);
        todo.retain(|&index| fill.to_fill[index]);
    }
    let values = fill.values;
    Some(
        hole_pixels(hole)
            .map(|(x, y)| (y * scan.width + x, values[window.index(x, y)]))
            .collect(),
    )
}

/// State of the exemplar fill in the window of one hole.
struct ExemplarFill<'a> {
    window: &'a Window,
    values: Vec<[f32; CHANNELS]>,
    /// The pixel has an original or a filled value. Masked pixels of other
    /// holes are never known.
    known: Vec<bool>,
    /// Pixels of the hole that are not filled yet.
    to_fill: Vec<bool>,
    /// Reliability of each value: 1 for original pixels, the confidence of
    /// its square for a filled pixel, 0 for unknown pixels.
    confidence: Vec<f32>,
    /// Change of the level of each channel per pixel along x and y.
    slopes: [[f32; 2]; CHANNELS],
}

impl<'a> ExemplarFill<'a> {
    fn new(scan: &Scan, window: &'a Window, hole: &Component) -> Self {
        let values: Vec<[f32; CHANNELS]> = (0..window.height)
            .flat_map(|y| (0..window.width).map(move |x| (x, y)))
            .map(|(x, y)| scan.pixel(window.left + x, window.top + y))
            .collect();
        let known: Vec<bool> = window.masked.iter().map(|&masked| !masked).collect();
        let mut to_fill = vec![false; known.len()];
        for (x, y) in hole_pixels(hole) {
            to_fill[window.index(x, y)] = true;
        }
        let confidence = known
            .iter()
            .map(|&known| f32::from(u8::from(known)))
            .collect();
        let slopes = level_slopes(&values, &known, window.width);
        Self {
            window,
            values,
            known,
            to_fill,
            confidence,
            slopes,
        }
    }

    /// Level difference of each channel between the pixel at `to` and the
    /// pixel at `from` on the plane of the window.
    fn level_shift(&self, from: usize, to: usize) -> [f32; CHANNELS] {
        let width = self.window.width;
        let dx = (to % width) as f32 - (from % width) as f32;
        let dy = (to / width) as f32 - (from / width) as f32;
        self.slopes
            .map(|[along_x, along_y]| along_x * dx + along_y * dy)
    }

    /// Window indices of the square of side `2 * half + 1` around `center`,
    /// with their offset from it, clipped to the window.
    fn square(
        &self,
        center: usize,
        half: usize,
    ) -> impl Iterator<Item = (usize, isize, isize)> + '_ {
        let half = half as isize;
        (-half..=half).flat_map(move |dy| {
            (-half..=half).filter_map(move |dx| {
                let index = self.window.neighbor(center, dx, dy)?;
                Some((index, dx, dy))
            })
        })
    }

    /// The pixel to fill next: of the pixels to fill next to a known pixel,
    /// the one whose square has the highest mean confidence. `None` if no
    /// pixel to fill touches a known pixel.
    fn next_target(&self, todo: &[usize], half: usize) -> Option<(usize, f32)> {
        todo.iter()
            .filter(|&&index| {
                NEIGHBORS.iter().any(|&(dx, dy)| {
                    self.window
                        .neighbor(index, dx, dy)
                        .is_some_and(|near| self.known[near])
                })
            })
            .map(|&index| {
                let (sum, count) = self
                    .square(index, half)
                    .fold((0.0, 0.0), |(sum, count), (near, ..)| {
                        (sum + self.confidence[near], count + 1.0)
                    });
                (index, sum / count)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The center of the square within the search distance of `target`
    /// that best matches the known pixels of the square of `target`, with
    /// the level shift of the plane. The candidate squares have no masked
    /// pixel.
    fn best_source(&self, target: usize, patch: Patch, table: &MaskedTable) -> Option<usize> {
        let known: Vec<(usize, isize, isize)> = self
            .square(target, patch.half)
            .filter(|&(index, ..)| self.known[index])
            .collect();
        let (width, height) = (self.window.width as isize, self.window.height as isize);
        let (target_x, target_y) = (
            (target % self.window.width) as isize,
            (target / self.window.width) as isize,
        );
        let (half, search) = (patch.half as isize, patch.search as isize);
        let mut best: Option<(f32, usize)> = None;
        for y in target_y - search..=target_y + search {
            for x in target_x - search..=target_x + search {
                let inside = x >= half && y >= half && x + half < width && y + half < height;
                if !inside || (x, y) == (target_x, target_y) {
                    continue;
                }
                let rect = BoundingBox {
                    left: (self.window.left as isize + x - half) as u32,
                    top: (self.window.top as isize + y - half) as u32,
                    right: (self.window.left as isize + x + half + 1) as u32,
                    bottom: (self.window.top as isize + y + half + 1) as u32,
                };
                if table.any_masked(self.window, rect) {
                    continue;
                }
                let center = (y * width + x) as usize;
                let shift = self.level_shift(center, target);
                let limit = best.map_or(f32::INFINITY, |(lowest, _)| lowest);
                let mut cost = 0.0;
                for &(index, dx, dy) in &known {
                    // The candidate square is inside the window.
                    let source = (center as isize + dy * width + dx) as usize;
                    for channel in 0..CHANNELS {
                        let delta = self.values[index][channel]
                            - self.values[source][channel]
                            - shift[channel];
                        cost += delta * delta;
                    }
                    if cost >= limit {
                        break;
                    }
                }
                if cost < limit {
                    best = Some((cost, center));
                }
            }
        }
        best.map(|(_, center)| center)
    }

    /// Copies the square at `source` to the pixels to fill of the square
    /// at `target`, with the level shift of the plane.
    fn copy(&mut self, target: usize, source: usize, confidence: f32, half: usize) {
        let width = self.window.width as isize;
        let offset = self.level_shift(source, target);
        let pixels: Vec<(usize, isize, isize)> = self
            .square(target, half)
            .filter(|&(index, ..)| self.to_fill[index])
            .collect();
        for (index, dx, dy) in pixels {
            let from = (source as isize + dy * width + dx) as usize;
            let value = self.values[from];
            self.values[index] = std::array::from_fn(|c| (value[c] + offset[c]).max(0.0));
            self.known[index] = true;
            self.to_fill[index] = false;
            self.confidence[index] = confidence;
        }
    }
}

/// Slopes along x and y of the plane that best fits the `known` pixels of
/// each channel (least squares); zero if the pixels give no plane.
fn level_slopes(values: &[[f32; CHANNELS]], known: &[bool], width: usize) -> [[f32; 2]; CHANNELS] {
    // Sums for the normal equations, with x and y as offsets from the
    // window center so the sums stay well conditioned.
    let height = values.len() / width.max(1);
    let (center_x, center_y) = (width as f64 / 2.0, height as f64 / 2.0);
    let (mut n, mut sx, mut sy, mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut sv = [0.0f64; CHANNELS];
    let mut sxv = [0.0f64; CHANNELS];
    let mut syv = [0.0f64; CHANNELS];
    for (index, value) in values.iter().enumerate().filter(|&(index, _)| known[index]) {
        let x = (index % width) as f64 - center_x;
        let y = (index / width) as f64 - center_y;
        (n, sx, sy) = (n + 1.0, sx + x, sy + y);
        (sxx, syy, sxy) = (sxx + x * x, syy + y * y, sxy + x * y);
        for channel in 0..CHANNELS {
            let v = f64::from(value[channel]);
            sv[channel] += v;
            sxv[channel] += x * v;
            syv[channel] += y * v;
        }
    }
    // Remove the mean, then solve the 2 × 2 system for the slopes.
    if n < 3.0 {
        return [[0.0; 2]; CHANNELS];
    }
    let (cxx, cyy, cxy) = (sxx - sx * sx / n, syy - sy * sy / n, sxy - sx * sy / n);
    let determinant = cxx * cyy - cxy * cxy;
    if determinant.abs() < 1e-9 {
        return [[0.0; 2]; CHANNELS];
    }
    std::array::from_fn(|channel| {
        let cxv = sxv[channel] - sx * sv[channel] / n;
        let cyv = syv[channel] - sy * sv[channel] / n;
        [
            ((cxv * cyy - cyv * cxy) / determinant) as f32,
            ((cyv * cxx - cxv * cxy) / determinant) as f32,
        ]
    })
}

/// The pixel coordinates of a hole.
fn hole_pixels(hole: &Component) -> impl Iterator<Item = (usize, usize)> + '_ {
    hole.runs
        .iter()
        .flat_map(|run| (run.x_start..run.x_end).map(|x| (x as usize, run.y as usize)))
}

/// Summed-area table of the masked pixels of a window, for a fast test of
/// a rectangle.
struct MaskedTable {
    sums: Vec<u32>,
    stride: usize,
}

impl MaskedTable {
    fn new(window: &Window) -> Self {
        let stride = window.width + 1;
        let mut sums = vec![0; stride * (window.height + 1)];
        for y in 0..window.height {
            let mut row_sum = 0;
            for x in 0..window.width {
                row_sum += u32::from(window.masked[y * window.width + x]);
                sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row_sum;
            }
        }
        Self { sums, stride }
    }

    /// Returns `true` if a pixel of `rect` (inside the window) is masked.
    fn any_masked(&self, window: &Window, rect: BoundingBox) -> bool {
        let left = rect.left as usize - window.left;
        let right = rect.right as usize - window.left;
        let top = rect.top as usize - window.top;
        let bottom = rect.bottom as usize - window.top;
        let at = |x: usize, y: usize| self.sums[y * self.stride + x];
        at(right, bottom) + at(left, top) != at(left, bottom) + at(right, top)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: usize = 64;

    /// A smooth gradient with a different slope in each channel.
    fn gradient() -> LinearImage {
        let data = (0..SIZE * SIZE)
            .flat_map(|i| {
                let (x, y) = ((i % SIZE) as f32, (i / SIZE) as f32);
                [
                    0.2 + 0.006 * x + 0.003 * y,
                    0.5 - 0.004 * y,
                    0.1 + 0.002 * (x + y),
                ]
            })
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    /// Runs of a disc of `radius` pixels at the image center.
    fn hole(radius: f32) -> Vec<Run> {
        let center = SIZE as f32 / 2.0;
        (0..SIZE as u32)
            .filter_map(|y| {
                let dy = y as f32 + 0.5 - center;
                let half = (radius * radius - dy * dy).sqrt();
                (half >= 0.5).then(|| Run {
                    y,
                    x_start: (center - half).round() as u32,
                    x_end: (center + half).round() as u32,
                })
            })
            .collect()
    }

    /// Largest relative error in the hole, and `true` if the pixels outside
    /// the hole stayed the same.
    fn check(mask: &[Run]) -> (f32, bool) {
        let original = gradient();
        let filled = inpaint(original.clone(), mask);
        let in_hole = |x: u32, y: u32| {
            mask.iter()
                .any(|run| run.y == y && (run.x_start..run.x_end).contains(&x))
        };
        let mut worst = 0.0f32;
        let mut outside_same = true;
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (want, got) = (original.pixel(x, y).unwrap(), filled.pixel(x, y).unwrap());
                if in_hole(x as u32, y as u32) {
                    for c in 0..CHANNELS {
                        worst = worst.max((got[c] - want[c]).abs() / want[c]);
                    }
                } else {
                    outside_same &= got == want;
                }
            }
        }
        (worst, outside_same)
    }

    #[test]
    fn a_speck_fills_a_gradient() {
        let mask = vec![Run {
            y: 30,
            x_start: 30,
            x_end: 32,
        }];

        let (error, outside_same) = check(&mask);

        assert!(error < 0.01, "error {error}");
        assert!(outside_same);
    }

    #[test]
    fn the_exemplar_fills_a_large_hole_in_a_gradient() {
        let mask = hole(8.0);

        let (error, outside_same) = check(&mask);

        assert!(error < 0.01, "error {error}");
        assert!(outside_same);
    }

    #[test]
    fn telea_fills_a_large_hole_too() {
        let mask = hole(8.0);
        let original = gradient();
        let data: Vec<f32> = original.clone().into_data();
        let scan = Scan {
            data: &data,
            width: SIZE,
        };
        let map = MaskMap::new(SIZE, SIZE, &mask);

        for (index, value) in telea_fill(&scan, &map, &map.holes()[0]) {
            let want = original.pixel(index % SIZE, index / SIZE).unwrap();
            for c in 0..CHANNELS {
                assert!((value[c] - want[c]).abs() / want[c] < 0.01);
            }
        }
    }

    /// A flat gray with film grain: an independent noise of ±`amount` in
    /// each channel, from a fixed seed.
    fn grain(amount: f32) -> LinearImage {
        let mut seed = 12345u32;
        let data = (0..SIZE * SIZE * CHANNELS)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                0.3 + amount * (2.0 * (seed >> 8) as f32 / (1u32 << 24) as f32 - 1.0)
            })
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    #[test]
    fn telea_on_grain_stays_in_the_range_of_the_grain() {
        let mask = hole(10.0);
        let data = grain(0.05).into_data();
        let scan = Scan {
            data: &data,
            width: SIZE,
        };
        let map = MaskMap::new(SIZE, SIZE, &mask);

        for (_, value) in telea_fill(&scan, &map, &map.holes()[0]) {
            for channel in value {
                assert!((0.25..=0.35).contains(&channel), "{value:?}");
            }
        }
    }

    /// Standard deviation of the first channel of `pixels`.
    fn deviation(pixels: &[[f32; CHANNELS]]) -> f32 {
        let mean = pixels.iter().map(|p| p[0]).sum::<f32>() / pixels.len() as f32;
        let variance =
            pixels.iter().map(|p| (p[0] - mean).powi(2)).sum::<f32>() / pixels.len() as f32;
        variance.sqrt()
    }

    #[test]
    fn the_exemplar_copies_the_grain_instead_of_smoothing_it() {
        let mask = hole(10.0);
        let image = grain(0.05);
        let data = image.clone().into_data();
        let scan = Scan {
            data: &data,
            width: SIZE,
        };
        let map = MaskMap::new(SIZE, SIZE, &mask);
        let patch = Patch {
            half: MIN_PATCH_HALF,
            search: MIN_SEARCH,
        };

        let filled: Vec<[f32; CHANNELS]> = exemplar_fill(&scan, &map, &map.holes()[0], patch)
            .expect("the image has squares without masked pixels")
            .into_iter()
            .map(|(_, value)| value)
            .collect();

        let all: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .map(|i| image.pixel(i % SIZE, i / SIZE).unwrap())
            .collect();
        let mean = filled.iter().map(|p| p[0]).sum::<f32>() / filled.len() as f32;
        assert!((mean - 0.3).abs() < 0.01, "mean {mean}");
        // A smooth fill would have much less variation than the grain.
        let ratio = deviation(&filled) / deviation(&all);
        assert!(ratio > 0.7, "grain ratio {ratio}");
    }

    #[test]
    fn holes_far_apart_on_the_same_rows_fill_without_a_panic() {
        // Each hole has its own window; the run of the other hole in the
        // same row is outside it.
        let mask: Vec<Run> = (20..23)
            .flat_map(|y| {
                [
                    Run {
                        y,
                        x_start: 2,
                        x_end: 5,
                    },
                    Run {
                        y,
                        x_start: 50,
                        x_end: 53,
                    },
                ]
            })
            .collect();

        let filled = inpaint(gradient(), &mask);

        assert_eq!(filled.width(), gradient().width());
    }

    #[test]
    fn an_empty_mask_changes_nothing() {
        assert_eq!(inpaint(gradient(), &[]), gradient());
    }

    /// Grain with clumps of a few pixels: `grain` blurred with a 3 × 3 box,
    /// as film grain and the demosaic make it.
    fn clumped_grain() -> LinearImage {
        let flat = grain(0.15);
        let data = (0..SIZE * SIZE)
            .flat_map(|i| {
                let (x, y) = ((i % SIZE) as isize, (i / SIZE) as isize);
                let mut sum = [0.0; CHANNELS];
                let mut count = 0.0;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        let (nx, ny) = (x + dx, y + dy);
                        if (0..SIZE as isize).contains(&nx) && (0..SIZE as isize).contains(&ny) {
                            let p = flat.pixel(nx as usize, ny as usize).unwrap();
                            for c in 0..CHANNELS {
                                sum[c] += p[c];
                            }
                            count += 1.0;
                        }
                    }
                }
                sum.map(|total| total / count)
            })
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    /// Mean squared difference of each filled pixel to its neighbor along
    /// the radius of the hole, divided by the same along the tangent. A
    /// star (streaks that meet at the center) gives a value well below 1.
    fn streaks(filled: &LinearImage, radius: f32) -> f32 {
        let center = SIZE as f32 / 2.0;
        let value = |x: f32, y: f32| filled.pixel(x as usize, y as usize).unwrap()[0];
        let (mut radial, mut tangential) = (0.0, 0.0);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = (px - center, py - center);
                let distance = dx.hypot(dy);
                if !(2.0..radius - 1.0).contains(&distance) {
                    continue;
                }
                let (ux, uy) = (dx / distance, dy / distance);
                let here = value(px, py);
                radial += (here - value(px + 1.5 * ux, py + 1.5 * uy)).powi(2);
                tangential += (here - value(px - 1.5 * uy, py + 1.5 * ux)).powi(2);
            }
        }
        radial / tangential
    }

    #[test]
    fn the_exemplar_fill_of_clumped_grain_has_no_star() {
        // The squares and the search distance of a 24 MP scan: there a
        // coarse search grid made the copies line up into rays.
        let radius = 12.0;
        let image = clumped_grain();
        let data = image.clone().into_data();
        let scan = Scan {
            data: &data,
            width: SIZE,
        };
        let mask = hole(radius);
        let map = MaskMap::new(SIZE, SIZE, &mask);
        let patch = Patch {
            half: REFERENCE_PATCH_HALF as usize,
            search: REFERENCE_SEARCH as usize,
        };

        let fills = exemplar_fill(&scan, &map, &map.holes()[0], patch).unwrap();

        let mut out = data.clone();
        for (index, value) in fills {
            out[index * CHANNELS..(index + 1) * CHANNELS].copy_from_slice(&value);
        }
        let filled = LinearImage::try_new(SIZE, SIZE, out).unwrap();
        let (original, ratio) = (streaks(&image, radius), streaks(&filled, radius));
        assert!(
            ratio > 0.95 * original,
            "streaks {ratio} against {original}"
        );
    }

    #[test]
    fn the_exemplar_fill_keeps_the_grain_strength_and_level() {
        // With the level matched per square from a few grainy pixels, the
        // errors added up into a fill noisier than the grain, with blobs of
        // a wrong color.
        let radius = 12.0;
        let image = clumped_grain();
        let filled = inpaint(image.clone(), &hole(radius));
        let center = SIZE as f32 / 2.0;
        let inside: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .map(|i| (i % SIZE, i / SIZE))
            .filter(|&(x, y)| {
                (x as f32 + 0.5 - center).hypot(y as f32 + 0.5 - center) < radius - 1.0
            })
            .map(|(x, y)| filled.pixel(x, y).unwrap())
            .collect();
        let all: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .map(|i| image.pixel(i % SIZE, i / SIZE).unwrap())
            .collect();
        let ratio = deviation(&inside) / deviation(&all);
        let mean = inside.iter().map(|p| p[0]).sum::<f32>() / inside.len() as f32;
        assert!((0.7..1.15).contains(&ratio), "grain ratio {ratio}");
        assert!((mean - 0.3).abs() < 0.3 * deviation(&all), "mean {mean}");
    }
}
