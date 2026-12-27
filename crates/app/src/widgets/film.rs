//! Film decorations: the sprocket band of a film strip, a 35 mm film
//! canister, film that unrolls from a canister as a progress bar, a memory
//! card, and a photo album. They only draw; they publish no events.

use iced::alignment::{Horizontal, Vertical};
use iced::mouse::Cursor;
use iced::widget::canvas::{self, Frame, Geometry, Path, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use crate::theme::{self, AMBER, FILM_BASE, MONO, SD_CARD};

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

/// A progress bar: film unrolls from a canister with a colored `band`.
/// The strip reaches the right edge when `fraction` is 1.
pub fn film_progress<'a, M: 'a>(fraction: f32, band: Color) -> Element<'a, M> {
    canvas::Canvas::new(FilmProgress { fraction, band })
        .width(Length::Fill)
        .height(PROGRESS_HEIGHT)
        .into()
}

/// A closed photo album with a print on its cover, as large as a canister.
pub fn album<'a, M: 'a>() -> Element<'a, M> {
    canvas::Canvas::new(Album)
        .width(CANISTER_SIZE.width)
        .height(CANISTER_SIZE.height)
        .into()
}

/// An SD memory card with a short `label`, as large as a canister. It stands
/// for digital photos.
pub fn sd_card<'a, M: 'a>(label: String) -> Element<'a, M> {
    canvas::Canvas::new(SdCard { label })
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
        draw_canister(&mut frame, self.band, &self.label, bounds.width - 4.0);
        vec![frame.into_geometry()]
    }
}

/// The body of a canister drawing, caps and film leader not included.
const CANISTER_BODY: Rectangle = Rectangle {
    x: 8.0,
    y: 12.0,
    width: 56.0,
    height: 76.0,
};

/// Draws a canister with its film leader out to `leader_end` on the x axis.
fn draw_canister(frame: &mut Frame, band: Color, label: &str, leader_end: f32) {
    let body = CANISTER_BODY;

    // The film leader comes out of the slot on the right side.
    let leader = Path::new(|builder| {
        builder.move_to(Point::new(body.x + body.width, 36.0));
        builder.line_to(Point::new(leader_end, 40.0));
        builder.line_to(Point::new(leader_end, 70.0));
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
        band,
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
        content: label.to_owned(),
        position: Point::new(body.x + body.width / 2.0, body.y + 36.0),
        color: Color::from_rgb8(0x1e, 0x1a, 0x17),
        size: 14.0.into(),
        font: MONO,
        align_x: Horizontal::Center.into(),
        align_y: Vertical::Center,
        ..Text::default()
    });
}

struct FilmProgress {
    fraction: f32,
    band: Color,
}

/// Size of the canister next to the film, so a 35 mm strip is about three
/// quarters of the canister height, as on a real roll.
const PROGRESS_SCALE: f32 = 0.5;
/// Height of the unrolled film.
const FILM_HEIGHT: f32 = 28.0;
/// Height of the film progress drawing.
const PROGRESS_HEIGHT: f32 = 50.0;
/// The unrolled film: a little lighter than the film base, so it stands out
/// on the dark background.
const PROGRESS_FILM: Color = Color::from_rgb8(0x5a, 0x38, 0x20);
/// Length of the film leader before any film unrolls.
const LEADER: f32 = 14.0;
/// Distance between two frames on the unrolled film.
const FRAME_PITCH: f32 = 26.0;

/// The x of the slot where the film comes out of the small canister.
fn film_start() -> f32 {
    (CANISTER_BODY.x + CANISTER_BODY.width) * PROGRESS_SCALE
}

/// The x where the unrolled film ends: a short leader at 0, the right edge
/// of a `width` wide drawing at 1.
fn film_end(width: f32, fraction: f32) -> f32 {
    let leader = film_start() + LEADER;
    leader + fraction.clamp(0.0, 1.0) * (width - 4.0 - leader).max(0.0)
}

impl<M> canvas::Program<M> for FilmProgress {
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
        let start = film_start();
        let end = film_end(bounds.width, self.fraction);
        let top =
            (CANISTER_BODY.y + CANISTER_BODY.height / 2.0) * PROGRESS_SCALE - FILM_HEIGHT / 2.0;

        frame.fill_rectangle(
            Point::new(start, top),
            Size::new(end - start, FILM_HEIGHT),
            PROGRESS_FILM,
        );
        // Exposed frames and sprocket holes on the film out of the canister.
        let mut x = start + LEADER;
        while x + FRAME_PITCH <= end {
            frame.fill_rectangle(
                Point::new(x + 2.0, top + 6.0),
                Size::new(FRAME_PITCH - 4.0, FILM_HEIGHT - 12.0),
                theme::lit(PROGRESS_FILM, 0.55),
            );
            x += FRAME_PITCH;
        }
        let mut x = start + 2.0;
        while x + SPROCKET_WIDTH / 2.0 <= end {
            for y in [top + 1.5, top + FILM_HEIGHT - 4.5] {
                frame.fill_rectangle(
                    Point::new(x, y),
                    Size::new(SPROCKET_WIDTH / 2.0, 3.0),
                    theme::lit(PROGRESS_FILM, 0.25),
                );
            }
            x += SPROCKET_WIDTH;
        }
        // The canister draws last, so it covers the film at its slot.
        frame.with_save(|frame| {
            frame.scale(PROGRESS_SCALE);
            draw_canister(frame, self.band, "", CANISTER_BODY.x + CANISTER_BODY.width);
        });
        vec![frame.into_geometry()]
    }
}

struct SdCard {
    label: String,
}

impl<M> canvas::Program<M> for SdCard {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        const CUT_CORNER: f32 = 16.0;

        let mut frame = Frame::new(renderer, bounds.size());
        let card = Rectangle::new(Point::new(22.0, 6.0), Size::new(66.0, 88.0));
        let (right, bottom) = (card.x + card.width, card.y + card.height);

        let shell = Path::new(|builder| {
            builder.move_to(card.position());
            builder.line_to(Point::new(right - CUT_CORNER, card.y));
            builder.line_to(Point::new(right, card.y + CUT_CORNER));
            builder.line_to(Point::new(right, bottom));
            builder.line_to(Point::new(card.x, bottom));
            builder.close();
        });
        frame.fill(&shell, SD_CARD);

        // The gold contacts at the top edge.
        for contact in 0..5_u8 {
            frame.fill_rectangle(
                Point::new(card.x + 7.0 + f32::from(contact) * 8.0, card.y + 5.0),
                Size::new(5.0, 13.0),
                Color::from_rgb8(0xc8, 0x9b, 0x52),
            );
        }
        // The write-protection switch on the left edge.
        frame.fill_rectangle(
            Point::new(card.x - 2.0, card.y + 26.0),
            Size::new(4.0, 11.0),
            Color::from_rgb8(0xd6, 0xd2, 0xca),
        );

        let sticker = Rectangle::new(
            Point::new(card.x + 7.0, card.y + 30.0),
            Size::new(card.width - 14.0, 48.0),
        );
        frame.fill(
            &Path::rounded_rectangle(sticker.position(), sticker.size(), 3.0.into()),
            Color::from_rgb8(0xe9, 0xe1, 0xd2),
        );
        frame.fill_rectangle(sticker.position(), Size::new(sticker.width, 8.0), AMBER);
        frame.fill_text(Text {
            content: self.label.clone(),
            position: Point::new(sticker.center_x(), sticker.y + 28.0),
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
    fn film_unrolls_from_the_leader_to_the_right_edge() {
        let leader = film_start() + LEADER;
        assert_eq!(film_end(400.0, 0.0), leader);
        assert_eq!(film_end(400.0, 1.0), 396.0);
        assert_eq!(film_end(400.0, 2.0), 396.0);
        assert_eq!(film_end(10.0, 0.5), leader);
    }

    #[test]
    fn narrow_band_has_no_holes() {
        assert_eq!(sprocket_positions(10.0).count(), 0);
    }
}
