//! Tracing of the faint ends of accepted hairs and scratches.
//!
//! A hair or a scratch often fades toward its ends, or crosses an area of
//! texture (tree tops). There the line is weaker than the grain in each
//! pixel, and the line filter loses it. Only a part of the line is then
//! repaired. But the mean of the z-map along the line is still clearly
//! higher than the same mean along parallel paths next to it. The tracer
//! follows the line from each end of an accepted region, one step at a
//! time, as long as this holds.

use super::features::half_widths;
use super::params::DetectParams;
use super::plane::Plane;
use super::regions::Region;
use crate::components::Run;

/// Largest z of one pixel in the means of the tracer, so that a dust spot
/// or a strong image edge on the path does not carry a step.
const Z_CLIP: f32 = 4.0;

/// Distance from the end of a region in which its pixels give the
/// direction of the end.
const END_REACH_PX: f32 = 150.0;

/// Distance from the end of a region in which its pixels give the end
/// point.
const END_POINT_PX: f32 = 10.0;

/// Largest side shift of the start of a segment, so the path stays on the
/// center of the line.
const RECENTER_PX: i32 = 2;

/// Gap between the line edge and the first side path of the ridge test.
const SIDE_GAP_PX: f32 = 2.0;

/// Width of the band of side paths of the ridge test, on each side.
const SIDE_BAND_PX: f32 = 6.0;

/// Spacing of the parallel background paths.
const BACKGROUND_SPACING_PX: f32 = 4.0;

/// Smallest robust spread of the background means, so that a flat
/// background does not accept noise.
const MIN_SPREAD: f32 = 0.05;

/// Factor from the median absolute deviation to the standard deviation of
/// a normal distribution.
const MAD_TO_SIGMA: f32 = 1.4826;

/// Point or direction in full-resolution pixel coordinates.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Vector {
    x: f32,
    y: f32,
}

impl Vector {
    fn plus(self, other: Self) -> Self {
        Self {
            x: self.x + other.x,
            y: self.y + other.y,
        }
    }

    fn minus(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
        }
    }

    fn times(self, factor: f32) -> Self {
        Self {
            x: self.x * factor,
            y: self.y * factor,
        }
    }

    fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    fn length(self) -> f32 {
        self.x.hypot(self.y)
    }

    fn unit(self) -> Self {
        self.times(1.0 / self.length().max(f32::EPSILON))
    }

    /// The direction turned by 90°.
    fn normal(self) -> Self {
        Self {
            x: -self.y,
            y: self.x,
        }
    }
}

/// The region with the traced continuations of both its ends. The traced
/// path gets the median half width of the region along its skeleton: a
/// blob that the region holds does not widen it.
pub(crate) fn traced(
    region: &Region,
    z_map: &Plane,
    density: &Plane,
    params: &DetectParams,
    scale: f32,
) -> Region {
    let pixels: Vec<Vector> = region
        .runs
        .iter()
        .flat_map(|run| (run.x_start..run.x_end).map(move |x| (x, run.y)))
        .map(|(x, y)| Vector {
            x: x as f32 + 0.5,
            y: y as f32 + 0.5,
        })
        .collect();
    let mut widths = half_widths(region);
    let half_width = if widths.is_empty() {
        1
    } else {
        median_of(&mut widths).round().max(1.0) as i64
    };
    let tracer = Tracer::new(z_map, density, half_width as f32, params, scale);
    let mut extra = Vec::new();
    let mut extra_length = 0.0;
    for (start, direction) in ends(&pixels) {
        for (from, to) in tracer.trace(start, direction) {
            extra_length += to.minus(from).length();
            extra.extend(thick_segment(from, to, half_width, z_map));
        }
    }
    if extra.is_empty() {
        return region.clone();
    }
    region.extended(extra, extra_length)
}

/// The two ends of a line made of `pixels`, each with the direction that
/// points out of the line there.
fn ends(pixels: &[Vector]) -> Vec<(Vector, Vector)> {
    let Some(axis) = main_axis(pixels) else {
        return Vec::new();
    };
    [axis, axis.times(-1.0)]
        .into_iter()
        .filter_map(|outward| {
            let reach = pixels
                .iter()
                .map(|p| p.dot(outward))
                .fold(f32::NEG_INFINITY, f32::max);
            let near = |distance: f32| -> Vec<Vector> {
                pixels
                    .iter()
                    .copied()
                    .filter(|p| p.dot(outward) > reach - distance)
                    .collect()
            };
            let local = main_axis(&near(END_REACH_PX))?;
            let direction = if local.dot(outward) < 0.0 {
                local.times(-1.0)
            } else {
                local
            };
            let tip = near(END_POINT_PX);
            let point = tip
                .iter()
                .fold(Vector { x: 0.0, y: 0.0 }, |sum, &p| sum.plus(p))
                .times(1.0 / tip.len() as f32);
            Some((point, direction))
        })
        .collect()
}

/// Unit direction of the largest spread of `points`; `None` for fewer than
/// two points.
fn main_axis(points: &[Vector]) -> Option<Vector> {
    if points.len() < 2 {
        return None;
    }
    let count = points.len() as f32;
    let center = points
        .iter()
        .fold(Vector { x: 0.0, y: 0.0 }, |sum, &p| sum.plus(p))
        .times(1.0 / count);
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for p in points {
        let d = p.minus(center);
        (xx, yy, xy) = (xx + d.x * d.x, yy + d.y * d.y, xy + d.x * d.y);
    }
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    Some(Vector {
        x: angle.cos(),
        y: angle.sin(),
    })
}

/// Settings of the line tracer, in full-resolution pixels of this scan.
struct Tracer<'a> {
    z_map: &'a Plane,
    density: &'a Plane,
    /// Distances of the first and the last side path of the ridge test.
    sides: [f32; 2],
    max_asymmetry: f32,
    step: f32,
    segment: f32,
    max_shift: i32,
    background: [f32; 2],
    min_gain: f32,
    max_misses: usize,
    min_cos_turn: f32,
}

impl<'a> Tracer<'a> {
    fn new(
        z_map: &'a Plane,
        density: &'a Plane,
        half_width: f32,
        params: &DetectParams,
        scale: f32,
    ) -> Self {
        let first_side = half_width + SIDE_GAP_PX * scale;
        Self {
            z_map,
            density,
            sides: [first_side, first_side + SIDE_BAND_PX * scale],
            max_asymmetry: params.trace_max_asymmetry,
            step: params.trace_step_px * scale,
            segment: params.trace_segment_px * scale,
            max_shift: (params.trace_max_shift_px * scale).round().max(1.0) as i32,
            background: params.trace_background_px.map(|px| px * scale),
            min_gain: params.trace_min_gain,
            max_misses: params.trace_max_misses,
            min_cos_turn: params.trace_max_turn_deg.to_radians().cos(),
        }
    }

    /// The segments of the line from `start` along `direction`. Each step
    /// measures the mean z of segments from the current point at a few
    /// side shifts of their end, and keeps the best one if it beats the
    /// background. A failed step goes on straight; it joins the line only
    /// if a later step is good.
    ///
    /// shortcut: a step passes while its segment still holds a part of the
    /// line, so a traced end can pass the real end by up to one step. Trim
    /// the last step with shorter means if the repair of these pixels shows.
    fn trace(&self, start: Vector, direction: Vector) -> Vec<(Vector, Vector)> {
        let mut found = Vec::new();
        let mut pending = Vec::new();
        let (mut point, mut heading) = (start, direction);
        while let Some(best) = self.best_segment(point, heading) {
            let good = best.filter(|&(_, best)| best.dot(direction) >= self.min_cos_turn);
            let (start, next_heading) = good.unwrap_or((point, heading));
            let next = start.plus(next_heading.times(self.step));
            if !self.inside(next) {
                break;
            }
            if good.is_some() {
                found.append(&mut pending);
                found.push((start, next));
                heading = heading.plus(next_heading).unit();
            } else {
                pending.push((start, next));
                if pending.len() > self.max_misses {
                    break;
                }
            }
            point = next;
        }
        found
    }

    /// The start and the direction of the best segment near `point`, if
    /// its mean z beats the background; `Some(None)` if it does not; `None`
    /// if the segments leave the image. The start moves to the side by up
    /// to [`RECENTER_PX`] and the end by up to the largest shift, so the
    /// path follows the center of a curved line.
    fn best_segment(&self, point: Vector, heading: Vector) -> Option<Option<(Vector, Vector)>> {
        let side = heading.normal();
        let ahead = point.plus(heading.times(self.segment));
        let mut best = (f32::NEG_INFINITY, point, ahead);
        for start_shift in -RECENTER_PX..=RECENTER_PX {
            let start = point.plus(side.times(start_shift as f32));
            for shift in -self.max_shift..=self.max_shift {
                let end = ahead.plus(side.times((start_shift + shift) as f32));
                let mean = self.mean_z(start, end)?;
                if mean > best.0 {
                    best = (mean, start, end);
                }
            }
        }
        let (mean, start, end) = best;
        let (median, spread) = self.background(start, end, side)?;
        let beats = mean - median >= self.min_gain * spread && self.is_ridge(start, end, side)?;
        Some(beats.then(|| (start, end.minus(start).unit())))
    }

    /// Returns `true` if the density has the same level on both sides of
    /// the segment, as next to a hair or a scratch. An image edge (a step,
    /// a railing) has a different level on its two sides: there the
    /// difference is large against the contrast of the segment.
    fn is_ridge(&self, from: Vector, to: Vector, side: Vector) -> Option<bool> {
        let line = mean_of(self.density, from, to, None)?;
        let band = |sign: f32| -> Option<f32> {
            let [first, last] = self.sides;
            let count = (last - first).ceil().max(1.0) as usize;
            let mut sum = 0.0;
            for k in 0..=count {
                let shift = side.times(sign * (first + (last - first) * k as f32 / count as f32));
                sum += mean_of(self.density, from.plus(shift), to.plus(shift), None)?;
            }
            Some(sum / (count + 1) as f32)
        };
        let (left, right) = (band(1.0)?, band(-1.0)?);
        let contrast = (line - (left + right) / 2.0).abs();
        Some((left - right).abs() <= self.max_asymmetry * contrast)
    }

    /// Median and robust spread of the mean z of the segments parallel to
    /// `from`–`to` on both sides; `None` if none is inside the image.
    fn background(&self, from: Vector, to: Vector, side: Vector) -> Option<(f32, f32)> {
        let [inner, outer] = self.background;
        let count = ((outer - inner) / BACKGROUND_SPACING_PX) as usize + 1;
        let mut means: Vec<f32> = (0..count)
            .map(|k| inner + k as f32 * BACKGROUND_SPACING_PX)
            .flat_map(|distance| [distance, -distance])
            .filter_map(|distance| {
                let shift = side.times(distance);
                self.mean_z(from.plus(shift), to.plus(shift))
            })
            .collect();
        if means.is_empty() {
            return None;
        }
        let median = median_of(&mut means);
        let mut deviations: Vec<f32> = means.iter().map(|m| (m - median).abs()).collect();
        let spread = (median_of(&mut deviations) * MAD_TO_SIGMA).max(MIN_SPREAD);
        Some((median, spread))
    }

    /// Mean of the clipped z along the segment `from`–`to`.
    fn mean_z(&self, from: Vector, to: Vector) -> Option<f32> {
        mean_of(self.z_map, from, to, Some(Z_CLIP))
    }

    fn inside(&self, p: Vector) -> bool {
        inside(self.z_map, p)
    }
}

fn inside(plane: &Plane, p: Vector) -> bool {
    p.x >= 0.0 && p.y >= 0.0 && (p.x as usize) < plane.width() && (p.y as usize) < plane.height()
}

/// Mean of `plane` along the segment `from`–`to`, one sample per pixel,
/// each value clipped to `0..=clip` if a clip is given; `None` if a sample
/// is outside the plane.
fn mean_of(plane: &Plane, from: Vector, to: Vector, clip: Option<f32>) -> Option<f32> {
    let samples = to.minus(from).length().ceil().max(1.0) as usize;
    let mut sum = 0.0;
    for k in 0..=samples {
        let p = from.plus(to.minus(from).times(k as f32 / samples as f32));
        if !inside(plane, p) {
            return None;
        }
        let value = plane.get(p.x as usize, p.y as usize);
        sum += clip.map_or(value, |clip| value.clamp(0.0, clip));
    }
    Some(sum / (samples + 1) as f32)
}

/// Median of a non-empty slice (the upper one of an even count).
fn median_of(values: &mut [f32]) -> f32 {
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f32::total_cmp).1
}

/// Runs of the pixels within `half_width` (a square) of the segment
/// `from`–`to`, clipped to the plane.
fn thick_segment(from: Vector, to: Vector, half_width: i64, plane: &Plane) -> Vec<Run> {
    let (width, height) = (plane.width() as i64, plane.height() as i64);
    let samples = (to.minus(from).length() * 2.0).ceil().max(1.0) as usize;
    (0..=samples)
        .map(|k| from.plus(to.minus(from).times(k as f32 / samples as f32)))
        .flat_map(|p| {
            let (cx, cy) = (p.x.floor() as i64, p.y.floor() as i64);
            (cy - half_width..=cy + half_width).filter_map(move |y| {
                let x_start = (cx - half_width).max(0);
                let x_end = (cx + half_width + 1).min(width);
                (y >= 0 && y < height && x_start < x_end).then_some(Run {
                    y: y as u32,
                    x_start: x_start as u32,
                    x_end: x_end as u32,
                })
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::density::Polarity;
    use crate::detect::output::DefectClass;
    use crate::mask::merged;

    const WIDTH: usize = 1200;
    const HEIGHT: usize = 300;

    /// Grain-like z: |noise| from a fixed seed, mean about 0.4.
    fn noise(x: usize, y: usize) -> f32 {
        let mut h = (x as u32).wrapping_mul(73_856_093) ^ (y as u32).wrapping_mul(19_349_663);
        h ^= h >> 13;
        h = h.wrapping_mul(1_274_126_177);
        h ^= h >> 16;
        (h as f32 / u32::MAX as f32) * 0.8
    }

    /// A z-map with a faint line (`strength` above the noise) on row 150
    /// from x = `start` to x = `end`.
    fn z_with_line(start: usize, end: usize, strength: f32) -> Plane {
        Plane::from_fn(WIDTH, HEIGHT, |x, y| {
            let on_line = y == 150 && (start..end).contains(&x);
            noise(x, y) + if on_line { strength } else { 0.0 }
        })
    }

    /// A hair region on row 150 from x = 300 to 600, 1 px wide.
    fn hair() -> Region {
        let runs = vec![Run {
            y: 150,
            x_start: 300,
            x_end: 600,
        }];
        let region = Region {
            class: DefectClass::Hair,
            polarity: Polarity::DensityUp,
            runs: runs.clone(),
            area: 300,
            bounding_box: crate::components::BoundingBox::of_runs(&runs).unwrap(),
            length_px: Some(300.0),
            fit_residual_px: 0.0,
            line_z: None,
        };
        region.extended(Vec::new(), 0.0)
    }

    fn columns(region: &Region) -> (u32, u32) {
        let runs = merged(region.runs.clone());
        let left = runs.iter().map(|run| run.x_start).min().unwrap();
        let right = runs.iter().map(|run| run.x_end).max().unwrap();
        (left, right)
    }

    #[test]
    fn a_faint_line_end_is_traced_to_its_end() {
        // The line goes on faintly from 100 to 1000; the region holds
        // 300..600. A traced end can pass the line end by one step (32 px).
        let z = z_with_line(100, 1000, 1.0);
        let params = DetectParams::default();

        let traced = traced(&hair(), &z, &z, &params, 1.0);

        let (left, right) = columns(&traced);
        assert!((100 - 34..170).contains(&left), "left {left}");
        assert!((940..1000 + 34).contains(&right), "right {right}");
        assert!(traced.length_px.unwrap() > 800.0);
    }

    #[test]
    fn a_line_on_plain_grain_is_not_extended() {
        let z = z_with_line(300, 600, 0.0);
        let params = DetectParams::default();

        let traced = traced(&hair(), &z, &z, &params, 1.0);

        let (left, right) = columns(&traced);
        assert!(left >= 300 - 70 && right <= 600 + 70, "{left}..{right}");
    }

    #[test]
    fn an_image_edge_is_not_traced() {
        // The z-map has the same faint line, but the density has a step
        // across it: the edge of a darker area, not a hair.
        let z = z_with_line(100, 1000, 1.0);
        let density = Plane::from_fn(WIDTH, HEIGHT, |x, y| {
            noise(x, y) + if y > 150 { 2.0 } else { 0.0 } + if y == 150 { 1.0 } else { 0.0 }
        });
        let params = DetectParams::default();

        let traced = traced(&hair(), &z, &density, &params, 1.0);

        let (left, right) = columns(&traced);
        assert!(left >= 300 - 70 && right <= 600 + 70, "{left}..{right}");
    }
}
