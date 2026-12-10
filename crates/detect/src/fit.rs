//! One line for each side: RANSAC over the edge candidates, then a
//! least-squares refinement on the inliers.

use crate::Side;
use crate::params::DetectParams;
use crate::scanlines::{EdgeCandidate, SideEdges};

/// Fixed seed of the RANSAC sampling, so that each run gives the same result.
const RANSAC_SEED: u64 = 0x5EED_1F17_0000_0001;
/// Two lines whose support differs by less than this share of the larger
/// support count as equal. Then the mean edge strength selects.
const SUPPORT_TIE_SHARE: f32 = 0.1;
/// Shortest distance between two sample points of a RANSAC line, in pixels.
const MIN_SAMPLE_DISTANCE: f32 = 1e-3;

/// Straight line `normal · p = offset`, with a unit `normal`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub normal: [f32; 2],
    pub offset: f32,
}

impl Line {
    /// Line through two points. `None` if the points are almost the same.
    pub fn through(a: [f32; 2], b: [f32; 2]) -> Option<Self> {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = dx.hypot(dy);
        if length < MIN_SAMPLE_DISTANCE {
            return None;
        }
        let normal = [-dy / length, dx / length];
        Some(Self {
            normal,
            offset: dot(normal, a),
        })
    }

    /// Total least-squares line of `points` (smallest sum of squared
    /// perpendicular distances). `None` for fewer than two distinct points.
    pub fn fit(points: &[[f32; 2]]) -> Option<Self> {
        if points.len() < 2 {
            return None;
        }
        let count = points.len() as f64;
        let mean = |axis: usize| points.iter().map(|p| f64::from(p[axis])).sum::<f64>() / count;
        let (mx, my) = (mean(0), mean(1));
        let (mut sxx, mut syy, mut sxy) = (0.0, 0.0, 0.0);
        for point in points {
            let (dx, dy) = (f64::from(point[0]) - mx, f64::from(point[1]) - my);
            sxx += dx * dx;
            syy += dy * dy;
            sxy += dx * dy;
        }
        if sxx + syy < f64::from(MIN_SAMPLE_DISTANCE).powi(2) {
            return None;
        }
        // Angle of the principal axis of the point cloud.
        let angle = 0.5 * (2.0 * sxy).atan2(sxx - syy);
        let normal = [-angle.sin(), angle.cos()];
        Some(Self {
            normal: normal.map(|n| n as f32),
            offset: (normal[0] * mx + normal[1] * my) as f32,
        })
    }

    /// Signed perpendicular distance of `point` to the line.
    pub fn distance(&self, point: [f32; 2]) -> f32 {
        dot(self.normal, point) - self.offset
    }
}

/// Fitted line of one side and its quality.
#[derive(Clone, Debug)]
pub struct SideFit {
    pub side: Side,
    /// `None` if the side has fewer than two scan lines with candidates.
    pub line: Option<Line>,
    /// Share of the scan lines of the side with an inlier.
    pub inlier_ratio: f32,
    /// Mean edge strength of the inliers.
    pub mean_strength: f32,
    /// `true` if the inlier ratio is below the minimum inlier ratio.
    pub weak: bool,
}

/// Fits one line to the candidates of a side.
pub fn fit_side(edges: &SideEdges, params: &DetectParams) -> SideFit {
    let mut candidates = edges.candidates.clone();
    candidates.sort_by_key(|candidate| candidate.scan_line);
    let best = ransac(
        &candidates,
        params.ransac_iterations,
        params.ransac_inlier_distance,
    );
    let line = best
        .as_ref()
        .and_then(|support| Line::fit(&support.points()));
    let (inliers, mean_strength) = best.map_or((0, 0.0), |s| (s.inliers.len(), s.mean_strength));
    let inlier_ratio = inliers as f32 / edges.scan_lines.max(1) as f32;
    SideFit {
        side: edges.side,
        weak: line.is_none() || inlier_ratio < params.min_inlier_ratio,
        line,
        inlier_ratio,
        mean_strength,
    }
}

/// Inliers of one line: at most one candidate for each scan line.
struct Support {
    inliers: Vec<EdgeCandidate>,
    mean_strength: f32,
}

impl Support {
    /// Closest candidate of each scan line within `max_distance` of `line`.
    /// `candidates` must be sorted by scan line.
    fn of(line: &Line, candidates: &[EdgeCandidate], max_distance: f32) -> Self {
        let inliers: Vec<EdgeCandidate> = candidates
            .chunk_by(|a, b| a.scan_line == b.scan_line)
            .filter_map(|scan_line| {
                scan_line
                    .iter()
                    .map(|candidate| (candidate, line.distance(candidate.point).abs()))
                    .filter(|&(_, distance)| distance <= max_distance)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(candidate, _)| *candidate)
            })
            .collect();
        let mean_strength =
            inliers.iter().map(|c| c.strength).sum::<f32>() / inliers.len().max(1) as f32;
        Self {
            inliers,
            mean_strength,
        }
    }

    /// More support wins. Almost equal support: the higher mean strength wins.
    fn is_better_than(&self, other: &Self) -> bool {
        let (own, theirs) = (self.inliers.len() as f32, other.inliers.len() as f32);
        if (own - theirs).abs() >= SUPPORT_TIE_SHARE * own.max(theirs) {
            own > theirs
        } else {
            self.mean_strength > other.mean_strength
        }
    }

    fn points(&self) -> Vec<[f32; 2]> {
        self.inliers
            .iter()
            .map(|candidate| candidate.point)
            .collect()
    }
}

/// RANSAC: lines through two random candidates of different scan lines.
/// Returns the support of the best line. `candidates` must be sorted by scan line.
fn ransac(candidates: &[EdgeCandidate], iterations: usize, max_distance: f32) -> Option<Support> {
    if candidates.len() < 2 {
        return None;
    }
    let mut random = SplitMix64(RANSAC_SEED);
    (0..iterations)
        .filter_map(|_| {
            let a = &candidates[random.below(candidates.len())];
            let b = &candidates[random.below(candidates.len())];
            if a.scan_line == b.scan_line {
                return None;
            }
            let line = Line::through(a.point, b.point)?;
            Some(Support::of(&line, candidates, max_distance))
        })
        .reduce(|best, next| {
            if next.is_better_than(&best) {
                next
            } else {
                best
            }
        })
}

/// Small seeded random generator (SplitMix64). It is enough for the RANSAC
/// sampling and needs no extra dependency.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Random value in `0..bound`. `bound` must not be zero.
    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Polarity;
    use crate::test_scene::{Scene, SceneBuilder, detect_edges};

    /// Largest distance of a fitted line to the true image edge, in proxy pixels.
    const LINE_TOLERANCE: f32 = 0.3;

    fn candidate(scan_line: usize, point: [f32; 2]) -> EdgeCandidate {
        EdgeCandidate {
            scan_line,
            point,
            strength: 0.1,
        }
    }

    fn edges(side: Side, candidates: Vec<EdgeCandidate>, scan_lines: usize) -> SideEdges {
        SideEdges {
            side,
            candidates,
            scan_lines,
            lines_without_rebate: 0,
        }
    }

    fn fits_of(scene: &Scene, polarity: Polarity) -> Vec<SideFit> {
        let params = DetectParams::default();
        detect_edges(scene, polarity)
            .iter()
            .map(|side_edges| fit_side(side_edges, &params))
            .collect()
    }

    /// Point of `line` at the position `along` of the side (y for left and
    /// right, x for top and bottom).
    fn point_on(line: &Line, side: Side, along: f32) -> [f32; 2] {
        let [nx, ny] = line.normal;
        match side {
            Side::Left | Side::Right => [(line.offset - ny * along) / nx, along],
            Side::Top | Side::Bottom => [along, (line.offset - nx * along) / ny],
        }
    }

    /// Largest distance of the fitted line to the true edge over the scan line range.
    fn line_error(scene: &Scene, fit: &SideFit) -> f32 {
        let line = fit.line.expect("the side has a line");
        let length = match fit.side {
            Side::Left | Side::Right => scene.image.height(),
            Side::Top | Side::Bottom => scene.image.width(),
        } as f32;
        [0.1, 0.5, 0.9]
            .map(|share| {
                scene
                    .edge_distance(fit.side, point_on(&line, fit.side, share * length))
                    .abs()
            })
            .into_iter()
            .fold(0.0, f32::max)
    }

    fn assert_on_image_edge(scene: &Scene, fit: &SideFit) {
        assert!(!fit.weak, "{:?} is weak: {fit:?}", fit.side);
        let error = line_error(scene, fit);
        assert!(
            error < LINE_TOLERANCE,
            "{:?}: line error {error} px",
            fit.side
        );
    }

    #[test]
    fn line_through_two_points_has_zero_distance_at_both() {
        let line = Line::through([1.0, 2.0], [4.0, 6.0]).unwrap();
        assert!(line.distance([1.0, 2.0]).abs() < 1e-6);
        assert!(line.distance([4.0, 6.0]).abs() < 1e-6);
        assert!((line.distance([5.0, 2.0]).abs() - 3.2).abs() < 1e-5);
        assert!(Line::through([1.0, 1.0], [1.0, 1.0]).is_none());
    }

    #[test]
    fn least_squares_fits_a_steep_line() {
        // x = 100 + 0.05 y with alternating ±0.1 px offsets.
        let points: Vec<[f32; 2]> = (0..50)
            .map(|i| {
                let y = i as f32 * 4.0;
                let noise = if i % 2 == 0 { 0.1 } else { -0.1 };
                [100.0 + 0.05 * y + noise, y]
            })
            .collect();
        let line = Line::fit(&points).unwrap();
        let expected = Line::through([100.0, 0.0], [110.0, 200.0]).unwrap();
        for y in [0.0, 100.0, 200.0] {
            let point = [100.0 + 0.05 * y, y];
            assert!(line.distance(point).abs() < 0.02, "y {y}");
        }
        assert!((line.normal[0].abs() - expected.normal[0].abs()).abs() < 1e-3);
    }

    #[test]
    fn ransac_ignores_thirty_percent_outliers() {
        let mut random = SplitMix64(7);
        let true_line = Line::through([0.0, 50.0], [400.0, 70.0]).unwrap();
        let candidates: Vec<EdgeCandidate> = (0..100)
            .map(|scan_line| {
                let x = scan_line as f32 * 4.0;
                let y = if scan_line % 10 < 3 {
                    random.below(200) as f32
                } else {
                    50.0 + 0.05 * x
                };
                candidate(scan_line, [x, y])
            })
            .collect();
        let fit = fit_side(&edges(Side::Top, candidates, 100), &DetectParams::default());
        let line = fit.line.unwrap();
        assert!(!fit.weak);
        assert!(
            fit.inlier_ratio >= 0.7 && fit.inlier_ratio < 0.75,
            "{fit:?}"
        );
        for x in [0.0, 200.0, 400.0] {
            let point = [x, 50.0 + 0.05 * x];
            assert!(line.distance(point).abs() < 0.05, "x {x}");
        }
        assert!((line.normal[1].abs() - true_line.normal[1].abs()).abs() < 1e-4);
    }

    #[test]
    fn scan_line_counts_as_inlier_only_once() {
        let candidates: Vec<EdgeCandidate> = (0..10)
            .flat_map(|scan_line| {
                let x = scan_line as f32 * 10.0;
                [-0.3, 0.0, 0.3].map(|dy| candidate(scan_line, [x, 20.0 + dy]))
            })
            .collect();
        let fit = fit_side(&edges(Side::Top, candidates, 50), &DetectParams::default());
        assert!((fit.inlier_ratio - 0.2).abs() < 1e-6, "{fit:?}");
        assert!(fit.weak);
    }

    #[test]
    fn side_without_candidates_is_weak() {
        let fit = fit_side(
            &edges(Side::Left, Vec::new(), 200),
            &DetectParams::default(),
        );
        assert!(fit.weak && fit.line.is_none());
    }

    #[test]
    fn four_lines_match_the_true_edges_for_both_polarities() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            for (frame, holder) in [(0.0, 0.0), (3.0, -1.5), (-4.0, 2.0)] {
                let scene = SceneBuilder::new(polarity)
                    .frame_angle(frame)
                    .holder_angle(holder)
                    .build();
                for fit in fits_of(&scene, polarity) {
                    assert_on_image_edge(&scene, &fit);
                }
            }
        }
    }

    #[test]
    fn edge_print_does_not_move_the_line() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .edge_print()
            .build();
        for fit in fits_of(&scene, Polarity::Negative) {
            assert_on_image_edge(&scene, &fit);
        }
    }

    #[test]
    fn dark_shadows_give_the_image_edge_or_a_weak_side() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .thin_image()
            .dark_shadows()
            .build();
        for fit in fits_of(&scene, Polarity::Negative) {
            assert!(
                fit.weak || line_error(&scene, &fit) < LINE_TOLERANCE,
                "{:?}: line inside the image ({fit:?})",
                fit.side
            );
        }
    }

    #[test]
    fn slide_without_holder_separation_fits_the_image_edges() {
        let scene = SceneBuilder::new(Polarity::Slide)
            .frame_angle(2.0)
            .holder_angle(-1.0)
            .rebate_like_holder()
            .build();
        for fit in fits_of(&scene, Polarity::Slide) {
            assert_on_image_edge(&scene, &fit);
        }
    }
}
