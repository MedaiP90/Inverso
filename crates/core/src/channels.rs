//! Values with one entry per color channel, or one entry for a gray image.

use serde::{Deserialize, Serialize};

use crate::density::DensityRange;
use crate::image::CHANNELS;

/// One value for each RGB channel of a color film, or one value for a
/// black-and-white film.
///
/// The project file stores a gray value as a plain value and RGB values as
/// an array of three, so the stored form shows the film type.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PerChannel<T> {
    Rgb([T; CHANNELS]),
    Gray(T),
}

/// Density start and end points of a frame or a roll.
pub type EndPoints = PerChannel<DensityRange>;

impl<T: Copy> PerChannel<T> {
    /// The value for each of the three channels of an image. A gray value
    /// comes three times, because a B&W image keeps three equal channels so
    /// that all image operations work on it unchanged.
    pub fn channels(&self) -> [T; CHANNELS] {
        match *self {
            Self::Rgb(values) => values,
            Self::Gray(value) => [value; CHANNELS],
        }
    }

    /// `rgb` in the same layout as `self`: a gray value takes the first
    /// channel, because the channels of a B&W image are equal.
    pub fn like<U>(&self, rgb: [U; CHANNELS]) -> PerChannel<U> {
        match self {
            Self::Rgb(_) => PerChannel::Rgb(rgb),
            Self::Gray(_) => {
                let [first, ..] = rgb;
                PerChannel::Gray(first)
            }
        }
    }

    /// Applies `f` to each value and keeps the layout.
    pub fn map<U>(self, f: impl Fn(T) -> U) -> PerChannel<U> {
        match self {
            Self::Rgb(values) => PerChannel::Rgb(values.map(f)),
            Self::Gray(value) => PerChannel::Gray(f(value)),
        }
    }

    /// Returns `true` for the value of a B&W film.
    pub fn is_gray(&self) -> bool {
        matches!(self, Self::Gray(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gray_fills_all_channels_and_takes_the_first_back() {
        let gray = PerChannel::Gray(0.5);
        assert_eq!(gray.channels(), [0.5; 3]);
        assert_eq!(gray.like([1, 2, 3]), PerChannel::Gray(1));
        assert_eq!(
            PerChannel::Rgb([0.0; 3]).like([1, 2, 3]),
            PerChannel::Rgb([1, 2, 3])
        );
        assert_eq!(gray.map(|v| v * 2.0), PerChannel::Gray(1.0));
    }

    #[test]
    fn stored_form_shows_the_layout() {
        #[derive(Serialize, Deserialize, PartialEq, Debug)]
        struct File {
            base: PerChannel<f32>,
            points: EndPoints,
        }
        let gray = File {
            base: PerChannel::Gray(0.5),
            points: PerChannel::Gray(DensityRange::new(0.1, 1.5)),
        };
        let text = serde_json::to_string(&gray).unwrap();
        assert!(text.contains(r#""base":0.5"#), "{text}");
        assert_eq!(serde_json::from_str::<File>(&text).unwrap(), gray);

        let rgb = r#"{"base": [0.8, 0.5, 0.3], "points": [
            {"start": 0.1, "end": 1.9},
            {"start": 0.15, "end": 2.1},
            {"start": 0.2, "end": 2.5}]}"#;
        let file: File = serde_json::from_str(rgb).unwrap();
        assert_eq!(file.base, PerChannel::Rgb([0.8, 0.5, 0.3]));
        assert!(!file.points.is_gray());
    }
}
