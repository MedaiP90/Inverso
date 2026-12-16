//! Parameters of the dust removal.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Strength of the automatic dust removal.
///
/// Automatic removal is off by default: a catchlight on a negative looks
/// like dust, and the user turns the removal on only where it helps.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DustStrength {
    /// No automatic detection.
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl DustStrength {
    /// All strengths, from off to the strongest.
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];
}

impl fmt::Display for DustStrength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "Off",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        })
    }
}
