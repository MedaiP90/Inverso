//! Shows the histogram, the curve editor, and the crop overlay with fake data.
//!
//! Run with `cargo run -p inverso-app --example widgets_demo`.

use iced::widget::{column, container, row, stack, text};
use iced::{Color, Element, Length};
use inverso_app::widgets::curve_editor::CurveEvent;
use inverso_app::widgets::histogram::{CHANNELS, HistogramEvent};
use inverso_app::widgets::{CropEvent, CropOverlay, CurveEditor, Histogram};

const BINS: usize = 256;

fn main() -> iced::Result {
    iced::application(Demo::new, Demo::update, Demo::view)
        .title("Inverso widgets demo")
        .run()
}

struct Demo {
    histogram: Histogram<BINS>,
    curve: CurveEditor,
    crop: CropOverlay,
}

#[derive(Debug, Clone)]
enum Message {
    Histogram(HistogramEvent),
    Curve(CurveEvent),
    Crop(CropEvent),
}

impl Demo {
    fn new() -> Self {
        Self {
            histogram: Histogram::new(fake_bins()),
            curve: CurveEditor::default(),
            crop: CropOverlay::default(),
        }
    }

    fn update(&mut self, message: Message) {
        match message {
            Message::Histogram(HistogramEvent::Moved(event)) => self.histogram.apply(event),
            Message::Histogram(HistogramEvent::Released) => {}
            Message::Curve(event) => {
                if let Some(curve) = self.curve.curve_after(event) {
                    self.curve.set_curve(curve);
                }
            }
            Message::Crop(CropEvent::Changed(crop)) => self.crop.set_crop(crop),
            Message::Crop(CropEvent::Released) => {}
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let crop = self.crop.crop();
        let crop_area = stack![
            container(text("image area"))
                .center(Length::Fill)
                .style(|_| container::background(Color::from_rgb(0.35, 0.3, 0.25))),
            self.crop.view().map(Message::Crop),
        ];
        let crop_label = format!(
            "x {:.3}  y {:.3}  w {:.3}  h {:.3}  angle {:.1}°",
            crop.rect.x, crop.rect.y, crop.rect.width, crop.rect.height, crop.angle_degrees
        );
        row![
            panel(
                "Histogram (drag the markers)",
                self.histogram.view().map(Message::Histogram)
            ),
            panel(
                "Curve (click: add, drag: move, right click: remove)",
                self.curve.view().map(Message::Curve)
            ),
            column![
                panel("Crop (drag corners and the top handle)", crop_area.into()),
                text(crop_label)
            ]
            .spacing(4),
        ]
        .spacing(16)
        .padding(16)
        .into()
    }
}

fn panel<'a>(title: &'a str, content: Element<'a, Message>) -> Element<'a, Message> {
    column![
        text(title),
        container(content).width(Length::Fill).height(Length::Fill)
    ]
    .spacing(4)
    .into()
}

/// Makes one bell-shaped histogram per channel, each with a different peak.
fn fake_bins() -> [[u32; BINS]; CHANNELS] {
    let peaks = [0.35_f32, 0.5, 0.62];
    peaks.map(|peak| {
        std::array::from_fn(|bin| {
            let x = bin as f32 / BINS as f32;
            (1000.0 * (-((x - peak) / 0.12).powi(2)).exp()) as u32
        })
    })
}
