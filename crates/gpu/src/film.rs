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

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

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
use crate::readback::{read_back_bytes, wait_for_gpu};

type Result<T = (), E = FilmChainError> = std::result::Result<T, E>;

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

/// The most pixels that one submission processes. The slowest pass needs less than
/// 0.1 s for them on a GTX 1650 Max-Q, so a GPU that is 20 times slower stays below
/// the time limit of the driver on Windows, about 2 s.
const PIXELS_PER_PART: u32 = 8_000_000;

/// Compiled shaders. The key is the source of the shader.
type Pipelines = HashMap<&'static str, ComputePipeline>;

/// The compiled film shaders for one device.
#[derive(Debug)]
pub(crate) struct FilmPipeline {
    /// The first photo that needs a shader compiles it, so the start of the
    /// application does not become slower. The lock lets only one chain run at a
    /// time, because a large photo can use most of the GPU memory.
    pipelines: Mutex<Pipelines>,
    pixels_per_part: u32,
}

impl Default for FilmPipeline {
    fn default() -> Self {
        Self {
            pipelines: Mutex::default(),
            pixels_per_part: PIXELS_PER_PART,
        }
    }
}

impl FilmPipeline {
    /// Runs all steps of `params` and reads the picture back. It stops between two
    /// submissions if `cancel` is set.
    pub(crate) fn run(
        &self,
        device: &Device,
        queue: &Queue,
        scopes: &ErrorScopes,
        params: &FilmChainParams<'_>,
        cancel: &AtomicBool,
    ) -> Result<ImageBuf> {
        let limits = device.limits();
        let workgroup_size = workgroup_size(&limits).map_err(FilmChainError::Failed)?;
        let (width, height) = (params.image.width, params.image.height);
        check_photo_size(&limits, u64::from(width) * u64::from(height))?;

        let mut pipelines = self.lock();
        let start = Instant::now();
        let runner = ChainRunner {
            device,
            queue,
            scopes,
            cancel,
            workgroup_size,
            pixels_per_part: self.pixels_per_part,
            parts: (width * height).div_ceil(self.pixels_per_part),
            pipelines: RefCell::new(&mut pipelines),
            longest_part: Cell::default(),
        };
        let result = runner.run_chain(params);
        tracing::debug!(
            width,
            height,
            total = ?start.elapsed(),
            longest_part = ?runner.longest_part.get(),
            "GPU film chain"
        );
        if matches!(
            result,
            Err(FilmChainError::Failed(_) | FilmChainError::TooLarge(_))
        ) {
            // The map can hold a pipeline that did not compile.
            pipelines.clear();
        }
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
fn check_photo_size(limits: &Limits, pixels: u64) -> Result {
    let largest = largest_buffer(limits) / BYTES_PER_PIXEL;
    if pixels > largest {
        return Err(FilmChainError::TooLarge(format!(
            "the photo has {pixels} pixels, the limit is {largest}"
        )));
    }
    Ok(())
}

/// The two images that the passes read and write in turn.
struct ChainImages {
    width: u32,
    height: u32,
    a: Buffer,
    b: Buffer,
    /// For the intermediate results of a step. At the start of a step, it has the
    /// values of an earlier step.
    extra: Buffer,
}

impl ChainImages {
    fn pixels(&self) -> u32 {
        self.width * self.height
    }
}

/// Runs the passes of one chain. It waits for the end of each submission before the
/// next one, so that the GPU can draw the window between them, and a slow GPU does
/// not reach the time limit of the driver.
struct ChainRunner<'a> {
    device: &'a Device,
    queue: &'a Queue,
    scopes: &'a ErrorScopes,
    cancel: &'a AtomicBool,
    workgroup_size: u32,
    pixels_per_part: u32,
    /// Submissions for each pass.
    parts: u32,
    pipelines: RefCell<&'a mut Pipelines>,
    /// Time of the longest submission, for the debug log.
    longest_part: Cell<Duration>,
}

impl ChainRunner<'_> {
    /// Runs all steps and returns the values of the picture.
    fn run_chain(&self, params: &FilmChainParams<'_>) -> Result<Vec<f32>> {
        let image = params.image;
        let size = u64::from(image.width) * u64::from(image.height) * BYTES_PER_PIXEL;
        let images = ChainImages {
            width: image.width,
            height: image.height,
            a: self.image_buffer("film image a", size)?,
            b: self.image_buffer("film image b", size)?,
            extra: self.image_buffer("film extra image", size)?,
        };
        self.upload(&image.data, &images.a)?;
        self.run_exposure(params, &images)?;
        self.run_development(params, &images)?;
        // A scan of the film reads the film density, which is already in `a`.
        if !params.scan_film {
            self.run_print_exposure(&images, params)?;
            self.run_density_curves(&images, &print_curves(params))?;
        }
        self.run_scanning(params, &images)?;
        self.download(&images.b)
    }

    /// Divides `size` bytes of an image into the offset and the size of the part for
    /// each submission.
    fn byte_parts(&self, size: u64) -> impl Iterator<Item = (u64, u64)> + use<> {
        let part_size = u64::from(self.pixels_per_part) * BYTES_PER_PIXEL;
        (0..size)
            .step_by(part_size as usize)
            .map(move |offset| (offset, part_size.min(size - offset)))
    }

    fn upload(&self, values: &[f32], image: &Buffer) -> Result {
        let bytes: &[u8] = bytemuck::cast_slice(values);
        for (offset, size) in self.byte_parts(image.size()) {
            let part = &bytes[offset as usize..(offset + size) as usize];
            // The queue copies the data at the start of the next submission.
            self.run_part(|_| self.queue.write_buffer(image, offset, part))?;
        }
        Ok(())
    }

    fn download(&self, image: &Buffer) -> Result<Vec<f32>> {
        let mut values = Vec::with_capacity(image.size() as usize / size_of::<f32>());
        for (offset, size) in self.byte_parts(image.size()) {
            let usage = BufferUsages::MAP_READ | BufferUsages::COPY_DST;
            let readback = self.buffer("film readback", size, usage)?;
            self.run_part(|encoder| {
                encoder.copy_buffer_to_buffer(image, offset, &readback, 0, size);
            })?;
            read_back_bytes(self.device, &readback, size, |bytes| {
                values.extend_from_slice(bytemuck::cast_slice(bytes));
            })
            .map_err(FilmChainError::Failed)?;
        }
        Ok(values)
    }

    /// Submits the work that `record` records, and waits for its end. It does not
    /// start if a cancel is set.
    fn run_part(&self, record: impl FnOnce(&mut CommandEncoder)) -> Result {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(FilmChainError::Cancelled);
        }
        let start = Instant::now();
        self.checked(|| {
            let mut encoder = self.device.create_command_encoder(&Default::default());
            record(&mut encoder);
            self.queue.submit([encoder.finish()]);
        })?;
        wait_for_gpu(self.device).map_err(FilmChainError::Failed)?;
        let longest = self.longest_part.get().max(start.elapsed());
        self.longest_part.set(longest);
        Ok(())
    }

    /// Returns the result of `work`, or the error of a GPU operation in it. `work`
    /// must not call this function, because it would wait for ever.
    fn checked<T>(&self, work: impl FnOnce() -> T) -> Result<T> {
        let _scopes = self.scopes.exclusive();
        self.device.push_error_scope(ErrorFilter::OutOfMemory);
        self.device.push_error_scope(ErrorFilter::Validation);
        let result = work();
        let validation = pollster::block_on(self.device.pop_error_scope());
        let memory = pollster::block_on(self.device.pop_error_scope());
        // A buffer without memory also causes validation errors, so memory is first.
        if let Some(error) = memory {
            return Err(FilmChainError::TooLarge(error.to_string()));
        }
        match validation {
            Some(error) => Err(FilmChainError::Failed(error.to_string())),
            None => Ok(result),
        }
    }

    /// Camera: `a` (linear RGB) to `b` (exposure of the film).
    fn run_exposure(&self, params: &FilmChainParams<'_>, images: &ChainImages) -> Result {
        self.run_hanatos(images, &params.front)?;
        if let Some(boost) = &params.highlight_boost {
            self.run_highlight_boost(boost, images)?;
        }
        self.run_lens_blur(images, params.camera_lens_blur_px)?;
        if let Some(halation) = &params.halation {
            self.run_halation(halation, images)?;
        }
        Ok(())
    }

    /// Development: `b` (exposure of the film) to `a` (density of the film).
    fn run_development(&self, params: &FilmChainParams<'_>, images: &ChainImages) -> Result {
        self.run_log10(images)?;
        self.run_density_curves(images, &film_curves(params))?;
        if let Some(couplers) = &params.dir_couplers {
            self.run_couplers(couplers, images)?;
        }
        if let Some(grain) = &params.grain {
            self.run_grain(grain, images)?;
        }
        Ok(())
    }

    /// Scanner: `a` (density) to `b` (final RGB).
    fn run_scanning(&self, params: &FilmChainParams<'_>, images: &ChainImages) -> Result {
        self.run_scan(images, params, &scanned_medium(params))?;
        if let Some(glare) = &params.glare {
            self.run_glare(glare, images)?;
        }
        if let Some(gamut) = &params.gamut {
            self.run_gamut_compression(gamut, images)?;
        }
        self.run_lens_blur(images, params.scanner_lens_blur_px)?;
        if let Some(unsharp) = &params.unsharp {
            let buffers = MixtureBuffers {
                source: &images.b,
                scratch: &images.a,
                blurred: &images.extra,
            };
            self.run_blur(images, buffers, unsharp.sigma_px)?;
            // sharpened = original + amount * (original - blurred)
            let sharpen = Blend {
                keep: [1.0 + unsharp.amount; 3],
                gain: [-unsharp.amount; 3],
            };
            self.run_blend(images.pixels(), &images.extra, &images.b, &sharpen)?;
        }
        self.run_post_scan(images, params.output_cctf_encoding)
    }

    /// Lens blur of `b` in place. `a` is free at both positions in the chain.
    fn run_lens_blur(&self, images: &ChainImages, sigma_px: Option<f32>) -> Result {
        if let Some(sigma_px) = sigma_px {
            let buffers = MixtureBuffers::in_place(&images.b, &images.a);
            self.run_blur(images, buffers, sigma_px)?;
        }
        Ok(())
    }

    fn buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Result<Buffer> {
        self.checked(|| self.new_buffer(label, size, usage))
    }

    /// A buffer that a shader can write. wgpu clears a new buffer in the first
    /// submission that uses it. For a large image in the main memory, this takes too
    /// long, so this function clears it in parts.
    fn image_buffer(&self, label: &str, size: u64) -> Result<Buffer> {
        let usage = BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC;
        let image = self.buffer(label, size, usage)?;
        for (offset, size) in self.byte_parts(size) {
            self.run_part(|encoder| encoder.clear_buffer(&image, offset, Some(size)))?;
        }
        Ok(image)
    }

    fn storage_buffer(&self, label: &str, data: &[f32]) -> Result<Buffer> {
        self.filled_buffer(label, bytemuck::cast_slice(data), BufferUsages::STORAGE)
    }

    fn filled_buffer(&self, label: &str, contents: &[u8], usage: BufferUsages) -> Result<Buffer> {
        self.checked(|| self.new_filled_buffer(label, contents, usage))
    }

    /// A new buffer with `contents`, without an error check. `create_buffer_init` of
    /// wgpu maps the buffer, and that panics if there is no memory for it.
    fn new_filled_buffer(&self, label: &str, contents: &[u8], usage: BufferUsages) -> Buffer {
        let size = contents.len() as u64;
        let buffer = self.new_buffer(label, size, usage | BufferUsages::COPY_DST);
        self.queue.write_buffer(&buffer, 0, contents);
        buffer
    }

    fn new_buffer(&self, label: &str, size: u64, usage: BufferUsages) -> Buffer {
        self.device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    /// Workgroups of the shaders that have one invocation for each item.
    fn item_workgroups(&self, items: u32) -> (u32, u32) {
        (items.div_ceil(self.workgroup_size), 1)
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use inverso_film_engine::data_source::EmbeddedSource;
    use inverso_film_engine::film_chain::FilmChain;
    use inverso_film_engine::params::RuntimeParams;
    use inverso_film_engine::pipeline::Pipeline;
    use inverso_film_engine::profile::load_profile_from;

    use super::*;
    use crate::GpuContext;
    use crate::pixels::compute_pipeline;
    use crate::test_utils::usable_gpu;

    static NO_CANCEL: AtomicBool = AtomicBool::new(false);

    /// A film pipeline of its own, so a test can change its shaders and the size of
    /// its submissions.
    struct TestChain {
        gpu: GpuContext,
        film: FilmPipeline,
    }

    impl TestChain {
        fn new(gpu: GpuContext, pixels_per_part: u32) -> Self {
            let film = FilmPipeline {
                pixels_per_part,
                ..FilmPipeline::default()
            };
            Self { gpu, film }
        }
    }

    impl FilmChain for TestChain {
        fn run(&self, params: &FilmChainParams<'_>, cancel: &AtomicBool) -> Result<ImageBuf> {
            let (device, queue) = (self.gpu.device(), self.gpu.queue());
            let scopes = ErrorScopes::default();
            self.film.run(device, queue, &scopes, params, cancel)
        }
    }

    /// A print with all steps of the chain.
    fn pipeline() -> Pipeline {
        let film = load_profile_from(&EmbeddedSource, "kodak_portra_400").unwrap();
        let paper = load_profile_from(&EmbeddedSource, "kodak_portra_endura").unwrap();
        let mut params = RuntimeParams::default();
        params.film_render.halation.boost_ev = 1.0;
        params.film_render.halation.protect_ev = 1.0;
        params.camera.lens_blur_um = 5.0;
        params.scanner.lens_blur = 3.5;
        Pipeline::new_with_source(film, paper, params, &EmbeddedSource).unwrap()
    }

    /// A photo with a different value in each pixel.
    fn photo(width: u32, height: u32) -> ImageBuf {
        let values = width * height * 3;
        let data = (0..values).map(|index| (index % 1009 * 7919 % 1009) as f32 / 1009.0);
        ImageBuf::from_data(width, height, data.collect())
    }

    #[test]
    fn a_gpu_error_gives_no_picture_and_the_next_photo_is_correct() {
        let Some(gpu) = usable_gpu() else { return };
        let chain = TestChain::new(gpu, PIXELS_PER_PART);
        let pipeline = pipeline();
        let photo = photo(40, 30);
        let expected = pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap();

        // This shader does not have the bindings of the scan.
        let wrong = compute_pipeline(chain.gpu.device(), "wrong", crate::shaders::SELF_TEST);
        chain.film.lock().insert(crate::shaders::film::SCAN, wrong);
        let failed = pipeline.process_with(&photo, &chain, &NO_CANCEL);
        let next = pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap();

        assert!(matches!(failed, Err(FilmChainError::Failed(_))));
        assert_eq!(next.data, expected.data);
    }

    #[test]
    fn the_picture_does_not_depend_on_the_size_of_the_parts() {
        let Some(gpu) = usable_gpu() else { return };
        let pipeline = pipeline();
        // Wide and high photos, because a blur divides both axes.
        for (width, height) in [(301, 97), (97, 301)] {
            let photo = photo(width, height);
            let print = |pixels_per_part| {
                let chain = TestChain::new(gpu.clone(), pixels_per_part);
                pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap()
            };
            let whole = print(PIXELS_PER_PART);
            for pixels_per_part in [10_000, 1_999] {
                assert!(
                    print(pixels_per_part).data == whole.data,
                    "{width} × {height} pixels in parts of {pixels_per_part}"
                );
            }
        }
    }

    #[test]
    fn a_cancel_stops_the_chain_and_the_next_photo_is_correct() {
        let Some(gpu) = usable_gpu() else { return };
        let pipeline = pipeline();
        // Many small parts, so the cancel comes in the middle of the chain.
        let chain = TestChain::new(gpu, 1_000);
        let photo = photo(600, 400);
        pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap();
        let start = Instant::now();
        let expected = pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap();
        let full_time = start.elapsed();

        let cancel = AtomicBool::new(false);
        let start = Instant::now();
        let cancelled = thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(full_time / 4);
                cancel.store(true, Ordering::Relaxed);
            });
            pipeline.process_with(&photo, &chain, &cancel)
        });
        let cancelled_time = start.elapsed();
        let next = pipeline.process_with(&photo, &chain, &NO_CANCEL).unwrap();

        assert_eq!(cancelled.unwrap_err(), FilmChainError::Cancelled);
        assert!(
            cancelled_time < full_time * 3 / 4,
            "{cancelled_time:?} of {full_time:?}"
        );
        assert!(next.data == expected.data);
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
    fn a_photo_must_fit_in_one_buffer() {
        let limits = Limits {
            max_buffer_size: 100 * BYTES_PER_PIXEL,
            ..Limits::default()
        };

        assert_eq!(check_photo_size(&limits, 100), Ok(()));
        let too_large = check_photo_size(&limits, 101);
        assert!(matches!(too_large, Err(FilmChainError::TooLarge(_))));
    }
}
