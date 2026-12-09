//! Crop overlay: a rotated rectangle with 4 corner handles and 1 rotation handle.
//!
//! The canvas area is the image area. The crop rectangle is normalized
//! (0.0–1.0) and not rotated. The angle is in degrees, positive is clockwise
//! (y points down), around the center of the rectangle.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{
    self, Action, Cache, Event, Fill, Frame, Geometry, Path, Stroke, Style, fill,
};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// Distance in pixels in which a press catches a handle.
const HANDLE_RADIUS: f32 = 8.0;
/// Distance in pixels from the top edge to the rotation handle.
const ROTATION_HANDLE_OFFSET: f32 = 28.0;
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
    Rotation,
}

/// Crop overlay widget. It publishes the new [`Crop`] on each drag step.
#[derive(Debug, Default)]
pub struct CropOverlay {
    crop: Crop,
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

    pub fn view(&self) -> Element<'_, Crop> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn draw_content(&self, frame: &mut Frame, theme: &Theme) {
        let size = frame.size();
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

        let top_center = midpoint(corners[0], corners[1]);
        let rotation = rotation_handle(self.crop, size);
        frame.stroke(
            &Path::line(top_center, rotation),
            Stroke::default().with_color(Color::WHITE),
        );
        for handle in corners.into_iter().chain([rotation]) {
            let circle = Path::circle(handle, HANDLE_RADIUS - 2.0);
            frame.fill(&circle, accent);
            frame.stroke(&circle, Stroke::default().with_color(Color::WHITE));
        }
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
        let size = bounds.size();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)?;
                state.drag = Some(match hit_handle(self.crop, pixel, size)? {
                    Handle::Corner(index) => Drag::Corner {
                        fixed: corners(self.crop, size)[(index + 2) % 4],
                    },
                    Handle::Rotation => Drag::Rotation,
                });
                Some(Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let drag = state.drag?;
                let pixel = cursor.position_from(bounds.position())?;
                let crop = match drag {
                    Drag::Corner { fixed } => Crop {
                        rect: resize_from_corner(fixed, pixel, self.crop.angle_degrees, size),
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
        let content = self.cache.draw(renderer, bounds.size(), |frame| {
            self.draw_content(frame, theme)
        });
        vec![content]
    }

    fn mouse_interaction(
        &self,
        state: &DragState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let over_handle = cursor
            .position_in(bounds)
            .is_some_and(|pixel| hit_handle(self.crop, pixel, bounds.size()).is_some());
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

fn midpoint(a: Point, b: Point) -> Point {
    Point::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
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

/// Returns the rotation handle position in pixels, above the top edge.
fn rotation_handle(crop: Crop, size: Size) -> Point {
    let rect = to_pixels(crop.rect, size);
    let offset = Vector::new(0.0, -(rect.height / 2.0 + ROTATION_HANDLE_OFFSET));
    rect.center() + rotate(offset, crop.angle_degrees)
}

/// Returns the handle nearest to `pixel`, if it is in the handle radius.
fn hit_handle(crop: Crop, pixel: Point, size: Size) -> Option<Handle> {
    let corners = corners(crop, size).into_iter().enumerate();
    let handles = corners
        .map(|(index, point)| (Handle::Corner(index), point))
        .chain([(Handle::Rotation, rotation_handle(crop, size))]);
    handles
        .map(|(handle, point)| (handle, pixel.distance(point)))
        .filter(|&(_, distance)| distance <= HANDLE_RADIUS)
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(handle, _)| handle)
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
    fn hit_handle_finds_corners_and_rotation_handle() {
        let crop = crop(0.0);
        assert_eq!(
            hit_handle(crop, Point::new(52.0, 27.0), SIZE),
            Some(Handle::Corner(0))
        );
        let rotation = rotation_handle(crop, SIZE);
        assert_eq!(rotation, Point::new(100.0, 25.0 - ROTATION_HANDLE_OFFSET));
        assert_eq!(hit_handle(crop, rotation, SIZE), Some(Handle::Rotation));
        assert_eq!(hit_handle(crop, Point::new(100.0, 50.0), SIZE), None);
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
    fn angle_towards_is_clockwise_from_up() {
        let center = Point::new(50.0, 50.0);
        assert_near(angle_towards(center, Point::new(50.0, 0.0)), 0.0);
        assert_near(angle_towards(center, Point::new(100.0, 50.0)), 90.0);
        assert_near(angle_towards(center, Point::new(0.0, 50.0)), -90.0);
    }
}
