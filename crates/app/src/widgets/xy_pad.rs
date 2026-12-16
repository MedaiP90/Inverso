//! XY pad: one handle that sets two values together, each from -1.0 to 1.0.
//! The frame view uses it for the white balance: temperature on the
//! horizontal axis (blue to yellow), tint on the vertical axis (green at
//! the bottom, magenta at the top).
//!
//! A press moves the handle to the pointer, and a drag moves it on. Wrap the
//! pad in [`super::on_double_click`] to reset it.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Event, Frame, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// Radius of the handle in pixels.
const HANDLE_RADIUS: f32 = 6.0;

/// Width of the colored strip at each edge, in pixels.
const EDGE_WIDTH: f32 = 3.0;

/// Opacity of the colored edge strips: a hint, not a color patch.
const EDGE_ALPHA: f32 = 0.6;

const BLUE: Color = Color::from_rgb(0.35, 0.55, 0.95);
const YELLOW: Color = Color::from_rgb(0.95, 0.82, 0.3);
const GREEN: Color = Color::from_rgb(0.4, 0.8, 0.45);
const MAGENTA: Color = Color::from_rgb(0.85, 0.4, 0.8);

/// A change of the pad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum XyPadEvent {
    /// The handle moved to this value: `x` and `y` in -1.0 to 1.0, `y`
    /// positive at the top.
    Moved(Point),
    /// The user released the handle.
    Released,
}

/// XY pad widget. The caller gives the value with [`XyPad::new`].
#[derive(Debug, Clone, Copy)]
pub struct XyPad {
    value: Point,
}

/// The pad is in a drag.
#[derive(Debug, Default)]
pub struct PadDrag {
    dragging: bool,
}

impl XyPad {
    /// Makes a pad with the handle at `x`, `y` (each in -1.0 to 1.0).
    pub fn new(x: f32, y: f32) -> Self {
        Self {
            value: Point::new(x, y),
        }
    }

    pub fn view(self) -> Element<'static, XyPadEvent> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn draw_edges(frame: &mut Frame) {
        let Size { width, height } = frame.size();
        let edges = [
            (Point::ORIGIN, Size::new(EDGE_WIDTH, height), BLUE),
            (
                Point::new(width - EDGE_WIDTH, 0.0),
                Size::new(EDGE_WIDTH, height),
                YELLOW,
            ),
            (Point::ORIGIN, Size::new(width, EDGE_WIDTH), MAGENTA),
            (
                Point::new(0.0, height - EDGE_WIDTH),
                Size::new(width, EDGE_WIDTH),
                GREEN,
            ),
        ];
        for (top_left, size, color) in edges {
            frame.fill_rectangle(top_left, size, color.scale_alpha(EDGE_ALPHA));
        }
    }
}

impl canvas::Program<XyPadEvent> for XyPad {
    type State = PadDrag;

    fn update(
        &self,
        state: &mut PadDrag,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<XyPadEvent>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)?;
                state.dragging = true;
                Some(
                    Action::publish(XyPadEvent::Moved(to_value(pixel, bounds.size())))
                        .and_capture(),
                )
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) if state.dragging => {
                let pixel = cursor.position_from(bounds.position())?;
                Some(
                    Action::publish(XyPadEvent::Moved(to_value(pixel, bounds.size())))
                        .and_capture(),
                )
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.dragging => {
                state.dragging = false;
                Some(Action::publish(XyPadEvent::Released).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &PadDrag,
        renderer: &Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let palette = theme.palette();
        let mut frame = Frame::new(renderer, bounds.size());
        let size = frame.size();
        Self::draw_edges(&mut frame);

        let center = frame.center();
        let axes = Path::new(|builder| {
            builder.move_to(Point::new(0.0, center.y));
            builder.line_to(Point::new(size.width, center.y));
            builder.move_to(Point::new(center.x, 0.0));
            builder.line_to(Point::new(center.x, size.height));
        });
        frame.stroke(
            &axes,
            Stroke::default().with_color(palette.text.scale_alpha(0.2)),
        );

        let handle = Path::circle(to_screen(self.value, size), HANDLE_RADIUS);
        frame.fill(&handle, palette.primary);
        frame.stroke(&handle, Stroke::default().with_color(palette.text));
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &PadDrag,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        if state.dragging {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::default()
        }
    }
}

/// The value at `pixel` of a pad of `size`, clamped to -1.0 to 1.0.
fn to_value(pixel: Point, size: Size) -> Point {
    let x = pixel.x / size.width * 2.0 - 1.0;
    let y = 1.0 - pixel.y / size.height * 2.0;
    Point::new(x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0))
}

/// The pixel of `value` on a pad of `size`.
fn to_screen(value: Point, size: Size) -> Point {
    let half = Vector::new(size.width / 2.0, size.height / 2.0);
    Point::new(half.x * (1.0 + value.x), half.y * (1.0 - value.y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_and_value_are_inverse() {
        let size = Size::new(200.0, 120.0);
        let value = Point::new(0.25, -0.5);

        let back = to_value(to_screen(value, size), size);

        assert!((back.x - value.x).abs() < 1e-6 && (back.y - value.y).abs() < 1e-6);
    }

    #[test]
    fn a_pointer_outside_the_pad_gives_the_nearest_edge() {
        let value = to_value(Point::new(-30.0, 500.0), Size::new(100.0, 100.0));

        assert_eq!(value, Point::new(-1.0, -1.0));
    }
}
