//! Repair of dust and scratches.

mod components;
mod inpaint;
mod mask;

pub use components::{BoundingBox, Run};
pub use inpaint::inpaint;
pub use mask::{Disc, DustCandidate, DustMask};
