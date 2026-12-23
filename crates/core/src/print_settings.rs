//! Settings of a digital print: a photo exposed on a film and printed on a paper.

/// How a digital photo is printed.
///
/// The film and the paper are text IDs, because this crate does not know the
/// film simulation. The film format is not here: it belongs to the caller,
/// which gives the render the size of the film.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintSettings {
    /// ID of the film.
    pub film: String,
    /// ID of the paper. `None` is the recommended paper of the film. A film
    /// that is already a positive ignores it.
    pub paper: Option<String>,
    /// Exposure of the film in stops, added to the automatic exposure;
    /// positive is brighter.
    pub exposure: f32,
    /// Blue-yellow axis of the white balance; positive is warmer.
    pub temperature: f32,
    /// Green-magenta axis of the white balance; positive is magenta.
    pub tint: f32,
    /// Exposure of the print in stops; positive is brighter. This is the
    /// opposite of a darkroom, where more light makes the paper darker.
    pub print_exposure: f32,
    /// Magenta filter of the enlarger, added to the neutral value.
    pub filter_magenta: f32,
    /// Yellow filter of the enlarger, added to the neutral value.
    pub filter_yellow: f32,
    /// Amount of grain: 0.0 is none, 1.0 is the amount of the real film.
    pub grain: f32,
    /// Amount of halation: 0.0 is none, 1.0 is the amount of the real film.
    pub halation: f32,
}

impl PrintSettings {
    /// Smallest and largest film exposure in stops.
    pub const EXPOSURE_RANGE: (f32, f32) = (-3.0, 3.0);
    /// Smallest and largest print exposure in stops.
    pub const PRINT_EXPOSURE_RANGE: (f32, f32) = (-2.0, 2.0);
    // shortcut: a temporary range, set the final one after the user looks at test prints.
    /// Smallest and largest value of the two enlarger filters.
    pub const FILTER_RANGE: (f32, f32) = (-30.0, 30.0);
    /// Smallest and largest amount of grain or halation.
    pub const EFFECT_RANGE: (f32, f32) = (0.0, 2.0);
}

impl Default for PrintSettings {
    fn default() -> Self {
        Self {
            film: "kodak_portra_400".into(),
            paper: None,
            exposure: 0.0,
            temperature: 0.0,
            tint: 0.0,
            print_exposure: 0.0,
            filter_magenta: 0.0,
            filter_yellow: 0.0,
            grain: 1.0,
            halation: 1.0,
        }
    }
}
