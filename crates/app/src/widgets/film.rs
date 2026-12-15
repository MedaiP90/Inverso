//! Film decorations: the sprocket band of a film strip, a 35 mm film
//! canister, and a photo album. They only draw; they publish no events.

use iced::alignment::{Horizontal, Vertical};
use iced::mouse::Cursor;
use iced::widget::canvas::{self, Frame, Geometry, Path, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::theme::{AMBER, FILM_BASE, MONO};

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

/// A closed photo album with a print on its cover, as large as a canister.
pub fn album<'a, M: 'a>() -> Element<'a, M> {
    canvas::Canvas::new(Album)
        .width(CANISTER_SIZE.width)
        .height(CANISTER_SIZE.height)
        .into()
}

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

struct Album;

impl<M> canvas::Program<M> for Album {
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
        let cover = Rectangle::new(Point::new(18.0, 8.0), Size::new(74.0, 84.0));

        // The edges of the pages show on the right and at the bottom.
        let pages = Path::rounded_rectangle(
            Point::new(cover.x + 4.0, cover.y + 4.0),
            cover.size(),
            3.0.into(),
        );
        frame.fill(&pages, Color::from_rgb8(0xe9, 0xe1, 0xd2));
        frame.fill(
            &Path::rounded_rectangle(cover.position(), cover.size(), 3.0.into()),
            Color::from_rgb8(0x5a, 0x3b, 0x2a),
        );
        // The spine, with two gold bands.
        frame.fill_rectangle(
            cover.position(),
            Size::new(12.0, cover.height),
            Color::from_rgb8(0x43, 0x2b, 0x1e),
        );
        for y in [cover.y + 10.0, cover.y + cover.height - 14.0] {
            frame.fill_rectangle(
                Point::new(cover.x, y),
                Size::new(12.0, 4.0),
                Color::from_rgb8(0xc8, 0x9b, 0x52),
            );
        }

        // A print with a white border: sky, sun, and a hill.
        let print = Rectangle::new(
            Point::new(cover.x + 22.0, cover.y + 16.0),
            Size::new(44.0, 36.0),
        );
        frame.fill_rectangle(
            print.position(),
            print.size(),
            Color::from_rgb8(0xf4, 0xee, 0xe2),
        );
        let picture = Rectangle::new(
            Point::new(print.x + 3.0, print.y + 3.0),
            Size::new(print.width - 6.0, print.height - 6.0),
        );
        frame.fill_rectangle(
            picture.position(),
            picture.size(),
            Color::from_rgb8(0x7d, 0x9c, 0xa8),
        );
        frame.fill(
            &Path::circle(Point::new(picture.x + 27.0, picture.y + 9.0), 4.5),
            AMBER,
        );
        let hill = Path::new(|builder| {
            builder.move_to(Point::new(picture.x, picture.y + picture.height));
            builder.line_to(Point::new(picture.x + 13.0, picture.y + 13.0));
            builder.line_to(Point::new(picture.x + 24.0, picture.y + 22.0));
            builder.line_to(Point::new(picture.x + 30.0, picture.y + 18.0));
            builder.line_to(Point::new(
                picture.x + picture.width,
                picture.y + picture.height,
            ));
            builder.close();
        });
        frame.fill(&hill, Color::from_rgb8(0x3f, 0x5a, 0x3c));

        // A label under the print.
        frame.fill_rectangle(
            Point::new(print.x + 6.0, print.y + print.height + 10.0),
            Size::new(print.width - 12.0, 8.0),
            Color::from_rgb8(0xe9, 0xe1, 0xd2),
        );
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
