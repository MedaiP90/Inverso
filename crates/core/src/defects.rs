//! Settings of the defect detection of one frame.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Sensitivity of the detection of one defect class. A higher sensitivity
/// finds fainter defects and also more false ones.
#[derive(Copy, Clone, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sensitivity {
    /// The default: fewer false positives, some faint dust is missed.
    #[default]
    Low,
    Medium,
    High,
}

impl Sensitivity {
    /// All sensitivities, from the lowest to the highest.
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];
}

impl fmt::Display for Sensitivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
        })
    }
}

/// Detection settings of one defect class.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ClassSettings {
    pub enabled: bool,
    pub sensitivity: Sensitivity,
}

impl Default for ClassSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            sensitivity: Sensitivity::default(),
        }
    }
}

/// Defect detection settings of one frame: one switch and one sensitivity
/// for each class. They are per frame only, because the detection is
/// expensive and runs only where the user turns it on.
#[derive(Copy, Clone, Debug, Default, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct DefectSettings {
    pub dust: ClassSettings,
    pub hair: ClassSettings,
    pub scratch: ClassSettings,
}

impl DefectSettings {
    /// Every class on, with the same `sensitivity`.
    pub fn all(sensitivity: Sensitivity) -> Self {
        let class = ClassSettings {
            enabled: true,
            sensitivity,
        };
        Self {
            dust: class,
            hair: class,
            scratch: class,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_turns_every_class_on_at_low_sensitivity() {
        let settings = DefectSettings::default();
        for class in [settings.dust, settings.hair, settings.scratch] {
            assert_eq!(
                class,
                ClassSettings {
                    enabled: true,
                    sensitivity: Sensitivity::Low
                }
            );
        }
    }

    #[test]
    fn sensitivity_is_stored_in_lowercase() {
        assert_eq!(
            serde_json::to_string(&Sensitivity::Medium).unwrap(),
            "\"medium\""
        );
    }
}
