//! Frame detection: rotation, crop, roll consensus, and orientation.

pub mod mask;
pub mod masks;
pub mod params;
pub mod proxy;

#[cfg(test)]
mod test_scene;

pub use mask::Mask;
pub use masks::{FrameMasks, RollEstimates, frame_masks};
pub use params::DetectParams;
pub use proxy::Proxy;

/// Polarity of the film for the detection. It sets the direction of the
/// rebate → image area transition and the rules of the masks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Polarity {
    /// C-41 and B&W negatives: bright rebate, darker image area.
    Negative,
    /// E-6 slides: dark rebate, brighter image area.
    Slide,
}

/// Film format for the detection. It sets the expected aspect ratio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameFormat {
    /// 35mm film, 36 × 24 mm frames.
    #[default]
    Mm35,
}
