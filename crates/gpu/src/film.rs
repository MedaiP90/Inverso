//! The film simulation of a digital print on the GPU: exposure, development,
//! print, and scan, with one upload and one read-back.
//!
//! The files in `film/` and `shaders/film/` come from
//! [spektrafilm-rs](https://github.com/MedaiP90/spektrafilm-rs), commit `747489f`,
//! a port to Rust by turbasvin of
//! [spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea Volpato.
//! Their license is `GPL-3.0-only`. The CPU path in `inverso-film-engine` has the
//! same steps in the same order.

mod blur;
mod compute_pass;
mod couplers;
mod gamut;
mod glare;
mod grain;
mod halation;
mod highlight_boost;
mod pixel_passes;
mod tables;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use inverso_film_engine::film_chain::{FilmChainError, FilmChainParams};
use inverso_film_engine::math::image::ImageBuf;
use wgpu::{
    Buffer, BufferDescriptor, BufferUsages, CommandEncoder, ComputePipeline, Device, ErrorFilter,
    Limits, Queue,
};

use crate::context::ErrorScopes;
use crate::film::blur::{Blend, MixtureBuffers};
use crate::film::tables::{film_curves, print_curves, scanned_medium};
use crate::pixels::largest_buffer;
use crate::readback::read_back;
use crate::timing::Laps;

/// Bytes of one pixel: three `f32` values.
const BYTES_PER_PIXEL: u64 = 3 * size_of::<f32>() as u64;

/// The scan shader reads seven buffers and writes one.
const STORAGE_BUFFERS: u32 = 8;

/// Invocations for each workgroup of the shaders with an `override`: the most that
/// they use, and the fixed size of the blur shader, which a device must permit.
const MAX_WORKGROUP_SIZE: u32 = 1024;
const MIN_WORKGROUP_SIZE: u32 = 256;

/// Side of the square workgroup of the kernel blur.
const TILE_SIZE: u32 = 16;

/// The highlight boost has one invocation for each value, not for each pixel.
const BOOST_ITEMS_PER_PIXEL: u64 = 3;

/// Compiled shaders. The key is the source of the shader.
type Pipelines = HashMap<&'static str, ComputePipeline>;

/// The compiled film shaders for one device.
#[derive(Debug, Default)]
pub(crate) struct FilmPipeline {
    /// The first photo that needs a shader compiles it, so the start of the
    /// application does not become slower. The lock lets only one chain run at a
    /// time, because a large photo can use most of the GPU memory.
    pipelines: Mutex<Pipelines>,
}

impl FilmPipeline {
    /// Runs all steps of `params` and reads the picture back.
    pub(crate) fn run(
        &self,
        device: &Device,
        queue: &Queue,
        scopes: &ErrorScopes,
        params: &FilmChainParams<'_>,
    ) -> Result<ImageBuf, FilmChainError> {
        let limits = device.limits();
        let workgroup_size = workgroup_size(&limits).map_err(FilmChainError::Failed)?;
        check_photo_size(&limits, workgroup_size, params)?;

        let mut pipelines = self.lock();
        let mut laps = Laps::start();
        let result = submit(
            device,
            queue,
            scopes,
            params,
            workgroup_size,
            &mut pipelines,
        )
        .and_then(|readback| {
            laps.lap("record");
            read_back(device, &readback, readback.size()).map_err(FilmChainError::Failed)
        });
        laps.lap("gpu_work_and_readback");
        if result.is_err() {
            // The map can hold a pipeline that did not compile.
            pipelines.clear();
        }
        let (width, height) = (params.image.width, params.image.height);
        tracing::debug!(width, height, "GPU film chain: {laps}");
        Ok(ImageBuf::from_data(width, height, result?))
    }

    fn lock(&self) -> MutexGuard<'_, Pipelines> {
        self.pipelines.lock().unwrap_or_else(|poisoned| {
            self.pipelines.clear_poison();
            let mut pipelines = poisoned.into_inner();
            pipelines.clear();
            pipelines
        })
    }
}

/// Records and submits the chain. Gives the buffer that receives the picture.
fn submit(
    device: &Device,
    queue: &Queue,
    scopes: &ErrorScopes,
    params: &FilmChainParams<'_>,
    workgroup_size: u32,
    pipelines: &mut Pipelines,
) -> Result<Buffer, FilmChainError> {
    let _scopes = scopes.exclusive();
    device.push_error_scope(ErrorFilter::OutOfMemory);
    device.push_error_scope(ErrorFilter::Validation);
    let recorder = Recorder {
        device,
        queue,
        workgroup_size,
        pipelines: RefCell::new(pipelines),
    };
    let readback = recorder.submit_chain(params);
    let validation = pollster::block_on(device.pop_error_scope());
    let memory = pollster::block_on(device.pop_error_scope());
    // A buffer without memory also causes validation errors, so memory is first.
    if let Some(error) = memory {
        return Err(FilmChainError::TooLarge(error.to_string()));
    }
    match validation {
        Some(error) => Err(FilmChainError::Failed(error.to_string())),
        None => Ok(readback),
    }
}

/// Invocations for each workgroup on this device, or the reason why the device
/// cannot run the chain.
fn workgroup_size(limits: &Limits) -> Result<u32, String> {
    let size = MAX_WORKGROUP_SIZE
        .min(limits.max_compute_invocations_per_workgroup)
        .min(limits.max_compute_workgroup_size_x);
    for (name, necessary, available) in [
        (
            "storage buffers for each shader",
            STORAGE_BUFFERS,
            limits.max_storage_buffers_per_shader_stage,
        ),
        ("invocations for each workgroup", MIN_WORKGROUP_SIZE, size),
        (
            "invocations on the second axis of a workgroup",
            TILE_SIZE,
            limits.max_compute_workgroup_size_y,
        ),
    ] {
        if available < necessary {
            return Err(format!(
                "the film simulation needs {necessary} {name}, the GPU has {available}"
            ));
        }
    }
    Ok(size)
}

/// Checks the size of the photo before the upload.
fn check_photo_size(
    limits: &Limits,
    workgroup_size: u32,
    params: &FilmChainParams<'_>,
) -> Result<(), FilmChainError> {
    let pixels = u64::from(params.image.width) * u64::from(params.image.height);
    let items_per_pixel = if params.highlight_boost.is_some() {
        BOOST_ITEMS_PER_PIXEL
    } else {
        1
    };
    let largest = largest_photo(limits, workgroup_size, items_per_pixel);
    if pixels > largest {
        return Err(FilmChainError::TooLarge(format!(
            "the photo has {pixels} pixels, the limit is {largest}"
        )));
    }
    Ok(())
}

/// The most pixels that fit in one buffer and in one dispatch.
fn largest_photo(limits: &Limits, workgroup_size: u32, items_per_pixel: u64) -> u64 {
    let buffer_pixels = largest_buffer(limits) / BYTES_PER_PIXEL;
    let dispatch_items =
        u64::from(limits.max_compute_workgroups_per_dimension) * u64::from(workgroup_size);
    buffer_pixels.min(dispatch_items / items_per_pixel)
}

/// The two images that the passes read and write in turn.
struct ChainImages {
    width: u32,
    height: u32,
    a: Buffer,
    b: Buffer,
}

impl ChainImages {
    fn pixels(&self) -> u32 {
        self.width * self.height
    }
}

/// Makes the buffers and records the passes of one chain. The encoder keeps the
/// buffers until the GPU completes the work.
struct Recorder<'a> {
    device: &'a Device,
    queue: &'a Queue,
    workgroup_size: u32,
    pipelines: RefCell<&'a mut Pipelines>,
}

impl Recorder<'_> {
    fn submit_chain(&self, params: &FilmChainParams<'_>) -> Buffer {
        let image = params.image;
        let size = u64::from(image.width) * u64::from(image.height) * BYTES_PER_PIXEL;
        let images = ChainImages {
            width: image.width,
            height: image.height,
            a: self.image_buffer("film image a", size),
            b: self.image_buffer("film image b", size),
        };
        self.queue
            .write_buffer(&images.a, 0, bytemuck::cast_slice(&image.data));

        let mut encoder = self.device.create_command_encoder(&Default::default());
        self.encode_exposure(&mut encoder, params, &images);
        self.encode_development(&mut encoder, params, &images);
        // A scan of the film reads the film density, which is already in `a`.
        if !params.scan_film {
            self.encode_print_exposure(&mut encoder, &images, params);
            self.encode_density_curves(&mut encoder, &images, &print_curves(params));
        }
        self.encode_scanning(&mut encoder, params, &images);

        let readback = self.buffer(
            "film readback",
            size,
            BufferUsages::MAP_READ | BufferUsages::COPY_DST,
        );
        encoder.copy_buffer_to_buffer(&images.b, 0, &readback, 0, size);
        self.queue.submit([encoder.finish()]);
        readback
    }

    /// Camera: `a` (linear RGB) to `b` (exposure of the film).
    fn encode_exposure(
        &self,
        encoder: &mut CommandEncoder,
        params: &FilmChainParams<'_>,
        images: &ChainImages,
    ) {
        self.encode_hanatos(encoder, images, &params.front);
        if let Some(boost) = &params.highlight_boost {
            self.encode_highlight_boost(encoder, boost, images);
        }
        self.encode_lens_blur(encoder, images, params.camera_lens_blur_px);
        if let Some(halation) = &params.halation {
            self.encode_halation(encoder, halation, images);
        }
    }

    /// Development: `b` (exposure of the film) to `a` (density of the film).
    fn encode_development(
        &self,
        encoder: &mut CommandEncoder,
        params: &FilmChainParams<'_>,
        images: &ChainImages,
    ) {
        self.encode_log10(encoder, images);
        self.encode_density_curves(encoder, images, &film_curves(params));
        if let Some(couplers) = &params.dir_couplers {
            self.encode_couplers(encoder, couplers, images);
        }
        if let Some(grain) = &params.grain {
            self.encode_grain(encoder, grain, images);
        }
    }

    /// Scanner: `a` (density) to `b` (final RGB).
    fn encode_scanning(
        &self,
        encoder: &mut CommandEncoder,
        params: &FilmChainParams<'_>,
        images: &ChainImages,
    ) {
        self.encode_scan(encoder, images, params, &scanned_medium(params));
        if let Some(glare) = &params.glare {
            self.encode_glare(encoder, glare, images);
        }
        if let Some(gamut) = &params.gamut {
            self.encode_gamut_compression(encoder, gamut, images);
        }
        self.encode_lens_blur(encoder, images, params.scanner_lens_blur_px);
        if let Some(unsharp) = &params.unsharp {
            let blurred = self.image_buffer("film unsharp", images.b.size());
            let buffers = MixtureBuffers {
                source: &images.b,
                scratch: &images.a,
                blurred: &blurred,
            };
            self.encode_blur(encoder, images, buffers, unsharp.sigma_px);
            // sharpened = original + amount * (original - blurred)
            let sharpen = Blend {
                keep: [1.0 + unsharp.amount; 3],
                gain: [-unsharp.amount; 3],
            };
            self.encode_blend(encoder, images.pixels(), &blurred, &images.b, &sharpen);
        }
        self.encode_post_scan(encoder, images, params.output_cctf_encoding);
    }

    /// Lens blur of `b` in place. `a` is free at both positions in the chain.
    fn encode_lens_blur(
        &self,
        encoder: &mut CommandEncoder,
        images: &ChainImages,
        sigma_px: Option<f32>,
    ) {
        if let Some(sigma_px) = sigma_px {
            let buffers = MixtureBuffers::in_place(&images.b, &images.a);
            self.encode_blur(encoder, images, buffers, sigma_px);
        }
    }

    fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Buffer {
        self.device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    /// A buffer that a shader can write.
    fn image_buffer(&self, label: &str, size: u64) -> Buffer {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC;
        self.buffer(label, size, usage)
    }

    /// A new buffer with `contents`. `create_buffer_init` of wgpu maps the buffer,
    /// and that panics if there is no memory for it.
    fn filled_buffer(&self, label: &str, contents: &[u8], usage: BufferUsages) -> Buffer {
        let buffer = self.buffer(label, contents.len() as u64, usage | BufferUsages::COPY_DST);
        self.queue.write_buffer(&buffer, 0, contents);
        buffer
    }

    fn storage_buffer(&self, label: &str, data: &[f32]) -> Buffer {
        self.filled_buffer(label, bytemuck::cast_slice(data), BufferUsages::STORAGE)
    }

    /// Workgroups of the shaders that have one invocation for each item.
    fn item_workgroups(&self, items: u32) -> (u32, u32) {
        (items.div_ceil(self.workgroup_size), 1)
    }
}

#[cfg(test)]
mod tests {
    use inverso_film_engine::data_source::EmbeddedSource;
    use inverso_film_engine::film_chain::FilmChain;
    use inverso_film_engine::params::RuntimeParams;
    use inverso_film_engine::pipeline::Pipeline;
    use inverso_film_engine::profile::load_profile_from;

    use super::*;
    use crate::GpuContext;
    use crate::pixels::compute_pipeline;
    use crate::test_utils::usable_gpu;

    /// A film pipeline of its own, so a test can change its shaders.
    struct TestChain {
        gpu: GpuContext,
        film: FilmPipeline,
    }

    impl FilmChain for TestChain {
        fn run(&self, params: &FilmChainParams<'_>) -> Result<ImageBuf, FilmChainError> {
            let (device, queue) = (self.gpu.device(), self.gpu.queue());
            self.film
                .run(device, queue, &ErrorScopes::default(), params)
        }
    }

    #[test]
    fn a_gpu_error_gives_no_picture_and_the_next_photo_is_correct() {
        let Some(gpu) = usable_gpu() else { return };
        let chain = TestChain {
            gpu,
            film: FilmPipeline::default(),
        };
        let film = load_profile_from(&EmbeddedSource, "kodak_portra_400").unwrap();
        let paper = load_profile_from(&EmbeddedSource, "kodak_portra_endura").unwrap();
        let pipeline =
            Pipeline::new_with_source(film, paper, RuntimeParams::default(), &EmbeddedSource)
                .unwrap();
        let photo = ImageBuf::from_data(40, 30, vec![0.184; 40 * 30 * 3]);
        let expected = pipeline.process_with(&photo, &chain).unwrap();

        // This shader does not have the bindings of the scan.
        let wrong = compute_pipeline(chain.gpu.device(), "wrong", crate::shaders::SELF_TEST);
        chain.film.lock().insert(crate::shaders::film::SCAN, wrong);
        let failed = pipeline.process_with(&photo, &chain);
        let next = pipeline.process_with(&photo, &chain).unwrap();

        assert!(matches!(failed, Err(FilmChainError::Failed(_))));
        assert_eq!(next.data, expected.data);
    }

    #[test]
    fn a_device_with_few_storage_buffers_cannot_run_the_chain() {
        let limits = Limits {
            max_storage_buffers_per_shader_stage: 4,
            ..Limits::default()
        };

        assert!(workgroup_size(&limits).unwrap_err().contains("8 storage"));
        assert_eq!(workgroup_size(&Limits::default()), Ok(256));
    }

    #[test]
    fn the_largest_photo_fits_in_one_buffer_and_one_dispatch() {
        let limits = Limits {
            max_buffer_size: 100 * BYTES_PER_PIXEL,
            ..Limits::default()
        };
        let few_workgroups = Limits {
            max_compute_workgroups_per_dimension: 3,
            ..Limits::default()
        };

        assert_eq!(largest_photo(&limits, 256, 1), 100);
        assert_eq!(largest_photo(&few_workgroups, 256, 1), 768);
        assert_eq!(largest_photo(&few_workgroups, 256, 3), 256);
    }
}
