//! Optional wgpu compute version of the processing pipeline.

mod context;
mod self_test;

pub use context::{GpuContext, GpuError, GpuInfo, MAX_FRAME_PIXELS};
