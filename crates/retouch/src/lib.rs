//! Detection and removal of dust and scratches.

mod components;
mod dust;
mod filter;
mod mask;
mod median;
mod shape;

pub use components::{BoundingBox, Run};
pub use dust::{DustCandidate, Strength, detect_dust};
pub use mask::DustMask;
