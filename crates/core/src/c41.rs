//! Roll parameters of the C-41 color negative conversion.

use serde::{Deserialize, Serialize};

use crate::density::{DensityRange, EndPointPercentiles};
use crate::film_base::FilmBase;
use crate::image::CHANNELS;

/// C-41 parameters of a roll, as stored in the project file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct C41Params {
    /// Color of the unexposed film.
    pub film_base: FilmBase,
    /// Histogram percentiles that give `end_points`.
    pub percentiles: EndPointPercentiles,
    /// Density start and end point of each channel.
    pub end_points: [DensityRange; CHANNELS],
}
