//! Film decorations: the sprocket band of a film strip and a 35 mm film
//! canister. They only draw; they publish no events.

use iced::alignment::{Horizontal, Vertical};
use iced::mouse::Cursor;
use iced::widget::canvas::{self, Frame, Geometry, Path, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::theme::{FILM_BASE, MONO};

/// Distance between two sprocket holes in pixels.
const SPROCKET_PITCH: f32 = 16.0;
const SPROCKET_WIDTH: f32 = 8.0;

/// A row of sprocket holes along the edge of a film strip, as wide as its
/// parent. The holes show the `hole` color of the light behind the film.
pub fn sprocket_band<'a, M: 'a>(height: f32, hole: Color) -> Element<'a, M> {
    canvas::Canvas::new(Sprockets { hole })
        .width(Length::Fill)
        .height(height)
        .into()
}

/// A 35 mm film canister with a colored label `band` and a short `label`
/// on it, and the film leader out of its side.
pub fn canister<'a, M: 'a>(band: Color, label: String) -> Element<'a, M> {
    canvas::Canvas::new(Canister { band, label })
        .width(CANISTER_SIZE.width)
        .height(CANISTER_SIZE.height)
        .into()
}

/// Size of the canister drawing, the film leader included.
pub const CANISTER_SIZE: Size = Size::new(110.0, 100.0);

/// The positions of the sprocket holes in a band of `width`: centered, at
/// a fixed pitch.
fn sprocket_positions(width: f32) -> impl Iterator<Item = f32> {
    let count = (width / SPROCKET_PITCH).floor() as usize;
    let start = (width - count as f32 * SPROCKET_PITCH) / 2.0;
    (0..count).map(move |index| {
        start + index as f32 * SPROCKET_PITCH + (SPROCKET_PITCH - SPROCKET_WIDTH) / 2.0
    })
}

struct Sprockets {
    hole: Color,
}

impl<M> canvas::Program<M> for Sprockets {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let hole_height = bounds.height * 0.55;
        let top = (bounds.height - hole_height) / 2.0;
        for x in sprocket_positions(bounds.width) {
            let hole = Path::rounded_rectangle(
                Point::new(x, top),
                Size::new(SPROCKET_WIDTH, hole_height),
                1.5.into(),
            );
            frame.fill(&hole, self.hole);
        }
        vec![frame.into_geometry()]
    }
}

struct Canister {
    band: Color,
    label: String,
}

impl<M> canvas::Program<M> for Canister {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let body = Rectangle::new(Point::new(8.0, 12.0), Size::new(56.0, 76.0));

        // The film leader comes out of the slot on the right side.
        let leader = Path::new(|builder| {
            builder.move_to(Point::new(body.x + body.width, 36.0));
            builder.line_to(Point::new(bounds.width - 4.0, 40.0));
            builder.line_to(Point::new(bounds.width - 4.0, 70.0));
            builder.line_to(Point::new(body.x + body.width, 70.0));
            builder.close();
        });
        frame.fill(&leader, FILM_BASE);

        frame.fill_rectangle(
            body.position(),
            body.size(),
            Color::from_rgb8(0x5a, 0x57, 0x54),
        );
        // A light stripe makes the body look round.
        frame.fill_rectangle(
            Point::new(body.x + 12.0, body.y),
            Size::new(10.0, body.height),
            Color::from_rgb8(0x8e, 0x8b, 0x86),
        );
        frame.fill_rectangle(
            Point::new(body.x, body.y + 16.0),
            Size::new(body.width, 40.0),
            self.band,
        );
        for y in [body.y - 6.0, body.y + body.height - 2.0] {
            let cap = Path::rounded_rectangle(
                Point::new(body.x - 3.0, y),
                Size::new(body.width + 6.0, 8.0),
                3.0.into(),
            );
            frame.fill(&cap, Color::from_rgb8(0x2e, 0x2c, 0x2a));
        }
        frame.fill_text(Text {
            content: self.label.clone(),
            position: Point::new(body.x + body.width / 2.0, body.y + 36.0),
            color: Color::from_rgb8(0x1e, 0x1a, 0x17),
            size: 14.0.into(),
            font: MONO,
            align_x: Horizontal::Center.into(),
            align_y: Vertical::Center,
            ..Text::default()
        });
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprocket_holes_are_centered_and_inside_the_band() {
        let width = 200.0;
        let positions: Vec<f32> = sprocket_positions(width).collect();
        assert_eq!(positions.len(), 12);
        let left = positions[0];
        let right = width - (positions[positions.len() - 1] + SPROCKET_WIDTH);
        assert!((left - right).abs() < 1e-3, "left {left}, right {right}");
    }

    #[test]
    fn narrow_band_has_no_holes() {
        assert_eq!(sprocket_positions(10.0).count(), 0);
    }
}
