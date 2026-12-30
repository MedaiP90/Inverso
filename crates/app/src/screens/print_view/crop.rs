//! The crop of the print view: its shape, its edits, and its controls.

use std::fmt;

use iced::widget::{column, pick_list, row, text, toggler};
use iced::{Center, Element, Fill, Point, Rectangle, Size};
use inverso_engine::format_aspect_ratio;
use inverso_project::{FilmFormat, PhotoGeometry};

use super::{Message, Stage, State};
use crate::screens::Action;
use crate::screens::viewer::{self, ROTATION_STEP, number_field};
use crate::session_edit::SessionCommand;
use crate::theme::{self, Icon, wide_icon_button};
use crate::widgets::{Crop, rotate_inside};

/// The shape that a crop keeps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Aspect {
    /// The shape of the full photo.
    #[default]
    Original,
    /// Any shape.
    Free,
    Format(FilmFormat),
}

impl Aspect {
    const ALL: [Self; 7] = [
        Self::Original,
        Self::Free,
        Self::Format(FilmFormat::Mm35),
        Self::Format(FilmFormat::Mm645),
        Self::Format(FilmFormat::Mm66),
        Self::Format(FilmFormat::Mm67),
        Self::Format(FilmFormat::Mm69),
    ];

    /// The long side divided by the short side, for a photo of `size`.
    pub(super) fn ratio(self, size: Size) -> f32 {
        match self {
            Self::Original | Self::Free => {
                size.width.max(size.height) / size.width.min(size.height)
            }
            Self::Format(format) => format_aspect_ratio(format),
        }
    }
}

impl fmt::Display for Aspect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Original => f.write_str("Original"),
            Self::Free => f.write_str("Free"),
            Self::Format(format) => format.fmt(f),
        }
    }
}

impl State {
    /// The crop of the photo on screen. A photo without a crop shows the full
    /// photo as its crop.
    pub(super) fn crop(&self) -> Option<Crop> {
        let geometry = self.photo()?.geometry;
        Some(viewer::crop_of(geometry.crop, geometry.rotation))
    }

    /// Size of the full photo, in pixels; `None` if the image is not the crop
    /// stage of this photo. The crop edits need it.
    pub(super) fn full_size(&self) -> Option<Size> {
        let shown = self.shown.as_ref()?;
        let is_crop = shown.request.stage == Stage::Crop
            && shown.request.photo == self.renders.wanted().photo;
        is_crop.then_some(shown.size)
    }

    /// The edit that sets the crop and the rotation of the photo on screen. The
    /// full photo is stored as no crop.
    pub(super) fn crop_command(&self, crop: Crop) -> SessionCommand {
        let geometry = self.photo().map(|photo| photo.geometry);
        let is_full = crop == viewer::crop_of(None, 0.0);
        let geometry = PhotoGeometry {
            crop: (!is_full).then(|| viewer::norm_rect(crop.rect)),
            rotation: crop.angle_degrees,
            ..geometry.unwrap_or_default()
        };
        SessionCommand::set_geometry(&self.session, self.renders.wanted().photo, geometry)
    }

    /// Turns the crop to `degrees`. Without a value, the field shows the current
    /// rotation again.
    pub(super) fn set_rotation(&mut self, degrees: Option<f32>) -> Action<Message> {
        let degrees = degrees.filter(|degrees| degrees.is_finite());
        let (Some(degrees), Some(crop), Some(size)) = (degrees, self.crop(), self.full_size())
        else {
            self.sync_crop();
            return Action::None;
        };
        Action::EditSession(self.crop_command(rotate_inside(crop, degrees, size)))
    }

    /// Keeps the shape for the next resizes, and gives it to the crop at once.
    pub(super) fn set_aspect(&mut self, aspect: Aspect) -> Action<Message> {
        self.aspect = aspect;
        self.sync_crop();
        let (Some(crop), Some(size)) = (self.crop(), self.full_size()) else {
            return Action::None;
        };
        if aspect == Aspect::Free {
            return Action::None;
        }
        Action::EditSession(self.crop_command(with_ratio(crop, aspect.ratio(size), size)))
    }

    /// Shows the crop of the photo on screen in the overlay and in the field.
    pub(super) fn sync_crop(&mut self) {
        let Some(crop) = self.crop() else {
            return;
        };
        self.rotation = format!("{:.2}", crop.angle_degrees);
        self.overlay.set_crop(crop);
        if let Some(size) = self.full_size() {
            self.overlay.set_viewport(self.viewport, size);
            self.overlay
                .set_aspect(self.aspect.ratio(size), self.aspect != Aspect::Free);
        }
    }

    /// The crop controls work on the full photo, where the crop shows.
    pub(super) fn crop_controls(&self) -> Element<'_, Message> {
        let editable = self.full_size().is_some();
        let has_crop = self
            .photo()
            .is_some_and(|photo| photo.geometry.crop.is_some() || photo.geometry.rotation != 0.0);
        let controls = column![
            row![
                text("Aspect ratio").size(13).width(Fill),
                pick_list(Aspect::ALL, Some(self.aspect), Message::AspectSelected),
            ]
            .align_y(Center),
            toggler(self.grid)
                .label("Show grid")
                .on_toggle(Message::GridToggled),
            number_field(
                "Rotation (°)",
                &self.rotation,
                editable.then_some(Message::RotationInput),
                Message::RotationSubmitted,
                Message::RotationStep(-ROTATION_STEP),
                Message::RotationStep(ROTATION_STEP),
            ),
            wide_icon_button(
                Icon::RotateCcw,
                "Full photo",
                has_crop.then_some(Message::ResetCrop),
            ),
            text("Drag the crop. Shift: change the aspect lock. Alt: from the center.").size(12),
        ]
        .spacing(8);
        if self.renders.wanted().stage == Stage::Crop {
            return controls.into();
        }
        theme::locked(
            controls,
            "The crop shows on the full photo.",
            "Switch to Crop",
            Message::StageSelected(Stage::Crop),
        )
    }
}

/// `crop` with the aspect ratio `ratio` (long side / short side) and the same
/// center: the smallest one that contains `crop`, or a smaller one if that does
/// not fit in the image of `size`.
pub(super) fn with_ratio(crop: Crop, ratio: f32, size: Size) -> Crop {
    let width = crop.rect.width * size.width;
    let height = crop.rect.height * size.height;
    // A square crop has no direction, so the photo gives it.
    let is_square = (width - height).abs() < 1.0;
    let is_wide = if is_square {
        size.width >= size.height
    } else {
        width >= height
    };
    let ratio = if is_wide { ratio } else { 1.0 / ratio };
    let new_width = width.max(height * ratio);
    // Rounding must not make a new crop from one that has the ratio.
    if new_width - width < 1.0 && new_width / ratio - height < 1.0 {
        return crop;
    }
    let extent = Size::new(new_width / size.width, new_width / ratio / size.height);
    let center = crop.rect.center();
    let corner = Point::new(
        center.x - extent.width / 2.0,
        center.y - extent.height / 2.0,
    );
    let rect = Rectangle::new(corner, extent);
    rotate_inside(Crop { rect, ..crop }, crop.angle_degrees, size)
}
