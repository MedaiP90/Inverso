//! Line candidates (hairs and scratches): Hessian ridge filter, hysteresis
//! and skeleton.

use inverso_core::gaussian_weights;
use rayon::iter::{IndexedParallelIterator, IntoParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;

use super::FilmAxis;
use super::density::{PerPolarity, Polarity};
use super::noise::{NoiseModel, percentile_of, robust_sigma};
use super::oriented::oriented_line_z_both;
use super::params::{DetectParams, scaled_length};
use super::plane::Plane;
use crate::components::{BoundingBox, Component, Run};

/// Frangi parameter of the blob ratio `λ1 / λ2`.
const FRANGI_BETA: f32 = 0.5;
/// Percentile of the line `z` of a component that gives its contrast: the
/// center of the line, not the weak pixels at its sides.
const LINE_Z_PERCENTILE: f32 = 0.75;
/// Kulpa weights of a straight and a diagonal skeleton link.
const STRAIGHT_LINK: f32 = 0.948;
const DIAGONAL_LINK: f32 = 1.343;

/// One line component at full resolution, with its skeleton measures.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LineCandidate {
    pub component: Component,
    /// Length of the skeleton, in full-resolution pixels.
    pub length_px: f32,
    /// RMS distance of the skeleton from its best straight line, in
    /// full-resolution pixels: low for a straight line, high for a curve.
    pub fit_residual_px: f32,
    /// Line `z` of the line center (a high percentile of the pixels);
    /// `None` for a line that the spot mask found.
    pub center_z: Option<f32>,
}

impl LineCandidate {
    /// Skeleton measures of a component found at full resolution.
    pub(crate) fn of_full_res(component: Component) -> Self {
        let skeleton = skeleton(&component);
        Self {
            component,
            length_px: skeleton_length(&skeleton),
            fit_residual_px: fit_residual(&skeleton),
            center_z: None,
        }
    }
}

/// Finds the line candidates of both polarities in `d_w`: the
/// [`line_z`] response with hysteresis and skeleton measures.
#[cfg(test)]
pub(crate) fn line_candidates(
    d_w: &Plane,
    sigma: &Plane,
    z_maps: &PerPolarity<Plane>,
    noise: &NoiseModel,
    film_axis: FilmAxis,
    params: &DetectParams,
    scale: f32,
) -> PerPolarity<Vec<LineCandidate>> {
    let z = line_z(d_w, sigma, z_maps, noise, film_axis, params, scale);
    line_components(&z, d_w.width(), d_w.height(), params)
}

/// The line response of both polarities in `d_w`, at the work resolution.
///
/// The filter runs at half resolution (full resolution with
/// `line_full_res`). The ridge strength at each scale is divided by its own
/// noise, measured on the flat noise blocks, and the best scale wins. As
/// for the spots, a pixel also needs the residual of the z-map
/// (`z_maps`). This also removes the side lobes of the opposite polarity
/// that the Hessian gives next to a strong line.
pub(crate) fn line_z(
    d_w: &Plane,
    sigma: &Plane,
    z_maps: &PerPolarity<Plane>,
    noise: &NoiseModel,
    film_axis: FilmAxis,
    params: &DetectParams,
    scale: f32,
) -> PerPolarity<Plane> {
    let factor = line_factor(params);
    let work = d_w.downscale(factor);
    let sigma = sigma.downscale(factor);
    let samples = work_samples(noise, factor, work.width(), work.height());

    let zero = || Plane::from_fn(work.width(), work.height(), |_, _| 0.0);
    let mut best = PerPolarity::from_fn(|_| zero());
    for ridge_scale in work_scales(params, scale) {
        let ridge = Ridge::at_scale(&work, ridge_scale);
        let noise_level = ridge.noise_level(&sigma, &samples);
        best = PerPolarity::from_fn(|polarity| {
            let previous = best.get(polarity);
            Plane::from_fn(work.width(), work.height(), |x, y| {
                let z = ridge.z(x, y, polarity) / (noise_level * sigma.get(x, y));
                previous.get(x, y).max(z)
            })
        });
    }

    let z_maps = PerPolarity::from_fn(|polarity| z_maps.get(polarity).downscale(factor));
    let length = oriented_length(params, scale);
    let oriented = oriented_line_z_both(&z_maps, film_axis, &samples, params, length);
    PerPolarity::from_fn(|polarity| {
        let z_map = z_maps.get(polarity);
        let ridge_z = best.get(polarity);
        let oriented = oriented.get(polarity);
        Plane::from_fn(work.width(), work.height(), |x, y| {
            ridge_z
                .get(x, y)
                .min(z_map.get(x, y))
                .max(oriented.get(x, y))
        })
    })
}

/// The line candidates of the [`line_z`] response `z`: hysteresis, and the
/// skeleton measures of each component at full resolution (`width` ×
/// `height`).
pub(crate) fn line_components(
    z: &PerPolarity<Plane>,
    width: usize,
    height: usize,
    params: &DetectParams,
) -> PerPolarity<Vec<LineCandidate>> {
    let factor = line_factor(params);
    PerPolarity::from_fn(|polarity| {
        let z = z.get(polarity);
        z.hysteresis(params.line_z_high, params.line_z_low)
            .iter()
            .map(|component| measure(component, z, factor, width, height))
            .collect()
    })
}

/// Downscale factor of the line filters.
pub(crate) fn line_factor(params: &DetectParams) -> usize {
    if params.line_full_res { 1 } else { 2 }
}

/// Pixels of the flat noise blocks at the work resolution of the line
/// filters, a plane of `width` × `height`.
pub(crate) fn work_samples(
    noise: &NoiseModel,
    factor: usize,
    width: usize,
    height: usize,
) -> Vec<(usize, usize)> {
    noise
        .flat_blocks()
        .iter()
        .flat_map(|block| block.pixels(2 * factor))
        .map(|(x, y)| ((x / factor).min(width - 1), (y / factor).min(height - 1)))
        .collect()
}

/// Gaussian `σ` of each Hessian scale, in pixels of the work resolution.
pub(crate) fn work_scales(params: &DetectParams, scale: f32) -> Vec<f32> {
    let factor = line_factor(params) as f32;
    params
        .scaled_line_scales(scale)
        .iter()
        .map(|scale_half_px| scale_half_px * 2.0 / factor)
        .collect()
}

/// Length of the oriented line segments, in pixels of the work resolution.
pub(crate) fn oriented_length(params: &DetectParams, scale: f32) -> f32 {
    scaled_length(params.oriented_length_px, scale) / line_factor(params) as f32
}

/// Scale-normalized Hessian eigenvalues of one scale.
struct Ridge {
    /// `σ² λ2`, the eigenvalue of the larger magnitude: below 0 on a line
    /// of high density, above 0 on a line of low density.
    strength: Plane,
    /// Frangi blob factor `exp(-(λ1 / λ2)² / 2β²)`: 1 for a line, low for a spot.
    shape: Plane,
}

impl Ridge {
    fn at_scale(plane: &Plane, scale: f32) -> Self {
        let smooth = gaussian_blur(plane, scale);
        let (width, height) = (plane.width(), plane.height());
        let at = |x: isize, y: isize| {
            smooth.get(
                x.clamp(0, width as isize - 1) as usize,
                y.clamp(0, height as isize - 1) as usize,
            )
        };
        let eigen = |x: usize, y: usize| {
            let (x, y) = (x as isize, y as isize);
            let center = at(x, y);
            let xx = at(x + 1, y) - 2.0 * center + at(x - 1, y);
            let yy = at(x, y + 1) - 2.0 * center + at(x, y - 1);
            let xy =
                (at(x + 1, y + 1) - at(x + 1, y - 1) - at(x - 1, y + 1) + at(x - 1, y - 1)) / 4.0;
            let mean = (xx + yy) / 2.0;
            let root = (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt();
            let (a, b) = (mean + root, mean - root);
            if a.abs() >= b.abs() { (b, a) } else { (a, b) }
        };
        let eigenvalues: Vec<(f32, f32)> = (0..height)
            .into_par_iter()
            .flat_map_iter(|y| (0..width).map(move |x| eigen(x, y)))
            .collect();
        let normalization = scale * scale;
        let strength = eigenvalues
            .iter()
            .map(|&(_, large)| normalization * large)
            .collect();
        let shape = eigenvalues
            .iter()
            .map(|&(small, large)| {
                if large == 0.0 {
                    return 0.0;
                }
                (-(small / large).powi(2) / (2.0 * FRANGI_BETA * FRANGI_BETA)).exp()
            })
            .collect();
        Self {
            strength: Plane::from_data(width, height, strength),
            shape: Plane::from_data(width, height, shape),
        }
    }

    /// Spread of `strength / σ_w` on grain: the noise unit of this scale.
    fn noise_level(&self, sigma: &Plane, samples: &[(usize, usize)]) -> f32 {
        let mut values: Vec<f32> = samples
            .iter()
            .map(|&(x, y)| self.strength.get(x, y) / sigma.get(x, y))
            .filter(|value| value.is_finite())
            .collect();
        robust_sigma(&mut values)
            .filter(|&level| level > 0.0)
            .unwrap_or(f32::INFINITY)
    }

    /// Line response of `polarity` before the noise division, 0 for the
    /// other polarity.
    fn z(&self, x: usize, y: usize, polarity: Polarity) -> f32 {
        let signed = -polarity.sign() * self.strength.get(x, y);
        signed.max(0.0) * self.shape.get(x, y)
    }
}

/// Separable Gaussian blur; the edges repeat the outer pixels.
fn gaussian_blur(plane: &Plane, sigma: f32) -> Plane {
    let weights = gaussian_weights(sigma);
    let radius = (weights.len() / 2) as isize;
    let (width, height) = (plane.width(), plane.height());
    let clamp = |i: isize, size: usize| i.clamp(0, size as isize - 1) as usize;

    let horizontal = Plane::from_fn(width, height, |x, y| {
        let row = plane.row(y);
        weights
            .iter()
            .zip(-radius..)
            .map(|(w, i)| w * row[clamp(x as isize + i, width)])
            .sum()
    });
    let mut data = vec![0.0; width * height];
    data.par_chunks_mut(width).enumerate().for_each(|(y, out)| {
        for (w, i) in weights.iter().zip(-radius..) {
            let row = horizontal.row(clamp(y as isize + i, height));
            for (value, source) in out.iter_mut().zip(row) {
                *value += w * source;
            }
        }
    });
    Plane::from_data(width, height, data)
}

/// Skeleton measures of a component at the work resolution, and the
/// component at full resolution.
fn measure(
    component: &Component,
    z: &Plane,
    factor: usize,
    width: usize,
    height: usize,
) -> LineCandidate {
    let skeleton = skeleton(component);
    let scale = factor as f32;
    let mut values: Vec<f32> = component
        .runs
        .iter()
        .flat_map(|run| (run.x_start..run.x_end).map(|x| z.get(x as usize, run.y as usize)))
        .collect();
    LineCandidate {
        component: upscale(component, factor, width, height),
        length_px: skeleton_length(&skeleton) * scale,
        fit_residual_px: fit_residual(&skeleton) * scale,
        center_z: percentile_of(&mut values, LINE_Z_PERCENTILE),
    }
}

/// Pixels of the Zhang-Suen thinning of the component.
pub(crate) fn skeleton(component: &Component) -> Vec<(usize, usize)> {
    let bounds = component.bounding_box;
    let (left, top) = (bounds.left as usize, bounds.top as usize);
    // One empty pixel around the box, so every pixel has 8 neighbors.
    let width = (bounds.right - bounds.left) as usize + 2;
    let height = (bounds.bottom - bounds.top) as usize + 2;
    let mut grid = vec![false; width * height];
    for run in &component.runs {
        let y = run.y as usize - top + 1;
        for x in run.x_start as usize..run.x_end as usize {
            grid[y * width + x - left + 1] = true;
        }
    }
    thin(&mut grid, width, height);
    (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| grid[y * width + x])
        .map(|(x, y)| (x + left - 1, y + top - 1))
        .collect()
}

/// Zhang-Suen thinning in place. The border pixels of the grid must be empty.
fn thin(grid: &mut [bool], width: usize, height: usize) {
    loop {
        let mut changed = false;
        for pass in 0..2 {
            let mut remove = Vec::new();
            for y in 1..height - 1 {
                for x in 1..width - 1 {
                    if grid[y * width + x] && can_remove(grid, width, x, y, pass) {
                        remove.push(y * width + x);
                    }
                }
            }
            changed |= !remove.is_empty();
            for index in remove {
                grid[index] = false;
            }
        }
        if !changed {
            return;
        }
    }
}

/// Zhang-Suen rule for one pixel in sub-iteration `pass` (0 or 1).
fn can_remove(grid: &[bool], width: usize, x: usize, y: usize, pass: usize) -> bool {
    let at = |dx: isize, dy: isize| {
        grid[(y as isize + dy) as usize * width + (x as isize + dx) as usize]
    };
    // Neighbors P2..P9, clockwise from the top.
    let ring = [
        at(0, -1),
        at(1, -1),
        at(1, 0),
        at(1, 1),
        at(0, 1),
        at(-1, 1),
        at(-1, 0),
        at(-1, -1),
    ];
    let count = ring.iter().filter(|&&on| on).count();
    let transitions = (0..8).filter(|&i| !ring[i] && ring[(i + 1) % 8]).count();
    let [p2, _, p4, _, p6, _, p8, _] = ring;
    let side_rule = if pass == 0 {
        !(p2 && p4 && p6) && !(p4 && p6 && p8)
    } else {
        !(p2 && p4 && p8) && !(p2 && p6 && p8)
    };
    (2..=6).contains(&count) && transitions == 1 && side_rule
}

/// Length of a skeleton from its straight and diagonal links, with the
/// weights of Kulpa (1977). The plain weights 1 and `√2` make a digital
/// curve about 5% too long, because its steps zigzag around the true curve.
/// A diagonal link with a pixel at its corner is not counted, because the
/// path goes through the corner pixel.
fn skeleton_length(skeleton: &[(usize, usize)]) -> f32 {
    let pixels: std::collections::HashSet<(usize, usize)> = skeleton.iter().copied().collect();
    let on = |x: usize, y: usize| pixels.contains(&(x, y));
    skeleton
        .iter()
        .map(|&(x, y)| {
            let (east, south) = (on(x + 1, y), on(x, y + 1));
            let straight = usize::from(east) + usize::from(south);
            let diagonal = usize::from(on(x + 1, y + 1) && !east && !south)
                + usize::from(x > 0 && on(x - 1, y + 1) && !on(x - 1, y) && !south);
            STRAIGHT_LINK * straight as f32 + DIAGONAL_LINK * diagonal as f32
        })
        .sum()
}

/// RMS distance of the points from their total least squares line.
fn fit_residual(points: &[(usize, usize)]) -> f32 {
    if points.len() < 2 {
        return 0.0;
    }
    let count = points.len() as f64;
    let (sum_x, sum_y) = points.iter().fold((0.0, 0.0), |(sx, sy), &(x, y)| {
        (sx + x as f64, sy + y as f64)
    });
    let (mean_x, mean_y) = (sum_x / count, sum_y / count);
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for &(x, y) in points {
        let (dx, dy) = (x as f64 - mean_x, y as f64 - mean_y);
        xx += dx * dx;
        yy += dy * dy;
        xy += dx * dy;
    }
    let (xx, yy, xy) = (xx / count, yy / count, xy / count);
    let smallest = (xx + yy) / 2.0 - (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt();
    smallest.max(0.0).sqrt() as f32
}

/// The component at full resolution: each work pixel covers
/// `factor` × `factor` pixels, cut at the image edge.
fn upscale(component: &Component, factor: usize, width: usize, height: usize) -> Component {
    let factor_u32 = factor as u32;
    let runs: Vec<Run> = component
        .runs
        .iter()
        .flat_map(|run| {
            (0..factor_u32).map(move |dy| Run {
                y: run.y * factor_u32 + dy,
                x_start: run.x_start * factor_u32,
                x_end: (run.x_end * factor_u32).min(width as u32),
            })
        })
        .filter(|run| (run.y as usize) < height)
        .collect();
    let bounds = component.bounding_box;
    Component {
        area: runs.iter().map(Run::len).sum(),
        bounding_box: BoundingBox {
            left: bounds.left * factor_u32,
            top: bounds.top * factor_u32,
            right: (bounds.right * factor_u32).min(width as u32),
            bottom: (bounds.bottom * factor_u32).min(height as u32),
        },
        runs,
        peak: component.peak,
    }
}

#[cfg(test)]
mod tests {
    use std::f32::consts::FRAC_PI_2;

    use inverso_core::FilmBase;

    use super::super::background::Background;
    use super::super::density::Density;
    use super::super::test_support::{Random, negative};
    use super::*;

    const ARC_CENTER: (f32, f32) = (50.0, 350.0);
    const ARC_RADIUS: f32 = 250.0;

    /// Density change of a 10 px wide quarter circle (length 392.7 px).
    fn arc(x: usize, y: usize, delta: f32) -> f32 {
        let (dx, dy) = (
            x as f32 + 0.5 - ARC_CENTER.0,
            ARC_CENTER.1 - (y as f32 + 0.5),
        );
        let angle = dy.atan2(dx);
        let on_arc = (0.0..=FRAC_PI_2).contains(&angle)
            && ((dx * dx + dy * dy).sqrt() - ARC_RADIUS).abs() <= 5.0;
        if on_arc { delta } else { 0.0 }
    }

    fn lines_of_arc(delta: f32) -> PerPolarity<Vec<LineCandidate>> {
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut random = Random::new(29);
        let image = negative(400, 400, &base, |x, y, _| {
            0.7 + arc(x, y, delta) + 0.01 * random.gaussian()
        });
        let density = Density::new(&image, &base);
        let (noise, d_w) = NoiseModel::estimate(&density, 32, 16);
        let background = Background::estimate(&d_w, 5);
        let sigma = background.sigma_map(&noise);
        let z_maps = PerPolarity::from_fn(|polarity| background.z_map(&d_w, &sigma, polarity));
        line_candidates(
            &d_w,
            &sigma,
            &z_maps,
            &noise,
            FilmAxis::Horizontal,
            &DetectParams::default(),
            1.0,
        )
    }

    fn assert_one_arc(lines: &[LineCandidate]) {
        assert_eq!(
            lines.len(),
            1,
            "{:?}",
            lines
                .iter()
                .map(|l| (l.length_px, l.component.bounding_box))
                .collect::<Vec<_>>()
        );
        let true_length = ARC_RADIUS * FRAC_PI_2;
        let error = (lines[0].length_px / true_length - 1.0).abs();
        let bounds = lines[0].component.bounding_box;
        assert!(
            error < 0.1,
            "length {} for {true_length}, box {bounds:?}",
            lines[0].length_px
        );
        assert!(
            lines[0].fit_residual_px > 10.0,
            "residual {}",
            lines[0].fit_residual_px
        );
    }

    #[test]
    fn curved_density_up_line_is_found_on_its_path_only() {
        let lines = lines_of_arc(0.3);
        assert_one_arc(&lines.up);
        assert!(lines.down.is_empty(), "{} down lines", lines.down.len());
    }

    #[test]
    fn curved_density_down_line_is_found_on_its_path_only() {
        let lines = lines_of_arc(-0.3);
        assert_one_arc(&lines.down);
        assert!(lines.up.is_empty(), "{} up lines", lines.up.len());
    }

    #[test]
    fn straight_skeleton_has_its_length_and_no_fit_residual() {
        let diagonal: Vec<(usize, usize)> = (0..11).map(|i| (i, i)).collect();
        assert!((skeleton_length(&diagonal) - 10.0 * DIAGONAL_LINK).abs() < 1e-4);
        assert!(fit_residual(&diagonal) < 1e-4);
        // A staircase corner does not count its diagonal link twice.
        let corner = skeleton_length(&[(0, 0), (1, 0), (1, 1)]);
        assert!((corner - 2.0 * STRAIGHT_LINK).abs() < 1e-4);
    }

    #[test]
    fn upscale_doubles_runs_and_cuts_them_at_the_edge() {
        let run = Run {
            y: 2,
            x_start: 1,
            x_end: 3,
        };
        let component = Component {
            runs: vec![run],
            area: 2,
            bounding_box: BoundingBox {
                left: 1,
                top: 2,
                right: 3,
                bottom: 3,
            },
            peak: 1.0,
        };
        let full = upscale(&component, 2, 5, 6);
        assert_eq!(full.area, 6);
        assert_eq!(full.runs.len(), 2);
        assert_eq!(
            full.bounding_box,
            BoundingBox {
                left: 2,
                top: 4,
                right: 5,
                bottom: 6
            }
        );
    }
}
