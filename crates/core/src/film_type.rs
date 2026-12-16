//! Film process of a roll.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Film process of a roll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilmType {
    /// Color negative film.
    #[default]
    C41,
    /// Black-and-white negative film.
    Bw,
    /// Color slide (reversal) film.
    E6,
}

impl FilmType {
    /// Returns `true` for a film with one gray channel.
    pub fn is_gray(self) -> bool {
        self == Self::Bw
    }

    /// Returns `true` for a slide film: a positive with a dark border.
    pub fn is_slide(self) -> bool {
        self == Self::E6
    }
}

impl fmt::Display for FilmType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::C41 => "C-41",
            Self::Bw => "B&W",
            Self::E6 => "E-6",
        })
    }
}
