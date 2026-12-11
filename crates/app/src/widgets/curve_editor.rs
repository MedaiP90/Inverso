//! Tone curve editor: control points on a unit square, joined by a curve.
//!
//! Points are normalized: x and y in 0.0–1.0, y points up. The first point
//! stays at x = 0 and the last point at x = 1. The curve is monotonic: x
//! increases strictly and y does not decrease from one point to the next.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Event, Frame, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

/// Distance in pixels in which a press catches a point.
const HANDLE_RADIUS: f32 = 6.0;
/// Free space around the unit square, so that the end handles are fully visible.
const PADDING: f32 = HANDLE_RADIUS + 2.0;
/// Smallest x distance between two neighbor points.
const MIN_X_GAP: f32 = 0.01;
const GRID_DIVISIONS: usize = 4;

/// Event that the curve editor publishes.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum CurveEvent {
    /// Add a point. It goes to the index that [`insertion_index`] gives.
    PointAdded(Point),
    PointMoved {
        index: usize,
        position: Point,
    },
    PointRemoved(usize),
}

/// Curve editor widget.
#[derive(Debug)]
pub struct CurveEditor {
    points: Vec<Point>,
    cache: Cache,
}

impl Default for CurveEditor {
    /// Makes the identity curve.
    fn default() -> Self {
        Self {
            points: vec![Point::ORIGIN, Point::new(1.0, 1.0)],
            cache: Cache::new(),
        }
    }
}

impl CurveEditor {
    pub fn points(&self) -> &[Point] {
        &self.points
    }

    /// Applies an event. Positions are constrained again, so the curve stays
    /// valid even if the points changed after the event was made.
    pub fn apply(&mut self, event: CurveEvent) {
        match event {
            CurveEvent::PointAdded(position) => {
                let Some(index) = insertion_index(&self.points, position.x) else {
                    return;
                };
                self.points.insert(index, position);
                self.points[index] = constrain(&self.points, index, position);
            }
            CurveEvent::PointMoved { index, position } => {
                if index < self.points.len() {
                    self.points[index] = constrain(&self.points, index, position);
                }
            }
            CurveEvent::PointRemoved(index) => {
                if is_interior(&self.points, index) {
                    self.points.remove(index);
                }
            }
        }
        self.cache.clear();
    }

    pub fn view(&self) -> Element<'_, CurveEvent> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn draw_content(&self, frame: &mut Frame, theme: &Theme) {
        let size = frame.size();
        let palette = theme.palette();
        let faint = palette.text.scale_alpha(0.2);

        let grid = Path::new(|builder| {
            for step in 0..=GRID_DIVISIONS {
                let t = step as f32 / GRID_DIVISIONS as f32;
                builder.move_to(to_screen(Point::new(t, 0.0), size));
                builder.line_to(to_screen(Point::new(t, 1.0), size));
                builder.move_to(to_screen(Point::new(0.0, t), size));
                builder.line_to(to_screen(Point::new(1.0, t), size));
            }
        });
        frame.stroke(&grid, Stroke::default().with_color(faint));

        // shortcut: straight segments between points; replace with the real spline from core when it exists.
        let curve = Path::new(|builder| {
            for (index, &point) in self.points.iter().enumerate() {
                let screen = to_screen(point, size);
                if index == 0 {
                    builder.move_to(screen);
                } else {
                    builder.line_to(screen);
                }
            }
        });
        frame.stroke(
            &curve,
            Stroke::default().with_width(2.0).with_color(palette.text),
        );

        for &point in &self.points {
            let handle = Path::circle(to_screen(point, size), HANDLE_RADIUS - 2.0);
            frame.fill(&handle, palette.primary);
            frame.stroke(&handle, Stroke::default().with_color(Color::WHITE));
        }
    }
}

/// Interaction state: the index of the point that the user drags.
#[derive(Debug, Default)]
pub struct DragState {
    dragged: Option<usize>,
}

impl canvas::Program<CurveEvent> for CurveEditor {
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<CurveEvent>> {
        let Event::Mouse(mouse_event) = event else {
            return None;
        };
        match mouse_event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                let pixel = cursor.position_in(bounds)?;
                if let Some(index) = hit_point(&self.points, pixel, bounds.size()) {
                    state.dragged = Some(index);
                    return Some(Action::capture());
                }
                let position = to_normalized(pixel, bounds.size());
                let index = insertion_index(&self.points, position.x)?;
                state.dragged = Some(index);
                Some(Action::publish(CurveEvent::PointAdded(position)).and_capture())
            }
            mouse::Event::ButtonPressed(mouse::Button::Right) => {
                let pixel = cursor.position_in(bounds)?;
                let index = hit_point(&self.points, pixel, bounds.size())
                    .filter(|&index| is_interior(&self.points, index))?;
                Some(Action::publish(CurveEvent::PointRemoved(index)).and_capture())
            }
            mouse::Event::CursorMoved { .. } => {
                let index = state.dragged?;
                let pixel = cursor.position_from(bounds.position())?;
                let position = constrain(&self.points, index, to_normalized(pixel, bounds.size()));
                Some(Action::publish(CurveEvent::PointMoved { index, position }).and_capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                state.dragged.take().map(|_| Action::capture())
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
        if state.dragged.is_some() {
            return mouse::Interaction::Grabbing;
        }
        match cursor.position_in(bounds) {
            Some(pixel) if hit_point(&self.points, pixel, bounds.size()).is_some() => {
                mouse::Interaction::Grab
            }
            Some(_) => mouse::Interaction::Crosshair,
            None => mouse::Interaction::default(),
        }
    }
}

/// Converts a normalized point to a pixel position in a canvas of `size`.
fn to_screen(point: Point, size: Size) -> Point {
    let inner = inner_size(size);
    Point::new(
        PADDING + point.x * inner.width,
        PADDING + (1.0 - point.y) * inner.height,
    )
}

/// Converts a pixel position to a normalized point, clamped to the unit square.
fn to_normalized(pixel: Point, size: Size) -> Point {
    let inner = inner_size(size);
    Point::new(
        ((pixel.x - PADDING) / inner.width).clamp(0.0, 1.0),
        (1.0 - (pixel.y - PADDING) / inner.height).clamp(0.0, 1.0),
    )
}

fn inner_size(size: Size) -> Size {
    let padding = 2.0 * PADDING;
    Size::new(
        (size.width - padding).max(1.0),
        (size.height - padding).max(1.0),
    )
}

/// Returns the index of the point nearest to `pixel`, if it is in the handle radius.
fn hit_point(points: &[Point], pixel: Point, size: Size) -> Option<usize> {
    points
        .iter()
        .map(|&point| pixel.distance(to_screen(point, size)))
        .enumerate()
        .filter(|&(_, distance)| distance <= HANDLE_RADIUS)
        .min_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(index, _)| index)
}

/// Returns the index for a new point at `x`, or `None` if `x` is too near to
/// a point that exists (the end points included).
pub fn insertion_index(points: &[Point], x: f32) -> Option<usize> {
    let index = points.partition_point(|point| point.x < x);
    let has_room =
        |neighbor: Option<&Point>| neighbor.is_some_and(|p| (p.x - x).abs() >= MIN_X_GAP);
    let fits =
        has_room(index.checked_sub(1).and_then(|i| points.get(i))) && has_room(points.get(index));
    fits.then_some(index)
}

fn is_interior(points: &[Point], index: usize) -> bool {
    index > 0 && index + 1 < points.len()
}

/// Limits `position` for the point at `index`, so the curve stays monotonic.
/// The end points keep their x.
fn constrain(points: &[Point], index: usize, position: Point) -> Point {
    let previous = index.checked_sub(1).and_then(|i| points.get(i));
    let next = points.get(index + 1);
    let x = match (previous, next) {
        (None, _) => 0.0,
        (_, None) => 1.0,
        (Some(previous), Some(next)) => {
            position.x.clamp(previous.x + MIN_X_GAP, next.x - MIN_X_GAP)
        }
    };
    let y_min = previous.map_or(0.0, |p| p.y);
    let y_max = next.map_or(1.0, |p| p.y);
    Point::new(x, position.y.clamp(y_min, y_max.max(y_min)))
}

#[cfg(test)]
mod tests {
    use iced::Vector;

    use super::*;

    const SIZE: Size = Size::new(116.0, 116.0); // 100 x 100 inside the padding

    fn three_points() -> Vec<Point> {
        vec![Point::ORIGIN, Point::new(0.5, 0.4), Point::new(1.0, 1.0)]
    }

    #[test]
    fn screen_and_normalized_round_trip() {
        let point = Point::new(0.25, 0.75);
        let pixel = to_screen(point, SIZE);
        assert_eq!(pixel, Point::new(PADDING + 25.0, PADDING + 25.0));
        assert_eq!(to_normalized(pixel, SIZE), point);
    }

    #[test]
    fn to_normalized_clamps_outside_pixels() {
        assert_eq!(to_normalized(Point::new(-50.0, 500.0), SIZE), Point::ORIGIN);
    }

    #[test]
    fn hit_point_finds_handle_in_radius_only() {
        let points = three_points();
        let middle = to_screen(points[1], SIZE);
        assert_eq!(
            hit_point(&points, middle + Vector::new(3.0, 3.0), SIZE),
            Some(1)
        );
        assert_eq!(
            hit_point(&points, middle + Vector::new(10.0, 0.0), SIZE),
            None
        );
    }

    #[test]
    fn insertion_index_sorts_by_x_and_rejects_near_points() {
        let points = three_points();
        assert_eq!(insertion_index(&points, 0.2), Some(1));
        assert_eq!(insertion_index(&points, 0.7), Some(2));
        assert_eq!(insertion_index(&points, 0.5), None);
        assert_eq!(insertion_index(&points, 0.0), None);
    }

    #[test]
    fn constrain_keeps_curve_monotonic_and_end_x_fixed() {
        let points = three_points();
        assert_eq!(
            constrain(&points, 1, Point::new(0.0, 2.0)),
            Point::new(MIN_X_GAP, 1.0)
        );
        assert_eq!(
            constrain(&points, 0, Point::new(0.3, 0.9)),
            Point::new(0.0, 0.4)
        );
        assert_eq!(
            constrain(&points, 2, Point::new(0.3, 0.1)),
            Point::new(1.0, 0.4)
        );
    }

    #[test]
    fn apply_adds_moves_and_removes_points() {
        let mut editor = CurveEditor::default();
        editor.apply(CurveEvent::PointAdded(Point::new(0.5, 0.6)));
        assert_eq!(editor.points().len(), 3);
        editor.apply(CurveEvent::PointMoved {
            index: 1,
            position: Point::new(0.4, 0.3),
        });
        assert_eq!(editor.points()[1], Point::new(0.4, 0.3));
        editor.apply(CurveEvent::PointRemoved(0));
        assert_eq!(editor.points().len(), 3, "end points cannot be removed");
        editor.apply(CurveEvent::PointRemoved(1));
        assert_eq!(editor.points().len(), 2);
    }
}
