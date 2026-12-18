//! Optional wgpu compute version of the processing pipeline.
//!
//! The GPU runs the per-pixel steps of a frame: flat field, rotated crop,
//! density or slide levels, normalization, tone curve, and output color.
//! Statistics over a full frame or roll (histograms, percentiles, the gray
//! world of a slide) stay on the CPU: they run on small proxies and are cheap.

mod context;
mod pixels;
mod readback;
mod self_test;
mod shaders;
mod timing;

pub use context::{GpuContext, GpuError, GpuInfo, MAX_FRAME_PIXELS};
pub use pixels::{Conversion, FrameImage, FrameJob, GpuImage, Inversion, PixelPipeline};
