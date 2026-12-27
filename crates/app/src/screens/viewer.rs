//! Parts of a screen that shows one large image with zoom and pan, for the
//! frame view and the print view.

use iced::widget::{button, center, column, container, image, row, space, stack, text, text_input};
use iced::{Color, Element, Length, Point, Rectangle, Size, Theme, border};
use inverso_project::NormRect;

use crate::edit::Turn;
use crate::preview::orient_handle;
use crate::theme::{self, Icon, MONO, icon, tool_button};
use crate::widgets::{Crop, Failure, GpuPicture, GpuView, GpuViewEvent, ImageView, Viewport};

/// Long side of the preview render in pixels: sharp on a large screen and
/// fast enough to render while the user waits.
pub(super) const PREVIEW_LONG_SIDE: usize = 1600;
/// Width of the side panel in logical pixels.
pub(super) const PANEL_WIDTH: f32 = 340.0;
/// Step of the "−" and "+" buttons of the rotation, in degrees.
pub(super) const ROTATION_STEP: f32 = 0.05;

/// The pixels of a shown image.
#[derive(Clone, Debug)]
pub(super) enum Picture {
    /// An image in memory, for the `image` path.
    Image(image::Handle),
    /// An image that the window GPU converts and draws.
    Gpu(GpuPicture),
}

impl Picture {
    /// The same picture, mirrored horizontally if `mirror` is `true` and then
    /// turned `quarter_turns` × 90° clockwise.
    pub(super) fn turned(&self, mirror: bool, quarter_turns: u8) -> Self {
        match self {
            Self::Image(handle) => Self::Image(orient_handle(handle, mirror, quarter_turns)),
            Self::Gpu(picture) => Self::Gpu(picture.turned(mirror, quarter_turns)),
        }
    }

    /// The picture at `viewport`. `size` is its size at full resolution.
    pub(super) fn view<'a>(
        &'a self,
        size: Size,
        viewport: Viewport,
        failure: &'a Failure,
    ) -> Element<'a, GpuViewEvent> {
        match self {
            Self::Image(handle) => ImageView::new(handle, size, viewport)
                .view()
                .map(GpuViewEvent::Viewport),
            Self::Gpu(picture) => GpuView::new(picture, size, viewport, failure).view(),
        }
    }
}

/// `size` after `quarter_turns` × 90°.
pub(super) fn turned_size(size: Size, quarter_turns: u8) -> Size {
    if quarter_turns % 2 == 1 {
        Size::new(size.height, size.width)
    } else {
        size
    }
}

/// The neutral area around the image, with `loading` over it while an image
/// loads.
pub(super) fn image_surround<'a, M: 'a>(
    content: Element<'a, M>,
    loading: Option<String>,
) -> Element<'a, M> {
    // Always a stack: another widget tree would end a pan of the user when the
    // badge comes or goes.
    container(stack![content, loading.map(loading_badge)])
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(theme::neutral_surround)
        .into()
}

/// The zoom level in a small badge at the bottom left of the image area.
pub(super) fn zoom_badge<'a, M: 'a>(viewport: Viewport) -> Element<'a, M> {
    let zoom = match viewport.chosen_scale() {
        Some(scale) => format!("{:.0}%", scale * 100.0),
        None => "Fit".to_owned(),
    };
    container(badge(text(zoom).font(MONO)))
        .padding(8)
        .align_left(Length::Fill)
        .align_bottom(Length::Fill)
        .into()
}

/// A small label on the image.
pub(super) fn badge<'a, M: 'a>(label: text::Text<'a>) -> Element<'a, M> {
    container(label.size(12))
        .padding([2, 6])
        .style(theme::badge)
        .into()
}

/// The line between the image and the side panel.
pub(super) fn panel_divider<'a, M: 'a>() -> Element<'a, M> {
    container(space())
        .width(1)
        .height(Length::Fill)
        .style(theme::divider)
        .into()
}

/// A dimmed layer with `label` in the middle, over the image that loads.
fn loading_badge<'a, M: 'a>(label: String) -> Element<'a, M> {
    let badge = container(text(label).size(20))
        .padding([12, 20])
        .style(|theme: &Theme| container::Style {
            background: Some(theme.palette().background.into()),
            border: border::rounded(8),
            ..container::Style::default()
        });
    center(badge)
        .style(|_| container::Style::default().background(Color::BLACK.scale_alpha(0.4)))
        .into()
}

/// The crop `rect` turned by `angle_degrees`. Without a rectangle it is the full
/// image, so the user can make a crop.
pub(super) fn crop_of(rect: Option<NormRect>, angle_degrees: f32) -> Crop {
    let rect = rect.map_or(
        Rectangle::with_size(Size::new(1.0, 1.0)),
        |NormRect {
             x,
             y,
             width,
             height,
         }| Rectangle::new(Point::new(x, y), Size::new(width, height)),
    );
    Crop {
        rect,
        angle_degrees,
    }
}

pub(super) fn norm_rect(rect: Rectangle) -> NormRect {
    NormRect {
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    }
}

/// The rotation of `crop` after a change by `step` degrees, on a full step, so
/// the field shows round values.
pub(super) fn rotation_after(crop: Crop, step: f32) -> f32 {
    ((crop.angle_degrees + step) / ROTATION_STEP).round() * ROTATION_STEP
}

/// The buttons that turn the image on screen (first row) and flip it (second
/// row).
pub(super) fn orientation_controls<'a, M: Clone + 'a>(
    on_turn: impl Fn(Turn) -> M,
) -> Element<'a, M> {
    let tool = |glyph, tip, turn| tool_button(glyph, tip, Some(on_turn(turn)));
    column![
        row![
            tool(Icon::RotateCcwSquare, "Rotate left", Turn::Left),
            tool(Icon::RotateCwSquare, "Rotate right", Turn::Right),
        ]
        .spacing(8),
        // The icons show the axis of the flip.
        row![
            tool(
                Icon::FlipVertical2,
                "Flip horizontally",
                Turn::FlipHorizontally
            ),
            tool(
                Icon::FlipHorizontal2,
                "Flip vertically",
                Turn::FlipVertically
            ),
        ]
        .spacing(8),
    ]
    .spacing(8)
    .into()
}

/// A number field with a "−" and a "+" button. Without `on_input`, all its
/// parts are off.
pub(super) fn number_field<'a, M: Clone + 'a>(
    label: &'a str,
    value: &'a str,
    on_input: Option<fn(String) -> M>,
    on_submit: M,
    minus: M,
    plus: M,
) -> Element<'a, M> {
    let enabled = on_input.is_some();
    let on = |message: M| enabled.then_some(message);
    column![
        text(label).size(13),
        row![
            button(icon(Icon::Minus)).on_press_maybe(on(minus)),
            text_input("", value)
                .on_input_maybe(on_input)
                .on_submit_maybe(on(on_submit))
                .width(Length::Fill),
            button(icon(Icon::Plus)).on_press_maybe(on(plus)),
        ]
        .spacing(4),
    ]
    .spacing(4)
    .into()
}
