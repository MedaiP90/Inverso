//! Features of a region (design 7.1). Each feature is measured only in a
//! box around the region, so the cost follows the region size and not the
//! frame size.

use inverso_core::{CHANNELS, FilmType};

use super::FilmAxis;
use super::background::FACTOR;
use super::candidates::Candidates;
use super::hard_cases::SpotPattern;
use super::lines::skeleton;
use super::noise::{median_of, percentile_of};
use super::output::DefectClass;
use super::params::{DetectParams, scaled_length, scaled_px};
use super::plane::Plane;
use super::regions::Region;
use super::ridge::{MAX_ASYMMETRY, RidgeMeter};
use crate::components::{BoundingBox, Component, Run};

/// The median `z` of the core that gives the full contrast feature.
const FULL_CONTRAST_Z: f32 = 10.0;
/// A region wider than this gets a core erosion of 2 px, else 1 px.
const WIDE_REGION_PX: f32 = 8.0;
/// Percentile of the background `z` that the isolation compares with.
const ISOLATION_PERCENTILE: f32 = 0.95;
/// Texture ratio above the grain level (1) that gives the full texture feature.
const FULL_TEXTURE_RATIO: f32 = 3.0;
/// Width spread of a line at which its width constancy falls to 0.
const MAX_WIDTH_SPREAD: f32 = 1.0;
/// Size of the box around a region, in region sizes.
const BOX_FACTOR: u32 = 3;
/// Most background pixels for the statistics of one region. Only the
/// feature box of a long line has more; it then takes a regular sample.
const MAX_BACKGROUND_PX: usize = 1 << 16;

/// Feature values of one region, each from 0 to 1.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Features {
    /// `f_z`: median `z` in the core.
    pub contrast: f32,
    /// `f_n`: neutrality of the core residual; `None` for B&W.
    pub neutrality: Option<f32>,
    /// `f_i`: how much the region peak stands out of the box.
    pub isolation: f32,
    /// `f_s`: gradient at the region border against the region contrast.
    pub sharpness: f32,
    /// `f_t`: high-frequency energy of the box background.
    pub texture: f32,
    /// `f_c`: strongest background gradient near the region.
    pub context: f32,
    /// `f_p`: 1 for a member of a pattern of repeated spots, else 0.
    pub pattern: f32,
    /// `f_shape`: roundness, length or straightness, for each class.
    pub shape: f32,
    /// `f_a`: alignment of a scratch with the film axis; 0 for the others.
    pub axis: f32,
    /// `f_l`: length of a line, from 0 at the texture line length to 1 at
    /// the full line length; 0 for dust. Grain or texture rarely makes a
    /// line that long.
    pub length: f32,
    /// `f_r`: share of the line where the image has the same level on both
    /// sides, as next to a hair or a scratch; 0 for dust.
    pub ridge: f32,
}

/// Measures the features of the regions of one frame.
pub(crate) struct FeatureMeter<'a> {
    pub candidates: &'a Candidates,
    pub spot_pattern: &'a SpotPattern,
    pub film_type: FilmType,
    pub film_axis: FilmAxis,
    pub params: &'a DetectParams,
    pub scale: f32,
}

impl FeatureMeter<'_> {
    pub(crate) fn measure(&self, region: &Region) -> Features {
        let candidates = self.candidates;
        let (width, height) = (candidates.d_w.width(), candidates.d_w.height());
        let min_side = scaled_px(self.params.feature_box_min_px, self.scale) as u32;
        let window = Window::around(&region.bounding_box, min_side, width, height);

        let inside = LocalMask::of_runs(&region.runs, window);
        let erosion = if region.width_px() > WIDE_REGION_PX {
            2
        } else {
            1
        };
        let eroded = inside.eroded(erosion);
        let core = if eroded.is_empty() { &inside } else { &eroded };
        let texture_radius = scaled_px(self.params.texture_radius_px, self.scale);
        // Background pixels are far enough that the texture box mean does
        // not see the region.
        let near = inside.dilated(texture_radius + 1);
        // A long line has a feature box of millions of pixels; a regular
        // sample of them gives the same statistics.
        let area = (window.width() * window.height()) as f64;
        let step = ((area / MAX_BACKGROUND_PX as f64).sqrt().ceil() as usize).max(1);
        let background: Vec<(usize, usize)> = window
            .pixels()
            .filter(|&(x, y)| {
                (x - window.left).is_multiple_of(step) && (y - window.top).is_multiple_of(step)
            })
            .filter(|&(x, y)| !near.contains(x, y))
            .collect();

        let z_map = candidates.z_maps.get(region.polarity);
        let mut core_z: Vec<f32> = core.pixels().map(|(x, y)| z_map.get(x, y)).collect();
        let contrast_z = median_of(&mut core_z)
            .unwrap_or(0.0)
            .max(region.line_z.unwrap_or(0.0));
        let peak = inside
            .pixels()
            .map(|(x, y)| z_map.get(x, y))
            .fold(f32::MIN, f32::max);
        let mut background_z: Vec<f32> = background.iter().map(|&(x, y)| z_map.get(x, y)).collect();
        let background_peak = percentile_of(&mut background_z, ISOLATION_PERCENTILE).unwrap_or(0.0);

        let residual = |plane: &Plane| core_residual(plane, core, &background);
        let contrast = region.polarity.sign() * residual(&candidates.d_w);
        let neutrality = (!self.film_type.is_gray()).then(|| {
            let channels = candidates.density.channels();
            neutrality(
                std::array::from_fn(|c| residual(&channels[c])),
                self.params.neutrality_c_max,
            )
        });

        let center = region.moments();
        let sigma = candidates
            .sigma
            .get(center.center_x as usize, center.center_y as usize);
        // The same small-box high-pass as the noise model: 1 on grain.
        let texture_ratio = high_pass_rms(&candidates.d_w, window, &background, texture_radius)
            * candidates.grain_factor
            / sigma;

        Features {
            contrast: (contrast_z / FULL_CONTRAST_Z).clamp(0.0, 1.0),
            neutrality,
            isolation: if peak > 0.0 {
                (1.0 - background_peak.max(0.0) / peak).clamp(0.0, 1.0)
            } else {
                0.0
            },
            sharpness: (2.0 * border_gradient(&candidates.d_w, &inside)
                / contrast.max(f32::EPSILON))
            .clamp(0.0, 1.0),
            texture: ((texture_ratio - 1.0) / FULL_TEXTURE_RATIO).clamp(0.0, 1.0),
            context: self.context(region, contrast),
            pattern: if self.spot_pattern.contains(region) {
                1.0
            } else {
                0.0
            },
            shape: self.shape(region),
            axis: self.axis(region),
            length: region.length_px.map_or(0.0, |length| {
                let short = scaled_length(self.params.short_line_length_px, self.scale);
                let long = scaled_length(self.params.full_line_length_px, self.scale);
                ((length - short) / (long - short)).clamp(0.0, 1.0)
            }),
            ridge: self.ridge(region),
        }
    }

    /// `f_c`: the strongest gradient of the quarter-resolution median
    /// background within the context reach of the region, as a density
    /// change over the reach, against the region contrast.
    fn context(&self, region: &Region, contrast: f32) -> f32 {
        let median = self.candidates.background.median();
        let reach_px = scaled_length(self.params.context_reach_px, self.scale);
        let reach_cells = (reach_px / FACTOR as f32).ceil() as u32;
        let factor = FACTOR as u32;
        let quarter_runs: Vec<Run> = region
            .runs
            .iter()
            .map(|run| Run {
                y: run.y / factor,
                x_start: run.x_start / factor,
                x_end: (run.x_end - 1) / factor + 1,
            })
            .collect();
        let bounds = region.bounding_box;
        let quarter_box = BoundingBox {
            left: bounds.left / factor,
            top: bounds.top / factor,
            right: bounds.right.div_ceil(factor),
            bottom: bounds.bottom.div_ceil(factor),
        };
        let window = Window::grown(&quarter_box, reach_cells, median.width(), median.height());
        let near = LocalMask::of_runs(&quarter_runs, window).dilated(reach_cells as usize);
        let strongest = near
            .pixels()
            .map(|(x, y)| gradient(median, x, y) / FACTOR as f32)
            .fold(0.0, f32::max);
        let change = strongest * reach_px;
        change / (change + contrast.max(f32::EPSILON))
    }

    fn shape(&self, region: &Region) -> f32 {
        match region.class {
            DefectClass::Dust => 1.0 / region.moments().elongation(),
            // Half length, half width constancy.
            DefectClass::Hair => {
                let length = region.length_px.unwrap_or(0.0);
                let length = (length
                    / (2.0 * scaled_length(self.params.hair_min_length_px, self.scale)))
                .clamp(0.0, 1.0);
                (length + width_constancy(region)) / 2.0
            }
            DefectClass::Scratch(_) => {
                let limit = scaled_length(self.params.scratch_max_fit_residual_px, self.scale);
                (1.0 - region.fit_residual_px / limit).clamp(0.0, 1.0)
            }
        }
    }

    fn ridge(&self, region: &Region) -> f32 {
        if region.class == DefectClass::Dust {
            return 0.0;
        }
        let mut widths = half_widths(region);
        let half_width = median_of(&mut widths).unwrap_or(1.0);
        let meter = RidgeMeter {
            density: &self.candidates.d_w,
            scale: self.scale,
        };
        let asymmetries = meter.asymmetries(region, half_width);
        if asymmetries.is_empty() {
            return 0.0;
        }
        let ridges = asymmetries.iter().filter(|&&a| a <= MAX_ASYMMETRY).count();
        ridges as f32 / asymmetries.len() as f32
    }

    fn axis(&self, region: &Region) -> f32 {
        if !matches!(region.class, DefectClass::Scratch(_)) {
            return 0.0;
        }
        let axis_deg = match self.film_axis {
            FilmAxis::Horizontal => 0.0,
            FilmAxis::Vertical => 90.0,
        };
        let deviation =
            ((region.moments().angle_deg() - axis_deg + 90.0).rem_euclid(180.0) - 90.0).abs();
        let (full, zero) = (self.params.axis_full_deg, self.params.axis_zero_deg);
        ((zero - deviation) / (zero - full)).clamp(0.0, 1.0)
    }
}

/// Width constancy of a line region: 1 for a constant width, 0 when the
/// spread `(p90 − p10) / median` of the half width along the skeleton
/// reaches [`MAX_WIDTH_SPREAD`]. The percentiles ignore the thin tips.
fn width_constancy(region: &Region) -> f32 {
    let mut half_widths = half_widths(region);
    let (Some(low), Some(high), Some(middle)) = (
        percentile_of(&mut half_widths, 0.1),
        percentile_of(&mut half_widths, 0.9),
        median_of(&mut half_widths),
    ) else {
        return 0.0;
    };
    let spread = (high - low) / middle.max(f32::EPSILON);
    (1.0 - spread / MAX_WIDTH_SPREAD).clamp(0.0, 1.0)
}

/// Half width of a line region at each pixel of its skeleton: the distance
/// to the nearest pixel outside the region.
pub(crate) fn half_widths(region: &Region) -> Vec<f32> {
    let component = Component {
        runs: region.runs.clone(),
        area: region.area,
        bounding_box: region.bounding_box,
        peak: 0.0,
    };
    let distance = ChamferDistance::of(&region.runs, &region.bounding_box);
    skeleton(&component)
        .into_iter()
        .map(|(x, y)| distance.at(x, y))
        .collect()
}

/// Chamfer (3-4) distance of each region pixel to the nearest pixel
/// outside the region, in pixels. The error is below 8%, which is enough
/// for a width spread.
struct ChamferDistance {
    left: usize,
    top: usize,
    width: usize,
    steps: Vec<u32>,
}

impl ChamferDistance {
    fn of(runs: &[Run], bounds: &BoundingBox) -> Self {
        // One empty pixel around the box: the outside of the region.
        let (left, top) = (bounds.left as usize, bounds.top as usize);
        let width = bounds.width() as usize + 2;
        let height = bounds.height() as usize + 2;
        let mut steps = vec![0; width * height];
        for run in runs {
            let row = (run.y as usize - top + 1) * width;
            for x in run.x_start as usize..run.x_end as usize {
                steps[row + x - left + 1] = u32::MAX / 2;
            }
        }
        let forward = [(-1, 0, 3), (-1, -1, 4), (0, -1, 3), (1, -1, 4)];
        let mut pass = |order: &mut dyn Iterator<Item = usize>, sign: isize| {
            for index in order {
                if steps[index] == 0 {
                    continue;
                }
                let (x, y) = ((index % width) as isize, (index / width) as isize);
                for &(dx, dy, cost) in &forward {
                    let (nx, ny) = (x + sign * dx, y + sign * dy);
                    if nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height {
                        let neighbor = steps[ny as usize * width + nx as usize];
                        steps[index] = steps[index].min(neighbor + cost);
                    }
                }
            }
        };
        pass(&mut (0..width * height), 1);
        pass(&mut (0..width * height).rev(), -1);
        Self {
            left,
            top,
            width,
            steps,
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.steps[(y - self.top + 1) * self.width + x - self.left + 1] as f32 / 3.0
    }
}

/// `f_n` of the per-channel core residual `r`:
/// `c = ‖r − mean(r)·1‖ / (√3 · |mean(r)|)`, `f_n = 1 − c / c_max`.
fn neutrality(residual: [f32; CHANNELS], c_max: f32) -> f32 {
    let mean = residual.iter().sum::<f32>() / CHANNELS as f32;
    let spread = residual
        .iter()
        .map(|r| (r - mean).powi(2))
        .sum::<f32>()
        .sqrt();
    let c = spread / ((CHANNELS as f32).sqrt() * mean.abs());
    if c.is_finite() {
        (1.0 - c / c_max).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Mean of `plane` in the core minus its median on the background pixels.
fn core_residual(plane: &Plane, core: &LocalMask, background: &[(usize, usize)]) -> f32 {
    let mut values: Vec<f32> = background.iter().map(|&(x, y)| plane.get(x, y)).collect();
    let level = median_of(&mut values).unwrap_or(0.0);
    let (sum, count) = core.pixels().fold((0.0, 0usize), |(sum, count), (x, y)| {
        (sum + plane.get(x, y), count + 1)
    });
    sum / count.max(1) as f32 - level
}

/// Gradient magnitude of `plane` at a pixel, by central differences; the
/// edges repeat the outer pixels.
fn gradient(plane: &Plane, x: usize, y: usize) -> f32 {
    let (width, height) = (plane.width(), plane.height());
    let dx = plane.get((x + 1).min(width - 1), y) - plane.get(x.saturating_sub(1), y);
    let dy = plane.get(x, (y + 1).min(height - 1)) - plane.get(x, y.saturating_sub(1));
    dx.hypot(dy) / 2.0
}

/// Mean gradient at the border pixels of the region. Each border pixel
/// takes the strongest gradient of its 3 × 3 neighbors, because the
/// hysteresis border can be one pixel off the true edge.
fn border_gradient(plane: &Plane, inside: &LocalMask) -> f32 {
    let (width, height) = (plane.width(), plane.height());
    let (sum, count) = inside
        .pixels()
        .filter(|&(x, y)| inside.is_border(x, y))
        .map(|(x, y)| {
            let columns = x.saturating_sub(1)..(x + 2).min(width);
            let rows = y.saturating_sub(1)..(y + 2).min(height);
            rows.flat_map(|yy| columns.clone().map(move |xx| (xx, yy)))
                .map(|(xx, yy)| gradient(plane, xx, yy))
                .fold(0.0, f32::max)
        })
        .fold((0.0, 0usize), |(sum, count), g| (sum + g, count + 1));
    sum / count.max(1) as f32
}

/// RMS of `plane` minus its box mean of `radius`, on the `pixels` of the
/// window. On pure grain it is about the grain `σ`.
fn high_pass_rms(plane: &Plane, window: Window, pixels: &[(usize, usize)], radius: usize) -> f32 {
    if pixels.is_empty() {
        return 0.0;
    }
    let area = Window::grown_usize(window, radius, plane.width(), plane.height());
    let sums = SummedArea::new(plane, area);
    let total: f64 = pixels
        .iter()
        .map(|&(x, y)| {
            let left = x.saturating_sub(radius).max(area.left);
            let top = y.saturating_sub(radius).max(area.top);
            let right = (x + radius + 1).min(area.right);
            let bottom = (y + radius + 1).min(area.bottom);
            let count = ((right - left) * (bottom - top)) as f64;
            let mean = sums.sum(left, top, right, bottom) / count;
            (plane.get(x, y) as f64 - mean).powi(2)
        })
        .sum();
    (total / pixels.len() as f64).sqrt() as f32
}

/// Summed-area table of a plane window, for box sums in constant time.
struct SummedArea {
    window: Window,
    sums: Vec<f64>,
}

impl SummedArea {
    fn new(plane: &Plane, window: Window) -> Self {
        let stride = window.width() + 1;
        let mut sums = vec![0.0; stride * (window.height() + 1)];
        for y in 0..window.height() {
            let mut row_sum = 0.0;
            for x in 0..window.width() {
                row_sum += plane.get(window.left + x, window.top + y) as f64;
                sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row_sum;
            }
        }
        Self { window, sums }
    }

    /// Sum of the plane over columns `left..right` and rows `top..bottom`,
    /// inside the window.
    fn sum(&self, left: usize, top: usize, right: usize, bottom: usize) -> f64 {
        let stride = self.window.width() + 1;
        let at =
            |x: usize, y: usize| self.sums[(y - self.window.top) * stride + x - self.window.left];
        at(right, bottom) - at(left, bottom) - at(right, top) + at(left, top)
    }
}

/// Pixel rectangle inside the image: columns `left..right`, rows `top..bottom`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Window {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Window {
    /// The feature box: [`BOX_FACTOR`] times the region size, at least
    /// `min_side`, centered on the region and clipped to the image.
    fn around(bounds: &BoundingBox, min_side: u32, width: usize, height: usize) -> Self {
        let span = |start: u32, end: u32, limit: usize| {
            let size = ((end - start) * BOX_FACTOR).max(min_side) as i64;
            let first = (start as i64 + end as i64 - size) / 2;
            let first = first.clamp(0, limit as i64) as usize;
            (first, (first + size as usize).min(limit))
        };
        let (left, right) = span(bounds.left, bounds.right, width);
        let (top, bottom) = span(bounds.top, bounds.bottom, height);
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// The box grown by `margin` on each side, clipped to the image.
    fn grown(bounds: &BoundingBox, margin: u32, width: usize, height: usize) -> Self {
        Self::grown_usize(
            Self {
                left: bounds.left as usize,
                top: bounds.top as usize,
                right: bounds.right as usize,
                bottom: bounds.bottom as usize,
            },
            margin as usize,
            width,
            height,
        )
    }

    fn grown_usize(window: Self, margin: usize, width: usize, height: usize) -> Self {
        Self {
            left: window.left.saturating_sub(margin),
            top: window.top.saturating_sub(margin),
            right: (window.right + margin).min(width),
            bottom: (window.bottom + margin).min(height),
        }
    }

    fn width(&self) -> usize {
        self.right - self.left
    }

    fn height(&self) -> usize {
        self.bottom - self.top
    }

    fn pixels(self) -> impl Iterator<Item = (usize, usize)> {
        (self.top..self.bottom).flat_map(move |y| (self.left..self.right).map(move |x| (x, y)))
    }
}

/// Pixel set inside a window, for the erosion and dilation of one region.
#[derive(Clone, Debug, PartialEq)]
struct LocalMask {
    window: Window,
    cells: Vec<bool>,
}

impl LocalMask {
    /// The pixels of `runs` inside `window`.
    fn of_runs(runs: &[Run], window: Window) -> Self {
        let mut cells = vec![false; window.width() * window.height()];
        for run in runs {
            let y = run.y as usize;
            if !(window.top..window.bottom).contains(&y) {
                continue;
            }
            let start = (run.x_start as usize).max(window.left);
            let end = (run.x_end as usize).min(window.right);
            for x in start..end {
                cells[(y - window.top) * window.width() + x - window.left] = true;
            }
        }
        Self { window, cells }
    }

    fn contains(&self, x: usize, y: usize) -> bool {
        let window = self.window;
        (window.left..window.right).contains(&x)
            && (window.top..window.bottom).contains(&y)
            && self.cells[(y - window.top) * window.width() + x - window.left]
    }

    fn is_empty(&self) -> bool {
        !self.cells.contains(&true)
    }

    /// Returns `true` for a pixel of the set with a 4-neighbor outside it.
    fn is_border(&self, x: usize, y: usize) -> bool {
        x == 0
            || y == 0
            || !self.contains(x - 1, y)
            || !self.contains(x + 1, y)
            || !self.contains(x, y - 1)
            || !self.contains(x, y + 1)
    }

    fn pixels(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.window
            .pixels()
            .zip(&self.cells)
            .filter_map(|(pixel, &on)| on.then_some(pixel))
    }

    /// The pixels whose (2 `steps` + 1)² box is all inside the set: the
    /// same as `steps` erosions by 3 × 3. Pixels outside the window count
    /// as outside the set.
    fn eroded(&self, steps: usize) -> Self {
        let full = ((2 * steps + 1) * (2 * steps + 1)) as u32;
        self.by_box_count(steps, |count| count == full)
    }

    /// The pixels whose (2 `steps` + 1)² box holds a pixel of the set: the
    /// same as `steps` dilations by 3 × 3.
    fn dilated(&self, steps: usize) -> Self {
        self.by_box_count(steps, |count| count > 0)
    }

    /// The pixels where `keep` accepts the count of set pixels in the box
    /// of the given radius. A summed-area table gives each count in
    /// constant time, so the cost does not grow with the radius.
    fn by_box_count(&self, radius: usize, keep: impl Fn(u32) -> bool) -> Self {
        let (width, height) = (self.window.width(), self.window.height());
        let stride = width + 1;
        let mut sums = vec![0u32; stride * (height + 1)];
        for y in 0..height {
            let mut row = 0;
            for x in 0..width {
                row += u32::from(self.cells[y * width + x]);
                sums[(y + 1) * stride + x + 1] = sums[y * stride + x + 1] + row;
            }
        }
        let mut cells = vec![false; self.cells.len()];
        for y in 0..height {
            let (top, bottom) = (y.saturating_sub(radius), (y + radius + 1).min(height));
            for x in 0..width {
                let (left, right) = (x.saturating_sub(radius), (x + radius + 1).min(width));
                let count = sums[bottom * stride + right] + sums[top * stride + left]
                    - sums[top * stride + right]
                    - sums[bottom * stride + left];
                cells[y * width + x] = keep(count);
            }
        }
        Self {
            window: self.window,
            cells,
        }
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::FilmBase;

    use super::super::density::Polarity;
    use super::super::params::{DetectParams, PixelScale};
    use super::super::regions::extract_regions;
    use super::super::test_support::{Random, negative};
    use super::*;

    /// Features of the dust region of a gray frame with grain and one disc
    /// of 8 px that adds `delta[c]` to each channel.
    fn dust_features(delta: [f32; CHANNELS]) -> Features {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(23);
        let image = negative(200, 200, &base, |x, y, c| {
            let (dx, dy) = (x as f32 + 0.5 - 100.0, y as f32 + 0.5 - 100.0);
            let disc = if dx * dx + dy * dy <= 16.0 {
                delta[c]
            } else {
                0.0
            };
            0.7 + disc + 0.01 * random.gaussian()
        });
        let params = DetectParams::default();
        let candidates = Candidates::find(
            &image,
            &base,
            FilmAxis::Horizontal,
            PixelScale::from_scan_size(6000, 4000),
            &params,
        );
        let regions = extract_regions(&candidates, &params, 1.0);
        let dust: Vec<&Region> = regions
            .iter()
            .filter(|region| region.class == DefectClass::Dust)
            .collect();
        assert_eq!(dust.len(), 1, "{regions:?}");
        assert_eq!(dust[0].polarity, Polarity::DensityUp);
        let spots = candidates.spots.get(Polarity::DensityUp);
        let meter = FeatureMeter {
            candidates: &candidates,
            spot_pattern: &SpotPattern::find(spots, &params, 1.0),
            film_type: FilmType::C41,
            film_axis: FilmAxis::Horizontal,
            params: &params,
            scale: 1.0,
        };
        meter.measure(dust[0])
    }

    #[test]
    fn neutral_spot_is_neutral_and_colored_spot_is_not() {
        let neutral = dust_features([0.4, 0.4, 0.4]);
        assert!(neutral.neutrality.unwrap() > 0.9, "{neutral:?}");
        assert!(
            neutral.contrast > 0.9 && neutral.isolation > 0.8,
            "{neutral:?}"
        );
        assert!(
            neutral.texture < 0.2 && neutral.context < 0.2,
            "{neutral:?}"
        );
        let colored = dust_features([0.8, 0.3, 0.1]);
        assert!(colored.neutrality.unwrap() < 0.3, "{colored:?}");
    }

    /// Line region of 300 px along x with the half width `half(x)`.
    fn band(half: impl Fn(f32) -> f32) -> Region {
        let runs: Vec<Run> = (0..60u32)
            .flat_map(|y| {
                let half = &half;
                (10..310u32).filter_map(move |x| {
                    ((y as f32 + 0.5 - 30.0).abs() <= half(x as f32)).then_some(Run {
                        y,
                        x_start: x,
                        x_end: x + 1,
                    })
                })
            })
            .collect();
        let runs = crate::mask::merged(runs);
        Region {
            class: DefectClass::Hair,
            polarity: Polarity::DensityUp,
            area: runs.iter().map(Run::len).sum(),
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            length_px: Some(300.0),
            fit_residual_px: 0.0,
            line_z: None,
        }
    }

    #[test]
    fn constant_width_is_constant_and_a_taper_is_not() {
        let constant = width_constancy(&band(|_| 5.0));
        assert!(constant > 0.8, "{constant}");
        let taper = width_constancy(&band(|x| 1.5 + 12.0 * (x - 10.0) / 300.0));
        assert!(taper < 0.2, "{taper}");
    }

    #[test]
    fn chamfer_distance_of_a_bar_grows_to_its_middle() {
        let runs: Vec<Run> = (0..7)
            .map(|y| Run {
                y,
                x_start: 0,
                x_end: 30,
            })
            .collect();
        let distance = ChamferDistance::of(&runs, &BoundingBox::of_runs(&runs).unwrap());
        assert_eq!(distance.at(15, 0), 1.0);
        assert_eq!(distance.at(15, 3), 4.0);
    }

    #[test]
    fn neutrality_of_residual_vectors() {
        assert_eq!(neutrality([0.3, 0.3, 0.3], 0.35), 1.0);
        assert_eq!(neutrality([0.3, 0.0, 0.0], 0.35), 0.0);
        assert_eq!(neutrality([0.0, 0.0, 0.0], 0.35), 0.0);
    }

    #[test]
    fn local_mask_erodes_and_dilates_in_its_window() {
        let runs: Vec<Run> = (5..10)
            .map(|y| Run {
                y,
                x_start: 5,
                x_end: 10,
            })
            .collect();
        let window = Window {
            left: 0,
            top: 0,
            right: 20,
            bottom: 20,
        };
        let mask = LocalMask::of_runs(&runs, window);
        assert_eq!(mask.eroded(1).pixels().count(), 9);
        assert_eq!(mask.dilated(1).pixels().count(), 49);
        assert!(mask.is_border(5, 7) && !mask.is_border(7, 7));
    }

    #[test]
    fn box_is_three_region_sizes_and_at_least_the_minimum() {
        let bounds = BoundingBox {
            left: 100,
            top: 100,
            right: 120,
            bottom: 104,
        };
        let window = Window::around(&bounds, 32, 1000, 1000);
        assert_eq!((window.width(), window.height()), (60, 32));
        assert_eq!((window.left, window.top), (80, 86));
        let corner = Window::around(&bounds, 32, 110, 110);
        assert_eq!((corner.right, corner.bottom), (110, 110));
    }
}
