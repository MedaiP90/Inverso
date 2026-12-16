//! Shape filter: keeps the candidates that look like dust or scratches and
//! removes the candidates that follow image detail.

use crate::dust::DustCandidate;
use crate::shape::Shape;

/// A rival pixel is darker than its median by more than this part of the
/// peak contrast of the candidate.
const RIVAL_CONTRAST: f32 = 0.5;

/// Largest cosine between a line and the background gradient for which the
/// line is parallel to the edge (about 20°).
const EDGE_ALIGNMENT: f32 = 0.34;

/// Smallest area of a kept component in pixels, for small images where the
/// scaled limit drops below it. One or two pixels are mostly noise peaks.
const MIN_AREA: f32 = 3.0;

/// Limits of the shape filter for one strength. A higher strength has
/// looser limits, so it keeps a superset of the spots.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct FilterLimits {
    /// Smallest area, as a part of the median radius squared. Smaller
    /// components are mostly noise and texture troughs.
    pub min_area_factor: f32,
    /// Largest area of a dust spot, in multiples of the median radius
    /// squared. Larger round components are image content.
    pub max_spot_area_factor: f32,
    /// Smallest roundness of a dust spot.
    pub min_roundness: f32,
    /// Largest elongation of a dust spot.
    pub max_spot_elongation: f32,
    /// Limits of scratches and hairs, or `None` to keep no lines. Pen
    /// strokes, text, and line art have the same shape as hairs, so only
    /// the strongest setting keeps lines.
    pub lines: Option<LineLimits>,
    /// Largest part of rival pixels around a candidate. More rivals mean
    /// fine texture: dust is an isolated dark spot, a texture has many.
    pub max_rival_fraction: f32,
}

/// Limits of the thin long components that the filter keeps.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct LineLimits {
    /// Smallest length-to-width ratio.
    pub min_aspect: f32,
    /// Largest area, in multiples of the median radius squared. The median
    /// removes thin lines of any length, so this limit is much larger than
    /// the spot limit.
    pub max_area_factor: f32,
}

impl FilterLimits {
    /// Largest area of a component that can pass the filter, in multiples
    /// of the median radius squared.
    pub fn max_area_factor(&self) -> f32 {
        self.lines.map_or(self.max_spot_area_factor, |lines| {
            lines.max_area_factor.max(self.max_spot_area_factor)
        })
    }
}

/// Log maps of the scan that the filter looks at.
pub(crate) struct ScanMaps<'a> {
    pub width: usize,
    pub height: usize,
    /// Median radius of the detection in pixels.
    pub radius: usize,
    /// Median-filtered log luminance: the image without the dust.
    pub background: &'a [f32],
    /// Darkening against the background in log10 units.
    pub contrast: &'a [f32],
}

impl FilterLimits {
    /// Returns `true` if `candidate` looks like dust (a small round spot) or
    /// like a scratch or a hair (a thin long line), and not like image
    /// detail.
    pub fn keeps(&self, candidate: &DustCandidate, maps: &ScanMaps) -> bool {
        let shape = Shape::of(&candidate.runs);
        let area = shape.area as f32;
        let radius_squared = (maps.radius * maps.radius) as f32;
        if area < (self.min_area_factor * radius_squared).max(MIN_AREA) {
            return false;
        }
        let is_spot = area <= self.max_spot_area_factor * radius_squared
            && shape.roundness >= self.min_roundness
            && shape.elongation <= self.max_spot_elongation;
        let is_line = self.lines.is_some_and(|lines| {
            area <= lines.max_area_factor * radius_squared && shape.aspect() >= lines.min_aspect
        });
        (is_spot || is_line)
            && maps.rival_fraction(candidate) <= self.max_rival_fraction
            && !(is_line && maps.follows_edge(candidate, &shape))
    }
}

impl ScanMaps<'_> {
    /// Part of the pixels around `candidate` that are darker than their
    /// median by more than half of its peak contrast. The window is the
    /// bounding box grown by the median radius; the box itself grown by
    /// one pixel does not count, so the candidate is not its own rival.
    fn rival_fraction(&self, candidate: &DustCandidate) -> f32 {
        let rect = candidate.bounding_box;
        let (left, top) = (rect.left as usize, rect.top as usize);
        let (right, bottom) = (rect.right as usize, rect.bottom as usize);
        let inner_x = left.saturating_sub(1)..right + 1;
        let inner_y = top.saturating_sub(1)..bottom + 1;
        let limit = RIVAL_CONTRAST * candidate.contrast;

        let (mut rivals, mut total) = (0usize, 0usize);
        for y in top.saturating_sub(self.radius)..(bottom + self.radius).min(self.height) {
            let first = left.saturating_sub(self.radius);
            let last = (right + self.radius).min(self.width);
            let row = &self.contrast[y * self.width..][first..last];
            for (x, &value) in (first..).zip(row) {
                if inner_y.contains(&y) && inner_x.contains(&x) {
                    continue;
                }
                total += 1;
                rivals += usize::from(value > limit);
            }
        }
        rivals as f32 / total.max(1) as f32
    }

    /// Returns `true` if the line `candidate` with `shape` lies along an
    /// image edge: the background changes across the line by more than the
    /// darkening of the line, and the line is parallel to the edge. Such
    /// lines are the dark side of the edge, not a scratch.
    fn follows_edge(&self, candidate: &DustCandidate, shape: &Shape) -> bool {
        let at = |x: usize, y: usize| self.background[y * self.width + x];
        let (mut gx, mut gy) = (0.0f32, 0.0f32);
        for run in &candidate.runs {
            let y = run.y as usize;
            let (up, down) = (y.saturating_sub(1), (y + 1).min(self.height - 1));
            for x in run.x_start as usize..run.x_end as usize {
                let (before, after) = (x.saturating_sub(1), (x + 1).min(self.width - 1));
                gx += at(after, y) - at(before, y);
                gy += at(x, down) - at(x, up);
            }
        }
        // Central differences span two pixels.
        let scale = 0.5 / candidate.area as f32;
        let (gx, gy) = (gx * scale, gy * scale);
        let gradient = gx.hypot(gy);
        let step = gradient * self.radius as f32;
        if step <= candidate.contrast {
            return false;
        }
        let (dx, dy) = shape.direction;
        (gx * dx + gy * dy).abs() / gradient < EDGE_ALIGNMENT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::{BoundingBox, Run};

    const SIZE: usize = 40;

    /// Background with a vertical step edge at column 20: 0.3 log10 units.
    fn step_background() -> Vec<f32> {
        (0..SIZE * SIZE)
            .map(|index| if index % SIZE < 20 { -1.0 } else { -0.7 })
            .collect()
    }

    fn line(runs: Vec<Run>) -> (DustCandidate, Shape) {
        let shape = Shape::of(&runs);
        let candidate = DustCandidate {
            id: 0,
            area: shape.area,
            bounding_box: BoundingBox {
                left: runs.iter().map(|run| run.x_start).min().unwrap_or(0),
                top: runs[0].y,
                right: runs.iter().map(|run| run.x_end).max().unwrap_or(0),
                bottom: runs[runs.len() - 1].y + 1,
            },
            runs,
            contrast: 0.05,
        };
        (candidate, shape)
    }

    #[test]
    fn line_along_an_edge_follows_it_and_a_crossing_line_does_not() {
        let background = step_background();
        let contrast = vec![0.0; SIZE * SIZE];
        let maps = ScanMaps {
            width: SIZE,
            height: SIZE,
            radius: 4,
            background: &background,
            contrast: &contrast,
        };
        let along: Vec<Run> = (5..35)
            .map(|y| Run {
                y,
                x_start: 19,
                x_end: 21,
            })
            .collect();
        let (candidate, shape) = line(along);
        assert!(maps.follows_edge(&candidate, &shape));

        let (candidate, shape) = line(vec![Run {
            y: 20,
            x_start: 5,
            x_end: 35,
        }]);
        assert!(!maps.follows_edge(&candidate, &shape));
    }
}
