//! Filling of masked pixels from the pixels around them.
//!
//! Small holes get the fast marching method of Telea (2004): the fill moves
//! from the edge of the hole to its center, and each new pixel is a
//! weighted mean of the known pixels near it, extrapolated along their
//! gradient. Holes above an area limit get one patch of the image near
//! them, because a smooth fill of a wide hole looks blurred against film
//! grain. Both work on each channel of the linear data.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use inverso_core::{CHANNELS, LinearImage};
use rayon::prelude::*;

use crate::components::{BoundingBox, Component, MarkedRun, Run, connected_components};
use crate::dust::REFERENCE_LONG_SIDE;

/// Radius in pixels of the known pixels that give the value of a new pixel.
const TELEA_RADIUS: usize = 5;

/// Smallest hole area at the reference size that gets the patch fill. It
/// scales with the image area.
const REFERENCE_PATCH_AREA: f32 = 400.0;

/// Smallest hole area that gets the patch fill in a small image. Below it,
/// a hole has too few pixels around it for a reliable patch match.
const MIN_PATCH_AREA: usize = 64;

/// Width in pixels of the known ring around a hole that the patch match
/// compares.
const PATCH_RING: usize = 3;

/// Search distance of the patch at the reference size. It scales with the
/// long side.
const REFERENCE_SEARCH: f32 = 60.0;

/// Smallest search distance of the patch.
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
    let patch_area = ((REFERENCE_PATCH_AREA * scale * scale) as usize).max(MIN_PATCH_AREA);
    let search = ((REFERENCE_SEARCH * scale) as usize).max(MIN_SEARCH);

    let mut data = image.into_data();
    let scan = Scan {
        data: &data,
        width,
        height,
    };
    let fills: Vec<Vec<(usize, [f32; CHANNELS])>> = map
        .holes()
        .par_iter()
        .map(|hole| {
            let patch = (hole.area >= patch_area)
                .then(|| patch_fill(&scan, &map, hole, search))
                .flatten();
            patch.unwrap_or_else(|| telea_fill(&scan, &map, hole))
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
    height: usize,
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
                let row = (y - top) * width;
                masked[row + start.saturating_sub(left)..row + end.saturating_sub(left)].fill(true);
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
    fn fill_value(&self, index: usize) -> [f32; CHANNELS] {
        let radius = TELEA_RADIUS as isize;
        let time_gradient = self.gradient(index, |i| self.time[i]);
        let mut sum = [0.0; CHANNELS];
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
                    let slope = self.gradient(near, |i| self.values[i][channel]);
                    let value = self.values[near][channel] + slope[0] * r[0] + slope[1] * r[1];
                    *total += weight * value;
                }
                weight_sum += weight;
            }
        }
        if weight_sum == 0.0 {
            return self.values[index];
        }
        // The extrapolation can overshoot, and light is never negative.
        sum.map(|total| (total / weight_sum).max(0.0))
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

/// Fills `hole` with the shifted copy of the image whose ring around the
/// hole best matches the ring of the hole, within `search` pixels. Returns
/// `None` if no copy without masked pixels fits in the image.
///
/// shortcut: one patch for the whole hole with a mean level match per
/// channel; fill in layers with one patch per pixel (exemplar-based
/// inpainting) if seams show on large spots in real scans.
fn patch_fill(
    scan: &Scan,
    map: &MaskMap,
    hole: &Component,
    search: usize,
) -> Option<Vec<(usize, [f32; CHANNELS])>> {
    let window = Window::around(map, hole.bounding_box, PATCH_RING + search);
    let table = MaskedTable::new(&window);
    let target = grown(hole.bounding_box, PATCH_RING, scan);
    let ring: Vec<(usize, usize)> = (target.top..target.bottom)
        .flat_map(|y| (target.left..target.right).map(move |x| (x as usize, y as usize)))
        .filter(|&(x, y)| !window.masked[window.index(x, y)])
        .collect();
    if ring.is_empty() {
        return None;
    }
    let search = search as isize;
    let step = if search > 2 * MIN_SEARCH as isize {
        2
    } else {
        1
    };
    let mut best: Option<(f32, isize, isize)> = None;
    for dy in (-search..=search).step_by(step) {
        for dx in (-search..=search).step_by(step) {
            let Some(source) = shifted(target, dx, dy, &window) else {
                continue;
            };
            if table.any_masked(&window, source) {
                continue;
            }
            let limit = best.map_or(f32::INFINITY, |(cost, ..)| cost);
            if let Some(cost) = ring_cost(scan, &ring, dx, dy, limit) {
                best = Some((cost, dx, dy));
            }
        }
    }
    let (_, dx, dy) = best?;
    // `shifted` checked that the shifted ring is in the image.
    let source =
        |x: usize, y: usize| scan.pixel(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
    let mut offset = [0.0; CHANNELS];
    for &(x, y) in &ring {
        let (here, there) = (scan.pixel(x, y), source(x, y));
        for channel in 0..CHANNELS {
            offset[channel] += here[channel] - there[channel];
        }
    }
    let offset = offset.map(|total| total / ring.len() as f32);
    let fills = hole_pixels(hole)
        .map(|(x, y)| {
            let value = source(x, y);
            let value = std::array::from_fn(|c| (value[c] + offset[c]).max(0.0));
            (y * scan.width + x, value)
        })
        .collect();
    Some(fills)
}

/// Sum of squared differences between the ring and the ring shifted by
/// (`dx`, `dy`), or `None` once it passes `limit`.
fn ring_cost(
    scan: &Scan,
    ring: &[(usize, usize)],
    dx: isize,
    dy: isize,
    limit: f32,
) -> Option<f32> {
    let mut cost = 0.0;
    for &(x, y) in ring {
        let here = scan.pixel(x, y);
        let there = scan.pixel(x.wrapping_add_signed(dx), y.wrapping_add_signed(dy));
        cost += (0..CHANNELS)
            .map(|c| (here[c] - there[c]).powi(2))
            .sum::<f32>();
        if cost >= limit {
            return None;
        }
    }
    Some(cost)
}

/// `bounds` grown by `margin` pixels, clipped to the image.
fn grown(bounds: BoundingBox, margin: usize, scan: &Scan) -> BoundingBox {
    let margin = margin as u32;
    BoundingBox {
        left: bounds.left.saturating_sub(margin),
        top: bounds.top.saturating_sub(margin),
        right: (bounds.right + margin).min(scan.width as u32),
        bottom: (bounds.bottom + margin).min(scan.height as u32),
    }
}

/// `bounds` moved by (`dx`, `dy`), if it stays in the window.
fn shifted(bounds: BoundingBox, dx: isize, dy: isize, window: &Window) -> Option<BoundingBox> {
    let shift = |value: u32, by: isize| u32::try_from(value as isize + by).ok();
    let moved = BoundingBox {
        left: shift(bounds.left, dx)?,
        top: shift(bounds.top, dy)?,
        right: shift(bounds.right, dx)?,
        bottom: shift(bounds.bottom, dy)?,
    };
    let inside = moved.left as usize >= window.left
        && moved.top as usize >= window.top
        && moved.right as usize <= window.left + window.width
        && moved.bottom as usize <= window.top + window.height;
    inside.then_some(moved)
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
    fn telea_fills_a_small_hole_in_a_gradient() {
        let mask = hole(3.5);
        let area: usize = mask.iter().map(Run::len).sum();
        assert!(area < MIN_PATCH_AREA, "the hole must take the Telea fill");

        let (error, outside_same) = check(&mask);

        assert!(error < 0.01, "error {error}");
        assert!(outside_same);
    }

    #[test]
    fn the_patch_fills_a_large_hole_in_a_gradient() {
        let mask = hole(8.0);
        let area: usize = mask.iter().map(Run::len).sum();
        assert!(area >= MIN_PATCH_AREA, "the hole must take the patch fill");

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
            height: SIZE,
        };
        let map = MaskMap::new(SIZE, SIZE, &mask);

        for (index, value) in telea_fill(&scan, &map, &map.holes()[0]) {
            let want = original.pixel(index % SIZE, index / SIZE).unwrap();
            for c in 0..CHANNELS {
                assert!((value[c] - want[c]).abs() / want[c] < 0.01);
            }
        }
    }

    #[test]
    fn an_empty_mask_changes_nothing() {
        assert_eq!(inpaint(gradient(), &[]), gradient());
    }
}
