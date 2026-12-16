//! Detection and removal of dust and scratches.

mod components;
mod dust;
mod median;

pub use components::{BoundingBox, Run};
pub use dust::{DustCandidate, Strength, detect_dust};
