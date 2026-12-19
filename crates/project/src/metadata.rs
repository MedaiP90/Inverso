//! Analog metadata of a roll: the data that the user enters one time for
//! all frames.

use std::fmt;
use std::num::NonZeroU32;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Analog metadata of the full roll. All frames get the same values. An
/// empty text means "not set". Film type and format are roll parameters,
/// so they are not here.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
// Unknown keys are refused, so a typo in a metadata file is not lost.
#[serde(default, deny_unknown_fields)]
pub struct RollMetadata {
    /// Make of the camera that took the photos (not the scanning camera).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub camera_make: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub camera_model: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lens_make: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lens_model: String,
    /// Box speed of the film.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub iso: Option<NonZeroU32>,
    /// For example "Kodak Portra 400".
    #[serde(skip_serializing_if = "String::is_empty")]
    pub film_stock: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lab: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub copyright: String,
    /// Date when the photos were taken. Without it, the scan date of each
    /// file stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture_date: Option<CaptureDate>,
    /// Make and model of the camera that scanned the film, from the scan
    /// files. The analysis sets it; the user cannot change it. It must
    /// never be written as the camera of the photo, because catalog
    /// software would then show the wrong equipment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scanning_device: Option<String>,
}

impl RollMetadata {
    /// The photo date as EXIF date text ("YYYY:MM:DD HH:MM:SS"): the
    /// capture date if the user entered one, otherwise `scan_date`, the
    /// date from the scan file.
    pub fn photo_date(&self, scan_date: Option<&str>) -> Option<String> {
        match self.capture_date {
            Some(date) => Some(date.to_exif()),
            None => scan_date.map(str::to_owned),
        }
    }
}

/// A calendar date in the form "YYYY-MM-DD". Analog shooters rarely know
/// the time of a photo, so there is no time.
#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct CaptureDate {
    year: u16,
    month: u8,
    day: u8,
}

/// Error of a capture date that is not a valid "YYYY-MM-DD" date.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error("invalid date \"{0}\": use YYYY-MM-DD, for example 2026-12-18")]
pub struct InvalidDate(String);

impl CaptureDate {
    /// EXIF date text at midnight.
    fn to_exif(self) -> String {
        format!(
            "{:04}:{:02}:{:02} 00:00:00",
            self.year, self.month, self.day
        )
    }
}

impl FromStr for CaptureDate {
    type Err = InvalidDate;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidDate(text.to_owned());
        let mut parts = text.trim().split('-');
        let (Some(year), Some(month), Some(day), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(invalid());
        };
        if year.len() != 4 || month.len() != 2 || day.len() != 2 {
            return Err(invalid());
        }
        let year: u16 = year.parse().map_err(|_| invalid())?;
        let month: u8 = month.parse().map_err(|_| invalid())?;
        let day: u8 = day.parse().map_err(|_| invalid())?;
        if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
            return Err(invalid());
        }
        Ok(Self { year, month, day })
    }
}

impl TryFrom<String> for CaptureDate {
    type Error = InvalidDate;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<CaptureDate> for String {
    fn from(date: CaptureDate) -> Self {
        date.to_string()
    }
}

impl fmt::Display for CaptureDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn days_in_month(year: u16, month: u8) -> u8 {
    match month {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(text: &str) -> CaptureDate {
        text.parse().unwrap()
    }

    #[test]
    fn capture_date_accepts_valid_dates() {
        assert_eq!(date("2026-12-18").to_string(), "2026-12-18");
        assert_eq!(date(" 2024-02-29 ").to_string(), "2024-02-29");
    }

    #[test]
    fn capture_date_refuses_invalid_dates() {
        for text in [
            "",
            "2026",
            "2026-12",
            "26-12-18",
            "2026-1-18",
            "2026-13-01",
            "2026-00-10",
            "2026-04-31",
            "2025-02-29",
            "1900-02-29",
            "2026-12-18-01",
            "2026/12/18",
            "abcd-ef-gh",
        ] {
            assert!(
                text.parse::<CaptureDate>().is_err(),
                "{text:?} must be refused"
            );
        }
    }

    #[test]
    fn photo_date_is_the_capture_date_when_set() {
        let metadata = RollMetadata {
            capture_date: Some(date("1998-07-04")),
            ..RollMetadata::default()
        };
        assert_eq!(
            metadata.photo_date(Some("2026:12:09 10:30:00")).as_deref(),
            Some("1998:07:04 00:00:00")
        );
    }

    #[test]
    fn photo_date_keeps_the_scan_date_without_a_capture_date() {
        let metadata = RollMetadata::default();
        assert_eq!(
            metadata.photo_date(Some("2026:12:09 10:30:00")).as_deref(),
            Some("2026:12:09 10:30:00")
        );
        assert_eq!(metadata.photo_date(None), None);
    }
}
