//! Repair of dust and scratches.

mod components;
// The region and score step uses these items; the module is not public yet.
#[expect(dead_code, reason = "used by the next detection step")]
mod detect;
mod inpaint;
mod mask;

pub use components::{BoundingBox, Run};
pub use inpaint::inpaint;
pub use mask::{Disc, DustCandidate, DustMask};
