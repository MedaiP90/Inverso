pub mod colorspace;
pub mod gaussian;
pub mod image;
pub mod matrix;
pub mod spectral;

pub(crate) mod exp10;
pub(crate) mod gemm;
pub(crate) mod interp;
pub(crate) mod lut;
pub(crate) mod npy;
pub(crate) mod numpy_rng;
pub(crate) mod pchip3d;
pub(crate) mod srgb;

/// The reason why a function of this crate fails.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("unknown color space: {name:?}")]
    UnknownColorSpace { name: String },
    #[error("unknown light source: {name:?}")]
    UnknownIlluminant { name: String },
    #[error("cannot read the .npy data")]
    ReadNpy { source: std::io::Error },
    #[error("not a .npy file")]
    NotNpy,
    #[error("invalid .npy file: {reason}")]
    InvalidNpy { reason: String },
}

// `#[from]` of thiserror gives code that Clippy rejects (`redundant_field_names`).
impl From<std::io::Error> for Error {
    fn from(source: std::io::Error) -> Self {
        Self::ReadNpy { source }
    }
}
