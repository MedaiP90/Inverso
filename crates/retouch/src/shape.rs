//! Shape features of candidate components. They tell dust and scratches
//! from image detail.

use crate::components::Run;

/// Shape measures of one component.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct Shape {
    pub area: usize,
    /// Number of pixel sides between the component and the background.
    pub perimeter: usize,
    /// Area divided by the area of the smallest circle around the centroid
    /// that holds all pixels: near 1 for a disc, low for a line or a ring.
    pub roundness: f32,
    /// Ratio of the principal axes: 1 for a disc, high for a straight line.
    pub elongation: f32,
    /// Unit vector `(x, y)` of the major axis.
    pub direction: (f32, f32),
}

impl Shape {
    /// Measures the component with the pixels `runs`, in row order.
    pub fn of(runs: &[Run]) -> Self {
        let pixels = || {
            runs.iter()
                .flat_map(|run| (run.x_start..run.x_end).map(move |x| (x as f32, run.y as f32)))
        };
        let area: usize = runs.iter().map(Run::len).sum();
        let count = area as f32;
        let (sum_x, sum_y) = pixels().fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
        let (cx, cy) = (sum_x / count, sum_y / count);

        let (mut xx, mut yy, mut xy, mut max_distance) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for (x, y) in pixels() {
            let (dx, dy) = (x - cx, y - cy);
            xx += dx * dx;
            yy += dy * dy;
            xy += dx * dy;
            max_distance = max_distance.max(dx * dx + dy * dy);
        }
        let (xx, yy, xy) = (xx / count, yy / count, xy / count);

        // Eigenvalues of the covariance matrix; the 1/12 is the variance of
        // one pixel, so a one-pixel-wide line has a finite minor axis.
        let half_trace = (xx + yy) / 2.0;
        let spread = (((xx - yy) / 2.0).powi(2) + xy * xy).sqrt();
        let major = half_trace + spread + 1.0 / 12.0;
        let minor = half_trace - spread + 1.0 / 12.0;
        let angle = 0.5 * (2.0 * xy).atan2(xx - yy);

        // The extra half pixel makes the circle hold the pixel squares,
        // not only their centers.
        let circle_radius = max_distance.sqrt() + 0.5;
        Self {
            area,
            perimeter: perimeter(runs),
            roundness: count / (std::f32::consts::PI * circle_radius * circle_radius),
            elongation: (major / minor).sqrt(),
            direction: (angle.cos(), angle.sin()),
        }
    }

    /// Length divided by width, from the perimeter: the length of a thin
    /// line is about half its perimeter, and its width is the area divided
    /// by the length. Unlike the elongation, it stays high for curved hairs.
    /// It is about 4 for a square and 5 for a disc.
    pub fn aspect(&self) -> f32 {
        (self.perimeter * self.perimeter) as f32 / (4 * self.area) as f32
    }
}

/// Pixel sides between the component and the background (4-neighbors).
/// `runs` must be in row order and, inside a row, in column order.
fn perimeter(runs: &[Run]) -> usize {
    // Each run has a left and a right side, and a top and a bottom side
    // for each pixel. Where runs of neighbor rows overlap, both lose a side.
    let sides: usize = runs.iter().map(|run| 2 + 2 * run.len()).sum();
    let rows: Vec<&[Run]> = runs.chunk_by(|a, b| a.y == b.y).collect();
    let shared: usize = rows
        .windows(2)
        .filter(|pair| pair[0][0].y + 1 == pair[1][0].y)
        .map(|pair| overlap(pair[0], pair[1]))
        .sum();
    sides - 2 * shared
}

/// Number of columns that the runs of two sorted rows have in common.
fn overlap(above: &[Run], below: &[Run]) -> usize {
    let (mut a, mut b, mut total) = (0, 0, 0);
    while a < above.len() && b < below.len() {
        let start = above[a].x_start.max(below[b].x_start);
        let end = above[a].x_end.min(below[b].x_end);
        total += end.saturating_sub(start) as usize;
        if above[a].x_end < below[b].x_end {
            a += 1;
        } else {
            b += 1;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disc(radius: i32) -> Vec<Run> {
        (-radius..=radius)
            .map(|dy| {
                let half = ((radius * radius - dy * dy) as f32).sqrt() as i32;
                Run {
                    y: (20 + dy) as u32,
                    x_start: (20 - half) as u32,
                    x_end: (21 + half) as u32,
                }
            })
            .collect()
    }

    #[test]
    fn disc_is_round_and_compact() {
        let shape = Shape::of(&disc(6));
        assert!(shape.roundness > 0.8, "{shape:?}");
        assert!(shape.elongation < 1.1, "{shape:?}");
        assert!(shape.aspect() < 6.0, "{shape:?}");
    }

    #[test]
    fn perimeter_counts_sides_of_u_shape() {
        // Two 1x2 columns joined by a 3 px row below them: an U of 7 px.
        let runs = [
            Run {
                y: 0,
                x_start: 0,
                x_end: 1,
            },
            Run {
                y: 0,
                x_start: 2,
                x_end: 3,
            },
            Run {
                y: 1,
                x_start: 0,
                x_end: 1,
            },
            Run {
                y: 1,
                x_start: 2,
                x_end: 3,
            },
            Run {
                y: 2,
                x_start: 0,
                x_end: 3,
            },
        ];
        assert_eq!(perimeter(&runs), 16);
    }

    #[test]
    fn horizontal_line_is_long_and_thin() {
        let shape = Shape::of(&[Run {
            y: 3,
            x_start: 0,
            x_end: 30,
        }]);
        assert_eq!(shape.perimeter, 62);
        assert!(shape.elongation > 25.0, "{shape:?}");
        assert!(shape.aspect() > 30.0, "{shape:?}");
        assert!(shape.direction.0.abs() > 0.99, "{shape:?}");
    }

    #[test]
    fn diagonal_line_points_along_its_axis() {
        let runs: Vec<Run> = (0..20)
            .map(|i| Run {
                y: i,
                x_start: i,
                x_end: i + 2,
            })
            .collect();
        let shape = Shape::of(&runs);
        let (dx, dy) = shape.direction;
        assert!((dx * dy - 0.5).abs() < 0.01, "{shape:?}");
        assert!(shape.aspect() > 10.0, "{shape:?}");
    }
}
