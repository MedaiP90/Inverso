//! Detection and repair of dust, hairs and scratches.

mod components;
mod detect;
mod inpaint;
mod mask;

pub use components::{BoundingBox, Run};
pub use detect::{
    CredibilityMap, DefectClass, DefectFlag, DefectMap, DefectRegion, FilmAxis, Polarity,
    ScratchKind, detect_defects, write_debug_images,
};
pub use inpaint::inpaint;
pub use mask::{Disc, DustCandidate, DustMask, MaskArea};
