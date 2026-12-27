//! The wgpu device of the `gpu` crate: setup and capability check.
//!
//! This device serves the engine, the export, and the command line. The app
//! preview runs the same compute code on the device of the iced renderer,
//! so the compute code takes a `Device` and a `Queue`, not a `GpuContext`.

use std::fmt;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use inverso_core::{DefectFilters, FilterError, FilterJob, FilterPlanes, LinearImage};
use inverso_film_engine::film_chain::{FilmChain, FilmChainError, FilmChainParams};
use inverso_film_engine::math::image::ImageBuf;
use wgpu::{
    Adapter, Device, DownlevelCapabilities, DownlevelFlags, Limits, Queue, TextureFormat,
    TextureFormatFeatures, TextureUsages,
};

use crate::defects::DefectPipeline;
use crate::film::FilmPipeline;
use crate::pixels::{FrameJob, GpuImage, PixelPipeline, largest_buffer};

/// The largest frame that the GPU must hold in one buffer: 60 MP.
pub const MAX_FRAME_PIXELS: u64 = 60_000_000;

/// Bytes of the largest frame as RGBA `f32`.
const MAX_FRAME_BYTES: u64 = MAX_FRAME_PIXELS * 4 * size_of::<f32>() as u64;

/// Storage buffers that one compute pass can need (input, output, parameters,
/// look-up table).
const MIN_STORAGE_BUFFERS: u32 = 4;

/// Why the GPU cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    #[error("no GPU adapter: {0}")]
    NoAdapter(#[from] wgpu::RequestAdapterError),
    #[error("{name} cannot run the pipeline: {reason}")]
    Unsupported { name: String, reason: String },
    #[error("cannot open the GPU device: {0}")]
    Device(#[from] wgpu::RequestDeviceError),
    #[error("the GPU self-test failed: {0}")]
    SelfTest(String),
    #[error("a GPU job failed: {0}")]
    Job(String),
}

/// Name and backend of the GPU, for the settings panel and the logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuInfo {
    pub name: String,
    /// The graphics API, such as "vulkan" or "metal".
    pub backend: String,
    /// A software adapter (such as Mesa lavapipe or WARP) runs on the CPU.
    pub software: bool,
}

impl fmt::Display for GpuInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{} ({})", self.name, self.backend)
    }
}

impl From<wgpu::AdapterInfo> for GpuInfo {
    fn from(info: wgpu::AdapterInfo) -> Self {
        Self {
            name: info.name,
            backend: info.backend.to_string(),
            software: info.device_type == wgpu::DeviceType::Cpu,
        }
    }
}

/// A wgpu device that passed the capability check and the self-test.
/// Clones share the same device.
#[derive(Debug, Clone)]
pub struct GpuContext {
    device: Device,
    queue: Queue,
    info: GpuInfo,
    pixels: Arc<PixelPipeline>,
    defects: Arc<DefectPipeline>,
    film: Arc<FilmPipeline>,
    scopes: Arc<ErrorScopes>,
}

/// Keeps the error scopes of a film chain apart from the scopes of the other
/// jobs. A device has one stack of scopes for all threads, so an error of a chain
/// could go to the scope of a different job, and the chain would give a wrong
/// picture.
#[derive(Debug, Default)]
pub(crate) struct ErrorScopes(RwLock<()>);

impl ErrorScopes {
    /// For a frame or a dust detection. They can run at the same time.
    fn shared(&self) -> RwLockReadGuard<'_, ()> {
        self.0.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// For the part of a film chain that has open scopes.
    pub(crate) fn exclusive(&self) -> RwLockWriteGuard<'_, ()> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

impl GpuContext {
    /// Opens the most powerful GPU, checks that it can run the pipeline, and
    /// runs a small compute self-test. The `WGPU_BACKEND` environment
    /// variable can choose the graphics API.
    ///
    /// # Errors
    ///
    /// Returns an error if there is no adapter, if the adapter lacks a
    /// necessary feature or limit, or if the device or the self-test fails.
    pub fn new() -> Result<Self, GpuError> {
        pollster::block_on(Self::create())
    }

    async fn create() -> Result<Self, GpuError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor::from_env_or_default());
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await?;
        let info = GpuInfo::from(adapter.get_info());
        check_adapter(&adapter).map_err(|reason| GpuError::Unsupported {
            name: info.name.clone(),
            reason,
        })?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("inverso-gpu"),
                // The largest limits of the adapter, so a full frame fits in one buffer.
                required_limits: adapter.limits(),
                // Only for the GPU time of each pass in the debug log.
                required_features: adapter.features() & wgpu::Features::TIMESTAMP_QUERY,
                ..Default::default()
            })
            .await?;
        // The default handler panics; a GPU error must give a CPU fallback, not a crash.
        device.on_uncaptured_error(Arc::new(|error| {
            tracing::error!("uncaptured GPU error: {error}");
        }));
        let pixels = Arc::new(PixelPipeline::new(&device, &queue)?);
        let defects = Arc::new(DefectPipeline::new(&device)?);
        let context = Self {
            device,
            queue,
            info,
            pixels,
            defects,
            film: Arc::default(),
            scopes: Arc::default(),
        };
        context.self_test().await?;
        tracing::info!(gpu = %context.info, "GPU ready");
        Ok(context)
    }

    pub fn info(&self) -> &GpuInfo {
        &self.info
    }

    pub fn device(&self) -> &Device {
        &self.device
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    /// Runs the pixel steps of one frame on this device; see
    /// [`PixelPipeline::run`].
    ///
    /// # Errors
    ///
    /// Returns an error if a GPU operation fails.
    pub fn run(&self, job: &FrameJob) -> Result<LinearImage, GpuError> {
        let _scopes = self.scopes.shared();
        self.pixels.run(&self.device, &self.queue, job)
    }

    /// Keeps `image` in GPU memory for the next jobs; see
    /// [`PixelPipeline::upload`].
    ///
    /// # Errors
    ///
    /// Returns an error if the image does not fit in GPU memory.
    pub fn upload(&self, image: &LinearImage) -> Result<GpuImage, GpuError> {
        let _scopes = self.scopes.shared();
        self.pixels.upload(&self.device, &self.queue, image)
    }
}

/// The filter steps of the defect detection on this device; see
/// [`DefectPipeline::run`].
impl DefectFilters for GpuContext {
    fn run(&self, job: &FilterJob) -> Result<FilterPlanes, FilterError> {
        let _scopes = self.scopes.shared();
        Ok(self.defects.run(&self.device, &self.queue, job)?)
    }
}

/// The film simulation of a digital print on this device; see
/// [`FilmPipeline::run`].
impl FilmChain for GpuContext {
    fn run(
        &self,
        params: &FilmChainParams<'_>,
        cancel: &AtomicBool,
    ) -> Result<ImageBuf, FilmChainError> {
        self.film
            .run(&self.device, &self.queue, &self.scopes, params, cancel)
    }
}

fn check_adapter(adapter: &Adapter) -> Result<(), String> {
    check_capabilities(
        &adapter.get_downlevel_capabilities(),
        &adapter.limits(),
        &adapter.get_texture_format_features(TextureFormat::Rgba32Float),
    )
}

/// Checks the features and limits that the compute pipeline needs. Gives
/// the first missing one.
fn check_capabilities(
    downlevel: &DownlevelCapabilities,
    limits: &Limits,
    rgba32_float: &TextureFormatFeatures,
) -> Result<(), String> {
    if !downlevel.flags.contains(DownlevelFlags::COMPUTE_SHADERS) {
        return Err("no compute shaders".to_owned());
    }
    if limits.max_storage_buffers_per_shader_stage < MIN_STORAGE_BUFFERS {
        return Err(format!(
            "only {} storage buffers per shader stage",
            limits.max_storage_buffers_per_shader_stage
        ));
    }
    let frame_limit = largest_buffer(limits);
    if frame_limit < MAX_FRAME_BYTES {
        return Err(format!(
            "the largest buffer is {} MB, a 60 MP frame needs {} MB",
            frame_limit / 1_000_000,
            MAX_FRAME_BYTES / 1_000_000
        ));
    }
    if !rgba32_float
        .allowed_usages
        .contains(TextureUsages::STORAGE_BINDING)
    {
        return Err("no Rgba32Float storage textures".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capable() -> (DownlevelCapabilities, Limits, TextureFormatFeatures) {
        let limits = Limits {
            max_buffer_size: MAX_FRAME_BYTES,
            max_storage_buffer_binding_size: u32::try_from(MAX_FRAME_BYTES).unwrap(),
            ..Limits::default()
        };
        let features = TextureFormatFeatures {
            allowed_usages: TextureUsages::STORAGE_BINDING,
            flags: wgpu::TextureFormatFeatureFlags::empty(),
        };
        (DownlevelCapabilities::default(), limits, features)
    }

    #[test]
    fn a_capable_adapter_passes() {
        let (downlevel, limits, features) = capable();
        assert_eq!(check_capabilities(&downlevel, &limits, &features), Ok(()));
    }

    #[test]
    fn default_limits_are_too_small_for_a_60_mp_frame() {
        let (downlevel, _, features) = capable();
        let error = check_capabilities(&downlevel, &Limits::default(), &features).unwrap_err();
        assert!(error.contains("60 MP"), "{error}");
    }

    #[test]
    fn missing_compute_or_storage_texture_fails() {
        let (_, limits, features) = capable();
        let no_compute = DownlevelCapabilities {
            flags: DownlevelFlags::empty(),
            ..DownlevelCapabilities::default()
        };
        assert!(check_capabilities(&no_compute, &limits, &features).is_err());

        let (downlevel, limits, _) = capable();
        let no_storage = TextureFormatFeatures {
            allowed_usages: TextureUsages::TEXTURE_BINDING,
            flags: wgpu::TextureFormatFeatureFlags::empty(),
        };
        assert!(check_capabilities(&downlevel, &limits, &no_storage).is_err());
    }
}
