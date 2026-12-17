//! Dust mask overlay and brush: colored marks on the dust spots that the
//! app repairs in the converted frame, and a round tool that marks one spot
//! per click or paints a stroke.
//!
//! Positions and radii are in pixels of the frame at full resolution, the
//! size that the image view shows. The image area is the image rectangle of
//! the [`Viewport`], as for the crop overlay. While the tool is on, the
//! overlay hides the pointer and gets the mouse wheel before the image view
//! under it, so it does the zoom itself.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Event, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

use super::image_view::Viewport;
use crate::theme::{DUST_ADDED, DUST_REPAIRED, MONO};

/// Smallest radius of a mark on screen, so a spot of a few pixels shows
/// also when the frame fits the window.
const MIN_MARK_RADIUS: f32 = 4.0;
/// Smallest radius of the tool outline on screen: the pointer is hidden, so
/// the outline must show also for a small tool at a low zoom.
const MIN_TOOL_RADIUS: f32 = 3.0;
/// Text size of a mark label on screen.
const LABEL_SIZE: f32 = 11.0;
/// Distance between two discs of a stroke, as a share of the radius: the
/// discs overlap, so the stroke has no gaps.
const STROKE_SPACING: f32 = 0.5;

/// What the overlay did.
#[derive(Debug, Clone, PartialEq)]
pub enum DustEvent {
    /// The disc centers of a finished spot or stroke.
    Painted(Vec<Point>),
    /// The mouse wheel changed the zoom.
    Zoomed(Viewport),
}

/// The origin of a dust spot that the app repairs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    /// Found by the automatic detection.
    Detected,
    /// Marked by the user.
    Added,
}

/// One spot of the mask in image pixels: a disc, or the pixels of a
/// detected region with the disc around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub center: Point,
    pub radius: f32,
    /// The pixels of the spot; empty for a disc. A hair or a scratch is
    /// long and thin, so a disc would cover much more than the repair.
    pub pixels: Vec<Rectangle>,
    pub kind: MarkKind,
    /// A short name next to the mark, for example the defect class.
    pub label: Option<&'static str>,
}

/// The tool that marks the image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tool {
    /// Radius in image pixels.
    pub radius: f32,
    /// A drag paints a stroke; else each click marks one spot.
    pub stroke: bool,
    /// The tool marks spots to repair, so a stroke in progress shows. A
    /// tool that keeps image detail only removes marks.
    pub repairs: bool,
}

/// Dust mask overlay widget. With a tool, it publishes the disc centers of
/// each spot or finished stroke.
#[derive(Debug, Default)]
pub struct DustOverlay {
    marks: Vec<Mark>,
    /// The kinds of marks that show.
    shown: Vec<MarkKind>,
    /// Zoom and pan, and the full image size; `None` if the image fills
    /// the canvas.
    placement: Option<(Viewport, Size)>,
    tool: Option<Tool>,
    cache: Cache,
}

/// The disc centers of the stroke in progress.
#[derive(Debug, Default)]
pub struct StrokeState {
    points: Vec<Point>,
}

impl DustOverlay {
    #[cfg(test)]
    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    pub fn set_marks(&mut self, marks: Vec<Mark>) {
        self.marks = marks;
        self.cache.clear();
    }

    /// Shows or hides the marks of `kind`. The tool works in both cases.
    pub fn set_show_marks(&mut self, kind: MarkKind, show: bool) {
        self.shown.retain(|&shown| shown != kind);
        if show {
            self.shown.push(kind);
        }
        self.cache.clear();
    }

    /// Returns `true` if the marks of `kind` show.
    pub fn shows(&self, kind: MarkKind) -> bool {
        self.shown.contains(&kind)
    }

    /// Places the overlay on an image of `image_size` pixels that is shown
    /// with `viewport`.
    pub fn set_viewport(&mut self, viewport: Viewport, image_size: Size) {
        self.placement = Some((viewport, image_size));
        self.cache.clear();
    }

    /// Turns the tool on, or off with `None`.
    pub fn set_tool(&mut self, tool: Option<Tool>) {
        self.tool = tool;
    }

    pub fn view(&self) -> Element<'_, DustEvent> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    /// The image area in a canvas of size `bounds`, and the screen pixels
    /// per image pixel.
    fn area(&self, bounds: Size) -> (Rectangle, f32) {
        match self.placement {
            Some((viewport, image)) => {
                let area = viewport.image_rect(bounds, image);
                (area, area.width / image.width)
            }
            None => (Rectangle::with_size(bounds), 1.0),
        }
    }
}

impl canvas::Program<DustEvent> for DustOverlay {
    type State = StrokeState;

    fn update(
        &self,
        state: &mut StrokeState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<DustEvent>> {
        let tool = self.tool?;
        let (area, scale) = self.area(bounds.size());
        let to_image =
            |pixel: Point| Point::new((pixel.x - area.x) / scale, (pixel.y - area.y) / scale);
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let (viewport, image) = self.placement?;
                let pixel = cursor.position_in(bounds)?;
                let zoomed = viewport.wheel_zoomed(*delta, pixel, bounds.size(), image);
                Some(Action::publish(DustEvent::Zoomed(zoomed)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let pixel = cursor.position_in(bounds)?;
                if !area.contains(pixel) {
                    return None;
                }
                let point = to_image(pixel);
                if !tool.stroke {
                    return Some(Action::publish(DustEvent::Painted(vec![point])).and_capture());
                }
                state.points = vec![point];
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let Some(&last) = state.points.last() else {
                    // The tool outline follows the pointer.
                    return Some(Action::request_redraw());
                };
                let point = to_image(cursor.position_from(bounds.position())?);
                state
                    .points
                    .extend(stroke_points(last, point, tool.radius * STROKE_SPACING));
                Some(Action::request_redraw().and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if state.points.is_empty() {
                    return None;
                }
                let points = std::mem::take(&mut state.points);
                Some(Action::publish(DustEvent::Painted(points)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        state: &StrokeState,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Vec<Geometry> {
        let (area, scale) = self.area(bounds.size());
        let to_screen =
            |point: Point| Point::new(area.x + point.x * scale, area.y + point.y * scale);
        // One path for all discs of a kind, so overlapping discs of a
        // stroke fill once and keep the same opacity.
        let discs = |discs: &mut dyn Iterator<Item = (Point, f32)>| {
            Path::new(|builder| {
                for (center, radius) in discs {
                    builder.circle(to_screen(center), (radius * scale).max(MIN_MARK_RADIUS));
                }
            })
        };
        // The pixels of a mark, or its smallest disc if they are too small
        // to see at this zoom.
        let marks = |marks: &mut dyn Iterator<Item = &Mark>| {
            Path::new(|builder| {
                for mark in marks {
                    if mark.pixels.is_empty() || mark.radius * scale < MIN_MARK_RADIUS {
                        let radius = (mark.radius * scale).max(MIN_MARK_RADIUS);
                        builder.circle(to_screen(mark.center), radius);
                        continue;
                    }
                    for pixels in &mark.pixels {
                        let size = Size::new(pixels.width * scale, pixels.height * scale);
                        builder.rectangle(to_screen(pixels.position()), size);
                    }
                }
            })
        };
        let mut geometry = Vec::new();
        if !self.shown.is_empty() {
            geometry.push(self.cache.draw(renderer, bounds.size(), |frame| {
                for kind in [MarkKind::Detected, MarkKind::Added] {
                    if !self.shows(kind) {
                        continue;
                    }
                    let path = marks(&mut self.marks.iter().filter(|mark| mark.kind == kind));
                    paint(frame, &path, kind);
                }
                for mark in self.marks.iter().filter(|mark| self.shows(mark.kind)) {
                    let Some(label) = mark.label else { continue };
                    // At the top right of the mark, out of the way of the defect.
                    let corner = match mark.pixels.iter().copied().reduce(|a, b| a.union(&b)) {
                        Some(bounds) => to_screen(Point::new(bounds.x + bounds.width, bounds.y)),
                        None => {
                            let radius = (mark.radius * scale).max(MIN_MARK_RADIUS);
                            let center = to_screen(mark.center);
                            Point::new(center.x + radius, center.y - radius)
                        }
                    };
                    frame.fill_text(canvas::Text {
                        content: label.to_owned(),
                        position: Point::new(corner.x, corner.y - LABEL_SIZE),
                        color: Color::WHITE,
                        size: LABEL_SIZE.into(),
                        font: MONO,
                        ..canvas::Text::default()
                    });
                }
            }));
        }
        let Some(tool) = self.tool else {
            return geometry;
        };
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        if tool.repairs && !state.points.is_empty() {
            let path = discs(&mut state.points.iter().map(|&point| (point, tool.radius)));
            paint(&mut frame, &path, MarkKind::Added);
        }
        if let Some(pixel) = cursor.position_in(bounds) {
            let circle = Path::circle(pixel, (tool.radius * scale).max(MIN_TOOL_RADIUS));
            // A dark and a light ring, so the tool shows on any image.
            frame.stroke(
                &circle,
                Stroke::default()
                    .with_width(3.0)
                    .with_color(Color::BLACK.scale_alpha(0.6)),
            );
            frame.stroke(
                &circle,
                Stroke::default().with_width(1.0).with_color(Color::WHITE),
            );
        }
        geometry.push(frame.into_geometry());
        geometry
    }

    fn mouse_interaction(
        &self,
        _state: &StrokeState,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> mouse::Interaction {
        let (area, _) = self.area(bounds.size());
        let over_image = cursor
            .position_in(bounds)
            .is_some_and(|pixel| area.contains(pixel));
        if self.tool.is_some() && over_image {
            // The tool outline shows the size; a pointer would hide a small one.
            mouse::Interaction::Hidden
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Fills `path` in the color of `kind`.
fn paint(frame: &mut canvas::Frame, path: &Path, kind: MarkKind) {
    match kind {
        MarkKind::Detected => frame.fill(path, DUST_REPAIRED),
        MarkKind::Added => frame.fill(path, DUST_ADDED),
    }
}

/// The points from `last` toward `point`, `spacing` apart, without `last`.
/// A fast drag thus gives a stroke without gaps.
fn stroke_points(last: Point, point: Point, spacing: f32) -> Vec<Point> {
    let spacing = spacing.max(0.5);
    let count = (last.distance(point) / spacing).floor() as usize;
    let (dx, dy) = (point.x - last.x, point.y - last.y);
    let length = last.distance(point);
    (1..=count)
        .map(|step| {
            let share = step as f32 * spacing / length;
            Point::new(last.x + dx * share, last.y + dy * share)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mask_shows_on_its_own() {
        let mut overlay = DustOverlay::default();
        overlay.set_show_marks(MarkKind::Detected, true);
        overlay.set_show_marks(MarkKind::Added, true);
        overlay.set_show_marks(MarkKind::Added, false);

        assert!(overlay.shows(MarkKind::Detected));
        assert!(!overlay.shows(MarkKind::Added));
    }

    #[test]
    fn a_fast_drag_gives_evenly_spaced_points() {
        let points = stroke_points(Point::ORIGIN, Point::new(10.0, 0.0), 4.0);

        assert_eq!(points, vec![Point::new(4.0, 0.0), Point::new(8.0, 0.0)]);
        assert!(stroke_points(Point::ORIGIN, Point::new(1.0, 0.0), 4.0).is_empty());
    }
}
