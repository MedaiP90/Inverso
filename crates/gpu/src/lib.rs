//! Optional wgpu compute version of the processing pipeline.
//!
//! The GPU runs the per-pixel steps of a frame: flat field, rotated crop,
//! density or slide levels, normalization, tone curve, and output color.
//! It also runs the filter steps of the defect detection (`DefectFilters`),
//! and the film simulation of digital prints (`FilmChain` of the film engine).
//! Statistics over a full frame or roll (histograms, percentiles, the gray
//! world of a slide) stay on the CPU: they run on small proxies and are cheap.
//!
//! [`ViewPipeline`] runs the conversion on the device of the window renderer
//! for the frame view, into textures that the window draws without a copy.
//! It also prints digital photos there, with a [`PrintConversion`].

mod buffers;
mod context;
mod defects;
mod film;
mod pixels;
mod print;
mod readback;
mod self_test;
mod shaders;
#[cfg(any(test, feature = "test-utils"))]
pub mod test_utils;
mod timing;
mod view;

pub use context::{GpuContext, GpuError, GpuInfo, MAX_FRAME_PIXELS};
pub use defects::DefectPipeline;
pub use pixels::{Conversion, FrameImage, FrameJob, GpuImage, Inversion, PixelPipeline};
pub use print::PrintConversion;
pub use view::{ViewPipeline, ViewTile};
