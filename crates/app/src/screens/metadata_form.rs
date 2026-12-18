//! Form of the roll metadata: the analog data that the user enters one time
//! for all frames. The new roll dialog and the roll grid both use it.

use std::num::NonZeroU32;

use iced::widget::{column, row, text, text_input};
use iced::{Center, Element, Fill};
use inverso_project::{CaptureDate, RollMetadata};

use crate::theme::{MONO, MUTED};

/// Width of the labels in front of the fields.
const LABEL_WIDTH: f32 = 150.0;

/// A text field of the form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    CameraMake,
    CameraModel,
    LensMake,
    LensModel,
    Iso,
    FilmStock,
    Lab,
    Author,
    Copyright,
    CaptureDate,
}

const FIELD_COUNT: usize = 10;

/// New text of a field.
#[derive(Clone, Debug)]
pub struct Message(pub Field, pub String);

/// The texts as the user typed them. They become metadata only when all
/// of them are valid.
#[derive(Clone, Debug, Default)]
pub struct MetadataForm {
    texts: [String; FIELD_COUNT],
    /// Read only: it comes from the scan files.
    scanning_device: Option<String>,
}

impl MetadataForm {
    /// A form that shows `metadata`.
    pub fn new(metadata: &RollMetadata) -> Self {
        let mut form = Self {
            scanning_device: metadata.scanning_device.clone(),
            ..Self::default()
        };
        let text = |value: Option<String>| value.unwrap_or_default();
        for (field, value) in [
            (Field::CameraMake, metadata.camera_make.clone()),
            (Field::CameraModel, metadata.camera_model.clone()),
            (Field::LensMake, metadata.lens_make.clone()),
            (Field::LensModel, metadata.lens_model.clone()),
            (Field::Iso, text(metadata.iso.map(|iso| iso.to_string()))),
            (Field::FilmStock, metadata.film_stock.clone()),
            (Field::Lab, metadata.lab.clone()),
            (Field::Author, metadata.author.clone()),
            (Field::Copyright, metadata.copyright.clone()),
            (
                Field::CaptureDate,
                text(metadata.capture_date.map(|date| date.to_string())),
            ),
        ] {
            form.texts[field as usize] = value;
        }
        form
    }

    pub fn update(&mut self, message: Message) {
        let Message(field, value) = message;
        self.texts[field as usize] = value;
    }

    /// The metadata of the form, or `None` while a field is not valid.
    pub fn metadata(&self) -> Option<RollMetadata> {
        Some(RollMetadata {
            camera_make: self.trimmed(Field::CameraMake),
            camera_model: self.trimmed(Field::CameraModel),
            lens_make: self.trimmed(Field::LensMake),
            lens_model: self.trimmed(Field::LensModel),
            iso: self.iso().ok()?,
            film_stock: self.trimmed(Field::FilmStock),
            lab: self.trimmed(Field::Lab),
            author: self.trimmed(Field::Author),
            copyright: self.trimmed(Field::Copyright),
            capture_date: self.capture_date().ok()?,
            scanning_device: self.scanning_device.clone(),
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut form = column![
            self.pair("Camera", Field::CameraMake, Field::CameraModel),
            self.pair("Lens", Field::LensMake, Field::LensModel),
            self.single("Film ISO", Field::Iso, "400"),
        ]
        .spacing(10);
        if self.iso().is_err() {
            form = form.push(warning("The ISO must be a whole number greater than 0."));
        }
        form = form.extend([
            self.single("Film stock", Field::FilmStock, "Kodak Portra 400"),
            self.single("Lab", Field::Lab, ""),
            self.single("Author", Field::Author, ""),
            self.single("Copyright", Field::Copyright, ""),
            self.single("Capture date", Field::CaptureDate, "YYYY-MM-DD"),
        ]);
        form = form.push(match self.capture_date() {
            Ok(_) => hint("Empty: each file keeps its scan date."),
            Err(()) => warning("The date must be YYYY-MM-DD, for example 2026-12-18."),
        });
        if let Some(device) = &self.scanning_device {
            form = form.push(labeled(
                "Scanning device",
                text(device).font(MONO).size(13).color(MUTED),
            ));
        }
        form.into()
    }

    fn trimmed(&self, field: Field) -> String {
        self.texts[field as usize].trim().to_owned()
    }

    /// The ISO: empty is "not set", otherwise a positive whole number.
    fn iso(&self) -> Result<Option<NonZeroU32>, ()> {
        let text = self.trimmed(Field::Iso);
        if text.is_empty() {
            return Ok(None);
        }
        text.parse().map(Some).map_err(|_| ())
    }

    /// The capture date: empty is "not set", otherwise YYYY-MM-DD.
    fn capture_date(&self) -> Result<Option<CaptureDate>, ()> {
        let text = self.trimmed(Field::CaptureDate);
        if text.is_empty() {
            return Ok(None);
        }
        text.parse().map(Some).map_err(|_| ())
    }

    fn input(&self, field: Field, placeholder: &str) -> Element<'_, Message> {
        text_input(placeholder, &self.texts[field as usize])
            .on_input(move |value| Message(field, value))
            .width(Fill)
            .into()
    }

    fn single<'a>(
        &'a self,
        label: &'a str,
        field: Field,
        placeholder: &str,
    ) -> Element<'a, Message> {
        labeled(label, self.input(field, placeholder))
    }

    /// A make and a model field in one row.
    fn pair<'a>(&'a self, label: &'a str, make: Field, model: Field) -> Element<'a, Message> {
        labeled(
            label,
            row![self.input(make, "Make"), self.input(model, "Model")].spacing(8),
        )
    }
}

fn labeled<'a>(label: &'a str, input: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![text(label).size(14).width(LABEL_WIDTH), input.into()]
        .spacing(8)
        .align_y(Center)
        .into()
}

fn warning(message: &str) -> Element<'_, Message> {
    text(message).size(12).style(text::warning).into()
}

fn hint(message: &str) -> Element<'_, Message> {
    text(message).size(12).color(MUTED).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(entries: &[(Field, &str)]) -> MetadataForm {
        let mut form = MetadataForm::default();
        for (field, value) in entries {
            form.update(Message(*field, (*value).to_owned()));
        }
        form
    }

    #[test]
    fn valid_texts_give_trimmed_metadata() {
        let form = typed(&[
            (Field::CameraMake, " Nikon "),
            (Field::CameraModel, "FM2"),
            (Field::Iso, "400"),
            (Field::CaptureDate, "1998-07-04"),
        ]);

        let metadata = form.metadata().unwrap();

        assert_eq!(metadata.camera_make, "Nikon");
        assert_eq!(metadata.camera_model, "FM2");
        assert_eq!(metadata.iso, NonZeroU32::new(400));
        assert_eq!(metadata.capture_date.unwrap().to_string(), "1998-07-04");
    }

    #[test]
    fn iso_must_be_a_positive_number() {
        for iso in ["0", "-100", "4OO", "400.5"] {
            assert!(typed(&[(Field::Iso, iso)]).metadata().is_none(), "{iso:?}");
        }
        assert_eq!(typed(&[(Field::Iso, " ")]).metadata().unwrap().iso, None);
    }

    #[test]
    fn invalid_date_gives_no_metadata() {
        assert!(
            typed(&[(Field::CaptureDate, "04/07/1998")])
                .metadata()
                .is_none()
        );
    }

    #[test]
    fn form_shows_the_metadata_and_keeps_the_scanning_device() {
        let metadata = RollMetadata {
            lens_model: "50mm f/1.4".into(),
            iso: NonZeroU32::new(100),
            capture_date: Some("2001-01-31".parse().unwrap()),
            scanning_device: Some("Fujifilm X-T5".into()),
            ..RollMetadata::default()
        };

        assert_eq!(MetadataForm::new(&metadata).metadata(), Some(metadata));
    }
}
