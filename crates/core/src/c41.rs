//! Roll parameters of the C-41 color negative conversion.

use serde::{Deserialize, Serialize};

use crate::density::DensityRange;
use crate::film_base::FilmBase;
use crate::image::CHANNELS;

/// C-41 parameters of a roll that the analysis finds, as stored in the
/// project file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct C41Params {
    /// Color of the unexposed film.
    pub film_base: FilmBase,
    /// Density start and end point of each channel.
    pub end_points: [DensityRange; CHANNELS],
    /// Median scan exposure of the roll (exposure time × ISO / f-number²).
    /// Each scan is scaled to it, so scans made with auto exposure have the
    /// same film base level. `None` if no scan has an exposure time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_exposure: Option<f32>,
}
