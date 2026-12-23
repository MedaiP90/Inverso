//! Two-sidedness of a line region: a hair or a scratch lies on the film,
//! so the image has the same level on both of its sides. Most thin image
//! lines are edges or outlines (a stair step, the rim of an object): there
//! the two sides have different levels.

use std::collections::HashMap;

use super::lines::skeleton;
use super::params::scaled_length;
use super::plane::Plane;
use super::regions::Region;
use crate::components::Component;

/// Gap between the line edge and the side bands.
const SIDE_GAP_PX: f32 = 2.0;
/// Width of each side band.
const SIDE_BAND_PX: f32 = 6.0;
/// Half length of the line piece that each sample averages.
const HALF_PIECE_PX: f32 = 6.0;
/// Radius of the skeleton neighbors that give the local line direction.
const DIRECTION_RADIUS_PX: f32 = 8.0;
/// Distance between two samples along the skeleton.
const SAMPLE_SPACING: usize = 4;
/// Largest side difference against the line contrast of a ridge sample.
pub(crate) const MAX_ASYMMETRY: f32 = 0.5;

/// Measures the two sides of a line region on the density plane.
pub(crate) struct RidgeMeter<'a> {
    pub density: &'a Plane,
    pub scale: f32,
}

impl RidgeMeter<'_> {
    /// Side asymmetry of each sample along the skeleton: the density
    /// difference of the two sides against the line contrast, both
    /// averaged over a short piece of the line.
    pub(crate) fn asymmetries(&self, region: &Region, half_width: f32) -> Vec<f32> {
        let component = Component {
            runs: region.runs.clone(),
            area: region.area,
            bounding_box: region.bounding_box,
            peak: 0.0,
        };
        let points: Vec<(f32, f32)> = skeleton(&component)
            .into_iter()
            .map(|(x, y)| (x as f32 + 0.5, y as f32 + 0.5))
            .collect();
        let radius = scaled_length(DIRECTION_RADIUS_PX, self.scale);
        let grid = PointGrid::new(&points, radius);
        let first = half_width + scaled_length(SIDE_GAP_PX, self.scale);
        let last = first + scaled_length(SIDE_BAND_PX, self.scale);
        points
            .iter()
            .step_by(SAMPLE_SPACING)
            .filter_map(|&center| {
                let along = local_direction(&grid.near(center), center, radius)?;
                let across = (-along.1, along.0);
                let left = self.band_mean(center, along, across, first, last)?;
                let right = self.band_mean(center, along, across, -last, -first)?;
                let line = self.band_mean(center, along, across, 0.0, 0.0)?;
                let contrast = (line - (left + right) / 2.0).abs().max(f32::EPSILON);
                Some((left - right).abs() / contrast)
            })
            .collect()
    }

    /// Mean density of the band from `near` to `far` across the line, over
    /// the piece of line around `center`; `None` if it leaves the image.
    fn band_mean(
        &self,
        center: (f32, f32),
        along: (f32, f32),
        across: (f32, f32),
        near: f32,
        far: f32,
    ) -> Option<f32> {
        let half_piece = scaled_length(HALF_PIECE_PX, self.scale).round() as i32;
        let steps = (far - near).abs().ceil() as i32;
        let (mut sum, mut count) = (0.0, 0);
        for t in -half_piece..=half_piece {
            for k in 0..=steps {
                let s = if steps == 0 {
                    near
                } else {
                    near + (far - near) * k as f32 / steps as f32
                };
                let x = center.0 + along.0 * t as f32 + across.0 * s;
                let y = center.1 + along.1 * t as f32 + across.1 * s;
                if x < 0.0 || y < 0.0 {
                    return None;
                }
                let (x, y) = (x as usize, y as usize);
                if x >= self.density.width() || y >= self.density.height() {
                    return None;
                }
                sum += self.density.get(x, y);
                count += 1;
            }
        }
        Some(sum / count as f32)
    }
}

/// Points in square cells of the search radius, so the points near a
/// center are in its cell and the 8 cells around it.
struct PointGrid {
    cell: f32,
    cells: HashMap<(i32, i32), Vec<(f32, f32)>>,
}

impl PointGrid {
    fn new(points: &[(f32, f32)], cell: f32) -> Self {
        let mut cells: HashMap<(i32, i32), Vec<(f32, f32)>> = HashMap::new();
        for &p in points {
            cells.entry(Self::key(p, cell)).or_default().push(p);
        }
        Self { cell, cells }
    }

    fn key(p: (f32, f32), cell: f32) -> (i32, i32) {
        ((p.0 / cell).floor() as i32, (p.1 / cell).floor() as i32)
    }

    /// The points of the 3 × 3 cells around `center`.
    fn near(&self, center: (f32, f32)) -> Vec<(f32, f32)> {
        let (cx, cy) = Self::key(center, self.cell);
        (cx - 1..=cx + 1)
            .flat_map(|x| (cy - 1..=cy + 1).map(move |y| (x, y)))
            .filter_map(|key| self.cells.get(&key))
            .flatten()
            .copied()
            .collect()
    }
}

/// Unit direction of the largest spread of the `points` within `radius`
/// of `center`; `None` if fewer than three points are near.
fn local_direction(points: &[(f32, f32)], center: (f32, f32), radius: f32) -> Option<(f32, f32)> {
    let near: Vec<(f32, f32)> = points
        .iter()
        .copied()
        .filter(|p| (p.0 - center.0).powi(2) + (p.1 - center.1).powi(2) <= radius * radius)
        .collect();
    if near.len() < 3 {
        return None;
    }
    let n = near.len() as f32;
    let (mx, my) = near
        .iter()
        .fold((0.0, 0.0), |(sx, sy), p| (sx + p.0 / n, sy + p.1 / n));
    let (mut xx, mut yy, mut xy) = (0.0, 0.0, 0.0);
    for p in &near {
        let (dx, dy) = (p.0 - mx, p.1 - my);
        xx += dx * dx;
        yy += dy * dy;
        xy += dx * dy;
    }
    let angle = 0.5 * (2.0 * xy).atan2(xx - yy);
    Some((angle.cos(), angle.sin()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{BoundingBox, Run};
    use crate::detect::density::Polarity;
    use crate::detect::output::DefectClass;

    /// A hair region of 3 rows (149 to 151) from x = 50 to 250.
    fn hair() -> Region {
        let runs: Vec<Run> = (149..152)
            .map(|y| Run {
                y,
                x_start: 50,
                x_end: 250,
            })
            .collect();
        Region {
            class: DefectClass::Hair,
            polarity: Polarity::DensityUp,
            area: 600,
            bounding_box: BoundingBox::of_runs(&runs).unwrap(),
            runs,
            length_px: Some(200.0),
            fit_residual_px: 0.0,
            line_z: None,
        }
    }

    /// Share of the samples that are a ridge, on a density plane with the
    /// line raised by 0.5 and the rows below `step_row` raised by `step`.
    fn ridge_share(step: f32, step_row: usize) -> f32 {
        let density = Plane::from_fn(300, 300, |_, y| {
            let line = if (149..152).contains(&y) { 0.5 } else { 0.0 };
            line + if y > step_row { step } else { 0.0 }
        });
        let meter = RidgeMeter {
            density: &density,
            scale: 1.0,
        };
        let asymmetries = meter.asymmetries(&hair(), 1.5);
        assert!(!asymmetries.is_empty());
        let ridges = asymmetries.iter().filter(|&&a| a <= MAX_ASYMMETRY).count();
        ridges as f32 / asymmetries.len() as f32
    }

    #[test]
    fn a_line_on_an_even_background_is_a_ridge() {
        assert!(ridge_share(0.0, 151) > 0.95);
    }

    #[test]
    fn a_line_along_an_image_edge_is_not_a_ridge() {
        // The image is 0.4 denser below the line: an outline, not a hair.
        assert!(ridge_share(0.4, 151) < 0.05);
    }
}
