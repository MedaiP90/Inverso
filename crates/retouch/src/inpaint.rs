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
use std::collections::{BinaryHeap, HashMap};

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

/// Width of the band at the edge of a hole where the fill blends into the
/// original pixels. The mask grows each defect by its soft border, so the
/// band holds only the faint edge of the defect.
const BLEND_PX: usize = 2;

/// Radius of the box mean that splits a pixel into its level and its grain
/// in the blend band.
const LEVEL_RADIUS: usize = 4;
/// How much cheaper a source square counts when it continues the copy of a
/// filled neighbor: its cost is divided by `1 + COHERENCE_BONUS`. Without
/// it, nearly every copy starts in a new place, so the fill is a mosaic of
/// small squares with straight seams that show as square grain.
const COHERENCE_BONUS: f32 = 3.0;
/// Smallest copied piece whose source level is one plane; a smaller piece
/// keeps the local level of each source pixel.
const MIN_PIECE_PX: usize = 12;
/// Largest move of a piece level away from the local level, in grain
/// deviations.
const GRAIN_CLUSTER_SIGMAS: f32 = 2.0;
/// Deviation of a normal distribution over its median absolute value.
const MAD_TO_SIGMA: f32 = 1.4826;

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
            let fill = exemplar_fill(&scan, &map, hole, patch)
                .unwrap_or_else(|| telea_fill(&scan, &map, hole));
            FilledWindow::new(&scan, &map, hole, fill).blended_into_edge()
        })
        .collect();
    for (index, value) in fills.into_iter().flatten() {
        data[index * CHANNELS..(index + 1) * CHANNELS].copy_from_slice(&value);
    }
    // The data keeps its length, so the size stays valid.
    LinearImage::try_new(width, height, data).expect("inpainting keeps the image size")
}

/// Directions of the rays that find the image around a filled pixel.
const RAYS: [(isize, isize); 8] = [
    (1, 0),
    (-1, 0),
    (0, 1),
    (0, -1),
    (1, 1),
    (1, -1),
    (-1, 1),
    (-1, -1),
];

/// The fill of one hole in a window around it, with the original pixels,
/// for the steps that fit the fill into the image.
struct FilledWindow {
    window: Window,
    original: Vec<[f32; CHANNELS]>,
    /// The original pixels with the fill in the hole.
    filled: Vec<[f32; CHANNELS]>,
    /// Image index and window index of each filled pixel.
    pixels: Vec<(usize, usize)>,
}

impl FilledWindow {
    fn new(
        scan: &Scan,
        map: &MaskMap,
        hole: &Component,
        fill: Vec<(usize, [f32; CHANNELS])>,
    ) -> Self {
        let window = Window::around(map, hole.bounding_box, LEVEL_RADIUS);
        let original: Vec<[f32; CHANNELS]> = (0..window.height)
            .flat_map(|y| (0..window.width).map(move |x| (x, y)))
            .map(|(x, y)| scan.pixel(window.left + x, window.top + y))
            .collect();
        let mut filled = original.clone();
        let pixels = fill
            .iter()
            .map(|&(index, value)| {
                let at = window.index(index % scan.width, index / scan.width);
                filled[at] = value;
                (index, at)
            })
            .collect();
        Self {
            window,
            original,
            filled,
            pixels,
        }
    }

    /// Level of the original image at `at`: the box mean of its unmasked
    /// pixels, so the core of the defect does not count.
    fn image_level(&self, at: usize) -> [f32; CHANNELS] {
        box_mean(&self.window, &self.original, at, |near| {
            !self.window.masked[near]
        })
    }

    /// Blends the fill into the original pixels over the [`BLEND_PX`]
    /// pixels next to the unmasked image. At distance `d` from the image
    /// the fill gets the weight `w = d / (BLEND_PX + 1)`.
    ///
    /// A plain blend of two grain patterns has less variance than each of
    /// them, and shows as a smooth ring. So the levels (box means) blend
    /// with `1 − w` and `w`, and the grain (the rest) with `√(1 − w)` and
    /// `√w`: the two grain patterns are independent, so their variance
    /// stays the same. The original grain then continues into the fill,
    /// with no hard seam.
    fn blended_into_edge(self) -> Vec<(usize, [f32; CHANNELS])> {
        self.pixels
            .iter()
            .map(|&(index, at)| {
                let value = self.filled[at];
                let Some(weight) = blend_weight(&self.window, at) else {
                    return (index, value);
                };
                let level_o = self.image_level(at);
                let level_f = box_mean(&self.window, &self.filled, at, |_| true);
                let (keep, take) = (1.0 - weight, weight);
                let blended = std::array::from_fn(|c| {
                    let level = keep * level_o[c] + take * level_f[c];
                    let grain = keep.sqrt() * (self.original[at][c] - level_o[c])
                        + take.sqrt() * (value[c] - level_f[c]);
                    (level + grain).max(0.0)
                });
                (index, blended)
            })
            .collect()
    }
}

/// Level at the unmasked pixel `at`: the value at `at` of the plane that
/// fits the unmasked pixels of its box. A box mean of these pixels is the
/// level of a point away from the mask, which is wrong on a gradient.
fn local_level(window: &Window, values: &[[f32; CHANNELS]], at: usize) -> [f32; CHANNELS] {
    let reach = LEVEL_RADIUS as isize;
    let points: Vec<(f64, f64, [f32; CHANNELS])> = (-reach..=reach)
        .flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy)))
        .filter_map(|(dx, dy)| {
            let near = window.neighbor(at, dx, dy)?;
            (!window.masked[near]).then(|| (dx as f64, dy as f64, values[near]))
        })
        .collect();
    plane_at_origin(&points)
        .unwrap_or_else(|| box_mean(window, values, at, |near| !window.masked[near]))
}

/// The first unmasked pixel from `at` along (`dx`, `dy`), with its
/// distance; `None` if the ray leaves the window first.
fn ray_exit(window: &Window, at: usize, dx: isize, dy: isize) -> Option<(usize, f32)> {
    (1..).find_map(|step| match window.neighbor(at, dx * step, dy * step) {
        None => Some(None),
        Some(near) if !window.masked[near] => {
            Some(Some((near, step as f32 * (dx as f32).hypot(dy as f32))))
        }
        Some(_) => None,
    })?
}

/// Value at (0, 0) of the plane that best fits `points` (x, y, value) in
/// each channel (least squares); `None` if the points give no plane.
fn plane_at_origin(points: &[(f64, f64, [f32; CHANNELS])]) -> Option<[f32; CHANNELS]> {
    plane_fit(points).map(|plane| plane.map(|(origin, _, _)| origin as f32))
}

/// The plane `v = a + b·x + c·y` that best fits `points` (x, y, value) in
/// each channel (least squares), as `(a, b, c)`; `None` if the points give
/// no plane.
fn plane_fit(points: &[(f64, f64, [f32; CHANNELS])]) -> Option<[(f64, f64, f64); CHANNELS]> {
    let n = points.len() as f64;
    if n < 3.0 {
        return None;
    }
    let (mx, my) = (
        points.iter().map(|p| p.0).sum::<f64>() / n,
        points.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let (mut cxx, mut cyy, mut cxy) = (0.0, 0.0, 0.0);
    for &(x, y, _) in points {
        let (dx, dy) = (x - mx, y - my);
        (cxx, cyy, cxy) = (cxx + dx * dx, cyy + dy * dy, cxy + dx * dy);
    }
    let determinant = cxx * cyy - cxy * cxy;
    if determinant.abs() < 1e-9 {
        return None;
    }
    Some(std::array::from_fn(|c| {
        let mean = points.iter().map(|p| f64::from(p.2[c])).sum::<f64>() / n;
        let (mut cxv, mut cyv) = (0.0, 0.0);
        for &(x, y, value) in points {
            let v = f64::from(value[c]) - mean;
            (cxv, cyv) = (cxv + (x - mx) * v, cyv + (y - my) * v);
        }
        let slope_x = (cxv * cyy - cyv * cxy) / determinant;
        let slope_y = (cyv * cxx - cxv * cxy) / determinant;
        (mean - slope_x * mx - slope_y * my, slope_x, slope_y)
    }))
}

/// Weight of the fill at the masked pixel `at`: its distance to the nearest
/// unmasked pixel of the window over `BLEND_PX + 1`, or `None` if no such
/// pixel is within [`BLEND_PX`].
fn blend_weight(window: &Window, at: usize) -> Option<f32> {
    let reach = BLEND_PX as isize;
    let nearest = (-reach..=reach)
        .flat_map(|dy| (-reach..=reach).map(move |dx| (dx, dy)))
        .filter(|&(dx, dy)| {
            window
                .neighbor(at, dx, dy)
                .is_some_and(|near| !window.masked[near])
        })
        .map(|(dx, dy)| (dx as f32).hypot(dy as f32))
        .fold(f32::INFINITY, f32::min);
    (nearest <= BLEND_PX as f32).then(|| nearest / (BLEND_PX + 1) as f32)
}

/// Mean of the `values` that `usable` accepts in the box of radius
/// [`LEVEL_RADIUS`] around `at`, clipped to the window. The box must hold
/// one usable pixel.
fn box_mean(
    window: &Window,
    values: &[[f32; CHANNELS]],
    at: usize,
    usable: impl Fn(usize) -> bool,
) -> [f32; CHANNELS] {
    let reach = LEVEL_RADIUS as isize;
    let mut sum = [0.0; CHANNELS];
    let mut count = 0.0;
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            if let Some(near) = window.neighbor(at, dx, dy).filter(|&near| usable(near)) {
                for c in 0..CHANNELS {
                    sum[c] += values[near][c];
                }
                count += 1.0;
            }
        }
    }
    sum.map(|total| total / count)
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
///
/// Two grainy squares differ by their grain, so a plain match prefers
/// squares with weaker grain, and the fill gets smoother than the image.
/// A square with less variance than the typical square near the target
/// pays the difference back (see [`ExemplarFill::best_source`]).
fn exemplar_fill(
    scan: &Scan,
    map: &MaskMap,
    hole: &Component,
    patch: Patch,
) -> Option<Vec<(usize, [f32; CHANNELS])>> {
    let window = Window::around(map, hole.bounding_box, patch.search + patch.half);
    let table = MaskedTable::new(&window);
    let mut fill = ExemplarFill::new(scan, &window, hole);
    let grain = GrainTable::new(&fill.values, window.width);
    let mut todo: Vec<usize> = hole_pixels(hole).map(|(x, y)| window.index(x, y)).collect();
    while !todo.is_empty() {
        let (target, confidence) = fill.next_target(&todo, patch.half)?;
        let source = fill.best_source(target, patch, &table, &grain)?;
        fill.copy(target, source, confidence, patch.half);
        todo.retain(|&index| fill.to_fill[index]);
    }
    let pixels: Vec<usize> = hole_pixels(hole).map(|(x, y)| window.index(x, y)).collect();
    let values = fill.leveled(&pixels);
    Some(
        hole_pixels(hole)
            .zip(values)
            .map(|((x, y), value)| (y * scan.width + x, value))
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
    /// The original pixel that each filled pixel is a copy of.
    sources: Vec<Option<usize>>,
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
        let sources = vec![None; known.len()];
        Self {
            window,
            values,
            known,
            to_fill,
            confidence,
            slopes,
            sources,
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
    /// pixel. A candidate that continues the copy of a filled neighbor gets
    /// the [`COHERENCE_BONUS`].
    ///
    /// The cost is the squared difference on the known pixels, plus, for
    /// each channel, the variance that the candidate lacks against the
    /// median variance of all candidates, once for each known pixel. The
    /// expected difference of two grain squares is the sum of their
    /// variances, so this cancels the gain of a smooth candidate.
    fn best_source(
        &self,
        target: usize,
        patch: Patch,
        table: &MaskedTable,
        grain: &GrainTable,
    ) -> Option<usize> {
        let known: Vec<(usize, isize, isize)> = self
            .square(target, patch.half)
            .filter(|&(index, ..)| self.known[index])
            .collect();
        let candidates = self.candidates(target, patch, table, grain);
        let typical = median_variance(&candidates);
        let width = self.window.width as isize;
        let coherent = self.coherent_centers(target, patch.half);
        let mut best: Option<(f32, usize)> = None;
        for (center, variance) in candidates {
            let lack: f32 = (0..CHANNELS)
                .map(|c| (typical[c] - variance[c]).max(0.0))
                .sum();
            let mut cost = lack * known.len() as f32;
            let shift = self.level_shift(center, target);
            let scale = if coherent.binary_search(&center).is_ok() {
                1.0 + COHERENCE_BONUS
            } else {
                1.0
            };
            // `best` holds the scaled cost, so the raw cost must stay below
            // the best one times the scale of this candidate.
            let limit = best.map_or(f32::INFINITY, |(lowest, _)| lowest * scale);
            for &(index, dx, dy) in &known {
                if cost >= limit {
                    break;
                }
                // The candidate square is inside the window.
                let source = (center as isize + dy * width + dx) as usize;
                for channel in 0..CHANNELS {
                    let delta =
                        self.values[index][channel] - self.values[source][channel] - shift[channel];
                    cost += delta * delta;
                }
            }
            if cost < limit {
                best = Some((cost / scale, center));
            }
        }
        best.map(|(_, center)| center)
    }

    /// The candidate centers that continue the copies around `target`,
    /// sorted: for each filled pixel of its square, the center whose square
    /// holds the source of that pixel at the same offset.
    fn coherent_centers(&self, target: usize, half: usize) -> Vec<usize> {
        let width = self.window.width as isize;
        let mut centers: Vec<usize> = self
            .square(target, half)
            .filter_map(|(index, dx, dy)| {
                let source = self.sources[index]? as isize;
                let center = source - dy * width - dx;
                // The offset must not wrap around the left or right edge.
                let column = source % width - dx;
                (center >= 0 && (0..width).contains(&column) && center % width == column)
                    .then_some(center as usize)
            })
            .collect();
        centers.sort_unstable();
        centers.dedup();
        centers
    }

    /// The centers of the squares within the search distance of `target`
    /// that are inside the window and have no masked pixel, each with the
    /// variance of its channels.
    fn candidates(
        &self,
        target: usize,
        patch: Patch,
        table: &MaskedTable,
        grain: &GrainTable,
    ) -> Vec<(usize, [f32; CHANNELS])> {
        let (width, height) = (self.window.width as isize, self.window.height as isize);
        let (target_x, target_y) = (
            (target % self.window.width) as isize,
            (target / self.window.width) as isize,
        );
        let (half, search) = (patch.half as isize, patch.search as isize);
        let mut found = Vec::new();
        for y in target_y - search..=target_y + search {
            for x in target_x - search..=target_x + search {
                let inside = x >= half && y >= half && x + half < width && y + half < height;
                if !inside || (x, y) == (target_x, target_y) {
                    continue;
                }
                let (left, top) = ((x - half) as usize, (y - half) as usize);
                let side = 2 * patch.half + 1;
                let rect = BoundingBox {
                    left: (self.window.left + left) as u32,
                    top: (self.window.top + top) as u32,
                    right: (self.window.left + left + side) as u32,
                    bottom: (self.window.top + top + side) as u32,
                };
                if !table.any_masked(self.window, rect) {
                    let variance = grain.variance(left, top, side);
                    found.push(((y * width + x) as usize, variance));
                }
            }
        }
        found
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
            self.sources[index] = Some(from);
        }
    }

    /// Final values of the pixels `at`, each its source pixel with the
    /// level of the image around the hole.
    ///
    /// The copies move with one plane for the whole window, but the image
    /// is not a plane. The copy fronts from the two sides of a thin hole
    /// thus keep the level of their own side, and meet in a step in the
    /// middle. So each pixel takes the grain of its source (the source
    /// minus its local level) and adds the target level: the mean of the
    /// image levels where the [`RAYS`] from the pixel leave the mask, with
    /// the weight `1 / d` for a ray of length `d`. Across a thin hole this
    /// is the straight line between the levels of its two sides.
    fn leveled(&self, pixels: &[usize]) -> Vec<[f32; CHANNELS]> {
        let source_levels = self.piece_source_levels(pixels);
        let mut exits: Vec<Option<[f32; CHANNELS]>> = vec![None; self.values.len()];
        pixels
            .iter()
            .map(|&at| {
                let Some(source) = self.sources[at] else {
                    return self.values[at];
                };
                let mut sum = [0.0; CHANNELS];
                let mut weights = 0.0;
                for (dx, dy) in RAYS {
                    let Some((exit, length)) = ray_exit(self.window, at, dx, dy) else {
                        continue;
                    };
                    let level = *exits[exit]
                        .get_or_insert_with(|| local_level(self.window, &self.values, exit));
                    for c in 0..CHANNELS {
                        sum[c] += level[c] / length;
                    }
                    weights += 1.0 / length;
                }
                if weights == 0.0 {
                    return self.values[at];
                }
                let grain = self.seam_grain(at, source, source_levels[&at]);
                std::array::from_fn(|c| (grain[c] + sum[c] / weights).max(0.0))
            })
            .collect()
    }

    /// Largest move of the piece level away from the local level, per
    /// channel: [`GRAIN_CLUSTER_SIGMAS`] times the grain deviation of the
    /// piece (robust, from the median absolute grain). A grain cluster
    /// moves the level by about the grain; a tone edge in the sources
    /// moves it much more, and the plane of the piece cannot follow it.
    fn grain_limit(&self, piece: &[(usize, usize)], local: &[[f32; CHANNELS]]) -> [f32; CHANNELS] {
        std::array::from_fn(|c| {
            let mut grain: Vec<f32> = piece
                .iter()
                .zip(local)
                .map(|(&(_, source), level)| (self.values[source][c] - level[c]).abs())
                .collect();
            let middle = grain.len() / 2;
            let median = *grain.select_nth_unstable_by(middle, f32::total_cmp).1;
            GRAIN_CLUSTER_SIGMAS * MAD_TO_SIGMA * median
        })
    }

    /// Grain of the filled pixel `at`: its source minus `source_level`.
    /// Where `at` touches a pixel of another copied piece, the grain of the
    /// two pieces do not continue each other and the border shows as a
    /// seam. There the grain of each touching piece, continued to `at`,
    /// joins with the same weight; the sum is divided by the square root
    /// of the count, so the variance stays that of the grain.
    fn seam_grain(
        &self,
        at: usize,
        source: usize,
        source_level: [f32; CHANNELS],
    ) -> [f32; CHANNELS] {
        let mut sum: [f32; CHANNELS] =
            std::array::from_fn(|c| self.values[source][c] - source_level[c]);
        let offset = source as isize - at as isize;
        let mut offsets = vec![offset];
        for (dx, dy) in NEIGHBORS {
            let Some(near) = self.window.neighbor(at, dx, dy) else {
                continue;
            };
            let Some(near_source) = self.sources[near] else {
                continue;
            };
            let near_offset = near_source as isize - near as isize;
            if offsets.contains(&near_offset) {
                continue;
            }
            let Some(other) = usize::try_from(at as isize + near_offset)
                .ok()
                .filter(|&other| other < self.values.len() && !self.window.masked[other])
            else {
                continue;
            };
            let level = local_level(self.window, &self.values, other);
            for c in 0..CHANNELS {
                sum[c] += self.values[other][c] - level[c];
            }
            offsets.push(near_offset);
        }
        let norm = (offsets.len() as f32).sqrt();
        sum.map(|total| total / norm)
    }

    /// Level of the source of each filled pixel of `pixels`, smooth over
    /// each copied piece (the pixels with the same copy offset): the plane
    /// that fits the local levels at all sources of the piece. A local
    /// level per pixel takes out the grain clusters larger than its box;
    /// over a piece they stay. A piece with fewer than [`MIN_PIECE_PX`]
    /// pixels keeps the local level of each source.
    fn piece_source_levels(&self, pixels: &[usize]) -> HashMap<usize, [f32; CHANNELS]> {
        let width = self.window.width;
        let mut pieces: HashMap<isize, Vec<(usize, usize)>> = HashMap::new();
        for &at in pixels {
            if let Some(source) = self.sources[at] {
                pieces
                    .entry(source as isize - at as isize)
                    .or_default()
                    .push((at, source));
            }
        }
        let mut levels = HashMap::new();
        for piece in pieces.values() {
            let local: Vec<[f32; CHANNELS]> = piece
                .iter()
                .map(|&(_, source)| local_level(self.window, &self.values, source))
                .collect();
            let points: Vec<(f64, f64, [f32; CHANNELS])> = piece
                .iter()
                .zip(&local)
                .map(|(&(_, source), &level)| {
                    ((source % width) as f64, (source / width) as f64, level)
                })
                .collect();
            let plane = (piece.len() >= MIN_PIECE_PX)
                .then(|| plane_fit(&points))
                .flatten();
            let limit = self.grain_limit(piece, &local);
            for (index, (&(at, _), &level)) in piece.iter().zip(&local).enumerate() {
                let (x, y, _) = points[index];
                let smooth = plane.map_or(level, |plane| {
                    std::array::from_fn(|c| {
                        let (mean, slope_x, slope_y) = plane[c];
                        let deviation = (mean + slope_x * x + slope_y * y) as f32 - level[c];
                        level[c] + deviation.clamp(-limit[c], limit[c])
                    })
                });
                levels.insert(at, smooth);
            }
        }
        levels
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

/// Median of the variance of each channel of `candidates`; zero if there
/// is none.
fn median_variance(candidates: &[(usize, [f32; CHANNELS])]) -> [f32; CHANNELS] {
    std::array::from_fn(|channel| {
        let mut values: Vec<f32> = candidates.iter().map(|(_, v)| v[channel]).collect();
        if values.is_empty() {
            return 0.0;
        }
        let middle = values.len() / 2;
        *values.select_nth_unstable_by(middle, f32::total_cmp).1
    })
}

/// Summed-area tables of the values and the squared values of each
/// channel of a window, for the variance of a square.
struct GrainTable {
    sums: Vec<[f64; CHANNELS]>,
    squares: Vec<[f64; CHANNELS]>,
    stride: usize,
}

impl GrainTable {
    fn new(values: &[[f32; CHANNELS]], width: usize) -> Self {
        let stride = width + 1;
        let height = values.len() / width.max(1);
        let mut sums = vec![[0.0; CHANNELS]; stride * (height + 1)];
        let mut squares = sums.clone();
        for y in 0..height {
            let mut row_sum = [0.0; CHANNELS];
            let mut row_square = [0.0; CHANNELS];
            for x in 0..width {
                let at = (y + 1) * stride + x + 1;
                let above = y * stride + x + 1;
                for c in 0..CHANNELS {
                    let v = f64::from(values[y * width + x][c]);
                    row_sum[c] += v;
                    row_square[c] += v * v;
                    sums[at][c] = sums[above][c] + row_sum[c];
                    squares[at][c] = squares[above][c] + row_square[c];
                }
            }
        }
        Self {
            sums,
            squares,
            stride,
        }
    }

    /// Variance of each channel of the `side` × `side` square with its top
    /// left corner at (`left`, `top`) of the window.
    fn variance(&self, left: usize, top: usize, side: usize) -> [f32; CHANNELS] {
        let corners = [
            top * self.stride + left,
            top * self.stride + left + side,
            (top + side) * self.stride + left,
            (top + side) * self.stride + left + side,
        ];
        let total = |table: &[[f64; CHANNELS]], c: usize| {
            table[corners[3]][c] - table[corners[1]][c] - table[corners[2]][c]
                + table[corners[0]][c]
        };
        let count = (side * side) as f64;
        std::array::from_fn(|c| {
            let mean = total(&self.sums, c) / count;
            (total(&self.squares, c) / count - mean * mean).max(0.0) as f32
        })
    }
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
        seeded_grain(amount, 12345)
    }

    fn seeded_grain(amount: f32, mut seed: u32) -> LinearImage {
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
        seeded_clumped_grain(12345)
    }

    fn seeded_clumped_grain(seed: u32) -> LinearImage {
        let flat = seeded_grain(0.15, seed);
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

    /// The exemplar fill of the only hole of `mask` in `image`, with the
    /// square of a 24 MP scan (9 × 9), not the smallest square that
    /// [`inpaint`] takes for a small test image.
    fn fill_with_full_size_squares(image: &LinearImage, mask: &[Run]) -> LinearImage {
        let mut data = image.clone().into_data();
        let scan = Scan {
            data: &data,
            width: SIZE,
        };
        let map = MaskMap::new(SIZE, SIZE, mask);
        let patch = Patch {
            half: REFERENCE_PATCH_HALF as usize,
            search: REFERENCE_SEARCH as usize,
        };
        let fills = exemplar_fill(&scan, &map, &map.holes()[0], patch).unwrap();
        for (index, value) in fills {
            data[index * CHANNELS..(index + 1) * CHANNELS].copy_from_slice(&value);
        }
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    #[test]
    fn copies_continue_their_neighbors_so_the_fill_has_few_seams() {
        // Without the coherence bonus, nearly each copy started in a new
        // place: the steps between filled pixels were 1.33 times those of
        // the grain, from the seams of many small squares.
        let mask = band(8);
        let inner: f32 = (1..=8u32)
            .map(|seed| {
                let image = seeded_clumped_grain(seed * 7919);
                let filled = fill_with_full_size_squares(&image, &mask);
                measures(&image, &filled, &mask).2
            })
            .sum::<f32>()
            / 8.0;
        println!("inner steps {inner:.3}");
        assert!(inner < 1.25, "inner steps {inner}");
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

    /// Runs of a band `width` rows high across the image, as a scratch.
    fn band(width: u32) -> Vec<Run> {
        let top = SIZE as u32 / 2 - width / 2;
        (top..top + width)
            .map(|y| Run {
                y,
                x_start: 4,
                x_end: SIZE as u32 - 4,
            })
            .collect()
    }

    /// Grain and seams of the fill of `mask` in clumped grain: the deviation
    /// inside the fill over the deviation of the image; the mean squared
    /// step between a filled pixel and an original neighbor, and between
    /// two filled pixels, each over the same step between two original
    /// pixels. All are 1 for a fill that looks like the grain.
    fn grain_and_seams(mask: &[Run], seed: u32) -> (f32, f32, f32) {
        let image = seeded_clumped_grain(seed);
        let filled = inpaint(image.clone(), mask);
        measures(&image, &filled, mask)
    }

    /// The measures of [`grain_and_seams`] for `filled`, the fill of `mask`
    /// in `image`.
    fn measures(image: &LinearImage, filled: &LinearImage, mask: &[Run]) -> (f32, f32, f32) {
        let in_mask = |x: usize, y: usize| {
            mask.iter().any(|run| {
                run.y as usize == y && (run.x_start as usize..run.x_end as usize).contains(&x)
            })
        };
        let value = |x: usize, y: usize| filled.pixel(x, y).unwrap()[0];
        let inside: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .map(|i| (i % SIZE, i / SIZE))
            .filter(|&(x, y)| in_mask(x, y))
            .map(|(x, y)| filled.pixel(x, y).unwrap())
            .collect();
        let all: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .map(|i| image.pixel(i % SIZE, i / SIZE).unwrap())
            .collect();
        let (mut seam, mut seams, mut plain, mut plains) = (0.0, 0.0, 0.0, 0.0);
        let (mut inner, mut inners) = (0.0, 0.0);
        for y in 0..SIZE - 1 {
            for x in 0..SIZE - 1 {
                for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                    let step = (value(x, y) - value(nx, ny)).powi(2);
                    match (in_mask(x, y), in_mask(nx, ny)) {
                        (false, false) => (plain, plains) = (plain + step, plains + 1.0),
                        (true, true) => (inner, inners) = (inner + step, inners + 1.0),
                        _ => (seam, seams) = (seam + step, seams + 1.0),
                    }
                }
            }
        }
        (
            deviation(&inside) / deviation(&all),
            (seam / seams) / (plain / plains),
            (inner / inners) / (plain / plains),
        )
    }

    #[test]
    fn the_edge_blend_does_not_bring_back_the_defect() {
        // A dark defect of radius 10 in a mask of radius 12, as the mask
        // grows a dust spot by its soft border.
        let image = clumped_grain();
        let center = SIZE as f32 / 2.0;
        let distance =
            |i: usize| ((i % SIZE) as f32 + 0.5 - center).hypot((i / SIZE) as f32 + 0.5 - center);
        let mut data = image.into_data();
        for (i, pixel) in data.as_chunks_mut::<CHANNELS>().0.iter_mut().enumerate() {
            if distance(i) < 10.0 {
                pixel.fill(0.0);
            }
        }
        let damaged = LinearImage::try_new(SIZE, SIZE, data).unwrap();

        let filled = inpaint(damaged, &hole(12.0));

        let band: Vec<[f32; CHANNELS]> = (0..SIZE * SIZE)
            .filter(|&i| (9.5..12.0).contains(&distance(i)))
            .map(|i| filled.pixel(i % SIZE, i / SIZE).unwrap())
            .collect();
        // The blend band: there the fill meets the original pixels.
        let mean = band.iter().map(|p| p[0]).sum::<f32>() / band.len() as f32;
        assert!((mean - 0.3).abs() < 0.015, "mean {mean}");
    }

    #[test]
    #[ignore = "prints the grain and seam measures of the fill"]
    fn measure_grain_and_seam() {
        for (name, mask) in [
            ("disc 12", hole(12.0)),
            ("band 8", band(8)),
            ("band 4", band(4)),
        ] {
            let seeds = 1..=8u32;
            let count = seeds.clone().count() as f32;
            let (grain, seam, inner) = seeds
                .map(|seed| grain_and_seams(&mask, seed * 7919))
                .fold((0.0, 0.0, 0.0), |(a, b, c), (x, y, z)| {
                    (a + x, b + y, c + z)
                });
            let (grain, seam, inner) = (grain / count, seam / count, inner / count);
            println!("{name}: grain {grain:.3}, edge seam {seam:.3}, inner steps {inner:.3}");
        }
    }

    /// [`seeded_clumped_grain`] plus a coarse layer: bilinear blobs from a
    /// grid of 8 px, ±0.03, like the grain clusters of a fast film.
    fn seeded_coarse_grain(seed: u32) -> LinearImage {
        const STEP: usize = 8;
        let cells = SIZE / STEP + 2;
        let mut state = seed ^ 0x5bd1_e995;
        let grid: Vec<f32> = (0..cells * cells)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 8) as f32 / (1u32 << 24) as f32 * 0.06 - 0.03
            })
            .collect();
        let coarse = |x: usize, y: usize| {
            let (fx, fy) = (x as f32 / STEP as f32, y as f32 / STEP as f32);
            let (ix, iy) = (fx as usize, fy as usize);
            let (tx, ty) = (fx - ix as f32, fy - iy as f32);
            let at = |i: usize, j: usize| grid[j * cells + i];
            let top = at(ix, iy) * (1.0 - tx) + at(ix + 1, iy) * tx;
            let bottom = at(ix, iy + 1) * (1.0 - tx) + at(ix + 1, iy + 1) * tx;
            top * (1.0 - ty) + bottom * ty
        };
        let data = seeded_clumped_grain(seed)
            .into_data()
            .chunks(CHANNELS)
            .enumerate()
            .flat_map(|(i, pixel)| {
                let shift = coarse(i % SIZE, i / SIZE);
                pixel.iter().map(move |v| v + shift).collect::<Vec<_>>()
            })
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    /// Deviation of the 5 × 5 box means of the fill of `mask` (boxes fully
    /// in the mask) over that of the image (boxes fully in the image): 1
    /// when the fill keeps the grain clusters, below 1 when it is finer.
    fn coarse_grain_ratio(mask: &[Run], seed: u32) -> f32 {
        let image = seeded_coarse_grain(seed);
        let filled = inpaint(image.clone(), mask);
        let in_mask = |x: usize, y: usize| {
            mask.iter().any(|run| {
                run.y as usize == y && (run.x_start as usize..run.x_end as usize).contains(&x)
            })
        };
        let box_means = |source: &LinearImage, keep: &dyn Fn(usize, usize) -> bool| {
            let mut means = Vec::new();
            for y in 2..SIZE - 2 {
                for x in 2..SIZE - 2 {
                    let inside = (y - 2..=y + 2).all(|by| (x - 2..=x + 2).all(|bx| keep(bx, by)));
                    if inside {
                        let sum: f32 = (y - 2..=y + 2)
                            .flat_map(|by| (x - 2..=x + 2).map(move |bx| (bx, by)))
                            .map(|(bx, by)| source.pixel(bx, by).unwrap()[0])
                            .sum();
                        means.push([sum / 25.0; CHANNELS]);
                    }
                }
            }
            means
        };
        deviation(&box_means(&filled, &in_mask)) / deviation(&box_means(&image, &|_, _| true))
    }

    #[test]
    fn a_band_fill_keeps_the_grain_clusters() {
        // A local level per source pixel kept 0.77 of the clusters.
        let ratio: f32 = (1..=4u32)
            .map(|seed| coarse_grain_ratio(&band(8), seed * 7919))
            .sum::<f32>()
            / 4.0;
        assert!(ratio > 0.85, "coarse grain {ratio}");
    }

    #[test]
    #[ignore = "prints measures, run by hand"]
    fn measure_coarse_grain() {
        for (name, mask) in [
            ("disc 12", hole(12.0)),
            ("band 8", band(8)),
            ("band 12", band(12)),
        ] {
            let ratio: f32 = (1..=8u32)
                .map(|seed| coarse_grain_ratio(&mask, seed * 7919))
                .sum::<f32>()
                / 8.0;
            println!("{name}: coarse grain {ratio:.3}");
        }
    }

    /// Clumped grain on a soft step of the level across the rows: ±0.04
    /// around 0.3, centered on the middle row. A plane cannot follow it.
    fn grain_on_a_step(seed: u32) -> LinearImage {
        let step = |y: usize| 0.04 * ((y as f32 - SIZE as f32 / 2.0) / 4.0).tanh();
        let data = seeded_clumped_grain(seed)
            .into_data()
            .chunks(CHANNELS * SIZE)
            .enumerate()
            .flat_map(|(y, row)| row.iter().map(move |v| v + step(y)).collect::<Vec<_>>())
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    /// Largest change of the mean level from one row to the next over a
    /// band of `width` rows on [`grain_on_a_step`], mean of 8 seeds. The
    /// original rows change by up to 0.015 (the step and the grain).
    fn largest_row_step(width: u32) -> f32 {
        let top = SIZE / 2 - width as usize / 2;
        let rows = top - 1..top + width as usize + 1;
        let mut levels = vec![0.0f32; rows.len()];
        for seed in 1..=8u32 {
            let filled = inpaint(grain_on_a_step(seed * 7919), &band(width));
            for (level, y) in levels.iter_mut().zip(rows.clone()) {
                let sum: f32 = (8..SIZE - 8).map(|x| filled.pixel(x, y).unwrap()[0]).sum();
                *level += sum / (SIZE - 16) as f32 / 8.0;
            }
        }
        levels
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn the_copy_fronts_meet_without_a_level_step() {
        // With the plane level alone, the two fronts met in a step of 0.031.
        let step = largest_row_step(12);
        assert!(step < 0.016, "largest row step {step}");
    }
}
