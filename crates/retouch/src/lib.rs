//! Detection and repair of dust, hairs and scratches.

mod components;
mod detect;
mod inpaint;
mod mask;

pub use components::{BoundingBox, Run};
#[cfg(feature = "test-utils")]
pub use detect::{CandidateMasks, candidate_masks, detect_defects_without_pattern_rule};
pub use detect::{
    CredibilityMap, DefectClass, DefectFlag, DefectMap, DefectRegion, DetectInput, FilmAxis,
    PixelScale, Polarity, ScratchKind, detect_defects, detect_defects_with, write_debug_images,
};
pub use inpaint::inpaint;
pub use mask::{Disc, DustCandidate, DustMask, MaskArea};
