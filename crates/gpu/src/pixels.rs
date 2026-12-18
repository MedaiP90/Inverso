//! The per-pixel steps of one frame on the GPU, in one dispatch chain: the
//! data stays on the GPU from the upload of the scan to the read-back of
//! the result. The parameters come from the same `core` types as on the CPU.

use std::sync::Mutex;

use bytemuck::{Pod, Zeroable};
use inverso_core::{
    CHANNELS, CropGeometry, EndPoints, FilmBase, LinearImage, MIN_FLAT_DIVISOR, MIN_TRANSMISSION,
    OutputColorSpace, OutputTransform, ToneLut, slide_levels,
};
use wgpu::{Buffer, BufferUsages, CommandEncoder, ComputePipeline, Device, ErrorFilter, Queue};

use crate::context::GpuError;
use crate::readback::read_back;
use crate::shaders;
use crate::timing::{Laps, PassTimer};

/// Side of the square workgroup of the image shaders.
const WORKGROUP_SIDE: u32 = 16;

/// Values of `mode` in the conversion shader.
const MODE_COLOR: u32 = 0;
const MODE_GRAY: u32 = 1;
const MODE_SLIDE: u32 = 2;

/// Bytes of one `f32` image value.
const VALUE_BYTES: u64 = size_of::<f32>() as u64;

/// One frame for [`PixelPipeline::run`]. The steps run in the order of the
/// fields; a step that is `None` does not run.
pub struct FrameJob<'a> {
    /// Linear camera RGB.
    pub image: FrameImage<'a>,
    /// The flat-field map for `image`; see `FlatField::map_for`.
    pub flat_field: Option<&'a LinearImage>,
    /// The rotated crop of the image after the flat field.
    pub crop: Option<CropGeometry>,
    /// The conversion to the final image.
    pub conversion: Option<Conversion<'a>>,
}

/// The input image of a [`FrameJob`].
#[derive(Clone, Copy, Debug)]
pub enum FrameImage<'a> {
    /// An image on the CPU, uploaded for the job.
    Cpu(&'a LinearImage),
    /// An image that stays on the GPU (see [`PixelPipeline::upload`]). The
    /// job works on a copy, so the image does not change.
    Gpu(&'a GpuImage),
}

impl FrameImage<'_> {
    fn size(&self) -> (usize, usize) {
        match self {
            Self::Cpu(image) => (image.width(), image.height()),
            Self::Gpu(image) => (image.width, image.height),
        }
    }
}

/// A linear RGB image in GPU memory. The memory is freed when the value
/// is dropped.
#[derive(Debug)]
pub struct GpuImage {
    buffer: Buffer,
    width: usize,
    height: usize,
}

/// The conversion of a cropped scan to the final image (encoded output
/// values in 0.0–1.0), with the same values as the CPU conversion.
pub struct Conversion<'a> {
    pub inversion: Inversion,
    /// Density end points of a negative, or `log10` black and white points
    /// of a slide.
    pub end_points: EndPoints,
    pub transform: OutputTransform,
    pub curve: &'a ToneLut,
}

/// The first step of the conversion, which gives the values between the
/// end points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Inversion {
    /// Density of each camera channel with the film base.
    Color { film_base: FilmBase },
    /// Density of one gray value: the camera channels times `weights`
    /// (see `BwSource::weights`).
    Gray {
        film_base: FilmBase,
        weights: [f32; CHANNELS],
    },
    /// Linear levels of a slide, after the exposure `gain`.
    Slide { gain: f32 },
}

/// The compiled image shaders for one device, and the buffers of the
/// last frame.
#[derive(Debug)]
pub struct PixelPipeline {
    flat_field: ComputePipeline,
    crop: ComputePipeline,
    convert: ComputePipeline,
    /// One frame at a time: a frame needs some hundred MB of GPU memory, and
    /// the parallel frames of an export would run out of it. Each frame uses
    /// the buffers of the frame before.
    frame: Mutex<FrameBuffers>,
    /// GPU time of each pass, for the debug log.
    timer: Option<PassTimer>,
}

impl PixelPipeline {
    /// Compiles the image shaders on `device`.
    ///
    /// # Errors
    ///
    /// Returns an error if the device refuses a shader.
    pub fn new(device: &Device, queue: &Queue) -> Result<Self, GpuError> {
        device.push_error_scope(ErrorFilter::Validation);
        let pipeline = Self {
            flat_field: compute_pipeline(device, "flat field", shaders::FLAT_FIELD),
            crop: compute_pipeline(device, "crop", shaders::CROP_ROTATE),
            convert: compute_pipeline(device, "convert", shaders::CONVERT),
            frame: Mutex::new(FrameBuffers::new()),
            timer: PassTimer::new(device, queue),
        };
        match pollster::block_on(device.pop_error_scope()) {
            Some(error) => Err(GpuError::Job(error.to_string())),
            None => Ok(pipeline),
        }
    }

    /// Runs the steps of `job` and reads the result back.
    ///
    /// # Errors
    ///
    /// Returns an error if the frame is too large for the device, if the
    /// device runs out of memory, or if a GPU operation fails.
    pub fn run(
        &self,
        device: &Device,
        queue: &Queue,
        job: &FrameJob,
    ) -> Result<LinearImage, GpuError> {
        check_buffer_size(device, job)?;
        let mut buffers = self.frame.lock().unwrap_or_else(|poisoned| {
            self.frame.clear_poison();
            poisoned.into_inner()
        });
        let result = self.run_with(device, queue, job, &mut buffers);
        if result.is_err() {
            // A failed frame can leave a buffer mapped or half written.
            *buffers = FrameBuffers::new();
        }
        result
    }

    /// Copies `image` to a new GPU buffer that stays until the result is
    /// dropped, so the next jobs on this image need no upload.
    ///
    /// # Errors
    ///
    /// Returns an error if the image is too large for one buffer or if the
    /// device runs out of memory.
    pub fn upload(
        &self,
        device: &Device,
        queue: &Queue,
        image: &LinearImage,
    ) -> Result<GpuImage, GpuError> {
        let (width, height) = (image.width(), image.height());
        let size = image_bytes(width, height);
        check_size(device, size)?;
        device.push_error_scope(ErrorFilter::OutOfMemory);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kept image"),
            size,
            usage: BufferUsages::COPY_SRC.union(BufferUsages::COPY_DST),
            mapped_at_creation: false,
        });
        queue.write_buffer(&buffer, 0, bytemuck::cast_slice(image.data()));
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            return Err(GpuError::Job(error.to_string()));
        }
        Ok(GpuImage {
            buffer,
            width,
            height,
        })
    }

    fn run_with(
        &self,
        device: &Device,
        queue: &Queue,
        job: &FrameJob,
        buffers: &mut FrameBuffers,
    ) -> Result<LinearImage, GpuError> {
        let mut laps = Laps::start();
        let timer = self
            .timer
            .as_ref()
            .filter(|_| tracing::enabled!(tracing::Level::DEBUG));
        device.push_error_scope(ErrorFilter::OutOfMemory);
        device.push_error_scope(ErrorFilter::Validation);
        let mut passes = Vec::new();
        let result = self.submit(device, queue, job, buffers, timer, &mut passes, &mut laps);
        let validation = pollster::block_on(device.pop_error_scope());
        let memory = pollster::block_on(device.pop_error_scope());
        if let Some(error) = validation.or(memory) {
            return Err(GpuError::Job(error.to_string()));
        }
        let (width, height) = result?;
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|error| GpuError::Job(error.to_string()))?;
        laps.lap("gpu_work");
        let readback = buffers.readback.reserve(device, image_bytes(width, height));
        let data =
            read_back(device, readback, image_bytes(width, height)).map_err(GpuError::Job)?;
        laps.lap("readback");
        let image = LinearImage::try_new(width, height, data)
            .map_err(|error| GpuError::Job(error.to_string()))?;
        if let Some(timer) = timer {
            log_pass_times(device, timer, &passes, &mut laps);
        }
        tracing::debug!(width, height, "GPU frame: {laps}");
        Ok(image)
    }

    /// Records and submits the passes of `job`, and the copy of the result
    /// to the read-back buffer. Gives the size of the result.
    #[allow(clippy::too_many_arguments)]
    fn submit(
        &self,
        device: &Device,
        queue: &Queue,
        job: &FrameJob,
        buffers: &mut FrameBuffers,
        timer: Option<&PassTimer>,
        passes: &mut Vec<&'static str>,
        laps: &mut Laps,
    ) -> Result<(usize, usize), GpuError> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let (mut width, mut height) = job.image.size();
        let scan = match job.image {
            FrameImage::Cpu(image) => {
                buffers
                    .scan
                    .write(device, queue, bytemuck::cast_slice(image.data()))
            }
            FrameImage::Gpu(image) => {
                let size = image_bytes(width, height);
                let scan = buffers.scan.reserve(device, size);
                // The passes change their input in place, so they get a copy.
                encoder.copy_buffer_to_buffer(&image.buffer, 0, scan, 0, size);
                scan
            }
        };
        laps.lap("upload_scan");

        if let Some(map) = job.flat_field {
            let params = FlatFieldParams {
                width: dimension(width)?,
                height: dimension(height)?,
                map_width: dimension(map.width())?,
                map_height: dimension(map.height())?,
                scale_x: map.width() as f32 / width as f32,
                scale_y: map.height() as f32 / height as f32,
                min_divisor: MIN_FLAT_DIVISOR,
                padding: 0.0,
            };
            let map = buffers
                .flat_field
                .write(device, queue, bytemuck::cast_slice(map.data()));
            let uniform =
                buffers
                    .flat_field_params
                    .write(device, queue, bytemuck::bytes_of(&params));
            let writes = timer.map(|timer| timer.writes(passes.len()));
            passes.push("flat_field");
            dispatch(
                device,
                &mut encoder,
                (&self.flat_field, writes),
                &[scan, map, uniform],
                &params.size(),
            );
        }

        let current = match job.crop {
            Some(crop) => {
                let params = CropParams {
                    source_width: dimension(width)?,
                    source_height: dimension(height)?,
                    width: dimension(crop.width)?,
                    height: dimension(crop.height)?,
                    center_x: crop.center_x,
                    center_y: crop.center_y,
                    sin: crop.sin,
                    cos: crop.cos,
                };
                let output = buffers
                    .crop
                    .reserve(device, image_bytes(crop.width, crop.height));
                let uniform = buffers
                    .crop_params
                    .write(device, queue, bytemuck::bytes_of(&params));
                let writes = timer.map(|timer| timer.writes(passes.len()));
                passes.push("crop");
                dispatch(
                    device,
                    &mut encoder,
                    (&self.crop, writes),
                    &[scan, output, uniform],
                    &params.size(),
                );
                (width, height) = (crop.width, crop.height);
                output
            }
            None => scan,
        };

        if let Some(conversion) = &job.conversion {
            let params = ConversionParams::new(conversion, dimension(width)?, dimension(height)?);
            let curve = buffers.curve.write(
                device,
                queue,
                bytemuck::cast_slice(conversion.curve.table()),
            );
            let uniform =
                buffers
                    .conversion_params
                    .write(device, queue, bytemuck::bytes_of(&params));
            let writes = timer.map(|timer| timer.writes(passes.len()));
            passes.push("convert");
            dispatch(
                device,
                &mut encoder,
                (&self.convert, writes),
                &[current, curve, uniform],
                &params.size(),
            );
        }

        let size = image_bytes(width, height);
        let readback = buffers.readback.reserve(device, size);
        encoder.copy_buffer_to_buffer(current, 0, readback, 0, size);
        if let Some(timer) = timer {
            timer.resolve(&mut encoder, passes.len());
        }
        laps.lap("record");
        queue.submit([encoder.finish()]);
        laps.lap("submit");
        Ok((width, height))
    }
}

/// The GPU buffers of one frame, kept for the next frame.
#[derive(Debug)]
struct FrameBuffers {
    scan: ReusedBuffer,
    flat_field: ReusedBuffer,
    crop: ReusedBuffer,
    curve: ReusedBuffer,
    readback: ReusedBuffer,
    flat_field_params: ReusedBuffer,
    crop_params: ReusedBuffer,
    conversion_params: ReusedBuffer,
}

impl FrameBuffers {
    const fn new() -> Self {
        let input = BufferUsages::STORAGE.union(BufferUsages::COPY_DST);
        let params = BufferUsages::UNIFORM.union(BufferUsages::COPY_DST);
        Self {
            // Without a crop, the result is copied from the scan buffer.
            scan: ReusedBuffer::new("scan", input.union(BufferUsages::COPY_SRC)),
            flat_field: ReusedBuffer::new("flat field", input),
            crop: ReusedBuffer::new("crop", BufferUsages::STORAGE.union(BufferUsages::COPY_SRC)),
            curve: ReusedBuffer::new("tone curve", input),
            readback: ReusedBuffer::new(
                "readback",
                BufferUsages::MAP_READ.union(BufferUsages::COPY_DST),
            ),
            flat_field_params: ReusedBuffer::new("flat field parameters", params),
            crop_params: ReusedBuffer::new("crop parameters", params),
            conversion_params: ReusedBuffer::new("conversion parameters", params),
        }
    }
}

/// A GPU buffer that stays from frame to frame. It is replaced with a larger
/// buffer only when a frame needs more space, so most frames allocate and
/// clear no GPU memory.
#[derive(Debug)]
struct ReusedBuffer {
    label: &'static str,
    usage: BufferUsages,
    buffer: Option<Buffer>,
}

impl ReusedBuffer {
    const fn new(label: &'static str, usage: BufferUsages) -> Self {
        Self {
            label,
            usage,
            buffer: None,
        }
    }

    /// Gives a buffer of at least `size` bytes.
    fn reserve(&mut self, device: &Device, size: u64) -> &Buffer {
        if must_grow(self.buffer.as_ref().map(Buffer::size), size) {
            // Free the old buffer before the larger one takes memory.
            self.buffer = None;
        }
        self.buffer.get_or_insert_with(|| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(self.label),
                size,
                usage: self.usage,
                mapped_at_creation: false,
            })
        })
    }

    /// Writes `data` to the start of the buffer, which grows if necessary.
    /// The copy runs on the GPU before the next submitted commands.
    fn write(&mut self, device: &Device, queue: &Queue, data: &[u8]) -> &Buffer {
        let buffer = self.reserve(device, data.len() as u64);
        queue.write_buffer(buffer, 0, data);
        buffer
    }
}

/// Returns `true` if a buffer of `capacity` bytes (`None`: no buffer yet)
/// cannot hold `size` bytes.
fn must_grow(capacity: Option<u64>, size: u64) -> bool {
    capacity.is_none_or(|capacity| capacity < size)
}

/// Parameters of `flat_field.wgsl`, in the layout of the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FlatFieldParams {
    width: u32,
    height: u32,
    map_width: u32,
    map_height: u32,
    scale_x: f32,
    scale_y: f32,
    min_divisor: f32,
    padding: f32,
}

impl FlatFieldParams {
    fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
}

/// Parameters of `crop_rotate.wgsl`, in the layout of the shader.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CropParams {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    center_x: f32,
    center_y: f32,
    sin: f32,
    cos: f32,
}

impl CropParams {
    fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
}

/// Parameters of `convert.wgsl`, in the layout of the shader: three-value
/// vectors take four values.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ConversionParams {
    width: u32,
    height: u32,
    mode: u32,
    slide_gain: f32,
    film_base: [f32; 4],
    start: [f32; 4],
    divisor: [f32; 4],
    gray_weights: [f32; 4],
    camera_to_output: [[f32; 4]; 3],
    min_transmission: f32,
    padding: [f32; 3],
}

impl ConversionParams {
    fn new(conversion: &Conversion, width: u32, height: u32) -> Self {
        // The shader encodes sRGB: a new output space needs its curve there.
        match conversion.transform.space() {
            OutputColorSpace::Srgb => {}
        }
        let no_weights = [0.0; CHANNELS];
        let (mode, slide_gain, film_base, gray_weights) = match conversion.inversion {
            Inversion::Color { film_base } => (MODE_COLOR, 1.0, film_base.channels(), no_weights),
            Inversion::Gray { film_base, weights } => {
                (MODE_GRAY, 1.0, film_base.channels(), weights)
            }
            Inversion::Slide { gain } => (MODE_SLIDE, gain, [1.0; CHANNELS], no_weights),
        };
        let ranges = match conversion.inversion {
            Inversion::Slide { .. } => slide_levels(&conversion.end_points),
            Inversion::Color { .. } | Inversion::Gray { .. } => conversion
                .end_points
                .channels()
                .map(|range| (range.start, range.span())),
        };
        Self {
            width,
            height,
            mode,
            slide_gain,
            film_base: vec4(film_base),
            start: vec4(ranges.map(|(start, _)| start)),
            divisor: vec4(ranges.map(|(_, divisor)| divisor)),
            gray_weights: vec4(gray_weights),
            camera_to_output: conversion.transform.camera_to_output().0.map(vec4),
            min_transmission: MIN_TRANSMISSION,
            padding: [0.0; 3],
        }
    }

    fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }
}

/// Adds the GPU time of each pass in `passes` to `laps`.
fn log_pass_times(device: &Device, timer: &PassTimer, passes: &[&'static str], laps: &mut Laps) {
    match timer.read(device, passes.len()) {
        Ok(times) => {
            for (name, time) in passes.iter().zip(times) {
                laps.add(name, time);
            }
        }
        Err(error) => tracing::debug!("no GPU pass times: {error}"),
    }
}

fn vec4([x, y, z]: [f32; CHANNELS]) -> [f32; 4] {
    [x, y, z, 0.0]
}

fn compute_pipeline(device: &Device, label: &str, source: &str) -> ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

/// Records one pass of `pipeline` over an image of `size` pixels, with
/// `buffers` at the bindings 0, 1, 2… of group 0, and with the timestamp
/// writes of the pass, if any.
fn dispatch(
    device: &Device,
    encoder: &mut CommandEncoder,
    (pipeline, timestamps): (&ComputePipeline, Option<wgpu::ComputePassTimestampWrites>),
    buffers: &[&Buffer],
    size: &[u32; 2],
) {
    let entries: Vec<wgpu::BindGroupEntry> = (0..)
        .zip(buffers)
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    let [width, height] = *size;
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
        label: None,
        timestamp_writes: timestamps,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.dispatch_workgroups(
        width.div_ceil(WORKGROUP_SIDE),
        height.div_ceil(WORKGROUP_SIDE),
        1,
    );
}

fn image_bytes(width: usize, height: usize) -> u64 {
    (width * height * CHANNELS) as u64 * VALUE_BYTES
}

/// An image size as the `u32` of the shaders.
fn dimension(pixels: usize) -> Result<u32, GpuError> {
    u32::try_from(pixels).map_err(|_| GpuError::Job(format!("an image side of {pixels} pixels")))
}

/// Checks that the scan and the crop of `job` fit in one storage buffer.
fn check_buffer_size(device: &Device, job: &FrameJob) -> Result<(), GpuError> {
    let (width, height) = job.image.size();
    let crop = job
        .crop
        .map_or(0, |crop| image_bytes(crop.width, crop.height));
    check_size(device, image_bytes(width, height).max(crop))
}

/// Checks that `largest` bytes fit in one storage buffer.
fn check_size(device: &Device, largest: u64) -> Result<(), GpuError> {
    let limits = device.limits();
    let limit = limits
        .max_buffer_size
        .min(u64::from(limits.max_storage_buffer_binding_size));
    if largest > limit {
        return Err(GpuError::Job(format!(
            "the frame needs a {} MB buffer, the largest GPU buffer is {} MB",
            largest / 1_000_000,
            limit / 1_000_000
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_buffer_grows_only_when_a_frame_needs_more_space() {
        assert!(must_grow(None, 16), "the first frame makes the buffer");
        assert!(
            must_grow(Some(16), 32),
            "a larger frame needs a larger buffer"
        );
        assert!(!must_grow(Some(32), 32), "the same size fits");
        assert!(
            !must_grow(Some(32), 16),
            "a smaller frame uses the larger buffer"
        );
    }
}
