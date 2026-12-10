//! Rotation and crop of one frame from its four side lines.
//!
//! All the work happens in the "frame" coordinates: proxy pixels turned by
//! the negative frame angle around the proxy center, so that the sides of
//! the image area are parallel to the axes.

use inverso_core::NormRect;

use crate::fit::{FrameFit, Line};
use crate::mask::Mask;
use crate::params::DetectParams;
use crate::scanlines::SideEdges;
use crate::{DetectionFlag, FrameFormat, FrameGeometry, Side};

/// Step of the edge push out of the holder, and spacing of the test points
/// on a crop edge, in proxy pixels.
const PUSH_STEP: f32 = 0.5;
/// The holder push stops when a crop dimension falls below this share of
/// the inscribed rectangle, so that a wrong holder mask cannot remove the crop.
const MIN_PUSH_SHARE: f32 = 0.5;

/// Calculates the rotation, the corners, and the crop of a frame from its
/// fitted side lines. `holder` is the holder mask, with the proxy size.
pub(crate) fn frame_geometry(
    fit: &FrameFit,
    edges: &[SideEdges],
    holder: &Mask,
    format: FrameFormat,
    params: &DetectParams,
    roll_crop: Option<NormRect>,
) -> FrameGeometry {
    let size = [holder.width() as f32, holder.height() as f32];
    // Without any good side or holder edge, the scan axes are the best guess.
    let angle_deg = fit.angle_deg.unwrap_or(0.0);
    let turn = Turn::new(angle_deg, size);

    let mut lines = [None; 4];
    for side_fit in fit.sides.iter().filter(|side_fit| !side_fit.weak) {
        lines[side_fit.side.index()] = side_fit
            .line
            .map(|line| oriented(turn.line_to_frame(line), side_fit.side));
    }
    let placer = Placer {
        turn,
        size,
        edges,
        roll: roll_crop.map(|crop| Rect::from_crop(crop, &turn, size, params.inner_margin)),
        aspect_ratio: format.aspect_ratio(),
    };
    let (lines, fallback_sides) = placer.place(lines);

    let corners = corners(&lines);
    let span = (params.scan_line_start, params.scan_line_end);
    let crop = push_out_of_holder(Rect::inscribed(&corners), &turn, holder, span)
        .shrink(params.inner_margin)
        .to_crop(&turn, size);
    FrameGeometry {
        angle_deg,
        quad: corners.map(|corner| normalized(turn.to_scan(corner), size)),
        crop,
        // shortcut: fixed confidence, until the aspect check and the
        // confidence score exist; then calculate it from the side fits.
        confidence: 0.0,
        flags: flags(fit, params),
        fallback_sides,
    }
}

/// Flags of the side fits, and `SidesNotParallel` if two opposite good
/// sides differ by more than the rectangle tolerance.
fn flags(fit: &FrameFit, params: &DetectParams) -> Vec<DetectionFlag> {
    let mut flags: Vec<DetectionFlag> = fit
        .sides
        .iter()
        .filter_map(|side_fit| {
            if side_fit.weak {
                Some(DetectionFlag::WeakEdge(side_fit.side))
            } else if side_fit.holder_limited {
                Some(DetectionFlag::HolderLimitsSide(side_fit.side))
            } else {
                None
            }
        })
        .collect();
    let good_angle = |side: Side| {
        fit.sides
            .iter()
            .find(|side_fit| side_fit.side == side && !side_fit.weak)
            .and_then(|side_fit| side_fit.line)
            .map(|line| line.axis_angle(side))
    };
    let tolerance = params.rectangle_tolerance_deg.to_radians();
    let not_parallel = [Side::Top, Side::Left].into_iter().any(|side| {
        matches!(
            (good_angle(side), good_angle(side.opposite())),
            (Some(a), Some(b)) if (a - b).abs() > tolerance
        )
    });
    if not_parallel {
        flags.push(DetectionFlag::SidesNotParallel);
    }
    flags
}

/// Line with its normal toward +x (left and right) or +y (top and bottom),
/// so that the offset is the position of the side in frame coordinates.
fn oriented(line: Line, side: Side) -> Line {
    let axis = if side.is_vertical() {
        line.normal[0]
    } else {
        line.normal[1]
    };
    if axis < 0.0 {
        Line {
            normal: line.normal.map(|n| -n),
            offset: -line.offset,
        }
    } else {
        line
    }
}

/// Line parallel to the frame axis of `side`, at `position`.
fn axis_line(side: Side, position: f32) -> Line {
    let normal = if side.is_vertical() {
        [1.0, 0.0]
    } else {
        [0.0, 1.0]
    };
    Line {
        normal,
        offset: position,
    }
}

/// Position of an oriented side line where it crosses the center line of
/// the frame (x for left and right, y for top and bottom).
fn position_at(line: &Line, side: Side, center: [f32; 2]) -> f32 {
    let [nx, ny] = line.normal;
    if side.is_vertical() {
        (line.offset - ny * center[1]) / nx
    } else {
        (line.offset - nx * center[0]) / ny
    }
}

/// Corners of the four lines: top-left, top-right, bottom-right, bottom-left.
fn corners(lines: &[Line; 4]) -> [[f32; 2]; 4] {
    let line = |side: Side| &lines[side.index()];
    [
        intersection(line(Side::Top), line(Side::Left)),
        intersection(line(Side::Top), line(Side::Right)),
        intersection(line(Side::Bottom), line(Side::Right)),
        intersection(line(Side::Bottom), line(Side::Left)),
    ]
}

/// Crossing point of two lines. The lines of adjacent sides are almost
/// perpendicular, so the determinant is close to 1.
fn intersection(a: &Line, b: &Line) -> [f32; 2] {
    let det = a.normal[0] * b.normal[1] - a.normal[1] * b.normal[0];
    [
        (a.offset * b.normal[1] - b.offset * a.normal[1]) / det,
        (a.normal[0] * b.offset - b.normal[0] * a.offset) / det,
    ]
}

fn normalized(point: [f32; 2], size: [f32; 2]) -> [f32; 2] {
    [point[0] / size[0], point[1] / size[1]]
}

/// Moves the crop edges inward until no point of them is in the holder or
/// outside the scan. The holder mask holds only components connected to
/// the scan border, so a holder area inside the crop always crosses an edge.
///
/// The first pass tests only the `span` of each edge that the scan lines of
/// its side cover: a holder band along an adjacent side crosses the ends of
/// the edge, and must move that adjacent side, not this one. The second pass
/// tests the full edges, for the corners.
fn push_out_of_holder(rect: Rect, turn: &Turn, holder: &Mask, span: (f32, f32)) -> Rect {
    let min_size = [
        rect.width() * MIN_PUSH_SHARE,
        rect.height() * MIN_PUSH_SHARE,
    ];
    let blocked = |point: [f32; 2]| {
        let [x, y] = turn.to_scan(point);
        let inside = x >= 0.0 && y >= 0.0 && x < turn.size[0] && y < turn.size[1];
        !inside || holder.get(x as usize, y as usize)
    };
    [span, (0.0, 1.0)].into_iter().fold(rect, |mut rect, span| {
        loop {
            let mut moved = false;
            for side in Side::ALL {
                let min = if side.is_vertical() {
                    min_size[0]
                } else {
                    min_size[1]
                };
                while rect.extent(side) > min && rect.edge_points(side, span).any(blocked) {
                    rect.move_inward(side, PUSH_STEP);
                    moved = true;
                }
            }
            if !moved {
                break rect;
            }
        }
    })
}

/// Fallback positions of the weak sides.
struct Placer<'a> {
    turn: Turn,
    size: [f32; 2],
    edges: &'a [SideEdges],
    /// Roll median crop in frame coordinates, before the inner margin.
    roll: Option<Rect>,
    aspect_ratio: f32,
}

impl Placer<'_> {
    /// Fills the sides without a line (the weak sides). Returns the four
    /// lines and the sides that a fallback set.
    ///
    /// Two opposite weak sides take a fixed position, and so does a weak
    /// side where most scan lines find no rebate. Any other weak side becomes
    /// parallel to the opposite side, at the expected size of the frame.
    fn place(&self, mut lines: [Option<Line>; 4]) -> ([Line; 4], Vec<Side>) {
        let mut fallback = Vec::new();
        for side in [Side::Top, Side::Left] {
            let pair = [side, side.opposite()];
            if pair.iter().all(|side| lines[side.index()].is_none()) {
                for side in pair {
                    lines[side.index()] = Some(self.position_line(side));
                    fallback.push(side);
                }
            }
        }
        for side in Side::ALL {
            if lines[side.index()].is_none() && self.mostly_without_rebate(side) {
                lines[side.index()] = Some(self.position_line(side));
                fallback.push(side);
            }
        }
        for side in Side::ALL {
            if lines[side.index()].is_none() {
                let line = self
                    .size_line(side, &lines)
                    .unwrap_or_else(|| self.position_line(side));
                lines[side.index()] = Some(line);
                fallback.push(side);
            }
        }
        let lines =
            Side::ALL.map(|side| lines[side.index()].unwrap_or_else(|| self.position_line(side)));
        (lines, fallback)
    }

    /// Line parallel to the opposite side at the expected size. `None` if
    /// the opposite side or the size is not known yet.
    fn size_line(&self, side: Side, lines: &[Option<Line>; 4]) -> Option<Line> {
        let opposite = lines[side.opposite().index()]?;
        let size = self.expected_size(side, lines)?;
        // Oriented lines grow toward the right and bottom sides.
        let sign = if matches!(side, Side::Right | Side::Bottom) {
            1.0
        } else {
            -1.0
        };
        Some(Line {
            normal: opposite.normal,
            offset: opposite.offset + sign * size,
        })
    }

    /// Distance between `side` and its opposite side: the roll median size,
    /// else the expected aspect ratio applied to the other dimension.
    fn expected_size(&self, side: Side, lines: &[Option<Line>; 4]) -> Option<f32> {
        if let Some(roll) = &self.roll {
            return Some(roll.extent(side));
        }
        let across = if side.is_vertical() {
            Side::Top
        } else {
            Side::Left
        };
        let center = self.turn.center;
        let near = position_at(&lines[across.index()]?, across, center);
        let far = position_at(&lines[across.opposite().index()]?, across, center);
        let other = far - near;
        // The long side of the frame lies along the long side of the scan.
        let landscape = self.size[0] >= self.size[1];
        Some(if side.is_vertical() == landscape {
            other * self.aspect_ratio
        } else {
            other / self.aspect_ratio
        })
    }

    /// `true` if most scan lines of `side` find no rebate: the holder or the
    /// scan border touches the image area, so the side is there and not at
    /// the expected size (for example a frame partly outside the scan).
    fn mostly_without_rebate(&self, side: Side) -> bool {
        self.edges
            .iter()
            .find(|edges| edges.side == side)
            .is_some_and(|edges| 2 * edges.lines_without_rebate > edges.scan_lines)
    }

    /// Line at a fixed position: the roll median crop, else the inner edge
    /// of the holder, else the scan border.
    fn position_line(&self, side: Side) -> Line {
        let position = self
            .roll
            .map(|roll| roll.edge(side))
            .or_else(|| self.holder_edge(side))
            .unwrap_or_else(|| self.scan_border(side));
        axis_line(side, position)
    }

    /// Median frame position of the holder-edge candidates of `side`.
    fn holder_edge(&self, side: Side) -> Option<f32> {
        let axis = usize::from(!side.is_vertical());
        let mut positions: Vec<f32> = self
            .edges
            .iter()
            .filter(|edges| edges.side == side)
            .flat_map(|edges| &edges.holder_edges)
            .map(|edge| self.turn.to_frame(edge.point)[axis])
            .collect();
        positions.sort_by(f32::total_cmp);
        positions.get(positions.len() / 2).copied()
    }

    /// Frame position of the middle of the scan border of `side`.
    fn scan_border(&self, side: Side) -> f32 {
        let [width, height] = self.size;
        let (point, axis) = match side {
            Side::Left => ([0.0, height / 2.0], 0),
            Side::Right => ([width, height / 2.0], 0),
            Side::Top => ([width / 2.0, 0.0], 1),
            Side::Bottom => ([width / 2.0, height], 1),
        };
        self.turn.to_frame(point)[axis]
    }
}

/// Axis-aligned rectangle in frame coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Rect {
    /// Largest axis-aligned rectangle inside the convex quadrilateral of
    /// `corners` (top-left, top-right, bottom-right, bottom-left), for
    /// sides that are almost parallel to the axes: each edge takes the
    /// inner one of the two corners of its side.
    fn inscribed(corners: &[[f32; 2]; 4]) -> Self {
        let [top_left, top_right, bottom_right, bottom_left] = *corners;
        Self {
            left: top_left[0].max(bottom_left[0]),
            top: top_left[1].max(top_right[1]),
            right: top_right[0].min(bottom_right[0]),
            bottom: bottom_left[1].min(bottom_right[1]),
        }
    }

    /// Side lines of a crop: the crop before its inner margin.
    fn from_crop(crop: NormRect, turn: &Turn, size: [f32; 2], margin: f32) -> Self {
        let center = turn.to_frame([
            (crop.x + crop.width / 2.0) * size[0],
            (crop.y + crop.height / 2.0) * size[1],
        ]);
        let scale = 1.0 / (1.0 - 2.0 * margin);
        let half = [
            crop.width * size[0] * scale / 2.0,
            crop.height * size[1] * scale / 2.0,
        ];
        Self {
            left: center[0] - half[0],
            top: center[1] - half[1],
            right: center[0] + half[0],
            bottom: center[1] + half[1],
        }
    }

    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn height(&self) -> f32 {
        self.bottom - self.top
    }

    /// Distance from `side` to the opposite side.
    fn extent(&self, side: Side) -> f32 {
        if side.is_vertical() {
            self.width()
        } else {
            self.height()
        }
    }

    fn edge(&self, side: Side) -> f32 {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
            Side::Top => self.top,
            Side::Bottom => self.bottom,
        }
    }

    fn move_inward(&mut self, side: Side, distance: f32) {
        match side {
            Side::Left => self.left += distance,
            Side::Right => self.right -= distance,
            Side::Top => self.top += distance,
            Side::Bottom => self.bottom -= distance,
        }
    }

    /// Points along the `span` (fractions of the length, from the left or
    /// top corner) of the edge of `side`, at most `PUSH_STEP` apart.
    fn edge_points(&self, side: Side, span: (f32, f32)) -> impl Iterator<Item = [f32; 2]> {
        let (start, end) = match side {
            Side::Left => ([self.left, self.top], [self.left, self.bottom]),
            Side::Right => ([self.right, self.top], [self.right, self.bottom]),
            Side::Top => ([self.left, self.top], [self.right, self.top]),
            Side::Bottom => ([self.left, self.bottom], [self.right, self.bottom]),
        };
        let length = (end[0] - start[0]).hypot(end[1] - start[1]) * (span.1 - span.0);
        let steps = (length / PUSH_STEP).ceil().max(1.0) as usize;
        (0..=steps).map(move |step| {
            let t = span.0 + (span.1 - span.0) * step as f32 / steps as f32;
            [
                start[0] + t * (end[0] - start[0]),
                start[1] + t * (end[1] - start[1]),
            ]
        })
    }

    /// Moves each side inward by `margin` times the size across it.
    fn shrink(self, margin: f32) -> Self {
        let (dx, dy) = (margin * self.width(), margin * self.height());
        Self {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right - dx,
            bottom: self.bottom - dy,
        }
    }

    /// Normalized crop: the center turned back to the scan, the size as it is.
    fn to_crop(self, turn: &Turn, size: [f32; 2]) -> NormRect {
        let center = turn.to_scan([
            (self.left + self.right) / 2.0,
            (self.top + self.bottom) / 2.0,
        ]);
        NormRect {
            x: (center[0] - self.width() / 2.0) / size[0],
            y: (center[1] - self.height() / 2.0) / size[1],
            width: self.width() / size[0],
            height: self.height() / size[1],
        }
    }
}

/// Rotation by the frame angle around the proxy center.
#[derive(Clone, Copy, Debug)]
struct Turn {
    size: [f32; 2],
    center: [f32; 2],
    sin: f32,
    cos: f32,
}

impl Turn {
    fn new(angle_deg: f32, size: [f32; 2]) -> Self {
        let (sin, cos) = angle_deg.to_radians().sin_cos();
        Self {
            size,
            center: [size[0] / 2.0, size[1] / 2.0],
            sin,
            cos,
        }
    }

    /// Scan position to frame position (turned by the negative angle).
    fn to_frame(self, point: [f32; 2]) -> [f32; 2] {
        let [dx, dy] = [point[0] - self.center[0], point[1] - self.center[1]];
        [
            self.center[0] + dx * self.cos + dy * self.sin,
            self.center[1] - dx * self.sin + dy * self.cos,
        ]
    }

    /// Frame position to scan position, the same rotation as `crop_rotate`.
    fn to_scan(self, point: [f32; 2]) -> [f32; 2] {
        let [dx, dy] = [point[0] - self.center[0], point[1] - self.center[1]];
        [
            self.center[0] + dx * self.cos - dy * self.sin,
            self.center[1] + dx * self.sin + dy * self.cos,
        ]
    }

    /// Scan line `normal · p = offset` in frame coordinates.
    fn line_to_frame(&self, line: Line) -> Line {
        let [nx, ny] = line.normal;
        let normal = [
            nx * self.cos + ny * self.sin,
            -nx * self.sin + ny * self.cos,
        ];
        let [cx, cy] = self.center;
        Line {
            normal,
            offset: line.offset - (nx * cx + ny * cy) + (normal[0] * cx + normal[1] * cy),
        }
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::{LinearImage, crop_rotate};

    use super::*;
    use crate::fit::SideFit;
    use crate::masks::RollEstimates;
    use crate::test_scene::{IMAGE_HALF, Region, Scene, SceneBuilder};
    use crate::{Polarity, detect_frame};

    /// Largest rotation error on the synthetic scenes, in degrees.
    const ROTATION_TOLERANCE: f32 = 0.05;

    fn detect_with(scene: &Scene, polarity: Polarity, params: &DetectParams) -> FrameGeometry {
        detect_frame(
            &scene.image,
            polarity,
            FrameFormat::Mm35,
            params,
            RollEstimates::default(),
        )
    }

    fn detect(scene: &Scene, polarity: Polarity) -> FrameGeometry {
        detect_with(scene, polarity, &DetectParams::default())
    }

    fn assert_rotation(geometry: &FrameGeometry, expected_deg: f32) {
        let error = (geometry.angle_deg - expected_deg).abs();
        assert!(
            error < ROTATION_TOLERANCE,
            "rotation {} instead of {expected_deg}",
            geometry.angle_deg
        );
    }

    /// Number of scan pixels in `region` whose center is inside the crop.
    fn pixels_in_crop(scene: &Scene, geometry: &FrameGeometry, region: Region) -> usize {
        let (width, height) = (scene.image.width(), scene.image.height());
        let crop = geometry.crop;
        let center = [
            (crop.x + crop.width / 2.0) * width as f32,
            (crop.y + crop.height / 2.0) * height as f32,
        ];
        let half = [
            crop.width * width as f32 / 2.0,
            crop.height * height as f32 / 2.0,
        ];
        let (sin, cos) = geometry.angle_deg.to_radians().sin_cos();
        (0..scene.labels.len())
            .filter(|&index| {
                let x = (index % width) as f32 + 0.5 - center[0];
                let y = (index / width) as f32 + 0.5 - center[1];
                let (u, v) = (x * cos + y * sin, -x * sin + y * cos);
                scene.labels[index] == region && u.abs() <= half[0] && v.abs() <= half[1]
            })
            .count()
    }

    /// Smallest value of the image-area map cut out by `crop_rotate`: 1.0
    /// if every pixel of the crop is in the image area.
    fn image_share_of_crop(scene: &Scene, crop: NormRect, angle_deg: f32) -> f32 {
        let data = scene
            .labels
            .iter()
            .flat_map(|&region| [f32::from(u8::from(region == Region::Image)); 3])
            .collect();
        let map = LinearImage::try_new(scene.image.width(), scene.image.height(), data).unwrap();
        crop_rotate(&map, crop, angle_deg)
            .rows()
            .flatten()
            .copied()
            .fold(1.0, f32::min)
    }

    /// Angle of the quad edge from `from` to `to`, relative to its scan axis, in degrees.
    fn edge_angle(scene: &Scene, from: [f32; 2], to: [f32; 2]) -> f32 {
        let dx = (to[0] - from[0]) * scene.image.width() as f32;
        let dy = (to[1] - from[1]) * scene.image.height() as f32;
        dy.atan2(dx).to_degrees()
    }

    #[test]
    fn rotation_comes_from_the_frame_and_not_from_the_holder() {
        let cases = [
            (-5.0, -3.0),
            (-0.5, 1.0),
            (0.0, 1.5),
            (0.3, -1.0),
            (4.0, 2.0),
        ];
        for polarity in [Polarity::Negative, Polarity::Slide] {
            for (frame, holder) in cases {
                let scene = SceneBuilder::new(polarity)
                    .frame_angle(frame)
                    .holder_angle(holder)
                    .build();
                let geometry = detect(&scene, polarity);
                assert_rotation(&geometry, frame);
                assert!(geometry.flags.is_empty(), "{:?}", geometry.flags);
                assert_eq!(pixels_in_crop(&scene, &geometry, Region::Holder), 0);
                // The crop is the full image area less the inner margin.
                let crop = geometry.crop;
                let size = [crop.width * 600.0, crop.height * 400.0];
                for (found, half) in size.into_iter().zip([IMAGE_HALF.0, IMAGE_HALF.1]) {
                    let expected = 2.0 * half * 0.98;
                    assert!((found - expected).abs() < 1.0, "{frame}°: size {size:?}");
                }
                // Sign convention: `crop_rotate` with the detected angle cuts
                // out only the image area. With the wrong sign, the corners
                // of a strongly turned frame are outside it.
                let share = image_share_of_crop(&scene, geometry.crop, geometry.angle_deg);
                assert!(share > 0.999, "{polarity:?} {frame}°: image share {share}");
                if frame.abs() >= 4.0 {
                    let wrong = image_share_of_crop(&scene, geometry.crop, -geometry.angle_deg);
                    assert!(wrong < 0.5, "{frame}°: the sign does not matter");
                }
            }
        }
    }

    #[test]
    fn side_covered_by_the_holder_is_holder_limited() {
        // The holder covers the top 20 px of the image area.
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.0)
            .holder_angle(0.8)
            .opening((250.0, 150.0), (0.0, 30.0))
            .build();
        let geometry = detect(&scene, Polarity::Negative);
        assert_eq!(
            geometry.flags,
            vec![DetectionFlag::HolderLimitsSide(Side::Top)]
        );
        assert_rotation(&geometry, 1.0);
        assert_eq!(pixels_in_crop(&scene, &geometry, Region::Holder), 0);
    }

    #[test]
    fn holder_on_part_of_a_side_does_not_turn_the_side_line() {
        // The holder edge crosses the top image edge, so the holder covers
        // the right part of the top side.
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(0.5)
            .holder_angle(3.0)
            .opening((250.0, 170.0), (0.0, 22.0))
            .build();
        let top = &crate::test_scene::detect_edges(&scene, Polarity::Negative)[0];
        let holder_share = top.holder_edges.len() as f32 / top.scan_lines as f32;
        assert!(
            (0.3..=0.5).contains(&holder_share),
            "holder on {holder_share} of the top side"
        );

        let geometry = detect(&scene, Polarity::Negative);
        assert_rotation(&geometry, 0.5);
        let [top_left, top_right, ..] = geometry.quad;
        let top_angle = edge_angle(&scene, top_left, top_right);
        assert!(
            (top_angle - 0.5).abs() < ROTATION_TOLERANCE,
            "top {top_angle}°"
        );
        assert!(
            !geometry.flags.iter().any(|flag| matches!(
                flag,
                DetectionFlag::WeakEdge(Side::Top) | DetectionFlag::HolderLimitsSide(Side::Top)
            )),
            "{:?}",
            geometry.flags
        );
        assert_eq!(pixels_in_crop(&scene, &geometry, Region::Holder), 0);
    }

    #[test]
    fn mounted_slide_takes_the_rotation_of_the_mount_opening() {
        let scene = SceneBuilder::new(Polarity::Slide)
            .frame_angle(2.0)
            .holder_angle(2.0)
            .mount()
            .build();
        let geometry = detect(&scene, Polarity::Slide);
        assert_rotation(&geometry, 2.0);
        assert_eq!(pixels_in_crop(&scene, &geometry, Region::Holder), 0);
    }

    #[test]
    fn inner_margin_shrinks_each_side_by_its_share_of_the_size() {
        let scene = SceneBuilder::new(Polarity::Negative)
            .frame_angle(1.5)
            .build();
        let without = detect_with(
            &scene,
            Polarity::Negative,
            &DetectParams {
                inner_margin: 0.0,
                ..DetectParams::default()
            },
        );
        let with = detect_with(
            &scene,
            Polarity::Negative,
            &DetectParams {
                inner_margin: 0.01,
                ..DetectParams::default()
            },
        );
        let (a, b) = (without.crop, with.crop);
        assert!((b.width - 0.98 * a.width).abs() < 1e-5, "{a:?} {b:?}");
        assert!((b.height - 0.98 * a.height).abs() < 1e-5, "{a:?} {b:?}");
        assert!((b.x - (a.x + 0.01 * a.width)).abs() < 1e-5, "{a:?} {b:?}");
        assert!((b.y - (a.y + 0.01 * a.height)).abs() < 1e-5, "{a:?} {b:?}");
    }

    /// Fits of a 420 × 280 px frame around (300, 200) in a 600 × 400 px scan,
    /// turned by `angle_deg`, with the `weak` sides marked weak.
    fn frame_fit(angle_deg: f32, weak: &[Side]) -> FrameFit {
        let angle = angle_deg.to_radians();
        let center: [f32; 2] = [300.0, 200.0];
        let (sin, cos) = angle.sin_cos();
        let sides = Side::ALL
            .iter()
            .map(|&side| {
                // Offset of the side line through the middle of the side.
                let half = if side.is_vertical() { 210.0 } else { 140.0 };
                let sign = if matches!(side, Side::Left | Side::Top) {
                    -1.0
                } else {
                    1.0
                };
                let local = if side.is_vertical() {
                    [sign * half, 0.0]
                } else {
                    [0.0, sign * half]
                };
                let point = [
                    center[0] + local[0] * cos - local[1] * sin,
                    center[1] + local[0] * sin + local[1] * cos,
                ];
                let direction = Line::at_angle(side, angle, 0.0);
                let is_weak = weak.contains(&side);
                SideFit {
                    side,
                    line: Some(Line::at_angle(side, angle, direction.distance(point))),
                    inlier_ratio: if is_weak { 0.1 } else { 0.9 },
                    mean_strength: Some(0.1),
                    weak: is_weak,
                    holder_limited: false,
                }
            })
            .collect();
        FrameFit {
            sides,
            angle_deg: Some(angle_deg),
        }
    }

    fn geometry_of(fit: &FrameFit, roll_crop: Option<NormRect>) -> FrameGeometry {
        let holder = Mask::new(600, 400);
        let params = DetectParams::default();
        frame_geometry(fit, &[], &holder, FrameFormat::Mm35, &params, roll_crop)
    }

    fn crop_aspect(crop: NormRect) -> f32 {
        (crop.width * 600.0) / (crop.height * 400.0)
    }

    #[test]
    fn one_weak_side_takes_the_expected_aspect_ratio() {
        for side in Side::ALL {
            let mut fit = frame_fit(2.0, &[side]);
            // Move the weak line far off: the fallback must not use it.
            let weak = &mut fit.sides[side.index()];
            weak.line = weak.line.map(|line| Line {
                offset: line.offset + 30.0,
                ..line
            });
            let geometry = geometry_of(&fit, None);
            let aspect = crop_aspect(geometry.crop);
            assert!(
                (aspect / 1.5 - 1.0).abs() < 0.01,
                "{side:?}: aspect {aspect}"
            );
            assert_eq!(geometry.flags, vec![DetectionFlag::WeakEdge(side)]);
            assert_eq!(geometry.fallback_sides, vec![side]);
        }
    }

    #[test]
    fn clean_fit_gives_the_frame_crop() {
        let geometry = geometry_of(&frame_fit(2.0, &[]), None);
        let crop = geometry.crop;
        assert!((crop.width * 600.0 - 420.0 * 0.98).abs() < 0.01, "{crop:?}");
        assert!(
            (crop.height * 400.0 - 280.0 * 0.98).abs() < 0.01,
            "{crop:?}"
        );
        assert!((crop.x + crop.width / 2.0 - 0.5).abs() < 1e-5, "{crop:?}");
        assert!((crop.y + crop.height / 2.0 - 0.5).abs() < 1e-5, "{crop:?}");
        assert!(geometry.fallback_sides.is_empty());
    }

    #[test]
    fn roll_crop_sets_two_opposite_weak_sides() {
        let reference = geometry_of(&frame_fit(2.0, &[]), None).crop;
        let geometry = geometry_of(&frame_fit(2.0, &[Side::Left, Side::Right]), Some(reference));
        let crop = geometry.crop;
        for (a, b) in [
            (crop.x, reference.x),
            (crop.y, reference.y),
            (crop.width, reference.width),
            (crop.height, reference.height),
        ] {
            assert!((a - b).abs() < 1e-5, "{crop:?} {reference:?}");
        }
        assert_eq!(geometry.fallback_sides, vec![Side::Left, Side::Right]);
    }

    #[test]
    fn weak_side_without_rebate_takes_the_scan_border() {
        // The top image edge is outside the scan: no scan line finds rebate.
        let fit = frame_fit(0.0, &[Side::Top]);
        let edges: Vec<SideEdges> = Side::ALL
            .map(|side| SideEdges {
                side,
                candidates: Vec::new(),
                scan_lines: 200,
                lines_without_rebate: if side == Side::Top { 200 } else { 0 },
                holder_edges: Vec::new(),
            })
            .to_vec();
        let holder = Mask::new(600, 400);
        let params = DetectParams::default();
        let geometry = frame_geometry(&fit, &edges, &holder, FrameFormat::Mm35, &params, None);
        // Top at the scan border, bottom at 340 px: 340 px high before the margin.
        let crop = geometry.crop;
        assert!((crop.y * 400.0 - 3.4).abs() < 0.01, "{crop:?}");
        assert!(
            (crop.height * 400.0 - 340.0 * 0.98).abs() < 0.01,
            "{crop:?}"
        );
        assert_eq!(geometry.flags, vec![DetectionFlag::WeakEdge(Side::Top)]);
        assert_eq!(geometry.fallback_sides, vec![Side::Top]);
    }

    #[test]
    fn two_opposite_weak_sides_without_roll_stay_inside_the_scan() {
        let geometry = geometry_of(&frame_fit(2.0, &[Side::Top, Side::Bottom]), None);
        let crop = geometry.crop;
        assert!(crop.height * 400.0 > 300.0, "{crop:?}");
        assert!(crop.height < 1.0, "{crop:?}");
        assert_eq!(geometry.fallback_sides, vec![Side::Top, Side::Bottom]);
    }
}
