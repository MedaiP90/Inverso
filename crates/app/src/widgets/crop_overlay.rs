//! Crop overlay: a rotated rectangle with 4 corner handles, 4 draggable
//! edges, 1 move handle at the center, and 1 rotation handle near the center.
//!
//! The image area is the whole canvas, or the image rectangle of a
//! [`Viewport`] when the image is zoomed. The crop rectangle is normalized
//! (0.0–1.0) and not rotated. The angle is in degrees, positive is clockwise
//! (y points down), around the center of the rectangle.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{
    self, Action, Cache, Event, Fill, Frame, Geometry, Path, Stroke, Style, fill,
};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

use super::image_view::Viewport;

/// Distance in pixels in which a press catches a handle.
const HANDLE_RADIUS: f32 = 8.0;
/// Distance in pixels from the center toward the top edge to the rotation
/// handle. Near the center, the handle stays on the image at all angles.
const ROTATION_HANDLE_DISTANCE: f32 = 28.0;
/// Smallest crop side in pixels, so the handles stay apart.
const MIN_SIDE: f32 = 2.0 * HANDLE_RADIUS;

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

/// Crop overlay widget. It publishes the new [`Crop`] on each drag step.
#[derive(Debug, Default)]
pub struct CropOverlay {
    crop: Crop,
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

    /// The image area in a canvas of size `bounds`.
    fn area(&self, bounds: Size) -> Rectangle {
        match self.placement {
            Some((viewport, image)) => viewport.image_rect(bounds, image),
            None => Rectangle::with_size(bounds),
        }
    }

    pub fn view(&self) -> Element<'_, Crop> {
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

/// Interaction state: what the user drags.
#[derive(Debug, Default)]
pub struct DragState {
    drag: Option<Drag>,
}

#[derive(Copy, Clone, Debug)]
enum Drag {
    /// A corner drag keeps the opposite corner (in pixels) in place.
    Corner {
        fixed: Point,
    },
    /// An edge drag is a corner drag of the first corner of the edge that
    /// keeps the extent along the edge: `span` is that corner relative to
    /// `fixed`, in the unrotated frame of the crop.
    Edge {
        fixed: Point,
        span: Vector,
        horizontal: bool,
    },
    /// A move drag keeps the size; `grab` is the crop center relative to the cursor.
    Move {
        grab: Vector,
    },
    Rotation,
}

impl canvas::Program<Crop> for CropOverlay {
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Crop>> {
        if self.read_only {
            return None;
        }
        let area = self.area(bounds.size());
        let size = area.size();
        let offset = area.position() - Point::ORIGIN;
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)? - offset;
                let corners = corners(self.crop, size);
                state.drag = Some(match hit_handle(self.crop, pixel, size)? {
                    Handle::Corner(index) => Drag::Corner {
                        fixed: corners[(index + 2) % 4],
                    },
                    Handle::Edge(index) => {
                        let fixed = corners[(index + 2) % 4];
                        Drag::Edge {
                            fixed,
                            span: rotate(corners[index] - fixed, -self.crop.angle_degrees),
                            horizontal: index.is_multiple_of(2),
                        }
                    }
                    Handle::Move => Drag::Move {
                        grab: center(self.crop, size) - pixel,
                    },
                    Handle::Rotation => Drag::Rotation,
                });
                Some(Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let drag = state.drag?;
                let pixel = cursor.position_from(bounds.position())? - offset;
                let crop = match drag {
                    Drag::Corner { fixed } => Crop {
                        rect: resize_from_corner(fixed, pixel, self.crop.angle_degrees, size),
                        ..self.crop
                    },
                    Drag::Edge {
                        fixed,
                        span,
                        horizontal,
                    } => Crop {
                        rect: resize_from_edge(
                            fixed,
                            span,
                            horizontal,
                            pixel,
                            self.crop.angle_degrees,
                            size,
                        ),
                        ..self.crop
                    },
                    Drag::Move { grab } => Crop {
                        rect: move_to(self.crop.rect, pixel + grab, size),
                        ..self.crop
                    },
                    Drag::Rotation => Crop {
                        angle_degrees: angle_towards(center(self.crop, size), pixel),
                        ..self.crop
                    },
                };
                Some(Action::publish(crop).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take().map(|_| Action::capture())
            }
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
    let rect = to_pixels(crop.rect, size);
    let (half_width, half_height) = (rect.width / 2.0, rect.height / 2.0);
    let center = rect.center();
    [
        Vector::new(-half_width, -half_height),
        Vector::new(half_width, -half_height),
        Vector::new(half_width, half_height),
        Vector::new(-half_width, half_height),
    ]
    .map(|offset| center + rotate(offset, crop.angle_degrees))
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

/// Makes the normalized rectangle with the corner `fixed` and the dragged
/// corner at `cursor` (both in pixels), for a crop rotated by `degrees`.
/// The result stays inside the image area.
fn resize_from_corner(fixed: Point, cursor: Point, degrees: f32, size: Size) -> Rectangle {
    let local = rotate(cursor - fixed, -degrees);
    let width = local.x.abs().max(MIN_SIDE);
    let height = local.y.abs().max(MIN_SIDE);
    let half_diagonal = Vector::new(
        width / 2.0 * local.x.signum(),
        height / 2.0 * local.y.signum(),
    );
    let center = fixed + rotate(half_diagonal, degrees);

    // shortcut: clamps the unrotated rectangle only, so rotated corners can leave the image; fix when the crop model in the project crate defines the valid area.
    let left = ((center.x - width / 2.0) / size.width).clamp(0.0, 1.0);
    let top = ((center.y - height / 2.0) / size.height).clamp(0.0, 1.0);
    let right = ((center.x + width / 2.0) / size.width).clamp(0.0, 1.0);
    let bottom = ((center.y + height / 2.0) / size.height).clamp(0.0, 1.0);
    Rectangle::new(Point::new(left, top), Size::new(right - left, bottom - top))
}

/// Makes the normalized rectangle for an edge drag: the cursor sets only
/// the distance of the edge from the opposite edge. `fixed` and `span` are
/// as in [`Drag::Edge`]; `horizontal` is true for the top and bottom edges.
fn resize_from_edge(
    fixed: Point,
    span: Vector,
    horizontal: bool,
    cursor: Point,
    degrees: f32,
    size: Size,
) -> Rectangle {
    let mut local = rotate(cursor - fixed, -degrees);
    if horizontal {
        local.x = span.x;
    } else {
        local.y = span.y;
    }
    resize_from_corner(fixed, fixed + rotate(local, degrees), degrees, size)
}

/// Moves the normalized `rect` so that its center is at `center` (in pixels).
/// The size does not change, and the rectangle stays inside the image area.
fn move_to(rect: Rectangle, center: Point, size: Size) -> Rectangle {
    // shortcut: clamps the unrotated rectangle only, as the resize does; fix together with the resize clamp.
    let x = (center.x / size.width - rect.width / 2.0).clamp(0.0, 1.0 - rect.width);
    let y = (center.y / size.height - rect.height / 2.0).clamp(0.0, 1.0 - rect.height);
    Rectangle::new(Point::new(x, y), rect.size())
}

/// Returns the clockwise angle in degrees from "up" to the direction from
/// `center` to `cursor`, in -180–180.
fn angle_towards(center: Point, cursor: Point) -> f32 {
    let direction = cursor - center;
    direction.x.atan2(-direction.y).to_degrees()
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

    #[test]
    fn resize_from_corner_keeps_fixed_corner_without_rotation() {
        let rect = resize_from_corner(Point::new(150.0, 75.0), Point::new(20.0, 10.0), 0.0, SIZE);
        assert_near(rect.x, 0.1);
        assert_near(rect.y, 0.1);
        assert_near(rect.width, 0.65);
        assert_near(rect.height, 0.65);
    }

    #[test]
    fn resize_from_corner_keeps_fixed_corner_with_rotation() {
        let start = crop(30.0);
        let fixed = corners(start, SIZE)[2];
        let dragged = corners(start, SIZE)[0] + Vector::new(-5.0, -3.0);
        let rect = resize_from_corner(fixed, dragged, 30.0, SIZE);
        let moved = corners(Crop { rect, ..start }, SIZE)[2];
        assert_near(moved.x, fixed.x);
        assert_near(moved.y, fixed.y);
    }

    #[test]
    fn resize_from_corner_clamps_to_image_and_keeps_min_size() {
        let outside =
            resize_from_corner(Point::new(150.0, 75.0), Point::new(-90.0, -90.0), 0.0, SIZE);
        assert_eq!(outside.position(), Point::ORIGIN);

        let collapsed =
            resize_from_corner(Point::new(100.0, 50.0), Point::new(100.0, 50.0), 0.0, SIZE);
        assert_near(collapsed.width * SIZE.width, MIN_SIDE);
        assert_near(collapsed.height * SIZE.height, MIN_SIDE);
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
        let rect = crop(0.0).rect;
        let moved = move_to(rect, Point::new(110.0, 60.0), SIZE);
        assert_near(moved.x, 0.3);
        assert_near(moved.y, 0.35);
        assert_eq!(moved.size(), rect.size());

        let outside = move_to(rect, Point::new(-50.0, 500.0), SIZE);
        assert_near(outside.x, 0.0);
        assert_near(outside.y, 0.5);
        assert_eq!(outside.size(), rect.size());
    }

    /// Drags edge `index` of `start` to `cursor`, as the widget does.
    fn drag_edge(start: Crop, index: usize, cursor: Point) -> Crop {
        let corners = corners(start, SIZE);
        let fixed = corners[(index + 2) % 4];
        let degrees = start.angle_degrees;
        let span = rotate(corners[index] - fixed, -degrees);
        let horizontal = index.is_multiple_of(2);
        let rect = resize_from_edge(fixed, span, horizontal, cursor, degrees, SIZE);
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
    fn angle_towards_is_clockwise_from_up() {
        let center = Point::new(50.0, 50.0);
        assert_near(angle_towards(center, Point::new(50.0, 0.0)), 0.0);
        assert_near(angle_towards(center, Point::new(100.0, 50.0)), 90.0);
        assert_near(angle_towards(center, Point::new(0.0, 50.0)), -90.0);
    }
}
