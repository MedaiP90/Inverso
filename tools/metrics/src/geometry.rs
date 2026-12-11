//! Rotated crop rectangles in pixels: overlap (IoU) and pixel counts.

use inverso_engine::Mask;

/// A crop rectangle that turns around its center, in pixels of an image.
#[derive(Clone, Copy, Debug)]
pub struct RotatedRect {
    center: [f64; 2],
    half_size: [f64; 2],
    /// Rotation in degrees, positive = clockwise (y points down).
    angle_deg: f64,
}

impl RotatedRect {
    /// Makes the rectangle of a crop in normalized coordinates (before
    /// rotation) on an image of `width` × `height` pixels. The crop turns
    /// around its center, as `inverso_core::crop_rotate` does.
    pub fn from_normalized(
        [x, y, w, h]: [f32; 4],
        angle_deg: f32,
        width: usize,
        height: usize,
    ) -> Self {
        let (width, height) = (width as f64, height as f64);
        let (x, y, w, h) = (f64::from(x), f64::from(y), f64::from(w), f64::from(h));
        Self {
            center: [(x + w / 2.0) * width, (y + h / 2.0) * height],
            half_size: [w * width / 2.0, h * height / 2.0],
            angle_deg: f64::from(angle_deg),
        }
    }

    /// The same rectangle, larger by `pixels` on each side.
    pub fn grown(&self, pixels: f64) -> Self {
        Self {
            half_size: self.half_size.map(|half| half + pixels),
            ..*self
        }
    }

    fn area(&self) -> f64 {
        4.0 * self.half_size[0] * self.half_size[1]
    }

    /// Converts an image point to the frame of this rectangle: the origin is
    /// the center and the axes follow the rectangle sides.
    fn local(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        rotate([x - self.center[0], y - self.center[1]], -self.angle_deg)
    }

    /// Corners in image pixels: top left, top right, bottom right, bottom left.
    fn corners(&self) -> [[f64; 2]; 4] {
        let [hw, hh] = self.half_size;
        [[-hw, -hh], [hw, -hh], [hw, hh], [-hw, hh]].map(|offset| {
            let [dx, dy] = rotate(offset, self.angle_deg);
            [self.center[0] + dx, self.center[1] + dy]
        })
    }

    fn contains(&self, point: [f64; 2]) -> bool {
        let [x, y] = self.local(point);
        x.abs() <= self.half_size[0] && y.abs() <= self.half_size[1]
    }

    /// Intersection over union of two crops. See [`Self::iou_polygon`].
    pub fn iou(&self, other: &Self) -> f64 {
        self.iou_polygon(&other.corners())
    }

    /// Intersection over union of this rectangle (the reference) and a
    /// convex polygon in image pixels.
    ///
    /// The calculation happens in the rotated frame of the reference: there,
    /// the reference is an axis-aligned rectangle and the polygon is turned
    /// by the angle difference. The polygon is clipped against the 4 sides
    /// of the reference (Sutherland–Hodgman), and the shoelace formula gives
    /// the area of the intersection. The result is exact for any angle.
    fn iou_polygon(&self, polygon: &[[f64; 2]]) -> f64 {
        let other_area = shoelace_area(polygon);
        let mut polygon: Vec<[f64; 2]> = polygon.iter().map(|&corner| self.local(corner)).collect();
        let [hw, hh] = self.half_size;
        // Each half-plane is `sign * coordinate[axis] <= limit`.
        for (axis, sign, limit) in [(0, -1.0, hw), (0, 1.0, hw), (1, -1.0, hh), (1, 1.0, hh)] {
            polygon = clip(&polygon, |point: [f64; 2]| limit - sign * point[axis]);
        }
        let intersection = shoelace_area(&polygon);
        let union = self.area() + other_area - intersection;
        if union > 0.0 {
            intersection / union
        } else {
            0.0
        }
    }

    /// Number of marked mask pixels whose center is inside the rectangle and
    /// not inside `excluded`. The rectangles must be in pixels of the mask.
    pub fn count_marked(&self, mask: &Mask, excluded: Option<&Self>) -> usize {
        (0..mask.height())
            .flat_map(|y| (0..mask.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let center = [x as f64 + 0.5, y as f64 + 0.5];
                mask.get(x, y)
                    && self.contains(center)
                    && !excluded.is_some_and(|rect| rect.contains(center))
            })
            .count()
    }
}

/// Rotates a vector by `degrees`, clockwise with y down.
fn rotate([x, y]: [f64; 2], degrees: f64) -> [f64; 2] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [x * cos - y * sin, x * sin + y * cos]
}

/// Keeps the part of a convex polygon where `inside(point) >= 0`.
/// `inside` must be linear, so the crossing point is an interpolation.
fn clip(polygon: &[[f64; 2]], inside: impl Fn([f64; 2]) -> f64) -> Vec<[f64; 2]> {
    let mut result = Vec::with_capacity(polygon.len() + 1);
    for (index, &current) in polygon.iter().enumerate() {
        let next = polygon[(index + 1) % polygon.len()];
        let (a, b) = (inside(current), inside(next));
        if a >= 0.0 {
            result.push(current);
        }
        if (a >= 0.0) != (b >= 0.0) {
            let t = a / (a - b);
            result.push([
                current[0] + t * (next[0] - current[0]),
                current[1] + t * (next[1] - current[1]),
            ]);
        }
    }
    result
}

fn shoelace_area(polygon: &[[f64; 2]]) -> f64 {
    let twice: f64 = (0..polygon.len())
        .map(|index| {
            let [x0, y0] = polygon[index];
            let [x1, y1] = polygon[(index + 1) % polygon.len()];
            x0 * y1 - x1 * y0
        })
        .sum();
    twice.abs() / 2.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(crop: [f32; 4], angle_deg: f32) -> RotatedRect {
        RotatedRect::from_normalized(crop, angle_deg, 200, 100)
    }

    fn assert_near(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-9,
            "expected {expected}, got {actual}"
        );
    }

    #[test]
    fn same_crop_gives_one() {
        let a = rect([0.1, 0.2, 0.5, 0.6], 3.0);
        assert_near(a.iou(&a), 1.0);
    }

    #[test]
    fn shifted_crop_gives_the_overlap_ratio() {
        // 100 × 50 px, shifted by half the width: overlap 50 × 50, union 150 × 50.
        let a = rect([0.0, 0.0, 0.5, 0.5], 0.0);
        let b = rect([0.25, 0.0, 0.5, 0.5], 0.0);
        assert_near(a.iou(&b), 1.0 / 3.0);
        assert_near(a.iou(&rect([0.6, 0.6, 0.2, 0.2], 0.0)), 0.0);
    }

    #[test]
    fn turned_square_gives_the_octagon_overlap() {
        // A square and the same square turned by 45°: the overlap is a
        // regular octagon with the area 8 (sqrt(2) - 1) r² for half side r.
        let a = RotatedRect::from_normalized([0.25, 0.25, 0.5, 0.5], 0.0, 100, 100);
        let b = RotatedRect::from_normalized([0.25, 0.25, 0.5, 0.5], 45.0, 100, 100);
        let octagon = 8.0 * (2f64.sqrt() - 1.0) * 25.0 * 25.0;
        assert_near(a.iou(&b), octagon / (2.0 * 2500.0 - octagon));
    }

    #[test]
    fn polygon_iou_matches_the_rectangle_iou() {
        let a = rect([0.1, 0.2, 0.5, 0.6], 0.0);
        let b = rect([0.2, 0.25, 0.5, 0.6], 2.0);
        assert_near(a.iou_polygon(&b.corners()), a.iou(&b));
        // The corner order (clockwise or not) does not change the result.
        let mut reversed = b.corners();
        reversed.reverse();
        assert_near(a.iou_polygon(&reversed), a.iou(&b));
    }

    #[test]
    fn count_marked_uses_pixel_centers_in_the_rotated_crop() {
        let mask = Mask::from_fn(10, 10, |_| true);
        let upright = RotatedRect::from_normalized([0.2, 0.2, 0.5, 0.5], 0.0, 10, 10);
        assert_eq!(upright.count_marked(&mask, None), 25);
        let turned = RotatedRect::from_normalized([0.2, 0.2, 0.5, 0.5], 90.0, 10, 10);
        assert_eq!(turned.count_marked(&mask, None), 25);
        let empty = Mask::new(10, 10);
        assert_eq!(upright.count_marked(&empty, None), 0);
        // The left 2 columns of the crop are outside the inner rectangle.
        let inner = RotatedRect::from_normalized([0.4, 0.0, 0.6, 1.0], 0.0, 10, 10);
        assert_eq!(upright.count_marked(&mask, Some(&inner)), 10);
        // Grown by 1 px, the inner rectangle covers 1 more column.
        assert_eq!(upright.count_marked(&mask, Some(&inner.grown(1.0))), 5);
    }
}
