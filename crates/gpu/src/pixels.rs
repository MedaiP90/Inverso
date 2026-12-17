//! The per-pixel steps of one frame on the GPU, in one dispatch chain: the
//! data stays on the GPU from the upload of the scan to the read-back of
//! the result. The parameters come from the same `core` types as on the CPU.

use std::sync::{Mutex, PoisonError};

use bytemuck::{Pod, Zeroable};
use inverso_core::{
    CHANNELS, CropGeometry, EndPoints, FilmBase, LinearImage, MIN_FLAT_DIVISOR, MIN_TRANSMISSION,
    OutputColorSpace, OutputTransform, ToneLut, slide_levels,
};
use wgpu::util::DeviceExt;
use wgpu::{Buffer, BufferUsages, CommandEncoder, ComputePipeline, Device, ErrorFilter, Queue};

use crate::context::GpuError;
use crate::readback::read_back;
use crate::shaders;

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
    pub image: &'a LinearImage,
    /// The flat-field map for `image`; see `FlatField::map_for`.
    pub flat_field: Option<&'a LinearImage>,
    /// The rotated crop of the image after the flat field.
    pub crop: Option<CropGeometry>,
    /// The conversion to the final image.
    pub conversion: Option<Conversion<'a>>,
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

/// The compiled image shaders for one device.
#[derive(Debug)]
pub struct PixelPipeline {
    flat_field: ComputePipeline,
    crop: ComputePipeline,
    convert: ComputePipeline,
    /// One frame at a time: a frame needs up to some hundred MB of GPU
    /// memory, and the parallel frames of an export would run out of it.
    busy: Mutex<()>,
}

impl PixelPipeline {
    /// Compiles the image shaders on `device`.
    ///
    /// # Errors
    ///
    /// Returns an error if the device refuses a shader.
    pub fn new(device: &Device) -> Result<Self, GpuError> {
        device.push_error_scope(ErrorFilter::Validation);
        let pipeline = Self {
            flat_field: compute_pipeline(device, "flat field", shaders::FLAT_FIELD),
            crop: compute_pipeline(device, "crop", shaders::CROP_ROTATE),
            convert: compute_pipeline(device, "convert", shaders::CONVERT),
            busy: Mutex::new(()),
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
        // The lock guards no data, so a panic in another frame leaves nothing broken.
        let _busy = self.busy.lock().unwrap_or_else(PoisonError::into_inner);
        check_buffer_size(device, job)?;
        device.push_error_scope(ErrorFilter::OutOfMemory);
        device.push_error_scope(ErrorFilter::Validation);
        let result = self.submit(device, queue, job);
        let validation = pollster::block_on(device.pop_error_scope());
        let memory = pollster::block_on(device.pop_error_scope());
        if let Some(error) = validation.or(memory) {
            return Err(GpuError::Job(error.to_string()));
        }
        let (readback, width, height) = result?;
        let data = read_back(device, &readback).map_err(GpuError::Job)?;
        LinearImage::try_new(width, height, data).map_err(|error| GpuError::Job(error.to_string()))
    }

    /// Records and submits the passes of `job`. Gives the read-back buffer
    /// and the size of the result.
    fn submit(
        &self,
        device: &Device,
        queue: &Queue,
        job: &FrameJob,
    ) -> Result<(Buffer, usize, usize), GpuError> {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let (mut width, mut height) = (job.image.width(), job.image.height());
        let scan = image_buffer(device, "scan", job.image);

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
            let map = image_buffer(device, "flat field", map);
            let uniform = uniform_buffer(device, &params);
            let buffers = [&scan, &map, &uniform];
            dispatch(
                device,
                &mut encoder,
                &self.flat_field,
                &buffers,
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
                let output = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("crop"),
                    size: image_bytes(crop.width, crop.height),
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                let uniform = uniform_buffer(device, &params);
                let buffers = [&scan, &output, &uniform];
                dispatch(device, &mut encoder, &self.crop, &buffers, &params.size());
                (width, height) = (crop.width, crop.height);
                output
            }
            None => scan,
        };

        if let Some(conversion) = &job.conversion {
            let params = ConversionParams::new(conversion, dimension(width)?, dimension(height)?);
            let curve = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tone curve"),
                contents: bytemuck::cast_slice(conversion.curve.table()),
                usage: BufferUsages::STORAGE,
            });
            let uniform = uniform_buffer(device, &params);
            let buffers = [&current, &curve, &uniform];
            dispatch(
                device,
                &mut encoder,
                &self.convert,
                &buffers,
                &params.size(),
            );
        }

        let size = image_bytes(width, height);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        encoder.copy_buffer_to_buffer(&current, 0, &readback, 0, size);
        queue.submit([encoder.finish()]);
        Ok((readback, width, height))
    }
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
/// `buffers` at the bindings 0, 1, 2… of group 0.
fn dispatch(
    device: &Device,
    encoder: &mut CommandEncoder,
    pipeline: &ComputePipeline,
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
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, &bind_group, &[]);
    pass.dispatch_workgroups(
        width.div_ceil(WORKGROUP_SIDE),
        height.div_ceil(WORKGROUP_SIDE),
        1,
    );
}

fn image_buffer(device: &Device, label: &str, image: &LinearImage) -> Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::cast_slice(image.data()),
        usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC,
    })
}

fn uniform_buffer(device: &Device, params: &impl Pod) -> Buffer {
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("parameters"),
        contents: bytemuck::bytes_of(params),
        usage: BufferUsages::UNIFORM,
    })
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
    let limits = device.limits();
    let limit = limits
        .max_buffer_size
        .min(u64::from(limits.max_storage_buffer_binding_size));
    let scan = image_bytes(job.image.width(), job.image.height());
    let crop = job
        .crop
        .map_or(0, |crop| image_bytes(crop.width, crop.height));
    let largest = scan.max(crop);
    if largest > limit {
        return Err(GpuError::Job(format!(
            "the frame needs a {} MB buffer, the largest GPU buffer is {} MB",
            largest / 1_000_000,
            limit / 1_000_000
        )));
    }
    Ok(())
}
