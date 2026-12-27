//! Zoomable image: a canvas that draws an image with zoom and pan.
//!
//! The zoom and pan are a [`Viewport`] value that the caller keeps. Other
//! layers on the same area (such as the crop overlay) use the same value,
//! so they stay aligned with the image.

use iced::mouse::{self, Cursor, ScrollDelta};
use iced::widget::canvas::{self, Action, Event, Frame, Geometry};
use iced::widget::image;
use iced::{Element, Length, Point, Rectangle, Renderer, Size, Theme, Vector};

/// Largest zoom: screen pixels per image pixel.
const MAX_SCALE: f32 = 8.0;
/// Smallest zoom, as a share of the zoom that fits the image.
const MIN_FIT_SHARE: f32 = 0.25;
/// Zoom factor of one wheel line.
const WHEEL_STEP: f32 = 1.25;
/// Pixels of a touchpad scroll that count as one wheel line.
const PIXELS_PER_LINE: f32 = 50.0;

/// Zoom and pan of an image in a canvas.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Viewport {
    /// Screen pixels per image pixel; `None` fits the whole image.
    scale: Option<f32>,
    /// Image point at the canvas center, normalized (0.0–1.0).
    center: Point,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            scale: None,
            center: Point::new(0.5, 0.5),
        }
    }
}

impl Viewport {
    /// Shows the whole image as large as the canvas allows.
    pub fn fit() -> Self {
        Self::default()
    }

    /// Keeps the center and shows one image pixel per screen pixel.
    pub fn actual_pixels(self) -> Self {
        Self {
            scale: Some(1.0),
            ..self
        }
    }

    /// The zoom that the user chose, or `None` if the image fits the canvas.
    pub fn chosen_scale(&self) -> Option<f32> {
        self.scale
    }

    /// Screen pixels per image pixel in a canvas of size `bounds`.
    pub fn scale(&self, bounds: Size, image: Size) -> f32 {
        self.scale.unwrap_or_else(|| fit_scale(bounds, image))
    }

    /// The image area in canvas coordinates.
    pub fn image_rect(&self, bounds: Size, image: Size) -> Rectangle {
        let size = image * self.scale(bounds, image);
        let origin = Point::new(
            bounds.width / 2.0 - self.center.x * size.width,
            bounds.height / 2.0 - self.center.y * size.height,
        );
        Rectangle::new(origin, size)
    }

    /// Changes the zoom by one mouse wheel step of `delta` at `cursor`
    /// (canvas coordinates), as [`Self::zoomed`] does.
    pub fn wheel_zoomed(
        self,
        delta: ScrollDelta,
        cursor: Point,
        bounds: Size,
        image: Size,
    ) -> Self {
        let lines = match delta {
            ScrollDelta::Lines { y, .. } => y,
            ScrollDelta::Pixels { y, .. } => y / PIXELS_PER_LINE,
        };
        self.zoomed(WHEEL_STEP.powf(lines), cursor, bounds, image)
    }

    /// Changes the zoom by `factor`. The image point under `cursor` (canvas
    /// coordinates) stays in place. The zoom stays between
    /// [`MIN_FIT_SHARE`] of the fit and [`MAX_SCALE`]. A zoom that goes past
    /// the fit stops at the fit, so the fit is easy to get back to.
    pub fn zoomed(self, factor: f32, cursor: Point, bounds: Size, image: Size) -> Self {
        let fit = fit_scale(bounds, image);
        let current = self.scale(bounds, image);
        let scale = current * factor;
        if (current - fit) * (scale - fit) < 0.0 || scale == fit {
            return Self::fit();
        }
        let scale = scale.clamp(fit * MIN_FIT_SHARE, MAX_SCALE.max(fit));
        let rect = self.image_rect(bounds, image);
        let under_cursor = Point::new(
            (cursor.x - rect.x) / rect.width,
            (cursor.y - rect.y) / rect.height,
        );
        let size = image * scale;
        let center = Point::new(
            under_cursor.x - (cursor.x - bounds.width / 2.0) / size.width,
            under_cursor.y - (cursor.y - bounds.height / 2.0) / size.height,
        );
        Self {
            scale: Some(scale),
            center: clamp_center(center, size, bounds),
        }
    }

    /// Moves the image by `delta` screen pixels. A fitted image does not move.
    pub fn panned(self, delta: Vector, bounds: Size, image: Size) -> Self {
        if self.scale.is_none() {
            return self;
        }
        let size = image * self.scale(bounds, image);
        let center = Point::new(
            self.center.x - delta.x / size.width,
            self.center.y - delta.y / size.height,
        );
        Self {
            center: clamp_center(center, size, bounds),
            ..self
        }
    }
}

/// Scale at which the whole image fits in `bounds`.
fn fit_scale(bounds: Size, image: Size) -> f32 {
    (bounds.width / image.width).min(bounds.height / image.height)
}

/// Keeps the center on the image, so the image never leaves the canvas.
/// On an axis where the image of `size` is not larger than `bounds`, the
/// image stays centered: there is nothing to pan to.
fn clamp_center(center: Point, size: Size, bounds: Size) -> Point {
    let clamp = |value: f32, length: f32, room: f32| {
        if length <= room {
            0.5
        } else {
            value.clamp(0.0, 1.0)
        }
    };
    Point::new(
        clamp(center.x, size.width, bounds.width),
        clamp(center.y, size.height, bounds.height),
    )
}

/// Canvas that draws an image with a [`Viewport`]. It publishes the new
/// viewport on each wheel step (zoom) and drag step (pan).
pub struct ImageView<'a> {
    handle: &'a image::Handle,
    /// Size of the image at full resolution. The handle can be smaller (a
    /// preview): it is drawn at this size, so the zoom is true to the scan.
    size: Size,
    viewport: Viewport,
}

impl<'a> ImageView<'a> {
    pub fn new(handle: &'a image::Handle, size: Size, viewport: Viewport) -> Self {
        Self {
            handle,
            size,
            viewport,
        }
    }

    pub fn view(self) -> Element<'a, Viewport> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

/// Interaction state: the last cursor position of a pan drag.
#[derive(Debug, Default)]
pub struct PanState {
    drag_from: Option<Point>,
}

impl canvas::Program<Viewport> for ImageView<'_> {
    type State = PanState;

    fn update(
        &self,
        state: &mut PanState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<Viewport>> {
        pan_zoom(
            self.viewport,
            self.size,
            state,
            event,
            bounds,
            cursor,
            |viewport| viewport,
        )
    }

    fn draw(
        &self,
        _state: &PanState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let rect = self.viewport.image_rect(bounds.size(), self.size);
        frame.draw_image(rect, self.handle);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &PanState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        pan_cursor(self.viewport, self.size, state, bounds, cursor)
    }
}

/// Canvas that draws a part of an image at its place, over a view of the full
/// image with the same [`Viewport`]. It takes no input, so the view below still
/// zooms and pans.
pub struct PartView<'a> {
    handle: &'a image::Handle,
    /// The part, in pixels of the full image.
    part: Rectangle,
    /// Size of the full image.
    size: Size,
    viewport: Viewport,
}

impl<'a> PartView<'a> {
    pub fn new(handle: &'a image::Handle, part: Rectangle, size: Size, viewport: Viewport) -> Self {
        Self {
            handle,
            part,
            size,
            viewport,
        }
    }

    pub fn view<M: 'a>(self) -> Element<'a, M> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

impl<M> canvas::Program<M> for PartView<'_> {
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
        let image = self.viewport.image_rect(bounds.size(), self.size);
        let area = self.part * self.viewport.scale(bounds.size(), self.size)
            + Vector::new(image.x, image.y);
        // A position between two screen pixels would blur the grain.
        frame.draw_image(area, canvas::Image::new(self.handle).snap(true));
        vec![frame.into_geometry()]
    }
}

/// Zooms with the mouse wheel and pans with a left or right drag over an
/// image of
/// `image` size in `bounds`: the shared event handler of the image views.
/// A tool layer on top keeps the left button, so the right drag still pans.
/// Each step publishes the new viewport through `publish`.
pub(crate) fn pan_zoom<M>(
    viewport: Viewport,
    image: Size,
    state: &mut PanState,
    event: &Event,
    bounds: Rectangle,
    cursor: Cursor,
    publish: impl Fn(Viewport) -> M,
) -> Option<Action<M>> {
    let size = bounds.size();
    match event {
        Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
            let position = cursor.position_in(bounds)?;
            let viewport = viewport.wheel_zoomed(*delta, position, size, image);
            Some(Action::publish(publish(viewport)).and_capture())
        }
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left | mouse::Button::Right)) => {
            state.drag_from = Some(cursor.position_in(bounds)?);
            Some(Action::capture())
        }
        Event::Mouse(mouse::Event::CursorMoved { .. }) => {
            let from = state.drag_from?;
            let position = cursor.position_from(bounds.position())?;
            state.drag_from = Some(position);
            let viewport = viewport.panned(position - from, size, image);
            Some(Action::publish(publish(viewport)).and_capture())
        }
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left | mouse::Button::Right)) => {
            state.drag_from.take().map(|_| Action::capture())
        }
        _ => None,
    }
}

/// The pointer of the image views: a hand while the image of `image` size
/// can move.
pub(crate) fn pan_cursor(
    viewport: Viewport,
    image: Size,
    state: &PanState,
    bounds: Rectangle,
    cursor: Cursor,
) -> mouse::Interaction {
    let shown = viewport.image_rect(bounds.size(), image).size();
    let movable = shown.width > bounds.width || shown.height > bounds.height;
    match state.drag_from {
        Some(_) => mouse::Interaction::Grabbing,
        None if movable && cursor.is_over(bounds) => mouse::Interaction::Grab,
        None => mouse::Interaction::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Size = Size::new(400.0, 200.0);
    const IMAGE: Size = Size::new(4000.0, 1000.0);
    const EPSILON: f32 = 1e-3;

    fn assert_near(actual: Point, expected: Point) {
        assert!(
            actual.distance(expected) < EPSILON,
            "expected {expected:?}, got {actual:?}"
        );
    }

    /// Canvas position of a normalized image point.
    fn to_canvas(viewport: Viewport, point: Point) -> Point {
        let rect = viewport.image_rect(BOUNDS, IMAGE);
        Point::new(
            rect.x + point.x * rect.width,
            rect.y + point.y * rect.height,
        )
    }

    #[test]
    fn fit_shows_the_whole_image_centered() {
        let rect = Viewport::fit().image_rect(BOUNDS, IMAGE);
        assert_eq!(
            rect,
            Rectangle::new(Point::new(0.0, 50.0), Size::new(400.0, 100.0))
        );
        assert_eq!(Viewport::fit().scale(BOUNDS, IMAGE), 0.1);
    }

    #[test]
    fn actual_pixels_maps_one_image_pixel_to_one_screen_pixel() {
        let viewport = Viewport::fit().actual_pixels();
        let rect = viewport.image_rect(BOUNDS, IMAGE);
        assert_eq!(rect.size(), IMAGE);
        // The image center stays at the canvas center.
        assert_near(
            to_canvas(viewport, Point::new(0.5, 0.5)),
            Point::new(200.0, 100.0),
        );
    }

    #[test]
    fn zoom_keeps_the_point_under_the_cursor() {
        let cursor = Point::new(300.0, 80.0);
        let before = Viewport::fit();
        let rect = before.image_rect(BOUNDS, IMAGE);
        let point = Point::new(
            (cursor.x - rect.x) / rect.width,
            (cursor.y - rect.y) / rect.height,
        );

        let after = before.zoomed(4.0, cursor, BOUNDS, IMAGE);

        assert_eq!(after.chosen_scale(), Some(0.4));
        assert_near(to_canvas(after, point), cursor);
    }

    #[test]
    fn zoom_stays_between_the_minimum_and_the_maximum() {
        let center = Point::new(200.0, 100.0);
        let smallest = Viewport::fit().zoomed(0.001, center, BOUNDS, IMAGE);
        assert_eq!(smallest.chosen_scale(), Some(0.1 * MIN_FIT_SHARE));
        let zoomed = Viewport::fit().zoomed(1000.0, center, BOUNDS, IMAGE);
        assert_eq!(zoomed.chosen_scale(), Some(MAX_SCALE));
    }

    #[test]
    fn zoom_past_the_fit_stops_at_the_fit() {
        let center = Point::new(200.0, 100.0);
        let large = Viewport::fit().zoomed(2.0, center, BOUNDS, IMAGE);
        assert_eq!(large.zoomed(0.25, center, BOUNDS, IMAGE), Viewport::fit());
        let small = Viewport::fit().zoomed(0.5, center, BOUNDS, IMAGE);
        assert_eq!(small.zoomed(4.0, center, BOUNDS, IMAGE), Viewport::fit());
    }

    #[test]
    fn a_small_image_stays_centered() {
        let corner = Point::new(10.0, 10.0);
        let small = Viewport::fit().zoomed(0.5, corner, BOUNDS, IMAGE);
        let rect = small.image_rect(BOUNDS, IMAGE);
        assert_near(rect.center(), Point::new(200.0, 100.0));
        assert_eq!(small.panned(Vector::new(50.0, 50.0), BOUNDS, IMAGE), small);
    }

    #[test]
    fn pan_moves_the_image_with_the_cursor() {
        let viewport = Viewport::fit().actual_pixels();
        let point = Point::new(0.5, 0.5);
        let panned = viewport.panned(Vector::new(-100.0, 20.0), BOUNDS, IMAGE);
        assert_near(to_canvas(panned, point), Point::new(100.0, 120.0));
        // A fitted image does not move.
        assert_eq!(
            Viewport::fit().panned(Vector::new(10.0, 0.0), BOUNDS, IMAGE),
            Viewport::fit()
        );
    }

    #[test]
    fn pan_keeps_the_center_on_the_image() {
        let viewport = Viewport::fit().actual_pixels();
        let panned = viewport.panned(Vector::new(1.0e6, 0.0), BOUNDS, IMAGE);
        assert_near(
            to_canvas(panned, Point::new(0.0, 0.5)),
            Point::new(200.0, 100.0),
        );
    }
}
