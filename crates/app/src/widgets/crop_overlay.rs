//! Crop overlay: a rotated rectangle with 4 corner handles, 4 draggable
//! edges, 1 move handle at the center, and 1 rotation handle near the center.
//!
//! The image area is the whole canvas, or the image rectangle of a
//! [`Viewport`] when the image is zoomed. The crop rectangle is normalized
//! (0.0–1.0) and not rotated. The angle is in degrees, positive is clockwise
//! (y points down), around the center of the rectangle.
//!
//! A drag keeps the rotated crop inside the image area and the rotation in
//! ±[`MAX_ROTATION_DEGREES`]. A resize keeps the aspect ratio of the format
//! when the lock is on; Shift inverts the lock, Alt resizes from the center.

use iced::keyboard::{self, Modifiers};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{
    self, Action, Cache, Event, Fill, Frame, Geometry, Path, Stroke, Style, fill,
};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use super::image_view::Viewport;
use crate::theme::EASEL_BLADE;

/// Distance in pixels in which a press catches a handle.
const HANDLE_RADIUS: f32 = 8.0;
/// Width of the easel blades on the outside of the crop edges, in pixels.
const BLADE_WIDTH: f32 = 14.0;
/// Distance in pixels from the center toward the top edge to the rotation
/// handle. Near the center, the handle stays on the image at all angles.
const ROTATION_HANDLE_DISTANCE: f32 = 28.0;
/// Smallest crop side in pixels, so the handles stay apart.
const MIN_SIDE: f32 = 2.0 * HANDLE_RADIUS;
/// Rotation in degrees for each pixel of horizontal drag of the rotation
/// handle. The handle is near the center, so its angle is too coarse.
const DEGREES_PER_PIXEL: f32 = 0.05;
/// Largest rotation of the crop in degrees, both ways. The detection finds
/// at most ±7°, so the user can go a little past it.
pub const MAX_ROTATION_DEGREES: f32 = 10.0;

/// What the overlay publishes.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum CropEvent {
    /// One drag step: the new crop.
    Changed(Crop),
    /// The user released the mouse button: the drag ended.
    Released,
}

/// Crop rectangle and rotation of one frame.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Crop {
    /// Normalized rectangle before rotation.
    pub rect: Rectangle,
    pub angle_degrees: f32,
}

impl Default for Crop {
    fn default() -> Self {
        Self {
            rect: Rectangle::new(Point::new(0.1, 0.1), Size::new(0.8, 0.8)),
            angle_degrees: 0.0,
        }
    }
}

/// A handle that the user can drag.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Handle {
    /// Corner index: top left, top right, bottom right, bottom left.
    Corner(usize),
    /// Edge index: top, right, bottom, left. Edge `i` goes from corner `i`
    /// to corner `i + 1`.
    Edge(usize),
    Move,
    Rotation,
}

/// Crop overlay widget. It publishes a [`CropEvent`] on each drag step.
#[derive(Debug, Default)]
pub struct CropOverlay {
    crop: Crop,
    /// Ratio of the long side to the short side of the format; `None` if no
    /// ratio is known, so the resize is always free.
    aspect_ratio: Option<f32>,
    /// A resize keeps `aspect_ratio`.
    lock_aspect: bool,
    /// Zoom and pan, and the full image size; `None` if the image fills the canvas.
    placement: Option<(Viewport, Size)>,
    /// Shows the crop without handles and ignores the mouse.
    read_only: bool,
    /// Shows rule-of-thirds lines in the crop.
    grid: bool,
    cache: Cache,
}

impl CropOverlay {
    pub fn crop(&self) -> Crop {
        self.crop
    }

    pub fn set_crop(&mut self, crop: Crop) {
        self.crop = crop;
        self.cache.clear();
    }

    /// Places the overlay on an image of `image_size` pixels that is shown
    /// with `viewport`.
    pub fn set_viewport(&mut self, viewport: Viewport, image_size: Size) {
        self.placement = Some((viewport, image_size));
        self.cache.clear();
    }

    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
        self.cache.clear();
    }

    pub fn set_grid(&mut self, grid: bool) {
        self.grid = grid;
        self.cache.clear();
    }

    /// Sets the format ratio (long side / short side) and if a resize keeps
    /// it. Without a ratio (a 120 format not detected yet) a resize is free.
    pub fn set_aspect(&mut self, ratio: Option<f32>, locked: bool) {
        self.aspect_ratio = ratio;
        self.lock_aspect = locked;
    }

    /// The rules of a resize of `start` with the pressed `modifiers`. The
    /// ratio follows the orientation of `start`.
    fn resize_rules(&self, start: Crop, modifiers: Modifiers, size: Size) -> Resize {
        let locked = self.lock_aspect != modifiers.shift();
        let rect = to_pixels(start.rect, size);
        let ratio = self.aspect_ratio.filter(|_| locked).map(|ratio| {
            if rect.width >= rect.height {
                ratio
            } else {
                1.0 / ratio
            }
        });
        Resize {
            ratio,
            from_center: modifiers.alt(),
        }
    }

    /// The image area in a canvas of size `bounds`.
    fn area(&self, bounds: Size) -> Rectangle {
        match self.placement {
            Some((viewport, image)) => viewport.image_rect(bounds, image),
            None => Rectangle::with_size(bounds),
        }
    }

    pub fn view(&self) -> Element<'_, CropEvent> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// Draws the overlay on an image area of `size` at the frame origin.
    fn draw_content(&self, frame: &mut Frame, size: Size, theme: &Theme) {
        let corners = corners(self.crop, size);
        let outline = Path::new(|builder| {
            builder.move_to(corners[0]);
            for &corner in &corners[1..] {
                builder.line_to(corner);
            }
            builder.close();
        });

        // Darken the area outside the crop: the even-odd rule leaves a hole.
        let shade = Path::new(|builder| {
            builder.rectangle(Point::ORIGIN, size);
            builder.move_to(corners[0]);
            for &corner in &corners[1..] {
                builder.line_to(corner);
            }
            builder.close();
        });
        frame.fill(
            &shade,
            Fill {
                style: Style::Solid(Color::BLACK.scale_alpha(0.5)),
                rule: fill::Rule::EvenOdd,
            },
        );

        for blade in easel_blades(corners, BLADE_WIDTH) {
            let blade = Path::new(|builder| {
                builder.move_to(blade[0]);
                for &corner in &blade[1..] {
                    builder.line_to(corner);
                }
                builder.close();
            });
            frame.fill(&blade, EASEL_BLADE.scale_alpha(0.92));
        }

        let accent = theme.palette().primary;
        frame.stroke(
            &outline,
            Stroke::default().with_width(1.5).with_color(Color::WHITE),
        );
        if self.grid {
            frame.stroke(
                &grid_lines(corners),
                Stroke::default().with_color(Color::WHITE.scale_alpha(0.6)),
            );
        }
        if self.read_only {
            return;
        }

        let center = center(self.crop, size);
        let rotation = rotation_handle(self.crop, size);
        frame.stroke(
            &Path::line(center, rotation),
            Stroke::default().with_color(Color::WHITE),
        );
        for handle in corners.into_iter().chain([rotation]) {
            let circle = Path::circle(handle, HANDLE_RADIUS - 2.0);
            frame.fill(&circle, accent);
            frame.stroke(&circle, Stroke::default().with_color(Color::WHITE));
        }
        // The move handle has inverted colors, so it differs from the rotation handle.
        let circle = Path::circle(center, HANDLE_RADIUS - 2.0);
        frame.fill(&circle, Color::WHITE);
        frame.stroke(
            &circle,
            Stroke::default().with_width(2.0).with_color(accent),
        );
    }
}

/// Interaction state: what the user drags, and the pressed modifier keys.
#[derive(Debug, Default)]
pub struct DragState {
    drag: Option<Drag>,
    modifiers: Modifiers,
}

/// A drag of a handle. Each one keeps the crop from the drag start, so each
/// step starts from the same crop and does not add up errors.
#[derive(Copy, Clone, Debug)]
enum Drag {
    /// A corner or edge drag.
    Resize { start: Crop, handle: Handle },
    /// A move drag keeps the size; `grab` is the crop center relative to the cursor.
    Move { start: Crop, grab: Vector },
    /// A rotation drag; `press` is where the drag started.
    Rotation { start: Crop, press: Point },
}

/// Rules of a resize drag.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Resize {
    /// Width / height in pixels that the crop keeps; `None` = free.
    ratio: Option<f32>,
    /// The crop center stays in place, not the opposite corner or edge.
    from_center: bool,
}

impl canvas::Program<CropEvent> for CropOverlay {
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<CropEvent>> {
        if self.read_only {
            return None;
        }
        if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
            state.modifiers = *modifiers;
            return None;
        }
        let area = self.area(bounds.size());
        let size = area.size();
        let offset = area.position() - Point::ORIGIN;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)? - offset;
                let handle = hit_handle(self.crop, pixel, size)?;
                // A crop from an older project can be outside the image.
                let start = rotate_inside(self.crop, self.crop.angle_degrees, size);
                state.drag = Some(match handle {
                    Handle::Move => Drag::Move {
                        start,
                        grab: center(start, size) - pixel,
                    },
                    Handle::Rotation => Drag::Rotation {
                        start,
                        press: pixel,
                    },
                    handle => Drag::Resize { start, handle },
                });
                Some(Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let drag = state.drag?;
                let pixel = cursor.position_from(bounds.position())? - offset;
                let crop = match drag {
                    Drag::Resize { start, handle } => {
                        let rules = self.resize_rules(start, state.modifiers, size);
                        let Some(rect) = resize(start, handle, pixel, rules, size) else {
                            return Some(Action::capture());
                        };
                        Crop { rect, ..start }
                    }
                    Drag::Move { start, grab } => Crop {
                        rect: move_to(start, pixel + grab, size),
                        ..start
                    },
                    Drag::Rotation { start, press } => {
                        let turn = (pixel.x - press.x) * DEGREES_PER_PIXEL;
                        rotate_inside(start, start.angle_degrees + turn, size)
                    }
                };
                Some(Action::publish(CropEvent::Changed(crop)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => state
                .drag
                .take()
                .map(|_| Action::publish(CropEvent::Released).and_capture()),
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &DragState,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let area = self.area(bounds.size());
        let content = self.cache.draw(renderer, bounds.size(), |frame| {
            frame.translate(area.position() - Point::ORIGIN);
            self.draw_content(frame, area.size(), theme);
        });
        vec![content]
    }

    fn mouse_interaction(
        &self,
        state: &DragState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if self.read_only {
            return mouse::Interaction::default();
        }
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let area = self.area(bounds.size());
        let over_handle = cursor.position_in(bounds).is_some_and(|pixel| {
            let pixel = pixel - (area.position() - Point::ORIGIN);
            hit_handle(self.crop, pixel, area.size()).is_some()
        });
        if over_handle {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Rotates `vector` by `degrees`, clockwise on screen (y points down).
fn rotate(vector: Vector, degrees: f32) -> Vector {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Vector::new(
        vector.x * cos - vector.y * sin,
        vector.x * sin + vector.y * cos,
    )
}

/// Converts the normalized crop rectangle to pixels in a canvas of `size`.
fn to_pixels(rect: Rectangle, size: Size) -> Rectangle {
    Rectangle::new(
        Point::new(rect.x * size.width, rect.y * size.height),
        Size::new(rect.width * size.width, rect.height * size.height),
    )
}

fn center(crop: Crop, size: Size) -> Point {
    to_pixels(crop.rect, size).center()
}

/// Returns the rotated corners in pixels: top left, top right, bottom right, bottom left.
fn corners(crop: Crop, size: Size) -> [Point; 4] {
    PixelCrop::of(crop, size).corners(crop.angle_degrees)
}

/// A crop in pixels of the image area: its center, and its size before the
/// rotation. The corners are linear in the center and the size, so a linear
/// step between two crops with the same angle moves each corner on a line.
#[derive(Copy, Clone, Debug, PartialEq)]
struct PixelCrop {
    center: Point,
    extent: Size,
}

impl PixelCrop {
    fn of(crop: Crop, size: Size) -> Self {
        let rect = to_pixels(crop.rect, size);
        Self {
            center: rect.center(),
            extent: rect.size(),
        }
    }

    /// The crop of `extent` that keeps `anchor` in place. `signs` gives the
    /// side of the crop on which the anchor is, from the crop center: -1, 0
    /// (the anchor is on the center line), or 1 on each axis of the crop.
    fn anchored(anchor: Point, signs: Vector, extent: Size, degrees: f32) -> Self {
        let half = Vector::new(signs.x * extent.width, signs.y * extent.height) * 0.5;
        Self {
            center: anchor + rotate(half, degrees),
            extent,
        }
    }

    fn corners(self, degrees: f32) -> [Point; 4] {
        let (half_width, half_height) = (self.extent.width / 2.0, self.extent.height / 2.0);
        [
            Vector::new(-half_width, -half_height),
            Vector::new(half_width, -half_height),
            Vector::new(half_width, half_height),
            Vector::new(-half_width, half_height),
        ]
        .map(|offset| self.center + rotate(offset, degrees))
    }

    /// The crop at `share` (0–1) of the way from `self` to `other`.
    fn lerp(self, other: Self, share: f32) -> Self {
        let along = |from: f32, to: f32| from + (to - from) * share;
        Self {
            center: Point::new(
                along(self.center.x, other.center.x),
                along(self.center.y, other.center.y),
            ),
            extent: Size::new(
                along(self.extent.width, other.extent.width),
                along(self.extent.height, other.extent.height),
            ),
        }
    }

    /// The normalized rectangle in an image area of `size`.
    fn normalized(self, size: Size) -> Rectangle {
        Rectangle::new(
            Point::new(
                (self.center.x - self.extent.width / 2.0) / size.width,
                (self.center.y - self.extent.height / 2.0) / size.height,
            ),
            Size::new(
                self.extent.width / size.width,
                self.extent.height / size.height,
            ),
        )
    }
}

/// Moves `from` toward `to` (both turned by `degrees`) as far as the corners
/// stay in an image area of `size`. `from` must be inside the image area.
fn toward(from: PixelCrop, to: PixelCrop, degrees: f32, size: Size) -> PixelCrop {
    let share = from
        .corners(degrees)
        .into_iter()
        .zip(to.corners(degrees))
        .fold(1.0_f32, |share, (start, end)| {
            let step = end - start;
            share
                .min(axis_share(start.x, step.x, size.width))
                .min(axis_share(start.y, step.y, size.height))
        });
    from.lerp(to, share.max(0.0))
}

/// Largest share of `step` that keeps `start + share × step` in 0–`length`.
fn axis_share(start: f32, step: f32, length: f32) -> f32 {
    // A start a rounding error outside counts as on the border.
    let start = start.clamp(0.0, length);
    if step > 0.0 {
        (length - start) / step
    } else if step < 0.0 {
        start / -step
    } else {
        f32::INFINITY
    }
}

/// Rule-of-thirds lines between the opposite edges of the rotated crop.
fn grid_lines(corners: [Point; 4]) -> Path {
    let along = |from: Point, to: Point, t: f32| from + (to - from) * t;
    let [top_left, top_right, bottom_right, bottom_left] = corners;
    Path::new(|builder| {
        for t in [1.0 / 3.0, 2.0 / 3.0] {
            builder.move_to(along(top_left, top_right, t));
            builder.line_to(along(bottom_left, bottom_right, t));
            builder.move_to(along(top_left, bottom_left, t));
            builder.line_to(along(top_right, bottom_right, t));
        }
    })
}

/// Returns the easel blades around a crop with `corners`: for each edge, a
/// band of `width` pixels on its outside, longer by `width` at both ends so
/// the blades meet at the corners. Each blade turns with its edge.
fn easel_blades(corners: [Point; 4], width: f32) -> [[Point; 4]; 4] {
    let center = Point::new(
        corners.iter().map(|corner| corner.x).sum::<f32>() / 4.0,
        corners.iter().map(|corner| corner.y).sum::<f32>() / 4.0,
    );
    std::array::from_fn(|index| {
        let start = corners[index];
        let end = corners[(index + 1) % 4];
        let edge = end - start;
        let length = edge.x.hypot(edge.y).max(f32::EPSILON);
        let along = Vector::new(edge.x / length, edge.y / length);
        let mut outward = Vector::new(-along.y, along.x);
        let middle = Point::new((start.x + end.x) / 2.0, (start.y + end.y) / 2.0);
        let from_center = middle - center;
        if outward.x * from_center.x + outward.y * from_center.y < 0.0 {
            outward = Vector::new(-outward.x, -outward.y);
        }
        let start = start - along * width;
        let end = end + along * width;
        [start, end, end + outward * width, start + outward * width]
    })
}

/// Returns the rotation handle position in pixels: above the center, toward
/// the top edge. In a low crop it moves to the top edge at most.
fn rotation_handle(crop: Crop, size: Size) -> Point {
    let rect = to_pixels(crop.rect, size);
    let offset = Vector::new(0.0, -ROTATION_HANDLE_DISTANCE.min(rect.height / 2.0));
    rect.center() + rotate(offset, crop.angle_degrees)
}

/// Returns the handle nearest to `pixel`, if it is in the handle radius.
/// The corner, move, and rotation handles come before the edges, so a press
/// on a corner never catches its edges.
fn hit_handle(crop: Crop, pixel: Point, size: Size) -> Option<Handle> {
    let corners = corners(crop, size);
    let points = corners
        .into_iter()
        .enumerate()
        .map(|(index, point)| (Handle::Corner(index), pixel.distance(point)))
        .chain([
            (Handle::Move, pixel.distance(center(crop, size))),
            (
                Handle::Rotation,
                pixel.distance(rotation_handle(crop, size)),
            ),
        ]);
    let edges = (0..4).map(|index| {
        let distance = distance_to_segment(pixel, corners[index], corners[(index + 1) % 4]);
        (Handle::Edge(index), distance)
    });
    nearest_in_radius(points).or_else(|| nearest_in_radius(edges))
}

fn nearest_in_radius(handles: impl Iterator<Item = (Handle, f32)>) -> Option<Handle> {
    handles
        .filter(|&(_, distance)| distance <= HANDLE_RADIUS)
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(handle, _)| handle)
}

/// Distance in pixels from `point` to the segment from `a` to `b`.
fn distance_to_segment(point: Point, a: Point, b: Point) -> f32 {
    let segment = b - a;
    let length_squared = segment.x * segment.x + segment.y * segment.y;
    if length_squared == 0.0 {
        return point.distance(a);
    }
    let along = point - a;
    let t = ((along.x * segment.x + along.y * segment.y) / length_squared).clamp(0.0, 1.0);
    point.distance(a + segment * t)
}

/// Makes the normalized rectangle when the user drags `handle` (a corner or
/// an edge) of `start` to `cursor`. The opposite corner or edge stays in
/// place, or the center with [`Resize::from_center`]. The crop stays inside
/// the image area of `size`. `None` if the crop would be smaller than the
/// smallest size: then the crop does not change.
fn resize(
    start: Crop,
    handle: Handle,
    cursor: Point,
    rules: Resize,
    size: Size,
) -> Option<Rectangle> {
    let degrees = start.angle_degrees;
    let current = PixelCrop::of(start, size);
    let corners = current.corners(degrees);
    let anchor = match handle {
        _ if rules.from_center => current.center,
        Handle::Corner(index) => corners[(index + 2) % 4],
        Handle::Edge(index) => {
            let (a, b) = (corners[(index + 2) % 4], corners[(index + 3) % 4]);
            Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
        }
        Handle::Move | Handle::Rotation => return None,
    };
    let local = rotate(cursor - anchor, -degrees);
    let scale = if rules.from_center { 2.0 } else { 1.0 };
    let depth = Vector::new(local.x.abs() * scale, local.y.abs() * scale);
    // With a locked ratio, an edge drag sets the other side from the ratio.
    let along = |length: f32| if rules.ratio.is_some() { 0.0 } else { length };
    let (extent, signs) = match handle {
        Handle::Edge(index) if index.is_multiple_of(2) => (
            Size::new(along(current.extent.width), depth.y),
            Vector::new(0.0, local.y.signum()),
        ),
        Handle::Edge(_) => (
            Size::new(depth.x, along(current.extent.height)),
            Vector::new(local.x.signum(), 0.0),
        ),
        _ => (
            Size::new(depth.x, depth.y),
            Vector::new(local.x.signum(), local.y.signum()),
        ),
    };
    let signs = if rules.from_center {
        Vector::new(0.0, 0.0)
    } else {
        signs
    };
    let target = shaped(extent, rules.ratio);
    let crop_of = |extent: Size| PixelCrop::anchored(anchor, signs, extent, degrees);

    // Grow from the anchor point: this keeps the ratio. A free crop then
    // grows each side alone, so a side at the border does not stop the other.
    let mut fitted = toward(crop_of(Size::ZERO), crop_of(target), degrees, size);
    if rules.ratio.is_none() {
        let wider = crop_of(Size::new(target.width, fitted.extent.height));
        fitted = toward(fitted, wider, degrees, size);
        let higher = crop_of(Size::new(fitted.extent.width, target.height));
        fitted = toward(fitted, higher, degrees, size);
    }
    let big_enough = fitted.extent.width.min(fitted.extent.height) >= MIN_SIDE * 0.999;
    big_enough.then(|| fitted.normalized(size))
}

/// Gives `extent` the width / height `ratio` (if any) and the smallest
/// size. With a ratio, the side that needs the larger crop sets the size.
fn shaped(extent: Size, ratio: Option<f32>) -> Size {
    match ratio {
        None => Size::new(extent.width.max(MIN_SIDE), extent.height.max(MIN_SIDE)),
        Some(ratio) => {
            let width = extent
                .width
                .max(extent.height * ratio)
                .max(MIN_SIDE)
                .max(MIN_SIDE * ratio);
            Size::new(width, width / ratio)
        }
    }
}

/// Turns `crop` to `degrees` (limited to ±[`MAX_ROTATION_DEGREES`]) around
/// its center. If a corner leaves the image area of `size`, the crop gets
/// smaller and keeps its aspect ratio. It never gets larger than `crop`.
pub fn rotate_inside(crop: Crop, degrees: f32, size: Size) -> Crop {
    let degrees = degrees.clamp(-MAX_ROTATION_DEGREES, MAX_ROTATION_DEGREES);
    let current = PixelCrop::of(crop, size);
    let point = PixelCrop {
        extent: Size::ZERO,
        ..current
    };
    Crop {
        rect: toward(point, current, degrees, size).normalized(size),
        angle_degrees: degrees,
    }
}

/// Moves `crop` so that its center is at `center` (in pixels). The size does
/// not change, and the rotated crop stays inside the image area of `size`.
fn move_to(crop: Crop, center: Point, size: Size) -> Rectangle {
    let current = PixelCrop::of(crop, size);
    let (sin, cos) = crop.angle_degrees.to_radians().sin_cos();
    let (width, height) = (current.extent.width, current.extent.height);
    // Half size of the box around the rotated crop.
    let half_x = (width * cos.abs() + height * sin.abs()) / 2.0;
    let half_y = (width * sin.abs() + height * cos.abs()) / 2.0;
    let center = Point::new(
        clamp_center(center.x, half_x, size.width),
        clamp_center(center.y, half_y, size.height),
    );
    PixelCrop { center, ..current }.normalized(size)
}

/// Keeps a center `value` so that `half` on each side stays in 0–`length`.
fn clamp_center(value: f32, half: f32, length: f32) -> f32 {
    if 2.0 * half >= length {
        length / 2.0
    } else {
        value.clamp(half, length - half)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Size = Size::new(200.0, 100.0);
    const EPSILON: f32 = 1e-4;

    fn assert_near(actual: f32, expected: f32) {
        assert!(
            (actual - expected).abs() < EPSILON,
            "expected {expected}, got {actual}"
        );
    }

    fn crop(angle_degrees: f32) -> Crop {
        Crop {
            rect: Rectangle::new(Point::new(0.25, 0.25), Size::new(0.5, 0.5)),
            angle_degrees,
        }
    }

    #[test]
    fn corners_follow_clockwise_rotation() {
        let unrotated = corners(crop(0.0), SIZE);
        assert_eq!(unrotated[0], Point::new(50.0, 25.0));
        assert_eq!(unrotated[2], Point::new(150.0, 75.0));

        // A quarter turn clockwise moves the top-left corner to the top right.
        let turned = corners(crop(90.0), SIZE);
        assert_near(turned[0].x, 125.0);
        assert_near(turned[0].y, 0.0);
    }

    #[test]
    fn hit_handle_finds_corners_move_and_rotation_handles() {
        let crop = Crop {
            rect: Rectangle::new(Point::new(0.25, 0.1), Size::new(0.5, 0.8)),
            angle_degrees: 0.0,
        };
        assert_eq!(
            hit_handle(crop, Point::new(52.0, 12.0), SIZE),
            Some(Handle::Corner(0))
        );
        assert_eq!(
            hit_handle(crop, Point::new(102.0, 51.0), SIZE),
            Some(Handle::Move)
        );
        let rotation = rotation_handle(crop, SIZE);
        assert_eq!(rotation, Point::new(100.0, 50.0 - ROTATION_HANDLE_DISTANCE));
        assert_eq!(hit_handle(crop, rotation, SIZE), Some(Handle::Rotation));
        let crop = self::crop(0.0);
        assert_eq!(
            hit_handle(crop, Point::new(80.0, 27.0), SIZE),
            Some(Handle::Edge(0))
        );
        assert_eq!(
            hit_handle(crop, Point::new(148.0, 40.0), SIZE),
            Some(Handle::Edge(1))
        );
        assert_eq!(hit_handle(crop, Point::new(70.0, 60.0), SIZE), None);
    }

    const FREE: Resize = Resize {
        ratio: None,
        from_center: false,
    };

    /// Asserts that all corners of `crop` are inside the image area.
    fn assert_inside(crop: Crop) {
        for corner in corners(crop, SIZE) {
            assert!(
                (-EPSILON..=SIZE.width + 1e-3).contains(&corner.x)
                    && (-EPSILON..=SIZE.height + 1e-3).contains(&corner.y),
                "corner {corner:?} is outside"
            );
        }
    }

    /// Drags corner `index` of `start` to `cursor` with `rules`.
    fn drag_corner(start: Crop, index: usize, cursor: Point, rules: Resize) -> Crop {
        let rect = resize(start, Handle::Corner(index), cursor, rules, SIZE)
            .expect("the crop is large enough");
        Crop { rect, ..start }
    }

    #[test]
    fn corner_drag_keeps_fixed_corner_without_rotation() {
        let rect = drag_corner(crop(0.0), 0, Point::new(20.0, 10.0), FREE).rect;
        assert_near(rect.x, 0.1);
        assert_near(rect.y, 0.1);
        assert_near(rect.width, 0.65);
        assert_near(rect.height, 0.65);
    }

    #[test]
    fn corner_drag_keeps_fixed_corner_with_rotation() {
        let start = crop(8.0);
        let fixed = corners(start, SIZE)[2];
        let dragged = corners(start, SIZE)[0] + Vector::new(-5.0, -3.0);
        let moved = drag_corner(start, 0, dragged, FREE);
        let after = corners(moved, SIZE)[2];
        assert_near(after.x, fixed.x);
        assert_near(after.y, fixed.y);
    }

    #[test]
    fn corner_drag_stays_inside_the_image() {
        // The left and top sides stop at the border; each side alone.
        let rect = drag_corner(crop(0.0), 0, Point::new(-90.0, -90.0), FREE).rect;
        assert_eq!(rect.position(), Point::ORIGIN);
        assert_near(rect.width, 0.75);
        assert_near(rect.height, 0.75);

        // A rotated crop: no corner goes past the border.
        let start = crop(-9.0);
        for cursor in [Point::new(-90.0, -90.0), Point::new(300.0, 10.0)] {
            assert_inside(drag_corner(start, 0, cursor, FREE));
            assert_inside(drag_corner(start, 1, cursor, FREE));
        }
    }

    #[test]
    fn corner_drag_keeps_the_minimum_size() {
        let collapsed = drag_corner(crop(0.0), 0, Point::new(150.0, 75.0), FREE);
        assert_near(collapsed.rect.width * SIZE.width, MIN_SIDE);
        assert_near(collapsed.rect.height * SIZE.height, MIN_SIDE);
    }

    #[test]
    fn locked_ratio_keeps_the_aspect_and_stays_inside() {
        let locked = Resize {
            ratio: Some(1.5),
            from_center: false,
        };
        let start = crop(5.0);
        for cursor in [
            Point::new(40.0, 20.0),
            Point::new(90.0, 10.0),
            Point::new(-200.0, -200.0),
        ] {
            let moved = drag_corner(start, 0, cursor, locked);
            let rect = to_pixels(moved.rect, SIZE);
            assert_near(rect.width / rect.height, 1.5);
            assert_inside(moved);
        }
        // An edge drag changes the other side to keep the ratio.
        let rect = resize(
            start,
            Handle::Edge(1),
            Point::new(170.0, 50.0),
            locked,
            SIZE,
        )
        .expect("the crop is large enough");
        let rect = to_pixels(rect, SIZE);
        assert_near(rect.width / rect.height, 1.5);
    }

    #[test]
    fn resize_from_center_keeps_the_center() {
        let from_center = Resize {
            ratio: None,
            from_center: true,
        };
        let start = crop(3.0);
        let moved = drag_corner(start, 2, Point::new(160.0, 70.0), from_center);
        assert_near(center(moved, SIZE).x, center(start, SIZE).x);
        assert_near(center(moved, SIZE).y, center(start, SIZE).y);
        assert!(moved.rect.width > start.rect.width);
        assert_inside(moved);
    }

    #[test]
    fn rotation_is_limited_and_shrinks_the_crop_into_the_image() {
        let full = Crop {
            rect: Rectangle::new(Point::ORIGIN, Size::new(1.0, 1.0)),
            angle_degrees: 0.0,
        };
        let turned = rotate_inside(full, 25.0, SIZE);
        assert_near(turned.angle_degrees, MAX_ROTATION_DEGREES);
        assert_inside(turned);
        // The crop keeps its aspect ratio and its center.
        assert_near(turned.rect.width / turned.rect.height, 1.0);
        assert_near(center(turned, SIZE).x, 100.0);

        let back = rotate_inside(turned, -3.0, SIZE);
        assert_near(back.angle_degrees, -3.0);
        assert_inside(back);
    }

    #[test]
    fn rotation_handle_stays_inside_a_low_crop() {
        let low = Crop {
            rect: Rectangle::new(Point::new(0.25, 0.4), Size::new(0.5, 0.2)),
            angle_degrees: 0.0,
        };
        // The crop is 20 px high: the handle stops at the top edge.
        assert_eq!(rotation_handle(low, SIZE), Point::new(100.0, 40.0));
    }

    #[test]
    fn move_keeps_size_and_stays_inside_image() {
        let start = crop(0.0);
        let moved = move_to(start, Point::new(110.0, 60.0), SIZE);
        assert_near(moved.x, 0.3);
        assert_near(moved.y, 0.35);
        assert_near(moved.width, start.rect.width);
        assert_near(moved.height, start.rect.height);

        let outside = move_to(start, Point::new(-50.0, 500.0), SIZE);
        assert_near(outside.x, 0.0);
        assert_near(outside.y, 0.5);

        let rotated = crop(7.0);
        let rect = move_to(rotated, Point::new(-50.0, 500.0), SIZE);
        assert_inside(Crop { rect, ..rotated });
    }

    /// Drags edge `index` of `start` to `cursor`, as the widget does.
    fn drag_edge(start: Crop, index: usize, cursor: Point) -> Crop {
        let rect = resize(start, Handle::Edge(index), cursor, FREE, SIZE)
            .expect("the crop is large enough");
        Crop { rect, ..start }
    }

    #[test]
    fn edge_drag_moves_only_that_edge() {
        let start = crop(0.0);
        // The top edge moves up 10 px; the cursor x does not change the width.
        let moved = drag_edge(start, 0, Point::new(10.0, 15.0));
        assert_near(moved.rect.x, start.rect.x);
        assert_near(moved.rect.width, start.rect.width);
        assert_near(moved.rect.y, 0.15);
        assert_near(moved.rect.y + moved.rect.height, 0.75);

        // The right edge moves right 20 px.
        let moved = drag_edge(start, 1, Point::new(170.0, 0.0));
        assert_near(moved.rect.x, start.rect.x);
        assert_near(moved.rect.width, 0.6);
        assert_near(moved.rect.height, start.rect.height);
    }

    #[test]
    fn edge_drag_keeps_the_opposite_edge_with_rotation() {
        let start = crop(20.0);
        let before = corners(start, SIZE);
        let moved = drag_edge(start, 0, before[0] + rotate(Vector::new(0.0, -6.0), 20.0));
        let after = corners(moved, SIZE);
        for index in [2, 3] {
            assert_near(after[index].x, before[index].x);
            assert_near(after[index].y, before[index].y);
        }
    }

    #[test]
    fn easel_blades_lie_outside_a_rotated_crop() {
        let crop = Crop {
            rect: Rectangle::new(Point::new(0.2, 0.2), Size::new(0.6, 0.6)),
            angle_degrees: 7.0,
        };
        let corners = corners(crop, SIZE);
        let middle = center(crop, SIZE);
        let inner = |point: Point| point.distance(middle);
        for (index, blade) in easel_blades(corners, 10.0).iter().enumerate() {
            let edge_middle = Point::new(
                (corners[index].x + corners[(index + 1) % 4].x) / 2.0,
                (corners[index].y + corners[(index + 1) % 4].y) / 2.0,
            );
            let outer_middle = Point::new(
                (blade[2].x + blade[3].x) / 2.0,
                (blade[2].y + blade[3].y) / 2.0,
            );
            assert!(
                (outer_middle.distance(edge_middle) - 10.0).abs() < 1e-3,
                "blade {index} is not {} px wide",
                10.0
            );
            assert!(
                inner(outer_middle) > inner(edge_middle),
                "blade {index} is inside the crop"
            );
        }
    }
}
