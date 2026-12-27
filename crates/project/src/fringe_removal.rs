//! The roll setting that removes the color fringes of the scanning lens.

use inverso_core::ColorShift;
use serde::{Deserialize, Serialize};

/// Removal of the color fringes of the scanning lens. It has no effect on a
/// B&W roll, because its print has no color.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FringeRemoval {
    /// Turns both corrections on. "Off" keeps the other values, so the user
    /// can compare without a new measurement.
    pub enabled: bool,
    /// Color shift that the app measured on the scans of the roll.
    pub shift: ColorShift,
    /// Part of the measured shift to remove, 0.0 to
    /// [`Self::MAX_SHIFT_AMOUNT`]; 1.0 = as measured.
    #[serde(default = "default_amount")]
    pub shift_amount: f32,
    /// Strength of the rule for purple and green fringes, 0.0 to
    /// [`Self::MAX_FRINGE_AMOUNT`].
    #[serde(default = "default_amount")]
    pub fringe_amount: f32,
}

impl FringeRemoval {
    /// Above 1.0, because the shift is the median of the roll: a frame with
    /// another focus can need more.
    pub const MAX_SHIFT_AMOUNT: f32 = 2.0;
    pub const MAX_FRINGE_AMOUNT: f32 = 1.0;

    /// The setting turned on for the measured `shift`, with the default
    /// amounts.
    pub fn new(shift: ColorShift) -> Self {
        Self {
            enabled: true,
            shift,
            shift_amount: default_amount(),
            fringe_amount: default_amount(),
        }
    }

    /// The setting with each amount inside its range. An amount that is not
    /// finite becomes the default, and such a shift becomes zero.
    pub(crate) fn limited(self) -> Self {
        let amount = |value: f32, max| finite_or(value, default_amount()).clamp(0.0, max);
        Self {
            enabled: self.enabled,
            shift: ColorShift {
                red: finite_or(self.shift.red, 0.0),
                blue: finite_or(self.shift.blue, 0.0),
            },
            shift_amount: amount(self.shift_amount, Self::MAX_SHIFT_AMOUNT),
            fringe_amount: amount(self.fringe_amount, Self::MAX_FRINGE_AMOUNT),
        }
    }
}

fn default_amount() -> f32 {
    1.0
}

/// `value`, or `default` if `value` is not finite.
pub(crate) fn finite_or(value: f32, default: f32) -> f32 {
    if value.is_finite() { value } else { default }
}
