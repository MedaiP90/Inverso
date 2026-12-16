//! Eyedropper overlay: the user drags a rectangle on the image to pick an
//! area. On release, the overlay publishes the rectangle in normalized image
//! coordinates (0.0–1.0).
//!
//! The image area is the whole canvas, or the image rectangle of a
//! [`Viewport`] when the image is zoomed.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Event, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};
use inverso_project::NormRect;

use super::image_view::Viewport;

/// Eyedropper overlay widget. It publishes the picked area on each release.
#[derive(Debug, Default)]
pub struct SampleOverlay {
    /// Zoom and pan, and the full image size; `None` if the image fills the canvas.
    placement: Option<(Viewport, Size)>,
}

/// The drag in progress: its start and its current point, normalized.
#[derive(Debug, Default)]
pub struct SampleDrag {
    points: Option<(Point, Point)>,
}

impl SampleOverlay {
    /// Places the overlay on an image of `image_size` pixels that is shown
    /// with `viewport`.
    pub fn set_viewport(&mut self, viewport: Viewport, image_size: Size) {
        self.placement = Some((viewport, image_size));
    }

    pub fn view(&self) -> Element<'_, NormRect> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// The image area in a canvas of size `bounds`.
    fn area(&self, bounds: Size) -> Rectangle {
        match self.placement {
            Some((viewport, image)) => viewport.image_rect(bounds, image),
            None => Rectangle::with_size(bounds),
        }
    }
}

impl canvas::Program<NormRect> for SampleOverlay {
    type State = SampleDrag;

    fn update(
        &self,
        state: &mut SampleDrag,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<NormRect>> {
        let area = self.area(bounds.size());
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)?;
                if !area.contains(pixel) {
                    return None;
                }
                let point = normalized(pixel, area);
                state.points = Some((point, point));
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (start, _) = state.points?;
                let pixel = cursor.position_from(bounds.position())?;
                state.points = Some((start, normalized(pixel, area)));
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let (start, end) = state.points.take()?;
                Some(Action::publish(rect_between(start, end)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &SampleDrag,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let Some((start, end)) = state.points else {
            return Vec::new();
        };
        let area = self.area(bounds.size());
        let rect = rect_between(start, end);
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let top_left = Point::new(area.x + rect.x * area.width, area.y + rect.y * area.height);
        let size = Size::new(rect.width * area.width, rect.height * area.height);
        let path = Path::rectangle(top_left, size);
        frame.fill(&path, Color::WHITE.scale_alpha(0.15));
        frame.stroke(
            &path,
            Stroke::default().with_width(1.5).with_color(Color::WHITE),
        );
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        _state: &SampleDrag,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        let area = self.area(bounds.size());
        if cursor
            .position_in(bounds)
            .is_some_and(|pixel| area.contains(pixel))
        {
            mouse::Interaction::Crosshair
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Position of `pixel` in `area`, normalized and clamped to the image.
fn normalized(pixel: Point, area: Rectangle) -> Point {
    Point::new(
        ((pixel.x - area.x) / area.width).clamp(0.0, 1.0),
        ((pixel.y - area.y) / area.height).clamp(0.0, 1.0),
    )
}

/// The rectangle with the corners `a` and `b`, in any order.
fn rect_between(a: Point, b: Point) -> NormRect {
    NormRect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        width: (a.x - b.x).abs(),
        height: (a.y - b.y).abs(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_in_any_direction_gives_the_same_rectangle_inside_the_image() {
        let area = Rectangle::new(Point::new(10.0, 20.0), Size::new(200.0, 100.0));
        let a = normalized(Point::new(60.0, 70.0), area);
        // Past the bottom-right corner of the image: clamped.
        let b = normalized(Point::new(400.0, 300.0), area);

        let expected = NormRect {
            x: 0.25,
            y: 0.5,
            width: 0.75,
            height: 0.5,
        };
        assert_eq!(rect_between(a, b), expected);
        assert_eq!(rect_between(b, a), expected);
    }
}
