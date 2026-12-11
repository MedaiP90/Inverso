//! Edge candidates of one side, found with 1D scan lines from the scan
//! border to the scan center.

use std::ops::{Range, RangeInclusive};

use crate::gradient::Gradients;
use crate::masks::FrameMasks;
use crate::params::DetectParams;
use crate::proxy::Proxy;
use crate::{Polarity, Side};

/// Smallest run of non-rebate pixels after a rebate pixel for a transition
/// (a run of more than 8 px).
const MIN_TRANSITION_RUN: usize = 9;
/// Distance from the gradient peak, in proxy pixels, of the two luminance
/// samples that give the rebate level and the image level.
const LEVEL_OFFSET: usize = 3;
/// Extra search depth, in proxy pixels, so that the edge of a fully rotated
/// frame stays inside the first-pass window.
const SEARCH_GUARD: f32 = 10.0;
/// The two density windows of the step test start `STEP_NEAR` and end
/// `STEP_FAR` proxy pixels from the edge center, one on each side.
const STEP_NEAR: usize = 3;
const STEP_FAR: usize = 9;

/// One possible edge point of a side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeCandidate {
    /// Index of the scan line that found the candidate.
    pub scan_line: usize,
    /// Sub-pixel position in proxy coordinates: pixel (x, y) covers
    /// `[x, x + 1) × [y, y + 1)`.
    pub point: [f32; 2],
    /// Edge strength (signed inward density gradient). Above 0.0 for an
    /// image edge, and below `G_min` only for a weak edge at the rebate
    /// boundary with a clear density step. 0.0 for a holder-edge candidate,
    /// which is not an image edge.
    pub strength: f32,
}

impl EdgeCandidate {
    /// `true` for a candidate on the inner edge of the holder.
    pub fn is_holder_edge(&self) -> bool {
        self.strength == 0.0
    }
}

/// Edge candidates of one side.
#[derive(Clone, Debug)]
pub struct SideEdges {
    pub side: Side,
    /// Candidates of all scan lines, outermost first within each scan line.
    pub candidates: Vec<EdgeCandidate>,
    /// Number of scan lines on the side.
    pub scan_lines: usize,
    /// Number of scan lines without a rebate pixel in their search range.
    pub lines_without_rebate: usize,
    /// One candidate on the inner edge of `holder_mask` for each scan line
    /// without rebate that starts in the holder: there the holder limits the
    /// side, unless the scan line also has an image candidate just inside
    /// the holder. Its strength is 0.0, because it is not an image edge.
    pub holder_edges: Vec<EdgeCandidate>,
}

/// Class of one pixel along a scan line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Label {
    /// In `holder_mask` or `backlight_mask`: skipped, and it ends a run.
    Masked,
    Rebate,
    Other,
}

/// Geometry of the scan lines of one side. `along` is the position on the
/// side, `depth` the distance from the scan border in the inward direction.
struct SideFrame {
    side: Side,
    width: usize,
    height: usize,
}

impl SideFrame {
    /// Length of the side.
    fn side_length(&self) -> usize {
        match self.side {
            Side::Left | Side::Right => self.height,
            Side::Top | Side::Bottom => self.width,
        }
    }

    /// Proxy size along the inward direction.
    fn across(&self) -> usize {
        match self.side {
            Side::Left | Side::Right => self.width,
            Side::Top | Side::Bottom => self.height,
        }
    }

    /// Pixel at (`along`, `depth`).
    fn pixel(&self, along: usize, depth: usize) -> (usize, usize) {
        match self.side {
            Side::Left => (depth, along),
            Side::Right => (self.width - 1 - depth, along),
            Side::Top => (along, depth),
            Side::Bottom => (along, self.height - 1 - depth),
        }
    }

    /// Continuous proxy position of the pixel center at (`along`, `depth`).
    fn point(&self, along: usize, depth: f32) -> [f32; 2] {
        let along = along as f32 + 0.5;
        let (width, height) = (self.width as f32, self.height as f32);
        match self.side {
            Side::Left => [depth + 0.5, along],
            Side::Right => [width - 0.5 - depth, along],
            Side::Top => [along, depth + 0.5],
            Side::Bottom => [along, height - 0.5 - depth],
        }
    }
}

/// Finds the edge candidates of `side`.
///
/// `expected_depth` is the roll median position of the side (distance from
/// the scan border, in proxy pixels) for the second pass. Then only a narrow
/// window around it is searched.
pub fn scan_side(
    proxy: &Proxy,
    gradients: &Gradients,
    masks: &FrameMasks,
    polarity: Polarity,
    side: Side,
    params: &DetectParams,
    expected_depth: Option<f32>,
) -> SideEdges {
    let scanner = Scanner {
        frame: SideFrame {
            side,
            width: gradients.width(),
            height: gradients.height(),
        },
        luminance: proxy.luminance(),
        density: proxy.blurred_density(),
        gradients,
        masks,
        polarity,
        params,
        expected_depth,
    };
    let count = params.scan_lines_per_side;
    let mut candidates = Vec::new();
    let mut lines_without_rebate = 0;
    let mut holder_edges = Vec::new();
    for scan_line in 0..count {
        match scanner.scan(scan_line) {
            Some(found) => candidates.extend(found),
            None => {
                lines_without_rebate += 1;
                if let Some(holder_edge) = scanner.holder_edge(scan_line) {
                    candidates.extend(scanner.image_edge_after_holder(&holder_edge));
                    holder_edges.push(holder_edge);
                }
            }
        }
    }
    SideEdges {
        side,
        candidates,
        scan_lines: count,
        lines_without_rebate,
        holder_edges,
    }
}

/// Inputs of the scan lines of one side.
struct Scanner<'a> {
    frame: SideFrame,
    luminance: &'a [f32],
    density: &'a [f32],
    gradients: &'a Gradients,
    masks: &'a FrameMasks,
    polarity: Polarity,
    params: &'a DetectParams,
    expected_depth: Option<f32>,
}

impl Scanner<'_> {
    /// Candidates of one scan line, or `None` if the search range has no rebate.
    fn scan(&self, scan_line: usize) -> Option<Vec<EdgeCandidate>> {
        let along = self.along(scan_line);
        let labels = self.labels(along);
        let range = self.search_range(&labels, along);
        if !labels[range.clone()].contains(&Label::Rebate) {
            return None;
        }
        let mut candidates: Vec<EdgeCandidate> = Vec::new();
        for transition in range.filter(|&depth| is_transition(&labels, depth)) {
            if candidates.len() == self.params.candidates_per_scan_line {
                break;
            }
            let window = self.params.edge_search_window;
            let depths = transition.saturating_sub(window)..=transition + window;
            let Some((depth, strength)) =
                self.refine(&labels, along, depths)
                    .filter(|&(_, strength)| {
                        self.is_valid_rebate_edge(&labels, along, transition, strength)
                    })
            else {
                continue;
            };
            let point = self.frame.point(along, depth);
            // Two close transitions can find the same gradient peak.
            if candidates.last().is_some_and(|last| last.point == point) {
                continue;
            }
            candidates.push(EdgeCandidate {
                scan_line,
                point,
                strength,
            });
        }
        Some(candidates)
    }

    /// `true` if the gradient peak of a rebate transition is a valid edge:
    /// at least `G_min`, or above 0.0 with a density step across the
    /// transition of at least half the rebate tolerance. On thin negatives
    /// the image next to the rebate is only a little denser than the film
    /// base, so the blurred gradient of a true edge can stay below `G_min`.
    fn is_valid_rebate_edge(
        &self,
        labels: &[Label],
        along: usize,
        transition: usize,
        strength: f32,
    ) -> bool {
        strength >= self.params.min_gradient
            || (strength > 0.0
                && self
                    .density_step(labels, along, transition + 1)
                    .is_some_and(|step| step >= 0.5 * self.params.rebate_tolerance))
    }

    /// Density step across an edge at `center`, with the sign of a valid edge
    /// (as `Gradients::edge_strength`): mean level inside minus mean level
    /// outside, each over a short window away from the edge. `None` if a
    /// window is masked or outside the scan line.
    fn density_step(&self, labels: &[Label], along: usize, center: usize) -> Option<f32> {
        let level = |depths: Range<usize>| {
            if labels.get(depths.clone())?.contains(&Label::Masked) {
                return None;
            }
            let count = depths.len() as f32;
            let sum: f32 = depths
                .map(|depth| {
                    let (x, y) = self.frame.pixel(along, depth);
                    self.density[y * self.frame.width + x]
                })
                .sum();
            Some(sum / count)
        };
        let outside = level(center.checked_sub(STEP_FAR)?..center - STEP_NEAR)?;
        let inside = level(center + STEP_NEAR..center + STEP_FAR)?;
        Some(match self.polarity {
            Polarity::Negative => inside - outside,
            Polarity::Slide => outside - inside,
        })
    }

    /// Candidate on the boundary between the holder and the first pixel
    /// outside `holder_mask`. `None` if the scan line does not start in the
    /// holder, or if the holder covers it up to the scan center.
    fn holder_edge(&self, scan_line: usize) -> Option<EdgeCandidate> {
        let along = self.along(scan_line);
        let depth = self.holder_end(along);
        (depth > 0 && depth < self.frame.across() / 2).then(|| EdgeCandidate {
            scan_line,
            point: self.frame.point(along, depth as f32 - 0.5),
            strength: 0.0,
        })
    }

    /// Image edge of a negative just inside the holder, on a scan line where
    /// the rebate mask does not find the film base strip. The holder edge
    /// is out of focus (it is not on the film plane), so its blur makes the
    /// strip denser than the film base. The search goes past the holder ramp
    /// (density falls inward) and takes the strongest valid edge within the
    /// edge search window. Slides are not searched: there the holder, the
    /// rebate, and the image all get less dense inward, so the end of the
    /// holder ramp is not clear.
    fn image_edge_after_holder(&self, holder_edge: &EdgeCandidate) -> Option<EdgeCandidate> {
        if self.polarity != Polarity::Negative {
            return None;
        }
        let along = self.along(holder_edge.scan_line);
        let holder_end = self.holder_end(along);
        let labels = self.labels(along);
        let strength = |depth: usize| {
            let (x, y) = self.frame.pixel(along, depth);
            self.gradients
                .edge_strength(self.frame.side, self.polarity, x, y)
        };
        let ramp_end = (holder_end..labels.len())
            .take_while(|&depth| labels[depth] != Label::Masked)
            .find(|&depth| strength(depth) >= 0.0)?;
        let depths = ramp_end..=ramp_end + self.params.edge_search_window;
        let (depth, strength) = self
            .refine(&labels, along, depths)
            .filter(|&(_, strength)| strength >= self.params.min_gradient)?;
        Some(EdgeCandidate {
            scan_line: holder_edge.scan_line,
            point: self.frame.point(along, depth),
            strength,
        })
    }

    /// Depth of the first pixel outside `holder_mask`, or the scan center.
    fn holder_end(&self, along: usize) -> usize {
        let center = self.frame.across() / 2;
        (0..center)
            .find(|&depth| {
                let (x, y) = self.frame.pixel(along, depth);
                !self.masks.holder.get(x, y)
            })
            .unwrap_or(center)
    }

    /// Position of the scan line on the side, equally spaced over the scan
    /// line range of the side length.
    fn along(&self, scan_line: usize) -> usize {
        let length = self.frame.side_length() as f32;
        let (start, end) = (self.params.scan_line_start, self.params.scan_line_end);
        let step = (end - start) / (self.params.scan_lines_per_side.max(2) - 1) as f32;
        let along = length * (start + step * scan_line as f32);
        (along as usize).min(self.frame.side_length() - 1)
    }

    /// Labels from the scan border up to the scan center.
    fn labels(&self, along: usize) -> Vec<Label> {
        (0..self.frame.across() / 2)
            .map(|depth| {
                let (x, y) = self.frame.pixel(along, depth);
                if self.masks.holder.get(x, y) || self.masks.backlight.get(x, y) {
                    Label::Masked
                } else if self.masks.rebate.get(x, y) {
                    Label::Rebate
                } else {
                    Label::Other
                }
            })
            .collect()
    }

    /// Depths to search for transitions.
    ///
    /// First pass: from the first pixel outside `holder_mask`, deep enough for
    /// the widest rebate plus the edge shift of a frame at the largest rotation.
    /// Second pass: a narrow window around the expected depth.
    fn search_range(&self, labels: &[Label], along: usize) -> Range<usize> {
        let center = labels.len();
        let across = self.frame.across() as f32;
        if let Some(expected) = self.expected_depth {
            let half_window = self.params.second_pass_window * across;
            let start = (expected - half_window).max(0.0) as usize;
            let end = ((expected + half_window).ceil() as usize + 1).min(center);
            return start.min(end)..end;
        }
        let start = self.holder_end(along);
        let range_half = (self.params.scan_line_end - self.params.scan_line_start) / 2.0;
        let rotation_shift = self.params.max_rotation_deg.to_radians().tan()
            * range_half
            * self.frame.side_length() as f32;
        let depth = self.params.edge_search_depth * across + rotation_shift + SEARCH_GUARD;
        start..(start + depth as usize).min(center)
    }

    /// Strongest edge (largest edge strength) at the unmasked `depths`,
    /// refined to sub-pixel depth. The caller checks the strength.
    fn refine(
        &self,
        labels: &[Label],
        along: usize,
        depths: RangeInclusive<usize>,
    ) -> Option<(f32, f32)> {
        let strength = |depth: usize| {
            matches!(labels.get(depth), Some(label) if *label != Label::Masked).then(|| {
                let (x, y) = self.frame.pixel(along, depth);
                self.gradients
                    .edge_strength(self.frame.side, self.polarity, x, y)
            })
        };
        let (peak, peak_strength) = depths
            .filter_map(|depth| strength(depth).map(|value| (depth, value)))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        let depth = self
            .linear_crossing(labels, along, peak)
            .unwrap_or(peak as f32);
        Some((depth, peak_strength))
    }

    /// Sub-pixel depth where the linear luminance crosses the middle between
    /// the levels on the two sides of the peak.
    ///
    /// Pixel averaging is linear, so in density a high-contrast edge moves
    /// toward its dark side (up to a few tenths of a pixel). The middle of
    /// the linear levels has no such bias. `None` if a sample is masked or
    /// the luminance does not cross the middle.
    fn linear_crossing(&self, labels: &[Label], along: usize, peak: usize) -> Option<f32> {
        let first = peak.checked_sub(LEVEL_OFFSET)?;
        let samples = labels.get(first..=peak + LEVEL_OFFSET)?;
        if samples.contains(&Label::Masked) {
            return None;
        }
        let values: Vec<f32> = (first..=peak + LEVEL_OFFSET)
            .map(|depth| {
                let (x, y) = self.frame.pixel(along, depth);
                self.luminance[y * self.frame.width + x]
            })
            .collect();
        let offset = middle_crossing(&values)?;
        Some(first as f32 + offset)
    }
}

/// `true` if `depth` is a rebate pixel followed by a long run of non-rebate pixels.
fn is_transition(labels: &[Label], depth: usize) -> bool {
    labels[depth] == Label::Rebate
        && labels
            .get(depth + 1..=depth + MIN_TRANSITION_RUN)
            .is_some_and(|run| run.iter().all(|&label| label == Label::Other))
}

/// Position (in samples) where `values` first cross the middle between the
/// first and the last value, with linear interpolation.
fn middle_crossing(values: &[f32]) -> Option<f32> {
    let (&first, &last) = (values.first()?, values.last()?);
    let middle = 0.5 * (first + last);
    values.windows(2).enumerate().find_map(|(index, pair)| {
        let (a, b) = (pair[0] - middle, pair[1] - middle);
        (a * b <= 0.0 && a != b).then(|| index as f32 + a / (a - b))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_scene::{FAINT_EDGE_WIDTH, Scene, SceneBuilder, detect_edges};

    /// Largest distance of a candidate to the true image edge in a clean scene.
    const CLEAN_TOLERANCE: f32 = 1.0;

    /// Asserts that each side has candidates and that each candidate lies on
    /// an image edge. Scan lines near a corner can pass outside the image
    /// area and find the next side: that is a true edge, which the line fit
    /// rejects as an outlier.
    fn assert_all_on_image_edge(scene: &Scene, edges: &[SideEdges]) {
        for side_edges in edges {
            assert!(!side_edges.candidates.is_empty(), "{:?}", side_edges.side);
            for candidate in &side_edges.candidates {
                let on_edge = Side::ALL.iter().any(|&side| {
                    scene.edge_distance(side, candidate.point).abs() < CLEAN_TOLERANCE
                });
                assert!(
                    on_edge,
                    "{:?}: candidate {:?} is not on an image edge",
                    side_edges.side, candidate.point
                );
            }
        }
    }

    /// Candidates of `side_edges` within `tolerance` of the image edge of its side.
    fn on_side_edge(scene: &Scene, side_edges: &SideEdges, tolerance: f32) -> Vec<EdgeCandidate> {
        side_edges
            .candidates
            .iter()
            .filter(|c| scene.edge_distance(side_edges.side, c.point).abs() < tolerance)
            .copied()
            .collect()
    }

    #[test]
    fn soft_holder_edge_gives_the_image_edge_inside_the_holder() {
        // A 12 px strip between the holder and the image area at the top and
        // the bottom: the holder blur makes it too dense for the rebate mask.
        let scene = SceneBuilder::new(Polarity::Negative)
            .opening((250.0, 152.0), (0.0, 0.0))
            .soft_holder()
            .build();
        let edges = detect_edges(&scene, Polarity::Negative);
        for side_edges in &edges[..2] {
            let side = side_edges.side;
            assert!(
                2 * side_edges.lines_without_rebate > side_edges.scan_lines,
                "{side:?}: {} lines without rebate",
                side_edges.lines_without_rebate
            );
            // The holder edges stay for the fixed-position fallback.
            assert_eq!(
                side_edges.holder_edges.len(),
                side_edges.lines_without_rebate
            );
            let on_edge = on_side_edge(&scene, side_edges, CLEAN_TOLERANCE).len();
            assert!(
                2 * on_edge > side_edges.lines_without_rebate,
                "{side:?}: {on_edge} candidates on the image edge"
            );
        }
    }

    #[test]
    fn faint_image_edge_below_g_min_gives_candidates() {
        let scene = SceneBuilder::new(Polarity::Negative).faint_image().build();
        let edges = detect_edges(&scene, Polarity::Negative);
        let min_gradient = DetectParams::default().min_gradient;
        for side_edges in &edges {
            let side = side_edges.side;
            let on_edge = on_side_edge(&scene, side_edges, FAINT_EDGE_WIDTH);
            assert!(
                2 * on_edge.len() > side_edges.scan_lines,
                "{side:?}: {} candidates on the image edge",
                on_edge.len()
            );
            assert!(
                on_edge
                    .iter()
                    .all(|c| c.strength > 0.0 && c.strength < min_gradient),
                "{side:?}: the edge is not below G_min"
            );
        }
    }

    #[test]
    fn middle_crossing_interpolates_linearly() {
        // Middle 0.5 is crossed a quarter of the way from sample 2 to 3.
        let offset = middle_crossing(&[0.0, 0.0, 0.4, 0.8, 1.0]).unwrap();
        assert!((offset - 2.25).abs() < 1e-6, "offset {offset}");
        assert!(middle_crossing(&[0.3, 0.3, 0.3]).is_none());
    }

    #[test]
    fn transition_needs_a_long_non_rebate_run() {
        use Label::{Masked, Other, Rebate};
        let mut labels = vec![Rebate, Rebate];
        labels.extend([Other; 9]);
        assert!(is_transition(&labels, 1));
        assert!(!is_transition(&labels, 0));
        labels[6] = Masked;
        assert!(!is_transition(&labels, 1));
    }

    #[test]
    fn rotated_holder_gives_no_edge_points() {
        for polarity in [Polarity::Negative, Polarity::Slide] {
            let scene = SceneBuilder::new(polarity)
                .frame_angle(2.5)
                .holder_angle(-2.0)
                .build();
            assert_all_on_image_edge(&scene, &detect_edges(&scene, polarity));
        }
    }

    #[test]
    fn sprocket_holes_give_no_edge_points() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(-1.5)
            .sprocket_holes()
            .film_gaps()
            .build();
        assert_all_on_image_edge(&scene, &detect_edges(&scene, Polarity::Negative));
    }

    #[test]
    fn clean_scene_finds_rebate_on_every_scan_line() {
        let scene = SceneBuilder::new(Polarity::Negative).build();
        for side_edges in detect_edges(&scene, Polarity::Negative) {
            assert_eq!(side_edges.lines_without_rebate, 0, "{:?}", side_edges.side);
        }
    }

    #[test]
    fn base_color_strip_inside_the_image_gives_no_edge_points() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .base_strip()
            .build();
        assert_all_on_image_edge(&scene, &detect_edges(&scene, Polarity::Negative));
    }

    #[test]
    fn holder_on_the_image_area_gives_scan_lines_without_rebate() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .holder_on_image()
            .build();
        let edges = detect_edges(&scene, Polarity::Negative);
        let top = &edges[0];
        assert_eq!(top.side, Side::Top);
        assert!(top.lines_without_rebate > top.scan_lines / 2, "{top:?}");
        assert_eq!(top.holder_edges.len(), top.lines_without_rebate);
        // The holder covers the image edge: the holder edges are inside the
        // image area, on one straight row (the holder is not rotated).
        let rows: Vec<f32> = top.holder_edges.iter().map(|edge| edge.point[1]).collect();
        let (low, high) = rows.iter().fold((f32::MAX, f32::MIN), |(low, high), &y| {
            (low.min(y), high.max(y))
        });
        assert!(high - low <= 1.0, "holder edge rows {low}..{high}");
        for edge in &top.holder_edges {
            assert!(scene.edge_distance(Side::Top, edge.point) < 0.0, "{edge:?}");
        }
    }
}
