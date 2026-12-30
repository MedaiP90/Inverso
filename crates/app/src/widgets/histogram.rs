//! Histogram of the R, G, and B channels with draggable start and end markers.
//!
//! Each channel has its own row. A gray histogram (B&W film) has one row:
//! the first channel. The markers are normalized positions
//! (0.0–1.0) along the bin axis; [`Axis`] maps them to values such as
//! densities.

use iced::mouse::{self, Cursor};
use iced::widget::canvas::{self, Action, Cache, Event, Frame, Geometry, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme};

/// Number of color channels (R, G, B).
pub const CHANNELS: usize = 3;

/// Horizontal distance in pixels in which a press catches a marker.
const MARKER_GRAB_DISTANCE: f32 = 6.0;
/// Smallest distance between the start and the end marker of a channel, as
/// a share of the width, so the range never becomes empty.
pub const MIN_MARKER_GAP: f32 = 0.02;
const ROW_GAP: f32 = 4.0;
const CHANNEL_COLORS: [Color; CHANNELS] = [
    Color::from_rgb(0.9, 0.3, 0.3),
    Color::from_rgb(0.3, 0.8, 0.3),
    Color::from_rgb(0.35, 0.5, 1.0),
];
const GRAY_COLOR: Color = Color::from_rgb(0.75, 0.75, 0.75);

/// The start or the end marker of a channel.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Marker {
    Start,
    End,
}

/// Start and end marker positions of one channel, with `start <= end`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Markers {
    pub start: f32,
    pub end: f32,
}

impl Default for Markers {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 1.0,
        }
    }
}

impl Markers {
    /// Returns the marker near `x` (normalized), or `None` if no marker is
    /// nearer than `tolerance`. When both are near, the nearer one wins.
    pub fn hit(&self, x: f32, tolerance: f32) -> Option<Marker> {
        let start_distance = (x - self.start).abs();
        let end_distance = (x - self.end).abs();
        let (marker, distance) = if start_distance < end_distance {
            (Marker::Start, start_distance)
        } else {
            (Marker::End, end_distance)
        };
        (distance <= tolerance).then_some(marker)
    }

    /// Limits `position` so that the marker stays in 0.0–1.0 and stays at
    /// least [`MIN_MARKER_GAP`] away from the other marker.
    pub fn clamp(&self, marker: Marker, position: f32) -> f32 {
        // min before max: a range that is already too narrow gives 0 or 1
        // and no panic.
        match marker {
            Marker::Start => position.min(self.end - MIN_MARKER_GAP).max(0.0),
            Marker::End => position.max(self.start + MIN_MARKER_GAP).min(1.0),
        }
    }
}

/// Linear map between the values of the horizontal axis and the normalized
/// marker positions: `min` is at 0.0, `max` at 1.0.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Axis {
    pub min: f32,
    pub max: f32,
}

impl Axis {
    /// The normalized position of `value`; not clamped.
    pub fn position(&self, value: f32) -> f32 {
        (value - self.min) / (self.max - self.min)
    }

    /// The value at the normalized `position`.
    pub fn value(&self, position: f32) -> f32 {
        self.min + position * (self.max - self.min)
    }
}

/// Vertical scale of the bars. Both make small counts visible next to a
/// high peak.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Sqrt,
    Log,
}

impl Scale {
    fn apply(self, count: u32) -> f32 {
        let count = count as f32;
        match self {
            Self::Sqrt => count.sqrt(),
            Self::Log => count.ln_1p(),
        }
    }
}

/// Event that the histogram publishes while the user drags a marker.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum HistogramEvent {
    Moved(MarkerMoved),
    /// The user released the dragged marker.
    Released,
}

/// A new position of the dragged marker.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MarkerMoved {
    pub channel: usize,
    pub marker: Marker,
    /// New normalized position, already clamped.
    pub position: f32,
}

/// Histogram widget for `N` bins per channel.
#[derive(Debug)]
pub struct Histogram<const N: usize> {
    bins: [[u32; N]; CHANNELS],
    markers: [Markers; CHANNELS],
    /// One row (gray) or one row per channel.
    rows: usize,
    scale: Scale,
    /// The bars change rarely; the markers change on each drag step.
    bars_cache: Cache,
    markers_cache: Cache,
}

impl<const N: usize> Histogram<N> {
    pub fn new(bins: [[u32; N]; CHANNELS]) -> Self {
        Self {
            bins,
            markers: [Markers::default(); CHANNELS],
            rows: CHANNELS,
            scale: Scale::default(),
            bars_cache: Cache::new(),
            markers_cache: Cache::new(),
        }
    }

    pub fn set_bins(&mut self, bins: [[u32; N]; CHANNELS]) {
        self.bins = bins;
        self.bars_cache.clear();
    }

    pub fn set_markers(&mut self, markers: [Markers; CHANNELS]) {
        if self.markers != markers {
            self.markers = markers;
            self.markers_cache.clear();
        }
    }

    /// Shows only the first channel, in gray, for a B&W film.
    pub fn set_gray(&mut self, gray: bool) {
        let rows = if gray { 1 } else { CHANNELS };
        if self.rows != rows {
            self.rows = rows;
            self.bars_cache.clear();
            self.markers_cache.clear();
        }
    }

    pub fn set_scale(&mut self, scale: Scale) {
        if self.scale != scale {
            self.scale = scale;
            self.bars_cache.clear();
        }
    }

    pub fn view(&self) -> Element<'_, HistogramEvent> {
        canvas::Canvas::new(self)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn draw_bars(&self, frame: &mut Frame) {
        for (channel, bins) in self.bins.iter().enumerate().take(self.rows) {
            let row = row_bounds(channel, self.rows, frame.size());
            let peak = self
                .scale
                .apply(bins.iter().copied().max().unwrap_or(0).max(1));
            let bar_width = row.width / N as f32;
            let color = if self.rows == 1 {
                GRAY_COLOR
            } else {
                CHANNEL_COLORS[channel]
            }
            .scale_alpha(0.6);
            for (index, &count) in bins.iter().enumerate() {
                let height = row.height * self.scale.apply(count) / peak;
                let top_left = Point::new(
                    row.x + index as f32 * bar_width,
                    row.y + row.height - height,
                );
                frame.fill_rectangle(top_left, Size::new(bar_width, height), color);
            }
        }
    }

    fn draw_markers(&self, frame: &mut Frame, line_color: Color) {
        for (channel, markers) in self.markers.iter().enumerate().take(self.rows) {
            let row = row_bounds(channel, self.rows, frame.size());
            for position in [markers.start, markers.end] {
                let x = row.x + position * row.width;
                let line = Path::line(Point::new(x, row.y), Point::new(x, row.y + row.height));
                frame.stroke(
                    &line,
                    Stroke::default().with_width(2.0).with_color(line_color),
                );
            }
        }
    }
}

/// Interaction state: the marker that the user drags.
#[derive(Debug, Default)]
pub struct DragState {
    dragged: Option<(usize, Marker)>,
}

impl<const N: usize> canvas::Program<HistogramEvent> for Histogram<N> {
    type State = DragState;

    fn update(
        &self,
        state: &mut DragState,
        event: &Event,
        bounds: Rectangle,
        cursor: Cursor,
    ) -> Option<Action<HistogramEvent>> {
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                let channel = channel_at(position.y, self.rows, bounds.size())?;
                let x = position.x / bounds.width;
                let marker = self.markers[channel].hit(x, MARKER_GRAB_DISTANCE / bounds.width)?;
                state.dragged = Some((channel, marker));
                Some(Action::capture())
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let (channel, marker) = state.dragged?;
                let position = cursor.position_from(bounds.position())?;
                let x = position.x / bounds.width;
                let moved = MarkerMoved {
                    channel,
                    marker,
                    position: self.markers[channel].clamp(marker, x),
                };
                Some(Action::publish(HistogramEvent::Moved(moved)).and_capture())
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => state
                .dragged
                .take()
                .map(|_| Action::publish(HistogramEvent::Released).and_capture()),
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
        let bars = self
            .bars_cache
            .draw(renderer, bounds.size(), |frame| self.draw_bars(frame));
        let line_color = theme.palette().text;
        let markers = self.markers_cache.draw(renderer, bounds.size(), |frame| {
            self.draw_markers(frame, line_color);
        });
        vec![bars, markers]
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
        let over_marker = cursor.position_in(bounds).is_some_and(|position| {
            channel_at(position.y, self.rows, bounds.size()).is_some_and(|channel| {
                self.markers[channel]
                    .hit(
                        position.x / bounds.width,
                        MARKER_GRAB_DISTANCE / bounds.width,
                    )
                    .is_some()
            })
        });
        if over_marker {
            mouse::Interaction::ResizingHorizontally
        } else {
            mouse::Interaction::default()
        }
    }
}

/// Returns the area of the row of `channel` of `rows` in a canvas of `size`.
fn row_bounds(channel: usize, rows: usize, size: Size) -> Rectangle {
    let row_height = (size.height - ROW_GAP * (rows - 1) as f32) / rows as f32;
    Rectangle::new(
        Point::new(0.0, channel as f32 * (row_height + ROW_GAP)),
        Size::new(size.width, row_height),
    )
}

/// Returns the channel whose row of `rows` contains `y`, or `None` in a gap
/// or outside.
fn channel_at(y: f32, rows: usize, size: Size) -> Option<usize> {
    (0..rows).find(|&channel| {
        let row = row_bounds(channel, rows, size);
        (row.y..=row.y + row.height).contains(&y)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARKERS: Markers = Markers {
        start: 0.2,
        end: 0.8,
    };

    #[test]
    fn hit_finds_nearest_marker_inside_tolerance() {
        assert_eq!(MARKERS.hit(0.21, 0.02), Some(Marker::Start));
        assert_eq!(MARKERS.hit(0.79, 0.02), Some(Marker::End));
        assert_eq!(MARKERS.hit(0.5, 0.02), None);
    }

    #[test]
    fn clamp_keeps_markers_ordered_with_a_gap_and_in_range() {
        assert_eq!(MARKERS.clamp(Marker::Start, -0.5), 0.0);
        assert_eq!(MARKERS.clamp(Marker::Start, 0.9), 0.8 - MIN_MARKER_GAP);
        assert_eq!(MARKERS.clamp(Marker::End, 0.1), 0.2 + MIN_MARKER_GAP);
        assert_eq!(MARKERS.clamp(Marker::End, 1.5), 1.0);
        let narrow = Markers {
            start: 0.0,
            end: 0.01,
        };
        assert_eq!(narrow.clamp(Marker::Start, 0.5), 0.0);
    }

    #[test]
    fn axis_maps_values_to_positions_and_back() {
        let axis = Axis {
            min: -0.2,
            max: 2.8,
        };
        assert_eq!(axis.position(-0.2), 0.0);
        assert_eq!(axis.position(2.8), 1.0);
        assert!((axis.position(1.3) - 0.5).abs() < 1e-6);
        for value in [-0.5, 0.0, 0.7, 3.0] {
            assert!((axis.value(axis.position(value)) - value).abs() < 1e-5);
        }
    }

    #[test]
    fn channel_at_maps_rows_and_skips_gaps() {
        let size = Size::new(100.0, 3.0 * 100.0 + 2.0 * ROW_GAP);
        assert_eq!(channel_at(50.0, CHANNELS, size), Some(0));
        assert_eq!(channel_at(100.0 + ROW_GAP / 2.0, CHANNELS, size), None);
        assert_eq!(channel_at(150.0 + ROW_GAP, CHANNELS, size), Some(1));
        assert_eq!(channel_at(size.height, CHANNELS, size), Some(2));
        assert_eq!(channel_at(size.height + 1.0, CHANNELS, size), None);
        // A gray histogram has one row over the full height.
        assert_eq!(channel_at(size.height, 1, size), Some(0));
    }

    #[test]
    fn drag_clamps_against_the_markers_of_its_channel() {
        let mut histogram = Histogram::new([[1_u32; 4]; CHANNELS]);
        let mut markers = [Markers::default(); CHANNELS];
        markers[1] = MARKERS;
        histogram.set_markers(markers);
        let bounds = Rectangle::with_size(Size::new(100.0, 100.0));
        let pointer = Point::new(200.0, 50.0);
        let mut state = DragState {
            dragged: Some((1, Marker::Start)),
        };

        let action = canvas::Program::update(
            &histogram,
            &mut state,
            &Event::Mouse(mouse::Event::CursorMoved { position: pointer }),
            bounds,
            Cursor::Available(pointer),
        );

        let (event, _, _) = action.unwrap().into_inner();
        let moved = MarkerMoved {
            channel: 1,
            marker: Marker::Start,
            position: MARKERS.end - MIN_MARKER_GAP,
        };
        assert_eq!(event, Some(HistogramEvent::Moved(moved)));
    }
}
