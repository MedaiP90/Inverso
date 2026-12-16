//! Detection and removal of dust and scratches.

mod components;
mod dust;
mod filter;
mod inpaint;
mod mask;
mod median;
mod shape;

pub use components::{BoundingBox, Run};
pub use dust::{DustCandidate, detect_dust};
pub use inpaint::inpaint;
pub use inverso_core::DustStrength;
pub use mask::{Disc, DustMask};
