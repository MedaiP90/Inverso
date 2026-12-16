//! Parameters of the dust removal.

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
