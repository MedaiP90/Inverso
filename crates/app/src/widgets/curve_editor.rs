//! Tone curve editor: the final tone curve of `core` on a unit square, with
//! the user control points as handles on it.
//!
//! The graph x axis is the curve input (normalized density) and the y axis
//! is the curve output, y points up. The user points of `core` apply to the
//! filmic output, so a point `(input, output)` shows at the graph position
//! `(filmic⁻¹(input), output)`: on the drawn curve. The first handle stays
//! at x = 0 and the last handle at x = 1. Handles do not cross in x and
//! their y does not decrease, so the monotone spline of `core` keeps the
//! curve monotonic.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Event, Frame, Geometry, LineDash, Path, Stroke};
use iced::{Element, Length, Point, Rectangle, Renderer, Size, Theme};
use inverso_core::{CurvePoint, FilmicCurve, LinearImage, ToneCurve};

/// Distance in pixels in which a press catches a point.
const HANDLE_RADIUS: f32 = 6.0;
/// Free space around the unit square, so that the end handles are fully visible.
const PADDING: f32 = HANDLE_RADIUS + 2.0;
/// Smallest x distance between two neighbor points.
const MIN_X_GAP: f32 = 0.01;
const GRID_DIVISIONS: usize = 4;
/// Number of segments of the drawn curve.
const CURVE_SAMPLES: usize = 256;
/// Number of bars of the luminance histogram behind the curve.
pub const LUMINANCE_BINS: usize = 64;
/// Bisection steps of the filmic inverse: more than the 24 bits of an `f32`.
const INVERSE_STEPS: usize = 32;
/// Rec. 709 luma weights of the encoded output values.
const LUMA_WEIGHTS: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Event that the curve editor publishes. Positions are graph positions.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum CurveEvent {
    /// Add a point. It goes to the index that [`insertion_index`] gives.
    PointAdded(Point),
    PointMoved {
        index: usize,
        position: Point,
    },
    PointRemoved(usize),
    /// The user released the point that they dragged.
    Released,
}

/// Curve editor widget. It shows a [`ToneCurve`]; the screen keeps the
/// curve and gives each new value with [`CurveEditor::set_curve`].
#[derive(Debug)]
pub struct CurveEditor {
    curve: ToneCurve,
    /// Graph positions of the control points, the two ends included.
    handles: Vec<Point>,
    /// Graph positions of the full curve, from the `core` lookup table.
    samples: Vec<Point>,
    /// Graph positions of the filmic curve without the user points.
    filmic_samples: Vec<Point>,
    /// Luminance histogram of the output, drawn faintly behind the curve.
    luminance: Option<Vec<u32>>,
    cache: Cache,
}

impl Default for CurveEditor {
    /// Shows the default curve.
    fn default() -> Self {
        let mut editor = Self {
            curve: ToneCurve::default(),
            handles: Vec::new(),
            samples: Vec::new(),
            filmic_samples: Vec::new(),
            luminance: None,
            cache: Cache::new(),
        };
        editor.set_curve(ToneCurve::default());
        editor
    }
}

impl CurveEditor {
    pub fn curve(&self) -> &ToneCurve {
        &self.curve
    }

    /// Shows `curve`.
    pub fn set_curve(&mut self, curve: ToneCurve) {
        self.handles = handles(&curve);
        self.samples = curve_samples(&curve);
        self.filmic_samples = sample(|x| curve.filmic.eval(x));
        self.curve = curve;
        self.cache.clear();
    }

    /// Shows the luminance histogram `bins` behind the curve, or none.
    pub fn set_luminance(&mut self, bins: Option<Vec<u32>>) {
        self.luminance = bins;
        self.cache.clear();
    }

    /// The curve after `event`. The positions are constrained again, so the
    /// curve stays valid even if it changed after the event was made.
    /// `None` if the event does not change the curve.
    pub fn curve_after(&self, event: CurveEvent) -> Option<ToneCurve> {
        let mut handles = self.handles.clone();
        match event {
            CurveEvent::PointAdded(position) => {
                let index = insertion_index(&handles, position.x)?;
                handles.insert(index, position);
                handles[index] = constrain(&handles, index, position);
            }
            CurveEvent::PointMoved { index, position } if index < handles.len() => {
                handles[index] = constrain(&handles, index, position);
            }
            CurveEvent::PointRemoved(index) if is_interior(&handles, index) => {
                handles.remove(index);
            }
            _ => return None,
        }
        Some(ToneCurve {
            filmic: self.curve.filmic,
            points: user_points(&handles, &self.curve.filmic),
        })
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

        if let Some(bins) = &self.luminance {
            self.draw_luminance(frame, bins, palette.text.scale_alpha(0.12));
        }

        let grid = Path::new(|builder| {
            for step in 0..=GRID_DIVISIONS {
                let t = step as f32 / GRID_DIVISIONS as f32;
                builder.move_to(to_screen(Point::new(t, 0.0), size));
                builder.line_to(to_screen(Point::new(t, 1.0), size));
                builder.move_to(to_screen(Point::new(0.0, t), size));
                builder.line_to(to_screen(Point::new(1.0, t), size));
            }
        });
        frame.stroke(
            &grid,
            Stroke::default().with_color(palette.text.scale_alpha(0.2)),
        );

        // The filmic curve alone shows what the user points change.
        if !self.curve.points.is_empty() {
            let dashed = Stroke {
                line_dash: LineDash {
                    segments: &[4.0, 4.0],
                    offset: 0,
                },
                ..Stroke::default().with_color(palette.text.scale_alpha(0.4))
            };
            frame.stroke(&polyline(&self.filmic_samples, size), dashed);
        }
        frame.stroke(
            &polyline(&self.samples, size),
            Stroke::default().with_width(2.0).with_color(palette.text),
        );

        for &point in &self.handles {
            let handle = Path::circle(to_screen(point, size), HANDLE_RADIUS - 2.0);
            frame.fill(&handle, palette.primary);
            frame.stroke(&handle, Stroke::default().with_color(palette.text));
        }
    }

    /// Draws the histogram bars from the bottom, with a square root scale.
    fn draw_luminance(&self, frame: &mut Frame, bins: &[u32], color: iced::Color) {
        let Some(&max) = bins.iter().max().filter(|&&max| max > 0) else {
            return;
        };
        let size = frame.size();
        let width = 1.0 / bins.len() as f32;
        for (index, &count) in bins.iter().enumerate() {
            let height = (count as f32 / max as f32).sqrt();
            let top_left = to_screen(Point::new(index as f32 * width, height), size);
            let bottom_right = to_screen(Point::new((index + 1) as f32 * width, 0.0), size);
            let bar = Size::new(bottom_right.x - top_left.x, bottom_right.y - top_left.y);
            frame.fill_rectangle(top_left, bar, color);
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
                if let Some(index) = hit_point(&self.handles, pixel, bounds.size()) {
                    state.dragged = Some(index);
                    return Some(Action::capture());
                }
                let position = to_normalized(pixel, bounds.size());
                let index = insertion_index(&self.handles, position.x)?;
                state.dragged = Some(index);
                Some(Action::publish(CurveEvent::PointAdded(position)).and_capture())
            }
            mouse::Event::ButtonPressed(mouse::Button::Right) => {
                let pixel = cursor.position_in(bounds)?;
                let index = hit_point(&self.handles, pixel, bounds.size())
                    .filter(|&index| is_interior(&self.handles, index))?;
                Some(Action::publish(CurveEvent::PointRemoved(index)).and_capture())
            }
            mouse::Event::CursorMoved { .. } => {
                let index = state.dragged?;
                let pixel = cursor.position_from(bounds.position())?;
                let position = to_normalized(pixel, bounds.size());
                Some(Action::publish(CurveEvent::PointMoved { index, position }).and_capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => state
                .dragged
                .take()
                .map(|_| Action::publish(CurveEvent::Released).and_capture()),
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
            Some(pixel) if hit_point(&self.handles, pixel, bounds.size()).is_some() => {
                mouse::Interaction::Grab
            }
            Some(_) => mouse::Interaction::Crosshair,
            None => mouse::Interaction::default(),
        }
    }
}

/// Histogram of the luma of an image with encoded output values in
/// 0.0–1.0, in [`LUMINANCE_BINS`] bars.
pub fn luminance_bins(image: &LinearImage) -> Vec<u32> {
    let mut bins = vec![0; LUMINANCE_BINS];
    for pixel in image.rows().flat_map(|row| row.as_chunks::<3>().0) {
        let luma: f32 = pixel.iter().zip(LUMA_WEIGHTS).map(|(v, w)| v * w).sum();
        let index = (luma.clamp(0.0, 1.0) * LUMINANCE_BINS as f32) as usize;
        bins[index.min(LUMINANCE_BINS - 1)] += 1;
    }
    bins
}

/// Graph positions of the full curve, sampled from the `core` lookup
/// table, so the graph and the render always agree.
fn curve_samples(curve: &ToneCurve) -> Vec<Point> {
    let lut = curve.lut();
    sample(|x| lut.apply(x))
}

/// Samples `f` at equal steps over 0.0–1.0.
fn sample(f: impl Fn(f32) -> f32) -> Vec<Point> {
    (0..=CURVE_SAMPLES)
        .map(|i| {
            let x = i as f32 / CURVE_SAMPLES as f32;
            Point::new(x, f(x))
        })
        .collect()
}

/// Graph positions of the control points of `curve`, with the two ends.
/// An end without a user point is at its identity value.
fn handles(curve: &ToneCurve) -> Vec<Point> {
    let mut points = curve.points.clone();
    points.sort_by(|a, b| a.input.total_cmp(&b.input));
    let end = |input: f32| points.iter().rev().find(|p| p.input == input);
    let first = end(0.0).map_or(0.0, |p| p.output);
    let last = end(1.0).map_or(1.0, |p| p.output);
    let interior = points
        .iter()
        .filter(|p| p.input > 0.0 && p.input < 1.0)
        .map(|p| Point::new(filmic_inverse(&curve.filmic, p.input), p.output));
    std::iter::once(Point::new(0.0, first))
        .chain(interior)
        .chain(std::iter::once(Point::new(1.0, last)))
        .collect()
}

/// The user points of the `core` curve from the graph positions of the
/// handles. The ends at their identity value are left out, so a curve
/// without edits has no points.
fn user_points(handles: &[Point], filmic: &FilmicCurve) -> Vec<CurvePoint> {
    let last = handles.len() - 1;
    handles
        .iter()
        .enumerate()
        .filter(|&(index, point)| match index {
            0 => point.y != 0.0,
            index if index == last => point.y != 1.0,
            _ => true,
        })
        .map(|(_, point)| CurvePoint::new(filmic.eval(point.x), point.y))
        .collect()
}

/// The input `x` with `filmic.eval(x) == y`. The filmic curve rises
/// monotonically, so a bisection finds it.
fn filmic_inverse(filmic: &FilmicCurve, y: f32) -> f32 {
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..INVERSE_STEPS {
        let middle = 0.5 * (low + high);
        if filmic.eval(middle) < y {
            low = middle;
        } else {
            high = middle;
        }
    }
    0.5 * (low + high)
}

fn polyline(points: &[Point], size: Size) -> Path {
    Path::new(|builder| {
        for (index, &point) in points.iter().enumerate() {
            let screen = to_screen(point, size);
            if index == 0 {
                builder.move_to(screen);
            } else {
                builder.line_to(screen);
            }
        }
    })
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

    fn assert_near(a: Point, b: Point) {
        assert!(a.distance(b) < 1e-4, "{a:?} != {b:?}");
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
    fn widget_samples_equal_the_core_lut() {
        let curve = ToneCurve {
            filmic: FilmicCurve {
                contrast: 2.5,
                toe: 0.3,
                shoulder: 0.7,
                pivot: 0.4,
            },
            points: vec![CurvePoint::new(0.3, 0.2), CurvePoint::new(0.8, 0.85)],
        };
        let mut editor = CurveEditor::default();
        editor.set_curve(curve.clone());
        let lut = curve.lut();
        assert_eq!(editor.samples.len(), CURVE_SAMPLES + 1);
        for point in &editor.samples {
            assert_eq!(point.y, lut.apply(point.x));
        }
    }

    #[test]
    fn handles_sit_on_the_drawn_curve() {
        let curve = ToneCurve {
            filmic: FilmicCurve::default(),
            points: vec![CurvePoint::new(0.6, 0.7)],
        };
        let lut = curve.lut();
        let handles = handles(&curve);
        assert_eq!(handles.len(), 3);
        assert!((lut.apply(handles[1].x) - handles[1].y).abs() < 1e-3);
    }

    #[test]
    fn add_move_and_remove_give_core_points_on_the_filmic_output() {
        let mut editor = CurveEditor::default();
        let filmic = editor.curve().filmic;

        let added = editor
            .curve_after(CurveEvent::PointAdded(Point::new(0.3, 0.2)))
            .unwrap();
        assert_eq!(
            added.points,
            vec![CurvePoint::new(filmic.eval(0.3), 0.2)],
            "the ends at their identity value are left out"
        );
        editor.set_curve(added);
        assert_near(editor.handles[1], Point::new(0.3, 0.2));

        let moved = editor
            .curve_after(CurveEvent::PointMoved {
                index: 0,
                position: Point::new(0.5, 0.1),
            })
            .unwrap();
        assert_eq!(
            moved.points[0],
            CurvePoint::new(0.0, 0.1),
            "the end keeps x = 0"
        );
        editor.set_curve(moved);

        assert_eq!(editor.curve_after(CurveEvent::PointRemoved(2)), None);
        let removed = editor.curve_after(CurveEvent::PointRemoved(1)).unwrap();
        assert_eq!(removed.points, vec![CurvePoint::new(0.0, 0.1)]);
        assert_eq!(editor.curve_after(CurveEvent::Released), None);
    }

    #[test]
    fn moved_points_cannot_cross_their_neighbors() {
        let mut editor = CurveEditor::default();
        editor.set_curve(
            editor
                .curve_after(CurveEvent::PointAdded(Point::new(0.3, 0.3)))
                .unwrap(),
        );
        editor.set_curve(
            editor
                .curve_after(CurveEvent::PointAdded(Point::new(0.6, 0.6)))
                .unwrap(),
        );
        let moved = editor
            .curve_after(CurveEvent::PointMoved {
                index: 1,
                position: Point::new(0.9, 0.9),
            })
            .unwrap();
        editor.set_curve(moved);
        assert!(editor.handles[1].x < editor.handles[2].x);
        assert!(editor.handles[1].y <= editor.handles[2].y);
    }

    #[test]
    fn luminance_bins_count_each_pixel() {
        let image = LinearImage::try_new(2, 1, vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0]).unwrap();
        let bins = luminance_bins(&image);
        assert_eq!(bins[0], 1);
        assert_eq!(bins[LUMINANCE_BINS - 1], 1);
        assert_eq!(bins.iter().sum::<u32>(), 2);
    }
}
