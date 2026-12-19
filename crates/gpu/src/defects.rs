//! The filter steps of the defect detection on the GPU: background,
//! z-maps, spot top-hat, Hessian and oriented line filters.
//!
//! The planes stay on the GPU from the upload of the combined density to
//! the read-back of the results. Between some steps the CPU computes a
//! statistic (a median or a robust spread) of the flat noise blocks: for
//! it the GPU reads back only the values at the block pixels. Each pass
//! mirrors one CPU step of the detector, which stays the reference.

use std::sync::Mutex;

use bytemuck::{Pod, Zeroable};
use inverso_core::{
    FilterJob, FilterPlane, FilterPlanes, OctagonLines, OrientedFilter, gaussian_weights,
    median_of, robust_sigma,
};
use wgpu::util::DeviceExt;
use wgpu::{Buffer, BufferUsages, CommandEncoder, ComputePipeline, Device, ErrorFilter, Queue};

use crate::buffers::ReusedBuffer;
use crate::context::GpuError;
use crate::pixels::{check_size, compute_pipeline, dimension};
use crate::readback::{read_back, read_back_bytes};
use crate::shaders::defects as shaders;
use crate::timing::Laps;

/// Side of the square workgroup of the plane shaders.
const WORKGROUP_SIDE: u32 = 16;
/// Invocations of one workgroup of the gather shader.
const GATHER_WORKGROUP: u32 = 256;
/// Largest workgroup count of one dispatch dimension.
const MAX_WORKGROUPS: u32 = 65_535;
/// Never wins a max or a min. The shaders cannot use infinity.
const NEUTRAL: f32 = 3.0e38;
/// Largest median radius of `median.wgsl`.
const MAX_MEDIAN_RADIUS: usize = 12;
/// The z-map shader binds five storage buffers.
const STORAGE_BUFFERS: u32 = 5;
/// Side of the tile that one workgroup of `reconstruct.wgsl` writes.
const RECONSTRUCTION_CORE: u32 = 30;
/// Passes of `reconstruct.wgsl` between two checks for a change: each
/// check waits for the GPU.
const RECONSTRUCTION_BATCH: usize = 8;
/// Bytes of one plane value.
const VALUE_BYTES: u64 = size_of::<f32>() as u64;
/// Signs of the density-up and the density-down polarity.
const SIGNS: [f32; 2] = [1.0, -1.0];

/// The compiled filter shaders for one device, and the buffers of the last
/// frame.
#[derive(Debug)]
pub struct DefectPipeline {
    shaders: Shaders,
    /// One frame at a time, as the pixel pipeline: the planes of a frame
    /// take about 1 GB of GPU memory at 24 MP.
    frame: Mutex<DefectBuffers>,
}

impl DefectPipeline {
    /// Compiles the filter shaders on `device`.
    ///
    /// # Errors
    ///
    /// Returns an error if the device refuses a shader.
    pub fn new(device: &Device) -> Result<Self, GpuError> {
        device.push_error_scope(ErrorFilter::Validation);
        let pipeline = Self {
            shaders: Shaders::new(device),
            frame: Mutex::new(DefectBuffers::new()),
        };
        match pollster::block_on(device.pop_error_scope()) {
            Some(error) => Err(GpuError::Job(error.to_string())),
            None => Ok(pipeline),
        }
    }

    /// Runs the filter steps of `job` and reads the planes back.
    ///
    /// # Errors
    ///
    /// Returns an error if the device has too few storage buffers per
    /// shader, if a plane is too large for the device, if the device runs
    /// out of memory, or if a GPU operation fails.
    pub fn run(
        &self,
        device: &Device,
        queue: &Queue,
        job: &FilterJob,
    ) -> Result<FilterPlanes, GpuError> {
        check_job(device, job)?;
        let mut buffers = self.frame.lock().unwrap_or_else(|poisoned| {
            self.frame.clear_poison();
            poisoned.into_inner()
        });
        device.push_error_scope(ErrorFilter::OutOfMemory);
        device.push_error_scope(ErrorFilter::Validation);
        let result = Chain::new(device, queue, &self.shaders).filter(job, &mut buffers);
        let validation = pollster::block_on(device.pop_error_scope());
        let memory = pollster::block_on(device.pop_error_scope());
        let result = match validation.or(memory) {
            Some(error) => Err(GpuError::Job(error.to_string())),
            None => result,
        };
        if result.is_err() {
            // A failed frame can leave a buffer mapped or half written.
            *buffers = DefectBuffers::new();
        }
        result
    }
}

/// Checks the device limits and the parameters that the shaders support.
fn check_job(device: &Device, job: &FilterJob) -> Result<(), GpuError> {
    let limits = device.limits();
    if limits.max_storage_buffers_per_shader_stage < STORAGE_BUFFERS {
        return Err(GpuError::Job(format!(
            "the defect filters need {STORAGE_BUFFERS} storage buffers per shader, the GPU has {}",
            limits.max_storage_buffers_per_shader_stage
        )));
    }
    if job.median_radius > MAX_MEDIAN_RADIUS {
        return Err(GpuError::Job(format!(
            "a median radius of {} pixels, the GPU filter takes at most {MAX_MEDIAN_RADIUS}",
            job.median_radius
        )));
    }
    if job.width == 0 || job.height == 0 || job.d_w.len() != job.width * job.height {
        return Err(GpuError::Job(format!(
            "a density plane of {} values for {}x{} pixels",
            job.d_w.len(),
            job.width,
            job.height
        )));
    }
    let padded = Size::of(job.width, job.height)?.padded(job.spot_octagon.extent())?;
    check_size(device, padded.bytes())
}

/// Width and height of a plane, as the `u32` of the shaders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Size {
    width: u32,
    height: u32,
}

impl Size {
    fn of(width: usize, height: usize) -> Result<Self, GpuError> {
        Ok(Self {
            width: dimension(width)?,
            height: dimension(height)?,
        })
    }

    /// The size of a plane that `Plane::downscale` makes with `factor`.
    fn reduced(self, factor: usize) -> Result<Self, GpuError> {
        let factor = dimension(factor)?;
        Ok(Self {
            width: self.width.div_ceil(factor),
            height: self.height.div_ceil(factor),
        })
    }

    /// The size with a border of `pad` pixels on each side.
    fn padded(self, pad: usize) -> Result<Self, GpuError> {
        let pad = dimension(2 * pad)?;
        Ok(Self {
            width: self.width + pad,
            height: self.height + pad,
        })
    }

    fn values(self) -> usize {
        self.width as usize * self.height as usize
    }

    fn bytes(self) -> u64 {
        self.values() as u64 * VALUE_BYTES
    }

    /// Workgroups of a dispatch over the plane.
    fn workgroups(self) -> (u32, u32) {
        (
            self.width.div_ceil(WORKGROUP_SIDE),
            self.height.div_ceil(WORKGROUP_SIDE),
        )
    }
}

/// The compute pipelines of the filter shaders.
#[derive(Debug)]
struct Shaders {
    downscale: ComputePipeline,
    median: ComputePipeline,
    window: ComputePipeline,
    octagon_line: ComputePipeline,
    upsample: ComputePipeline,
    z_map: ComputePipeline,
    spot_marker: ComputePipeline,
    reconstruct: ComputePipeline,
    spot_z: ComputePipeline,
    blur: ComputePipeline,
    ridge_strength: ComputePipeline,
    ridge_update: ComputePipeline,
    gather: ComputePipeline,
    oriented_prepare: ComputePipeline,
    oriented_halves: ComputePipeline,
    oriented_responses: ComputePipeline,
    oriented_expand: ComputePipeline,
    max_across: ComputePipeline,
    line_final: ComputePipeline,
}

impl Shaders {
    fn new(device: &Device) -> Self {
        let make = |label, source| compute_pipeline(device, label, source);
        Self {
            downscale: make("downscale", shaders::DOWNSCALE),
            median: make("median", shaders::MEDIAN),
            window: make("window", shaders::WINDOW),
            octagon_line: make("octagon line", shaders::OCTAGON_LINE),
            upsample: make("upsample", shaders::UPSAMPLE),
            z_map: make("z-map", shaders::Z_MAP),
            spot_marker: make("spot marker", shaders::SPOT_MARKER),
            reconstruct: make("reconstruct", shaders::RECONSTRUCT),
            spot_z: make("spot z", shaders::SPOT_Z),
            blur: make("blur", shaders::BLUR),
            ridge_strength: make("ridge strength", shaders::RIDGE_STRENGTH),
            ridge_update: make("ridge update", shaders::RIDGE_UPDATE),
            gather: make("gather", shaders::GATHER),
            oriented_prepare: make("oriented prepare", shaders::ORIENTED_PREPARE),
            oriented_halves: make("oriented halves", shaders::ORIENTED_HALVES),
            oriented_responses: make("oriented responses", shaders::ORIENTED_RESPONSES),
            oriented_expand: make("oriented expand", shaders::ORIENTED_EXPAND),
            max_across: make("max across", shaders::MAX_ACROSS),
            line_final: make("line final", shaders::LINE_FINAL),
        }
    }
}

/// The GPU buffers of one frame, kept for the next frame. The names give
/// the main use; some buffers hold more than one plane one after the other.
#[derive(Debug)]
struct DefectBuffers {
    density: ReusedBuffer,
    sigma: ReusedBuffer,
    z_maps: [ReusedBuffer; 2],
    /// Work planes of the octagon filter (with its border) and of the
    /// reconstruction, at full resolution.
    work: [ReusedBuffer; 3],
    background: ReusedBuffer,
    median: ReusedBuffer,
    morphology: [ReusedBuffer; 2],
    background_work: [ReusedBuffer; 4],
    background_sigma: ReusedBuffer,
    line_density: ReusedBuffer,
    line_sigma: ReusedBuffer,
    line_z_maps: [ReusedBuffer; 2],
    line_best: [ReusedBuffer; 2],
    line_work: [ReusedBuffer; 2],
    oriented: [ReusedBuffer; 2],
    squeezed: ReusedBuffer,
    halves: ReusedBuffer,
    squeezed_best: ReusedBuffer,
    flat_indices: ReusedBuffer,
    work_indices: ReusedBuffer,
    axis_indices: ReusedBuffer,
    gathered: ReusedBuffer,
    readback: ReusedBuffer,
}

impl DefectBuffers {
    const fn new() -> Self {
        const PLANE: BufferUsages = BufferUsages::STORAGE
            .union(BufferUsages::COPY_SRC)
            .union(BufferUsages::COPY_DST);
        const fn plane(label: &'static str) -> ReusedBuffer {
            ReusedBuffer::new(label, PLANE)
        }
        Self {
            density: plane("density"),
            sigma: plane("sigma"),
            z_maps: [plane("z-map up"), plane("z-map down")],
            work: [plane("work 0"), plane("work 1"), plane("work 2")],
            background: plane("background density"),
            median: plane("median background"),
            morphology: [plane("morphology up"), plane("morphology down")],
            background_work: [
                plane("background work 0"),
                plane("background work 1"),
                plane("background work 2"),
                plane("background work 3"),
            ],
            background_sigma: plane("background sigma"),
            line_density: plane("line density"),
            line_sigma: plane("line sigma"),
            line_z_maps: [plane("line z-map up"), plane("line z-map down")],
            line_best: [plane("line best up"), plane("line best down")],
            line_work: [plane("line work 0"), plane("line work 1")],
            oriented: [plane("oriented up"), plane("oriented down")],
            squeezed: plane("squeezed"),
            halves: plane("segment halves"),
            squeezed_best: plane("squeezed best"),
            flat_indices: plane("flat indices"),
            work_indices: plane("work indices"),
            axis_indices: plane("axis indices"),
            gathered: plane("gathered values"),
            readback: ReusedBuffer::new(
                "defect readback",
                BufferUsages::MAP_READ.union(BufferUsages::COPY_DST),
            ),
        }
    }
}

/// A buffer of `slot` that holds at least `values` plane values (and one
/// value at least: a binding cannot be empty).
fn reserve(slot: &mut ReusedBuffer, device: &Device, values: usize) -> Buffer {
    slot.reserve(device, values.max(1) as u64 * VALUE_BYTES)
        .clone()
}

/// The recorded passes of one frame. A read-back submits the passes
/// recorded so far and waits for them.
struct Chain<'a> {
    device: &'a Device,
    queue: &'a Queue,
    shaders: &'a Shaders,
    encoder: CommandEncoder,
}

impl<'a> Chain<'a> {
    fn new(device: &'a Device, queue: &'a Queue, shaders: &'a Shaders) -> Self {
        Self {
            device,
            queue,
            shaders,
            encoder: device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default()),
        }
    }

    /// All filter steps of `job`, in the order of `Candidates::find_timed`
    /// of the detector.
    fn filter(
        &mut self,
        job: &FilterJob,
        buffers: &mut DefectBuffers,
    ) -> Result<FilterPlanes, GpuError> {
        let full = Size::of(job.width, job.height)?;
        let device = self.device;
        // Each upload to a kept buffer runs before the first submitted pass.
        let density = buffers
            .density
            .write(device, self.queue, bytemuck::cast_slice(job.d_w))
            .clone();
        let flat = Indices::upload(
            self.queue,
            reserve(&mut buffers.flat_indices, device, job.flat_samples.len()),
            job.flat_samples,
            full,
        )?;
        let staging = &mut buffers.readback;
        let largest = full.padded(job.spot_octagon.extent())?.values();
        let readback = staging
            .reserve(device, largest as u64 * VALUE_BYTES)
            .clone();
        let gathered = reserve(
            &mut buffers.gathered,
            device,
            job.flat_samples.len().max(job.work_samples.len()),
        );
        let io = Io { readback, gathered };

        let mut laps = Laps::start();
        let background = self.background(job, full, buffers, &density, &io)?;
        laps.lap("background");
        let sigma_and_z =
            self.sigma_and_z_maps(job, full, buffers, &density, &flat, &io, &background)?;
        laps.lap("sigma_and_z_maps");
        let spot_z = self.spots(job, full, buffers, &density, &flat, &io, &sigma_and_z)?;
        laps.lap("spots");
        let line_z = self.lines(job, full, buffers, &density, &io, &sigma_and_z)?;
        laps.lap("lines");

        let read =
            |chain: &mut Self, buffer: &Buffer, size: Size| chain.read_plane(&io, buffer, size);
        let quarter = background.size;
        let planes = FilterPlanes {
            median: background.median_plane,
            morphology: [
                read(self, &background.morphology[0], quarter)?,
                read(self, &background.morphology[1], quarter)?,
            ],
            sigma: read(self, &sigma_and_z.sigma, full)?,
            grain_factor: sigma_and_z.grain_factor,
            z_maps: [
                read(self, &sigma_and_z.z_maps[0], full)?,
                read(self, &sigma_and_z.z_maps[1], full)?,
            ],
            spot_z,
            line_z,
        };
        laps.lap("readback");
        tracing::debug!(
            width = job.width,
            height = job.height,
            "GPU defect filters: {laps}"
        );
        Ok(planes)
    }

    /// The median and the morphological background at the background
    /// resolution (`Background::estimate`).
    fn background(
        &mut self,
        job: &FilterJob,
        full: Size,
        buffers: &mut DefectBuffers,
        density: &Buffer,
        io: &Io,
    ) -> Result<BackgroundPlanes, GpuError> {
        let factor = job.background_factor;
        let size = full.reduced(factor)?;
        let device = self.device;
        let source = reserve(&mut buffers.background, device, size.values());
        self.downscale(density, full, &source, size, factor)?;

        let median = reserve(&mut buffers.median, device, size.values());
        self.pass(
            &self.shaders.median,
            &[&source, &median],
            &MedianParams {
                width: size.width,
                height: size.height,
                radius: dimension(job.median_radius)?,
                padding: 0,
            },
            size.workgroups(),
        );

        let octagon = job.background_octagon;
        let padded = size.padded(octagon.extent())?.values();
        let [a, b, c, d] = buffers
            .background_work
            .each_mut()
            .map(|slot| reserve(slot, device, padded));
        let up = reserve(&mut buffers.morphology[0], device, size.values());
        let down = reserve(&mut buffers.morphology[1], device, size.values());
        let temps = (&a, &b);
        // Density up: closing of the opening; density down: opening of the closing.
        for (result, first, second) in [
            (&up, Extremum::Min, Extremum::Max),
            (&down, Extremum::Max, Extremum::Min),
        ] {
            self.octagon(&source, &c, size, octagon, first, 1.0, temps)?;
            self.octagon(&c, &d, size, octagon, second, 1.0, temps)?;
            self.octagon(&d, &c, size, octagon, second, 1.0, temps)?;
            self.octagon(&c, result, size, octagon, first, 1.0, temps)?;
        }
        let median_plane = self.read_plane(io, &median, size)?;
        Ok(BackgroundPlanes {
            size,
            factor,
            median,
            median_plane,
            morphology: [up, down],
        })
    }

    /// The noise `σ_w` at the background level, calibrated with the grain
    /// factor, and the z-maps (`Background::sigma_map`, `grain_factor` and
    /// `z_map`).
    #[allow(clippy::too_many_arguments)]
    fn sigma_and_z_maps(
        &mut self,
        job: &FilterJob,
        full: Size,
        buffers: &mut DefectBuffers,
        density: &Buffer,
        flat: &Indices,
        io: &Io,
        background: &BackgroundPlanes,
    ) -> Result<SigmaAndZ, GpuError> {
        let device = self.device;
        let quarter = background.size;
        let levels = &background.median_plane.data;
        let quarter_sigma: Vec<f32> = levels.iter().map(|&level| (job.sigma_w)(level)).collect();
        let quarter_sigma_buffer = buffers
            .background_sigma
            .reserve(device, quarter.bytes())
            .clone();
        // The passes so far must run before the new values arrive.
        self.submit();
        self.queue.write_buffer(
            &quarter_sigma_buffer,
            0,
            bytemuck::cast_slice(&quarter_sigma),
        );

        let sigma = reserve(&mut buffers.sigma, device, full.values());
        self.upsample(
            &quarter_sigma_buffer,
            quarter,
            &sigma,
            full,
            background.factor,
            1.0,
        )?;
        let plain_sigma = self.gather(io, &sigma, flat)?;
        let factor = background.factor;
        let quarter_width = quarter.width as usize;
        let quarter_height = quarter.height as usize;
        let mut residuals: Vec<f32> = job
            .flat_samples
            .iter()
            .zip(&plain_sigma)
            .map(|(&(x, y), &sigma)| {
                let level = levels[(y / factor).min(quarter_height - 1) * quarter_width
                    + (x / factor).min(quarter_width - 1)];
                (job.d_w[y * job.width + x] - level) / sigma
            })
            .filter(|value| value.is_finite())
            .collect();
        let grain_factor = robust_sigma(&mut residuals).map_or(1.0, |factor| factor.max(1.0));
        self.upsample(
            &quarter_sigma_buffer,
            quarter,
            &sigma,
            full,
            factor,
            grain_factor,
        )?;

        let z_maps = [0, 1].map(|index| reserve(&mut buffers.z_maps[index], device, full.values()));
        for (index, z_map) in z_maps.iter().enumerate() {
            self.pass(
                &self.shaders.z_map,
                &[
                    density,
                    &background.median,
                    &background.morphology[index],
                    &sigma,
                    z_map,
                ],
                &ZMapParams {
                    width: full.width,
                    height: full.height,
                    background_width: quarter.width,
                    background_height: quarter.height,
                    factor: dimension(factor)?,
                    padding_0: 0,
                    sign: SIGNS[index],
                    padding_1: 0.0,
                },
                full.workgroups(),
            );
        }
        let flat_sigma = plain_sigma
            .iter()
            .map(|&sigma| sigma * grain_factor)
            .collect();
        Ok(SigmaAndZ {
            sigma,
            flat_sigma,
            grain_factor,
            z_maps,
        })
    }

    /// The spot response of both polarities (`spot_z` of the detector):
    /// the top-hat by reconstruction from the lifted erosion.
    #[allow(clippy::too_many_arguments)]
    fn spots(
        &mut self,
        job: &FilterJob,
        full: Size,
        buffers: &mut DefectBuffers,
        density: &Buffer,
        flat: &Indices,
        io: &Io,
        sigma_and_z: &SigmaAndZ,
    ) -> Result<[FilterPlane; 2], GpuError> {
        let device = self.device;
        let octagon = job.spot_octagon;
        let padded = full.padded(octagon.extent())?.values();
        let [a, b, c] = buffers
            .work
            .each_mut()
            .map(|slot| reserve(slot, device, padded));
        let mut planes = Vec::with_capacity(2);
        for (index, sign) in SIGNS.into_iter().enumerate() {
            self.octagon(density, &c, full, octagon, Extremum::Min, sign, (&a, &b))?;
            let eroded = self.gather(io, &c, flat)?;
            let mut depths: Vec<f32> = job
                .flat_samples
                .iter()
                .zip(eroded.iter().zip(&sigma_and_z.flat_sigma))
                .map(|(&(x, y), (&eroded, &sigma))| {
                    (sign * job.d_w[y * job.width + x] - eroded) / sigma
                })
                .filter(|value| value.is_finite())
                .collect();
            let lift = median_of(&mut depths).unwrap_or(0.0);
            let signed = SignedParams {
                width: full.width,
                height: full.height,
                sign,
                value: lift,
            };
            self.pass(
                &self.shaders.spot_marker,
                &[&c, density, &sigma_and_z.sigma],
                &signed,
                full.workgroups(),
            );
            let rebuilt = self.reconstruct(full, sign, &c, &a, density)?;
            self.pass(
                &self.shaders.spot_z,
                &[
                    rebuilt,
                    density,
                    &sigma_and_z.sigma,
                    &sigma_and_z.z_maps[index],
                ],
                &signed,
                full.workgroups(),
            );
            planes.push(self.read_plane(io, rebuilt, full)?);
        }
        let down = planes.pop();
        let up = planes.pop();
        match (up, down) {
            (Some(up), Some(down)) => Ok([up, down]),
            // Both polarities ran above.
            _ => unreachable!("internal error: a spot polarity is missing"),
        }
    }

    /// The exact grayscale reconstruction of the marker in `marker` under
    /// the signed density, as on the CPU: passes of `reconstruct.wgsl`
    /// until one pass changes no pixel. `marker` and `spare` swap roles;
    /// the result is in one of them.
    fn reconstruct<'b>(
        &mut self,
        full: Size,
        sign: f32,
        marker: &'b Buffer,
        spare: &'b Buffer,
        density: &Buffer,
    ) -> Result<&'b Buffer, GpuError> {
        let changed = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reconstruction changed"),
            size: VALUE_BYTES,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let params = ReconstructParams {
            width: full.width,
            height: full.height,
            sign,
            padding: 0,
        };
        let groups = (
            full.width.div_ceil(RECONSTRUCTION_CORE),
            full.height.div_ceil(RECONSTRUCTION_CORE),
        );
        let (mut current, mut next) = (marker, spare);
        loop {
            for pass in 0..RECONSTRUCTION_BATCH {
                // The flag tells only if the last pass of the batch changed a pixel.
                if pass + 1 == RECONSTRUCTION_BATCH {
                    self.encoder.clear_buffer(&changed, 0, None);
                }
                self.pass(
                    &self.shaders.reconstruct,
                    &[current, next, density, &changed],
                    &params,
                    groups,
                );
                std::mem::swap(&mut current, &mut next);
            }
            let flag = self.read_flag(&changed)?;
            if !flag {
                return Ok(current);
            }
        }
    }

    /// Submits the passes so far and tells if the one-value flag buffer
    /// `flag` is set.
    fn read_flag(&mut self, flag: &Buffer) -> Result<bool, GpuError> {
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("flag readback"),
            size: VALUE_BYTES,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.encoder
            .copy_buffer_to_buffer(flag, 0, &readback, 0, VALUE_BYTES);
        self.submit();
        let mut set = false;
        read_back_bytes(self.device, &readback, VALUE_BYTES, |bytes| {
            set = bytes.iter().any(|&byte| byte != 0);
        })
        .map_err(GpuError::Job)?;
        Ok(set)
    }

    /// The line response of both polarities at the line resolution
    /// (`line_z` of the detector): the Hessian ridges at all scales, and
    /// the oriented line filter.
    fn lines(
        &mut self,
        job: &FilterJob,
        full: Size,
        buffers: &mut DefectBuffers,
        density: &Buffer,
        io: &Io,
        sigma_and_z: &SigmaAndZ,
    ) -> Result<[FilterPlane; 2], GpuError> {
        let device = self.device;
        let factor = job.line_factor;
        let size = full.reduced(factor)?;
        let values = size.values();
        let work_density = reserve(&mut buffers.line_density, device, values);
        let work_sigma = reserve(&mut buffers.line_sigma, device, values);
        let z_maps = [0, 1].map(|index| reserve(&mut buffers.line_z_maps[index], device, values));
        let best = [0, 1].map(|index| reserve(&mut buffers.line_best[index], device, values));
        let [blurred, smoothed] = buffers
            .line_work
            .each_mut()
            .map(|slot| reserve(slot, device, values));
        self.downscale(density, full, &work_density, size, factor)?;
        self.downscale(&sigma_and_z.sigma, full, &work_sigma, size, factor)?;
        for index in 0..2 {
            self.downscale(
                &sigma_and_z.z_maps[index],
                full,
                &z_maps[index],
                size,
                factor,
            )?;
            self.encoder
                .clear_buffer(&best[index], 0, Some(size.bytes()));
        }

        // The index buffers are written before the passes of this step run.
        self.submit();
        let work = Indices::upload(
            self.queue,
            reserve(&mut buffers.work_indices, device, job.work_samples.len()),
            job.work_samples,
            size,
        )?;
        let axis = AxisPlane::new(size, job.oriented)?;
        let axis_samples = axis.samples(job.work_samples);
        let axis_indices = Indices::upload(
            self.queue,
            reserve(&mut buffers.axis_indices, device, axis_samples.len()),
            &axis_samples,
            axis.squeezed,
        )?;

        let sample_sigma = self.gather(io, &work_sigma, &work)?;
        for &scale in job.line_scales {
            self.ridge_scale(
                scale,
                size,
                &work_density,
                &work_sigma,
                &best,
                (&blurred, &smoothed),
                io,
                &work,
                &sample_sigma,
            )?;
        }

        let oriented = [0, 1].map(|index| reserve(&mut buffers.oriented[index], device, values));
        let squeezed = reserve(&mut buffers.squeezed, device, axis.squeezed.values());
        let squeezed_best = reserve(&mut buffers.squeezed_best, device, axis.squeezed.values());
        let halves = reserve(
            &mut buffers.halves,
            device,
            2 * axis.largest_rows(job.oriented)?,
        );
        let oriented_planes = OrientedPlanes {
            squeezed: &squeezed,
            halves: &halves,
            best: &squeezed_best,
        };
        for index in 0..2 {
            self.oriented(
                job.oriented,
                &axis,
                &z_maps[index],
                &oriented[index],
                &oriented_planes,
                io,
                &axis_indices,
            )?;
        }

        // The ridge work planes are free now: they take the near maxima.
        let near = [&blurred, &smoothed];
        for index in 0..2 {
            self.pass(
                &self.shaders.max_across,
                &[&oriented[index], near[index]],
                &AcrossParams {
                    width: size.width,
                    height: size.height,
                    reach: dimension(job.oriented.opposite_reach)?,
                    horizontal: u32::from(job.oriented.horizontal_axis),
                },
                size.workgroups(),
            );
        }
        let mut planes = Vec::with_capacity(2);
        for index in 0..2 {
            self.pass(
                &self.shaders.line_final,
                &[
                    &best[index],
                    &z_maps[index],
                    &oriented[index],
                    near[1 - index],
                ],
                &SizeParams {
                    width: size.width,
                    height: size.height,
                    padding: [0; 2],
                },
                size.workgroups(),
            );
            planes.push(self.read_plane(io, &best[index], size)?);
        }
        let down = planes.pop();
        let up = planes.pop();
        match (up, down) {
            (Some(up), Some(down)) => Ok([up, down]),
            // Both polarities ran above.
            _ => unreachable!("internal error: a line polarity is missing"),
        }
    }

    /// One Hessian scale (`Ridge::at_scale`, `noise_level` and the best
    /// update of `line_z`).
    #[allow(clippy::too_many_arguments)]
    fn ridge_scale(
        &mut self,
        scale: f32,
        size: Size,
        density: &Buffer,
        sigma: &Buffer,
        best: &[Buffer; 2],
        (blurred, smoothed): (&Buffer, &Buffer),
        io: &Io,
        samples: &Indices,
        sample_sigma: &[f32],
    ) -> Result<(), GpuError> {
        let weights = gaussian_weights(scale);
        let radius = i32::try_from(weights.len() / 2)
            .map_err(|_| GpuError::Job(format!("a Gaussian kernel of {} values", weights.len())))?;
        let weights = self.small_buffer(bytemuck::cast_slice(&weights));
        for (source, result, vertical) in [(density, blurred, 0), (blurred, smoothed, 1)] {
            self.pass(
                &self.shaders.blur,
                &[source, result, &weights],
                &BlurParams {
                    width: size.width,
                    height: size.height,
                    radius,
                    vertical,
                },
                size.workgroups(),
            );
        }
        let scale_squared = scale * scale;
        self.pass(
            &self.shaders.ridge_strength,
            &[smoothed, blurred],
            &RidgeParams {
                width: size.width,
                height: size.height,
                scale_squared,
                noise_level: 0.0,
            },
            size.workgroups(),
        );
        let strength = self.gather(io, blurred, samples)?;
        let mut values: Vec<f32> = strength
            .iter()
            .zip(sample_sigma)
            .map(|(&strength, &sigma)| strength / sigma)
            .filter(|value| value.is_finite())
            .collect();
        // Without a noise level the scale adds 0 to the best response.
        let Some(noise_level) = robust_sigma(&mut values).filter(|&level| level > 0.0) else {
            return Ok(());
        };
        self.pass(
            &self.shaders.ridge_update,
            &[smoothed, sigma, &best[0], &best[1]],
            &RidgeParams {
                width: size.width,
                height: size.height,
                scale_squared,
                noise_level,
            },
            size.workgroups(),
        );
        Ok(())
    }

    /// The oriented line response of one polarity (`oriented_line_z`).
    #[allow(clippy::too_many_arguments)]
    fn oriented(
        &mut self,
        filter: &OrientedFilter,
        axis: &AxisPlane,
        z_map: &Buffer,
        result: &Buffer,
        planes: &OrientedPlanes,
        io: &Io,
        samples: &Indices,
    ) -> Result<(), GpuError> {
        let squeezed = axis.squeezed;
        let horizontal = u32::from(filter.horizontal_axis);
        let axis_step = dimension(filter.axis_step)?;
        self.pass(
            &self.shaders.oriented_prepare,
            &[z_map, planes.squeezed],
            &PrepareParams {
                width: axis.work.width,
                height: axis.work.height,
                squeezed_width: squeezed.width,
                rows: squeezed.height,
                axis_step,
                horizontal,
                clip: filter.clip_z,
                padding: 0.0,
            },
            squeezed.workgroups(),
        );
        let mut units = [f32::INFINITY; 2];
        for (index, &slope) in filter.slopes.iter().enumerate() {
            let shear = Shear::new(squeezed, slope);
            let shifts = self.small_buffer(bytemuck::cast_slice(&shear.shifts));
            let rows = dimension(shear.rows)?;
            self.pass(
                &self.shaders.oriented_halves,
                &[planes.squeezed, &shifts, planes.halves],
                &HalvesParams {
                    width: squeezed.width,
                    height: squeezed.height,
                    rows,
                    margin: shear.margin,
                    length: dimension(filter.half_length)?,
                    min_inside: filter.min_inside * (filter.half_length + 1) as f32,
                    padding: [0; 2],
                },
                Size {
                    width: squeezed.width,
                    height: rows,
                }
                .workgroups(),
            );
            let responses = |raw_band, units: [f32; 2]| ResponseParams {
                width: squeezed.width,
                height: squeezed.height,
                rows,
                margin: shear.margin,
                band_0: filter.band_half_widths[0] as u32,
                band_1: filter.band_half_widths[1] as u32,
                side_gap: filter.side_gap as u32,
                raw_band,
                use_band_0: u32::from(units[0].is_finite()),
                use_band_1: u32::from(units[1].is_finite()),
                unit_0: finite_or_one(units[0]),
                unit_1: finite_or_one(units[1]),
            };
            if index == 0 {
                // The first slope runs along the axis: the noise unit of each
                // band width comes from its plain response on the grain.
                for (band, unit) in units.iter_mut().enumerate() {
                    self.pass(
                        &self.shaders.oriented_responses,
                        &[planes.halves, &shifts, planes.best],
                        &responses(band as u32, [1.0; 2]),
                        squeezed.workgroups(),
                    );
                    let mut values = self.gather(io, planes.best, samples)?;
                    *unit = robust_sigma(&mut values)
                        .filter(|&unit| unit > 0.0)
                        .unwrap_or(f32::INFINITY);
                }
                self.encoder
                    .clear_buffer(planes.best, 0, Some(squeezed.bytes()));
            }
            self.pass(
                &self.shaders.oriented_responses,
                &[planes.halves, &shifts, planes.best],
                &responses(2, units),
                squeezed.workgroups(),
            );
        }
        self.pass(
            &self.shaders.oriented_expand,
            &[planes.best, result],
            &ExpandParams {
                width: axis.work.width,
                height: axis.work.height,
                squeezed_width: squeezed.width,
                rows: squeezed.height,
                axis_step,
                horizontal,
                edge_rows: dimension(filter.edge_rows)?,
                padding: 0,
            },
            axis.work.workgroups(),
        );
        Ok(())
    }

    /// Max or min of `source` over `octagon`, times `sign`, to `result`:
    /// a neutral border, the four lines, and the border off again.
    /// `temps` take the plane with its border.
    #[allow(clippy::too_many_arguments)]
    fn octagon(
        &mut self,
        source: &Buffer,
        result: &Buffer,
        size: Size,
        octagon: OctagonLines,
        extremum: Extremum,
        sign: f32,
        temps: (&Buffer, &Buffer),
    ) -> Result<(), GpuError> {
        let pad = octagon.extent();
        let padded = size.padded(pad)?;
        let offset =
            i32::try_from(pad).map_err(|_| GpuError::Job(format!("an octagon of {pad} pixels")))?;
        let neutral = match extremum {
            Extremum::Max => -NEUTRAL,
            Extremum::Min => NEUTRAL,
        };
        let (mut current, mut next) = temps;
        self.window(source, size, current, padded, -offset, sign, neutral);
        let lines = [
            ((1, 0), octagon.straight),
            ((0, 1), octagon.straight),
            ((-1, 1), octagon.diagonal),
            ((1, 1), octagon.diagonal),
        ];
        for ((step_x, step_y), radius) in lines {
            if radius == 0 {
                continue;
            }
            self.pass(
                &self.shaders.octagon_line,
                &[current, next],
                &LineParams {
                    width: padded.width,
                    height: padded.height,
                    step_x,
                    step_y,
                    radius: dimension(radius)?,
                    take_max: u32::from(extremum == Extremum::Max),
                    padding: [0; 2],
                },
                padded.workgroups(),
            );
            std::mem::swap(&mut current, &mut next);
        }
        self.window(current, padded, result, size, offset, 1.0, 0.0);
        Ok(())
    }

    /// `result(x, y) = scale × source(x + offset, y + offset)`, or `fill`
    /// outside the source.
    #[allow(clippy::too_many_arguments)]
    fn window(
        &mut self,
        source: &Buffer,
        source_size: Size,
        result: &Buffer,
        size: Size,
        offset: i32,
        scale: f32,
        fill: f32,
    ) {
        self.pass(
            &self.shaders.window,
            &[source, result],
            &WindowParams {
                width: size.width,
                height: size.height,
                source_width: source_size.width,
                source_height: source_size.height,
                offset_x: offset,
                offset_y: offset,
                scale,
                fill,
            },
            size.workgroups(),
        );
    }

    fn downscale(
        &mut self,
        source: &Buffer,
        source_size: Size,
        result: &Buffer,
        size: Size,
        factor: usize,
    ) -> Result<(), GpuError> {
        self.pass(
            &self.shaders.downscale,
            &[source, result],
            &DownscaleParams {
                source_width: source_size.width,
                source_height: source_size.height,
                width: size.width,
                height: size.height,
                factor: dimension(factor)?,
                padding: [0; 3],
            },
            size.workgroups(),
        );
        Ok(())
    }

    fn upsample(
        &mut self,
        source: &Buffer,
        source_size: Size,
        result: &Buffer,
        size: Size,
        factor: usize,
        multiplier: f32,
    ) -> Result<(), GpuError> {
        self.pass(
            &self.shaders.upsample,
            &[source, result],
            &UpsampleParams {
                source_width: source_size.width,
                source_height: source_size.height,
                width: size.width,
                height: size.height,
                factor: dimension(factor)?,
                padding_0: 0,
                multiplier,
                padding_1: 0.0,
            },
            size.workgroups(),
        );
        Ok(())
    }

    /// The values of `plane` at `indices`.
    fn gather(&mut self, io: &Io, plane: &Buffer, indices: &Indices) -> Result<Vec<f32>, GpuError> {
        if indices.count == 0 {
            return Ok(Vec::new());
        }
        let count = dimension(indices.count)?;
        let groups = count.div_ceil(GATHER_WORKGROUP);
        let columns = groups.min(MAX_WORKGROUPS);
        self.pass(
            &self.shaders.gather,
            &[plane, &indices.buffer, &io.gathered],
            &GatherParams {
                count,
                row_length: columns * GATHER_WORKGROUP,
                padding: [0; 2],
            },
            (columns, groups.div_ceil(columns)),
        );
        self.read(io, &io.gathered, indices.count)
    }

    /// Submits the passes so far, copies `size` of `buffer` back, and gives
    /// it as a plane.
    fn read_plane(
        &mut self,
        io: &Io,
        buffer: &Buffer,
        size: Size,
    ) -> Result<FilterPlane, GpuError> {
        Ok(FilterPlane {
            width: size.width as usize,
            height: size.height as usize,
            data: self.read(io, buffer, size.values())?,
        })
    }

    /// Submits the passes so far and reads the first `count` values of `buffer`.
    fn read(&mut self, io: &Io, buffer: &Buffer, count: usize) -> Result<Vec<f32>, GpuError> {
        let bytes = count as u64 * VALUE_BYTES;
        self.encoder
            .copy_buffer_to_buffer(buffer, 0, &io.readback, 0, bytes);
        self.submit();
        read_back(self.device, &io.readback, bytes).map_err(GpuError::Job)
    }

    /// Submits the recorded passes and starts a new command encoder.
    fn submit(&mut self) {
        let encoder = std::mem::replace(
            &mut self.encoder,
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default()),
        );
        self.queue.submit([encoder.finish()]);
    }

    /// A new small storage buffer with `contents`: per-step data such as the
    /// blur weights, which must not change under recorded passes.
    fn small_buffer(&self, contents: &[u8]) -> Buffer {
        self.device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents,
                usage: BufferUsages::STORAGE,
            })
    }

    /// Records one pass of `pipeline` with `buffers` at the bindings 0, 1,
    /// 2… of group 0 and a new uniform buffer with `params` after them.
    fn pass<P: Pod>(
        &mut self,
        pipeline: &ComputePipeline,
        buffers: &[&Buffer],
        params: &P,
        (groups_x, groups_y): (u32, u32),
    ) {
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: None,
                contents: bytemuck::bytes_of(params),
                usage: BufferUsages::UNIFORM,
            });
        let entries: Vec<wgpu::BindGroupEntry> = (0..)
            .zip(buffers.iter().copied().chain([&uniform]))
            .map(|(binding, buffer)| wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            })
            .collect();
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = self
            .encoder
            .begin_compute_pass(&wgpu::ComputePassDescriptor::default());
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(groups_x, groups_y, 1);
    }
}

/// A uniform with no unit gives 1: the shader does not use it.
fn finite_or_one(unit: f32) -> f32 {
    if unit.is_finite() { unit } else { 1.0 }
}

/// Max (dilation) or min (erosion).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum Extremum {
    Max,
    Min,
}

/// The read-back buffer and the buffer of the gathered values.
struct Io {
    readback: Buffer,
    gathered: Buffer,
}

/// Plane indices of sample pixels on the GPU.
struct Indices {
    buffer: Buffer,
    count: usize,
}

impl Indices {
    /// Writes the indices of `samples` in a plane of `size` to `buffer`.
    fn upload(
        queue: &Queue,
        buffer: Buffer,
        samples: &[(usize, usize)],
        size: Size,
    ) -> Result<Self, GpuError> {
        let (width, height) = (size.width as usize, size.height as usize);
        let indices = samples
            .iter()
            .map(|&(x, y)| {
                if x >= width || y >= height {
                    return Err(GpuError::Job(format!(
                        "a sample pixel ({x}, {y}) outside a {width}x{height} plane"
                    )));
                }
                dimension(y * width + x)
            })
            .collect::<Result<Vec<u32>, GpuError>>()?;
        if !indices.is_empty() {
            queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&indices));
        }
        Ok(Self {
            buffer,
            count: indices.len(),
        })
    }
}

/// The background planes on the GPU, and the median on the CPU.
struct BackgroundPlanes {
    size: Size,
    factor: usize,
    median: Buffer,
    median_plane: FilterPlane,
    morphology: [Buffer; 2],
}

/// The calibrated noise and the z-maps on the GPU.
struct SigmaAndZ {
    sigma: Buffer,
    /// The calibrated noise at the flat-block pixels.
    flat_sigma: Vec<f32>,
    grain_factor: f32,
    z_maps: [Buffer; 2],
}

/// The work planes of the oriented line filter.
struct OrientedPlanes<'a> {
    squeezed: &'a Buffer,
    halves: &'a Buffer,
    best: &'a Buffer,
}

/// The plane of the oriented filter: the film axis along the rows, and
/// `axis_step` columns averaged into one.
struct AxisPlane {
    /// The plane at the work resolution of the line filters.
    work: Size,
    squeezed: Size,
    horizontal: bool,
    axis_step: usize,
}

impl AxisPlane {
    fn new(work: Size, filter: &OrientedFilter) -> Result<Self, GpuError> {
        let (along, across) = if filter.horizontal_axis {
            (work.width, work.height)
        } else {
            (work.height, work.width)
        };
        Ok(Self {
            work,
            squeezed: Size {
                width: along.div_ceil(dimension(filter.axis_step)?),
                height: across,
            },
            horizontal: filter.horizontal_axis,
            axis_step: filter.axis_step,
        })
    }

    /// The work samples in the squeezed plane, without those outside it.
    fn samples(&self, work_samples: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let (width, height) = (self.squeezed.width as usize, self.squeezed.height as usize);
        work_samples
            .iter()
            .map(|&(x, y)| if self.horizontal { (x, y) } else { (y, x) })
            .map(|(x, y)| (x / self.axis_step, y))
            .filter(|&(x, y)| x < width && y < height)
            .collect()
    }

    /// Values of one half plane at the steepest slope of `filter`.
    fn largest_rows(&self, filter: &OrientedFilter) -> Result<usize, GpuError> {
        filter
            .slopes
            .iter()
            .map(|&slope| Shear::new(self.squeezed, slope).rows * self.squeezed.width as usize)
            .max()
            .ok_or_else(|| GpuError::Job("an oriented filter without slopes".to_owned()))
    }
}

/// The digital lines of one slope, as `SegmentMeans::new` of the detector.
struct Shear {
    /// Row offset of each column.
    shifts: Vec<i32>,
    /// Rows above the image in the sheared plane.
    margin: i32,
    /// Rows of the sheared plane.
    rows: usize,
}

impl Shear {
    fn new(size: Size, slope: f32) -> Self {
        let shifts: Vec<i32> = (0..size.width)
            .map(|x| (x as f32 * slope).round() as i32)
            .collect();
        let low = shifts.iter().copied().min().unwrap_or(0).min(0);
        let high = shifts.iter().copied().max().unwrap_or(0).max(0);
        Self {
            shifts,
            margin: high,
            rows: size.height as usize + (high - low) as usize,
        }
    }
}

/// Parameters of `downscale.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DownscaleParams {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    factor: u32,
    padding: [u32; 3],
}

/// Parameters of `median.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct MedianParams {
    width: u32,
    height: u32,
    radius: u32,
    padding: u32,
}

/// Parameters of `window.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct WindowParams {
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
    offset_x: i32,
    offset_y: i32,
    scale: f32,
    fill: f32,
}

/// Parameters of `octagon_line.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct LineParams {
    width: u32,
    height: u32,
    step_x: i32,
    step_y: i32,
    radius: u32,
    take_max: u32,
    padding: [u32; 2],
}

/// Parameters of `upsample.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct UpsampleParams {
    source_width: u32,
    source_height: u32,
    width: u32,
    height: u32,
    factor: u32,
    padding_0: u32,
    multiplier: f32,
    padding_1: f32,
}

/// Parameters of `z_map.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ZMapParams {
    width: u32,
    height: u32,
    background_width: u32,
    background_height: u32,
    factor: u32,
    padding_0: u32,
    sign: f32,
    padding_1: f32,
}

/// Parameters of `spot_marker.wgsl` (`value`: the lift) and `spot_z.wgsl`
/// (`value` not used).
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SignedParams {
    width: u32,
    height: u32,
    sign: f32,
    value: f32,
}

/// Parameters of `reconstruct.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ReconstructParams {
    width: u32,
    height: u32,
    sign: f32,
    padding: u32,
}

/// Parameters of `blur.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurParams {
    width: u32,
    height: u32,
    radius: i32,
    vertical: u32,
}

/// Parameters of `ridge_strength.wgsl` (`noise_level` not used) and
/// `ridge_update.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct RidgeParams {
    width: u32,
    height: u32,
    scale_squared: f32,
    noise_level: f32,
}

/// Parameters of `gather.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GatherParams {
    count: u32,
    row_length: u32,
    padding: [u32; 2],
}

/// Parameters of `oriented_prepare.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PrepareParams {
    width: u32,
    height: u32,
    squeezed_width: u32,
    rows: u32,
    axis_step: u32,
    horizontal: u32,
    clip: f32,
    padding: f32,
}

/// Parameters of `oriented_halves.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct HalvesParams {
    width: u32,
    height: u32,
    rows: u32,
    margin: i32,
    length: u32,
    min_inside: f32,
    padding: [u32; 2],
}

/// Parameters of `oriented_responses.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ResponseParams {
    width: u32,
    height: u32,
    rows: u32,
    margin: i32,
    band_0: u32,
    band_1: u32,
    side_gap: u32,
    raw_band: u32,
    use_band_0: u32,
    use_band_1: u32,
    unit_0: f32,
    unit_1: f32,
}

/// Parameters of `oriented_expand.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ExpandParams {
    width: u32,
    height: u32,
    squeezed_width: u32,
    rows: u32,
    axis_step: u32,
    horizontal: u32,
    edge_rows: u32,
    padding: u32,
}

/// Parameters of `max_across.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct AcrossParams {
    width: u32,
    height: u32,
    reach: u32,
    horizontal: u32,
}

/// Parameters of `line_final.wgsl`.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct SizeParams {
    width: u32,
    height: u32,
    padding: [u32; 2],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shear_has_the_rows_of_its_steepest_column() {
        let size = Size {
            width: 5,
            height: 10,
        };
        let rising = Shear::new(size, 0.5);
        assert_eq!(rising.shifts, [0, 1, 1, 2, 2], "rounds half away from zero");
        assert_eq!((rising.margin, rising.rows), (2, 12));
        let falling = Shear::new(size, -0.5);
        assert_eq!((falling.margin, falling.rows), (0, 12));
    }

    #[test]
    fn vertical_axis_samples_are_transposed_and_squeezed() {
        let filter = OrientedFilter {
            horizontal_axis: false,
            axis_step: 2,
            half_length: 1,
            slopes: vec![0.0],
            band_half_widths: [0, 2],
            side_gap: 1,
            min_inside: 0.5,
            clip_z: 4.0,
            edge_rows: 8,
            opposite_reach: 8,
        };
        let work = Size {
            width: 6,
            height: 9,
        };
        let axis = AxisPlane::new(work, &filter).unwrap();
        assert_eq!(
            axis.squeezed,
            Size {
                width: 5,
                height: 6
            }
        );
        assert_eq!(axis.samples(&[(1, 8), (5, 3)]), [(4, 1), (1, 5)]);
    }
}
