//! Side lines of one frame: RANSAC over the edge candidates of each side,
//! then the rectangle rule (all sides at 90° to each other) with a fit of
//! the position only for the sides that break it.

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

    /// Line of `side` at `angle` (radians, see [`Line::axis_angle`]) and `offset`.
    pub fn at_angle(side: Side, angle: f32, offset: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        let normal = match side {
            Side::Left | Side::Right => [cos, sin],
            Side::Top | Side::Bottom => [-sin, cos],
        };
        Self { normal, offset }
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

    /// Angle of the line relative to the axis of `side` (vertical for left
    /// and right, horizontal for top and bottom), in radians. Positive is
    /// clockwise on the scan (y down), the same for the four sides.
    pub fn axis_angle(&self, side: Side) -> f32 {
        let [nx, ny] = self.normal;
        match side {
            Side::Left | Side::Right => (ny / nx).atan(),
            Side::Top | Side::Bottom => (-nx / ny).atan(),
        }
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
    /// Mean edge strength of the inliers that are image edges. `None` if
    /// all inliers are holder edges, which have no edge strength.
    pub mean_strength: Option<f32>,
    /// `true` if the inlier ratio is below the minimum inlier ratio.
    pub weak: bool,
    /// `true` if the side is not weak and most of its inliers are holder-edge
    /// candidates: the holder, not the image edge, limits the side.
    pub holder_limited: bool,
}

impl SideFit {
    fn new(
        edges: &SideEdges,
        line: Option<Line>,
        support: Option<Support>,
        params: &DetectParams,
    ) -> Self {
        let (inliers, mean_strength) =
            support.map_or((0, None), |s| (s.inliers.len(), s.mean_strength));
        let inlier_ratio = inliers as f32 / edges.scan_lines.max(1) as f32;
        Self {
            side: edges.side,
            weak: line.is_none() || inlier_ratio < params.min_inlier_ratio,
            line,
            inlier_ratio,
            mean_strength,
            holder_limited: false,
        }
    }

    /// Weight of the side angle in the frame angle. A fit of holder edges
    /// only (mounted slide) has no strength, so only its inlier ratio counts;
    /// such fits are never mixed with fits of image edges.
    fn weight(&self) -> f32 {
        self.inlier_ratio * self.mean_strength.unwrap_or(1.0)
    }

    /// Angle of a side that is not weak, relative to its axis, in radians.
    fn good_angle(&self) -> Option<f32> {
        self.line
            .filter(|_| !self.weak)
            .map(|line| line.axis_angle(self.side))
    }
}

/// Side lines of one frame and the frame angle that they agree on.
#[derive(Clone, Debug)]
pub struct FrameFit {
    /// One fit for each side, in the order of the input.
    pub sides: Vec<SideFit>,
    /// Angle of the image area relative to the scan axes, in degrees,
    /// positive clockwise. `None` if no side is good: then all sides are weak.
    pub angle_deg: Option<f32>,
}

/// Fits the side lines of one frame with the rectangle rule.
///
/// Each side gets its own RANSAC line first. The good sides (not weak) give
/// the frame angle: the weighted median of their angles. A side that is weak
/// or more than the rectangle tolerance from the frame angle is fitted again
/// with its direction fixed to the frame angle, so that only its position is
/// searched. That fit also uses the holder-edge candidates of the side.
///
/// If no side is good, the holder-edge candidates alone give the frame
/// angle (a mounted slide: the mount opening is the crop). Otherwise the
/// holder edges never change the angle.
pub fn fit_frame(edges: &[SideEdges], params: &DetectParams) -> FrameFit {
    let mut sides: Vec<SideFit> = edges.iter().map(|side| fit_side(side, params)).collect();
    let tolerance = params.rectangle_tolerance_deg.to_radians();
    let angle = frame_angle(&sides, tolerance).or_else(|| {
        let holder_fits: Vec<SideFit> = edges
            .iter()
            .map(|side| fit_free(side, &side.holder_edges, params))
            .collect();
        frame_angle(&holder_fits, tolerance)
    });
    let Some(angle) = angle else {
        return FrameFit {
            sides,
            angle_deg: None,
        };
    };
    for (fit, side_edges) in sides.iter_mut().zip(edges) {
        let agrees = fit
            .good_angle()
            .is_some_and(|side_angle| (side_angle - angle).abs() <= tolerance);
        if !agrees {
            *fit = fit_side_at_angle(side_edges, angle, params);
        }
    }
    FrameFit {
        sides,
        angle_deg: Some(angle.to_degrees()),
    }
}

/// Frame angle from the good sides, in radians: the weighted mean of the
/// side angles within `tolerance` of their weighted median. The median
/// rejects a side that disagrees. The mean then averages the sides that
/// agree: the edges of a real frame are not exactly parallel, so one side
/// alone can be off by a few tenths of a degree.
fn frame_angle(sides: &[SideFit], tolerance: f32) -> Option<f32> {
    let angles: Vec<(f32, f32)> = sides
        .iter()
        .filter_map(|fit| Some((fit.good_angle()?, fit.weight())))
        .collect();
    let median = weighted_median(angles.iter().copied())?;
    let (sum, total) = angles
        .iter()
        .filter(|&&(angle, _)| (angle - median).abs() <= tolerance)
        .fold((0.0, 0.0), |(sum, total), &(angle, weight)| {
            (sum + angle * weight, total + weight)
        });
    Some(if total > 0.0 { sum / total } else { median })
}

/// Fits one line to the candidates of a side. RANSAC rejects the sample
/// lines at more than the largest rotation from the side axis.
pub fn fit_side(edges: &SideEdges, params: &DetectParams) -> SideFit {
    fit_free(edges, &edges.candidates, params)
}

/// RANSAC line of `candidates`, which belong to the side of `edges`.
fn fit_free(edges: &SideEdges, candidates: &[EdgeCandidate], params: &DetectParams) -> SideFit {
    let candidates = sorted(candidates.to_vec());
    let gate = Gate {
        side: edges.side,
        max_angle: params.max_rotation_deg.to_radians(),
    };
    let best = ransac(
        &candidates,
        gate,
        params.ransac_iterations,
        params.ransac_inlier_distance,
    );
    let line = best
        .as_ref()
        .and_then(|support| Line::fit(&support.points()));
    SideFit::new(edges, line, best, params)
}

/// Fits the line of a side with its direction fixed to `angle` (radians,
/// relative to the side axis). Only the offset is searched: the offset of
/// each candidate is a hypothesis, the one with the best support wins (same
/// rules as RANSAC), and the mean offset of its inliers is the result.
/// The holder-edge candidates take part, on the scan lines without rebate
/// and without an image edge just inside the holder: such an image edge is
/// the limit of the side, and the holder edge would compete with it.
fn fit_side_at_angle(edges: &SideEdges, angle: f32, params: &DetectParams) -> SideFit {
    let holder_edges = edges.holder_edges.iter().filter(|holder| {
        !edges
            .candidates
            .iter()
            .any(|candidate| candidate.scan_line == holder.scan_line)
    });
    let candidates = sorted(
        edges
            .candidates
            .iter()
            .chain(holder_edges)
            .copied()
            .collect(),
    );
    let direction = Line::at_angle(edges.side, angle, 0.0);
    let best = candidates
        .iter()
        .map(|candidate| {
            let line = Line::at_angle(edges.side, angle, direction.distance(candidate.point));
            Support::of(&line, &candidates, params.ransac_inlier_distance)
        })
        .reduce(|best, next| {
            if next.is_better_than(&best) {
                next
            } else {
                best
            }
        });
    let line = best.as_ref().map(|support| {
        let offsets: Vec<f32> = support
            .inliers
            .iter()
            .map(|inlier| direction.distance(inlier.point))
            .collect();
        let offset = offsets.iter().sum::<f32>() / offsets.len() as f32;
        Line::at_angle(edges.side, angle, offset)
    });
    let holder_inliers = best.as_ref().map_or(0, |support| {
        support
            .inliers
            .iter()
            .filter(|inlier| inlier.is_holder_edge())
            .count()
    });
    let inliers = best.as_ref().map_or(0, |support| support.inliers.len());
    let mut fit = SideFit::new(edges, line, best, params);
    fit.holder_limited = !fit.weak && 2 * holder_inliers > inliers;
    fit
}

fn sorted(mut candidates: Vec<EdgeCandidate>) -> Vec<EdgeCandidate> {
    candidates.sort_by_key(|candidate| candidate.scan_line);
    candidates
}

/// Value where the cumulative weight first reaches half of the total weight.
fn weighted_median(values: impl Iterator<Item = (f32, f32)>) -> Option<f32> {
    let mut values: Vec<(f32, f32)> = values.collect();
    values.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = values.iter().map(|&(_, weight)| weight).sum::<f32>() / 2.0;
    let mut cumulative = 0.0;
    values.into_iter().find_map(|(value, weight)| {
        cumulative += weight;
        (cumulative >= half).then_some(value)
    })
}

/// Inliers of one line: at most one candidate for each scan line.
struct Support {
    inliers: Vec<EdgeCandidate>,
    mean_strength: Option<f32>,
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
        let edges: Vec<f32> = inliers
            .iter()
            .filter(|c| !c.is_holder_edge())
            .map(|c| c.strength)
            .collect();
        let mean_strength =
            (!edges.is_empty()).then(|| edges.iter().sum::<f32>() / edges.len() as f32);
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
            // `None` (holder edges only) loses against any image edge.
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

/// Angle gate of the RANSAC sample lines: the side lines are roughly
/// parallel to the scan axes. It only rejects lines and never sets the angle.
#[derive(Clone, Copy)]
struct Gate {
    side: Side,
    /// Largest angle to the side axis, in radians.
    max_angle: f32,
}

/// RANSAC: lines through two random candidates of different scan lines that
/// pass the angle gate. Returns the support of the best line. `candidates`
/// must be sorted by scan line.
fn ransac(
    candidates: &[EdgeCandidate],
    gate: Gate,
    iterations: usize,
    max_distance: f32,
) -> Option<Support> {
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
            if line.axis_angle(gate.side).abs() > gate.max_angle {
                return None;
            }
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
            holder_edges: Vec::new(),
        }
    }

    fn fits_of(scene: &Scene, polarity: Polarity) -> Vec<SideFit> {
        let params = DetectParams::default();
        fit_frame(&detect_edges(scene, polarity), &params).sides
    }

    /// Point on the true edge of `side` of a 420 × 280 px rectangle around
    /// (300, 200), turned clockwise by `angle_deg`. `along` goes from −1 to 1.
    fn rectangle_point(side: Side, angle_deg: f32, along: f32) -> [f32; 2] {
        let (u, v) = match side {
            Side::Left => (-210.0, 140.0 * along),
            Side::Right => (210.0, 140.0 * along),
            Side::Top => (210.0 * along, -140.0),
            Side::Bottom => (210.0 * along, 140.0),
        };
        let (sin, cos) = angle_deg.to_radians().sin_cos();
        [300.0 + u * cos - v * sin, 200.0 + u * sin + v * cos]
    }

    /// Point at `inward` px from the true edge of `side` toward the center.
    fn inside_point(side: Side, angle_deg: f32, along: f32, inward: f32) -> [f32; 2] {
        let edge = rectangle_point(side, angle_deg, along);
        let normal = Line::at_angle(side, angle_deg.to_radians(), 0.0).normal;
        let toward = dot(normal, [300.0 - edge[0], 200.0 - edge[1]]).signum();
        [
            edge[0] + toward * inward * normal[0],
            edge[1] + toward * inward * normal[1],
        ]
    }

    /// Position of scan line `index` of 200 along the side, from −0.8 to 0.8.
    fn along(index: usize) -> f32 {
        -0.8 + 1.6 * index as f32 / 199.0
    }

    /// Largest distance of `line` to the true edge of `side` of the rectangle.
    fn rectangle_error(line: &Line, side: Side, angle_deg: f32) -> f32 {
        [-0.8, 0.0, 0.8]
            .map(|t| line.distance(rectangle_point(side, angle_deg, t)).abs())
            .into_iter()
            .fold(0.0, f32::max)
    }

    /// Side edges with a true candidate on each scan line where `on_edge` is
    /// `true`, plus the `extra` candidates of each scan line.
    fn rectangle_edges(
        side: Side,
        angle_deg: f32,
        on_edge: impl Fn(usize) -> bool,
        extra: impl Fn(usize) -> Vec<EdgeCandidate>,
    ) -> SideEdges {
        let candidates = (0..200)
            .flat_map(|scan_line| {
                let mut found = extra(scan_line);
                if on_edge(scan_line) {
                    found.push(candidate(
                        scan_line,
                        rectangle_point(side, angle_deg, along(scan_line)),
                    ));
                }
                found
            })
            .collect();
        edges(side, candidates, 200)
    }

    fn assert_parallel_to_frame(frame: &FrameFit, fit: &SideFit) {
        let angle = fit.line.unwrap().axis_angle(fit.side).to_degrees();
        let frame_angle = frame.angle_deg.unwrap();
        assert!(
            (angle - frame_angle).abs() < 1e-3,
            "{:?}: angle {angle}°, frame {frame_angle}°",
            fit.side
        );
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

    #[test]
    fn axis_angle_is_the_same_for_all_sides_of_a_turned_rectangle() {
        for side in Side::ALL {
            let line = Line::through(
                rectangle_point(side, 2.5, -1.0),
                rectangle_point(side, 2.5, 1.0),
            )
            .unwrap();
            let angle = line.axis_angle(side).to_degrees();
            assert!((angle - 2.5).abs() < 1e-3, "{side:?}: {angle}°");
            let fixed = Line::at_angle(side, line.axis_angle(side), line.offset);
            assert!((fixed.axis_angle(side) - line.axis_angle(side)).abs() < 1e-6);
        }
    }

    #[test]
    fn angle_gate_rejects_a_strong_edge_at_fifteen_degrees() {
        // 40% true edge at 0°, 70% stronger straight edge at 15° inside the image.
        let steep = Line::at_angle(Side::Top, 15f32.to_radians(), 0.0);
        let candidates: Vec<EdgeCandidate> = (0..200)
            .flat_map(|scan_line| {
                let x = 100.0 + 2.0 * scan_line as f32;
                let mut found = Vec::new();
                if scan_line % 10 < 4 {
                    found.push(candidate(scan_line, [x, 60.0]));
                }
                if scan_line % 10 < 7 {
                    // Point of the steep line through (300, 120).
                    let y = 120.0 + (steep.normal[0] / steep.normal[1]) * (300.0 - x);
                    found.push(EdgeCandidate {
                        strength: 0.5,
                        ..candidate(scan_line, [x, y])
                    });
                }
                found
            })
            .collect();
        let fit = fit_side(&edges(Side::Top, candidates, 200), &DetectParams::default());
        let angle = fit.line.unwrap().axis_angle(Side::Top).to_degrees();
        assert!(angle.abs() < 1.0, "line at {angle}°: {fit:?}");
        assert!((fit.inlier_ratio - 0.4).abs() < 1e-6, "{fit:?}");
    }

    #[test]
    fn rotated_holder_does_not_give_the_frame_angle() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(0.5)
            .holder_angle(3.0)
            .build();
        let frame = fit_frame(
            &detect_edges(&scene, Polarity::Negative),
            &DetectParams::default(),
        );
        for fit in &frame.sides {
            assert_on_image_edge(&scene, fit);
            let angle = fit.line.unwrap().axis_angle(fit.side).to_degrees();
            assert!((angle - 0.5).abs() < 0.1, "{:?}: {angle}°", fit.side);
        }
        let angle = frame.angle_deg.unwrap();
        assert!((angle - 0.5).abs() < 0.05, "frame angle {angle}°");
    }

    #[test]
    fn false_straight_edge_at_three_degrees_is_replaced() {
        let angle_deg = 1.0;
        let false_edge = |scan_line: usize| {
            // Stronger straight edge 3° from the frame, 15 px inside at the middle.
            let point = inside_point(Side::Right, angle_deg + 3.0, along(scan_line), 15.0);
            vec![EdgeCandidate {
                strength: 0.3,
                ..candidate(scan_line, point)
            }]
        };
        let all_edges: Vec<SideEdges> = Side::ALL
            .map(|side| match side {
                Side::Right => rectangle_edges(side, angle_deg, |_| true, false_edge),
                _ => rectangle_edges(side, angle_deg, |_| true, |_| Vec::new()),
            })
            .to_vec();
        let independent = fit_side(&all_edges[3], &DetectParams::default());
        let independent_angle = independent
            .line
            .unwrap()
            .axis_angle(Side::Right)
            .to_degrees();
        assert!((independent_angle - 4.0).abs() < 0.1, "{independent:?}");

        let frame = fit_frame(&all_edges, &DetectParams::default());
        assert!((frame.angle_deg.unwrap() - angle_deg).abs() < 1e-3);
        for fit in &frame.sides {
            assert!(!fit.weak, "{fit:?}");
            let error = rectangle_error(&fit.line.unwrap(), fit.side, angle_deg);
            assert!(error < LINE_TOLERANCE, "{:?}: {error} px", fit.side);
        }
        assert_parallel_to_frame(&frame, &frame.sides[3]);
    }

    #[test]
    fn one_good_side_sets_the_direction_of_the_others() {
        let angle_deg = 2.0;
        let mut random = SplitMix64(11);
        let all_edges: Vec<SideEdges> = Side::ALL
            .map(|side| {
                if side == Side::Top {
                    return rectangle_edges(side, angle_deg, |_| true, |_| Vec::new());
                }
                // 25% true candidates, two random outliers on every scan line.
                let depths: Vec<f32> = (0..400).map(|_| random.below(120) as f32 + 1.0).collect();
                rectangle_edges(
                    side,
                    angle_deg,
                    |scan_line| scan_line % 4 == 0,
                    |scan_line| {
                        (0..2)
                            .map(|k| {
                                let inward = depths[2 * scan_line + k];
                                let point = inside_point(side, angle_deg, along(scan_line), inward);
                                candidate(scan_line, point)
                            })
                            .collect()
                    },
                )
            })
            .to_vec();
        let frame = fit_frame(&all_edges, &DetectParams::default());
        assert!((frame.angle_deg.unwrap() - angle_deg).abs() < 1e-3);
        for fit in &frame.sides {
            let error = rectangle_error(&fit.line.unwrap(), fit.side, angle_deg);
            assert!(
                error < LINE_TOLERANCE,
                "{:?}: {error} px ({fit:?})",
                fit.side
            );
            assert_parallel_to_frame(&frame, fit);
            assert_eq!(fit.weak, fit.side != Side::Top, "{fit:?}");
        }
    }

    #[test]
    fn no_accepted_side_is_off_the_frame_angle() {
        let params = DetectParams::default();
        let mut random = SplitMix64(23);
        for _ in 0..30 {
            let angle_deg = random.below(1000) as f32 / 100.0 - 5.0;
            let all_edges: Vec<SideEdges> = Side::ALL
                .map(|side| {
                    let share = random.below(10);
                    let wrong_deg = angle_deg + random.below(600) as f32 / 100.0 - 3.0;
                    let inward = random.below(30) as f32;
                    rectangle_edges(
                        side,
                        angle_deg,
                        |scan_line| scan_line % 10 < share,
                        |scan_line| {
                            vec![candidate(
                                scan_line,
                                inside_point(side, wrong_deg, along(scan_line), inward),
                            )]
                        },
                    )
                })
                .to_vec();
            let frame = fit_frame(&all_edges, &params);
            let Some(frame_angle) = frame.angle_deg else {
                assert!(frame.sides.iter().all(|fit| fit.weak));
                continue;
            };
            for fit in frame.sides.iter().filter(|fit| !fit.weak) {
                let angle = fit.line.unwrap().axis_angle(fit.side).to_degrees();
                assert!(
                    (angle - frame_angle).abs() <= params.rectangle_tolerance_deg + 1e-4,
                    "{:?}: {angle}° against {frame_angle}°",
                    fit.side
                );
            }
        }
    }

    #[test]
    fn holder_edges_limit_a_side_without_changing_its_strength() {
        // Scan lines 0–119: holder edges at y = 10. Lines 120–199: image edges.
        let holder = |line: usize| EdgeCandidate {
            scan_line: line,
            point: [100.0 + line as f32, 10.0],
            strength: 0.0,
        };
        let mut side = edges(
            Side::Top,
            (120..200)
                .map(|line| candidate(line, [100.0 + line as f32, 10.0]))
                .collect(),
            200,
        );
        side.holder_edges = (0..120).map(holder).collect();
        let fit = fit_side_at_angle(&side, 0.0, &DetectParams::default());
        assert!(!fit.weak && fit.holder_limited, "{fit:?}");
        let strength = fit.mean_strength.unwrap();
        assert!((strength - 0.1).abs() < 1e-6, "strength {strength}");

        side.candidates.clear();
        let fit = fit_side_at_angle(&side, 0.0, &DetectParams::default());
        assert!(fit.holder_limited, "{fit:?}");
        assert_eq!(fit.mean_strength, None);
    }

    #[test]
    fn without_a_good_side_all_sides_stay_weak() {
        let all_edges: Vec<SideEdges> = Side::ALL
            .map(|side| rectangle_edges(side, 0.0, |scan_line| scan_line % 10 == 0, |_| Vec::new()))
            .to_vec();
        let frame = fit_frame(&all_edges, &DetectParams::default());
        assert_eq!(frame.angle_deg, None);
        for (fit, side_edges) in frame.sides.iter().zip(&all_edges) {
            assert!(fit.weak);
            assert_eq!(
                fit.line,
                fit_side(side_edges, &DetectParams::default()).line
            );
        }
    }
}
