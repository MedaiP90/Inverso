//! The conversion of the frame on screen, on the device of the window
//! renderer. The result stays on the GPU in display textures that the
//! window draws, so a change of a conversion setting needs no copy to the
//! CPU.
//!
//! The renderer device has the default limits (at most 8192 pixels per
//! texture side), so the frame is split into square tiles. Each tile has a
//! scan texture and a display texture with mipmaps, for a smooth image at
//! zoom levels below 100%.

use std::sync::Arc;

use inverso_core::{CHANNELS, LinearImage};
use wgpu::{
    BindGroupLayout, Buffer, BufferUsages, ComputePipeline, Device, ErrorFilter, Queue, Texture,
    TextureFormat, TextureUsages, TextureView,
};

use crate::buffers::ReusedBuffer;
use crate::context::GpuError;
use crate::pixels::{Conversion, ConversionParams, build_validated, compute_pipeline, dimension};
use crate::print::{PrintConversion, PrintParams};
#[cfg(any(test, feature = "test-utils"))]
use crate::readback::read_back_bytes;
use crate::shaders;

/// Side of the square workgroup of the view shaders.
const WORKGROUP_SIDE: u32 = 16;
/// Linear camera RGB of the scan, with an unused alpha.
const SCAN_FORMAT: TextureFormat = TextureFormat::Rgba32Float;
/// Encoded output RGB in 0.0–1.0, with alpha 1. Filterable on every device.
const DISPLAY_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
/// Bytes of one texel of each format.
const SCAN_TEXEL_BYTES: usize = 16;
#[cfg(any(test, feature = "test-utils"))]
const DISPLAY_TEXEL_BYTES: usize = 8;
/// Scan rows of one upload, so the RGBA copy on the CPU stays small.
const UPLOAD_ROWS: usize = 256;

/// The two conversions share the parameter buffer of a tile.
const _: () = assert!(size_of::<PrintParams>() <= size_of::<ConversionParams>());

/// The view shaders on one device, and the tiles of the last uploaded
/// frame.
#[derive(Debug)]
pub struct ViewPipeline {
    convert: ComputePipeline,
    print: ComputePipeline,
    convert_layout: BindGroupLayout,
    downsample: ComputePipeline,
    /// A power of two, so the mipmap blocks of a tile never cross into the
    /// next tile.
    tile_side: usize,
    curve: ReusedBuffer,
    lut: ReusedBuffer,
    /// The colors in `lut`. The pipeline keeps them, so another LUT cannot
    /// get the same address.
    lut_colors: Option<Arc<[f32]>>,
    tiles: Vec<ViewTile>,
    size: (usize, usize),
}

/// One square part of the frame; the tiles at the right and bottom edges
/// can be smaller.
#[derive(Debug)]
pub struct ViewTile {
    /// Position of the top left pixel in the frame.
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
    scan: Texture,
    display: Texture,
    params: Buffer,
}

impl ViewTile {
    /// All mipmap levels of the display texture: encoded output RGB in
    /// 0.0–1.0 as filterable `f16` values.
    pub fn display_view(&self) -> TextureView {
        self.display
            .create_view(&wgpu::TextureViewDescriptor::default())
    }

    /// One mipmap level of the display texture.
    fn level_view(&self, level: u32) -> TextureView {
        self.display.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    }
}

impl ViewPipeline {
    /// Compiles the view shaders on `device`. The tiles are as large as
    /// the device allows.
    ///
    /// # Errors
    ///
    /// Returns an error if the device cannot run compute shaders on
    /// textures.
    pub fn new(device: &Device) -> Result<Self, GpuError> {
        let limits = device.limits();
        if limits.max_storage_textures_per_shader_stage == 0
            || limits.max_compute_invocations_per_workgroup < WORKGROUP_SIDE * WORKGROUP_SIDE
        {
            return Err(GpuError::Job(
                "the window GPU cannot run compute shaders on textures".to_owned(),
            ));
        }
        build_validated(device, || {
            let convert_layout = convert_layout(device);
            Self {
                convert: layout_pipeline(
                    device,
                    &convert_layout,
                    "view conversion",
                    shaders::CONVERT_VIEW,
                ),
                print: layout_pipeline(device, &convert_layout, "view print", shaders::PRINT_VIEW),
                convert_layout,
                downsample: compute_pipeline(device, "downsample", shaders::DOWNSAMPLE),
                tile_side: largest_power_of_two(limits.max_texture_dimension_2d as usize),
                curve: ReusedBuffer::new(
                    "view tone curve",
                    BufferUsages::STORAGE.union(BufferUsages::COPY_DST),
                ),
                lut: ReusedBuffer::new(
                    "view print LUT",
                    BufferUsages::STORAGE.union(BufferUsages::COPY_DST),
                ),
                lut_colors: None,
                tiles: Vec::new(),
                size: (0, 0),
            }
        })
    }

    /// The same pipeline with tiles of at most `side` pixels (rounded down
    /// to a power of two), so a small frame can have more than one tile.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn with_tile_side(mut self, side: usize) -> Self {
        self.tile_side = self.tile_side.min(largest_power_of_two(side));
        self
    }

    /// Pixel size of the uploaded frame.
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// The tiles of the uploaded frame, row by row.
    pub fn tiles(&self) -> &[ViewTile] {
        &self.tiles
    }

    /// Frees the textures of the uploaded frame.
    pub fn clear(&mut self) {
        self.tiles.clear();
        self.size = (0, 0);
    }

    /// Copies `image` (linear camera RGB, the conversion input) to new scan
    /// textures, in place of the frame before. The display textures stay
    /// empty until [`Self::convert`] or [`Self::convert_print`].
    ///
    /// # Errors
    ///
    /// Returns an error if the device runs out of memory. Then no frame is
    /// uploaded.
    pub fn upload(
        &mut self,
        device: &Device,
        queue: &Queue,
        image: &LinearImage,
    ) -> Result<(), GpuError> {
        // Free the old frame before the new one takes memory.
        self.clear();
        let (width, height) = (image.width(), image.height());
        let side = self.tile_side;
        self.tiles = with_gpu_errors(device, || {
            (0..height)
                .step_by(side)
                .flat_map(|y| (0..width).step_by(side).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let (width, height) = (side.min(width - x), side.min(height - y));
                    let tile = ViewTile::new(device, x, y, width, height)?;
                    tile.upload(queue, image);
                    Ok(tile)
                })
                .collect()
        })?;
        self.size = (width, height);
        Ok(())
    }

    /// Converts the uploaded frame with `conversion` into the display
    /// textures and makes their mipmaps. The work is submitted to `queue`
    /// and runs before the next submitted commands, so a draw after this
    /// call sees the result.
    ///
    /// # Errors
    ///
    /// Returns an error if a GPU operation fails.
    pub fn convert(
        &mut self,
        device: &Device,
        queue: &Queue,
        conversion: &Conversion,
    ) -> Result<(), GpuError> {
        with_gpu_errors(device, || {
            let curve = self.curve.write(
                device,
                queue,
                bytemuck::cast_slice(conversion.curve.table()),
            );
            for tile in &self.tiles {
                let (width, height) = (dimension(tile.width)?, dimension(tile.height)?);
                let params = ConversionParams::new(conversion, width, height);
                queue.write_buffer(&tile.params, 0, bytemuck::bytes_of(&params));
            }
            let curve = curve.clone();
            self.fill_displays(device, queue, &self.convert, &curve);
            Ok(())
        })
    }

    /// Prints the uploaded photo with `conversion` into the display textures,
    /// as [`Self::convert`] does for a scan. If only the matrix is new, this
    /// copies no LUT to the GPU.
    ///
    /// # Errors
    ///
    /// Returns an error if the LUT has a wrong size or if a GPU operation
    /// fails.
    pub fn convert_print(
        &mut self,
        device: &Device,
        queue: &Queue,
        conversion: &PrintConversion,
    ) -> Result<(), GpuError> {
        conversion.check()?;
        // Empty until the end, so the call after an error copies the LUT again.
        let on_gpu = self.lut_colors.take();
        with_gpu_errors(device, || {
            let is_on_gpu = on_gpu.is_some_and(|colors| Arc::ptr_eq(&colors, &conversion.colors));
            if !is_on_gpu {
                let texels = conversion.texels();
                self.lut.write(device, queue, bytemuck::cast_slice(&texels));
            }
            let lut = self.lut.reserve(device, conversion.texel_bytes()).clone();
            let params = PrintParams::new(conversion);
            for tile in &self.tiles {
                queue.write_buffer(&tile.params, 0, bytemuck::bytes_of(&params));
            }
            self.fill_displays(device, queue, &self.print, &lut);
            Ok(())
        })?;
        self.lut_colors = Some(Arc::clone(&conversion.colors));
        Ok(())
    }

    /// Runs `pipeline` with its look-up `table` on each tile and makes the
    /// mipmaps. The parameters of the tiles must be written before.
    fn fill_displays(
        &self,
        device: &Device,
        queue: &Queue,
        pipeline: &ComputePipeline,
        table: &Buffer,
    ) {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for tile in &self.tiles {
            let scan = tile
                .scan
                .create_view(&wgpu::TextureViewDescriptor::default());
            let convert = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("view conversion"),
                layout: &self.convert_layout,
                entries: &[
                    texture_entry(0, &scan),
                    buffer_entry(1, table),
                    buffer_entry(2, &tile.params),
                    texture_entry(3, &tile.level_view(0)),
                ],
            });
            dispatch(&mut encoder, pipeline, &convert, (tile.width, tile.height));
            for level in 1..tile.display.mip_level_count() {
                let downsample = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("view mipmap"),
                    layout: &self.downsample.get_bind_group_layout(0),
                    entries: &[
                        texture_entry(0, &tile.level_view(level - 1)),
                        texture_entry(1, &tile.level_view(level)),
                    ],
                });
                let size = tile
                    .display
                    .size()
                    .mip_level_size(level, tile.display.dimension());
                dispatch(
                    &mut encoder,
                    &self.downsample,
                    &downsample,
                    (size.width as usize, size.height as usize),
                );
            }
        }
        queue.submit([encoder.finish()]);
    }

    /// Reads the first level of the display textures back, as one image of
    /// the frame size (RGB, the alpha left out). For tests and checks: the
    /// frame view never reads the result back.
    ///
    /// # Errors
    ///
    /// Returns an error if a GPU operation fails.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn read_display(&self, device: &Device, queue: &Queue) -> Result<LinearImage, GpuError> {
        let (width, height) = self.size;
        let mut data = vec![0.0; width * height * CHANNELS];
        for tile in &self.tiles {
            let row_bytes = (tile.width * DISPLAY_TEXEL_BYTES)
                .next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
            let size = (row_bytes * tile.height) as u64;
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("view read-back"),
                size,
                usage: BufferUsages::MAP_READ.union(BufferUsages::COPY_DST),
                mapped_at_creation: false,
            });
            let mut encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            encoder.copy_texture_to_buffer(
                tile.display.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(dimension(row_bytes)?),
                        rows_per_image: None,
                    },
                },
                tile.display.size(),
            );
            queue.submit([encoder.finish()]);
            read_back_bytes(device, &buffer, size, |bytes| {
                for (row, line) in bytes.chunks_exact(row_bytes).enumerate() {
                    let (texels, _) =
                        line[..tile.width * DISPLAY_TEXEL_BYTES].as_chunks::<DISPLAY_TEXEL_BYTES>();
                    let start = ((tile.y + row) * width + tile.x) * CHANNELS;
                    let (pixels, _) =
                        data[start..start + tile.width * CHANNELS].as_chunks_mut::<CHANNELS>();
                    for (pixel, texel) in pixels.iter_mut().zip(texels) {
                        // RGBA as little-endian `f16`; the alpha is left out.
                        for (channel, value) in pixel.iter_mut().enumerate() {
                            let half = [texel[2 * channel], texel[2 * channel + 1]];
                            *value = f16_to_f32(u16::from_le_bytes(half));
                        }
                    }
                }
            })
            .map_err(GpuError::Job)?;
        }
        LinearImage::try_new(width, height, data).map_err(|error| GpuError::Job(error.to_string()))
    }
}

impl ViewTile {
    /// Makes the empty textures of the tile at `x`, `y` of the frame.
    fn new(
        device: &Device,
        x: usize,
        y: usize,
        width: usize,
        height: usize,
    ) -> Result<Self, GpuError> {
        let size = wgpu::Extent3d {
            width: dimension(width)?,
            height: dimension(height)?,
            depth_or_array_layers: 1,
        };
        let texture = |label, format, mip_level_count, usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        Ok(Self {
            x,
            y,
            width,
            height,
            scan: texture(
                "view scan",
                SCAN_FORMAT,
                1,
                TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            ),
            display: texture(
                "view display",
                DISPLAY_FORMAT,
                size.max_mips(wgpu::TextureDimension::D2),
                TextureUsages::TEXTURE_BINDING
                    | TextureUsages::STORAGE_BINDING
                    | TextureUsages::COPY_SRC,
            ),
            params: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("view conversion parameters"),
                size: size_of::<ConversionParams>() as u64,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
        })
    }

    /// Writes the pixels of the tile from `image` to its scan texture, a
    /// band of rows at a time.
    fn upload(&self, queue: &Queue, image: &LinearImage) {
        let mut texels = Vec::with_capacity(self.width * UPLOAD_ROWS.min(self.height) * 4);
        for band in (0..self.height).step_by(UPLOAD_ROWS) {
            let rows = UPLOAD_ROWS.min(self.height - band);
            texels.clear();
            for row in self.y + band..self.y + band + rows {
                let start = (row * image.width() + self.x) * CHANNELS;
                let line = &image.data()[start..start + self.width * CHANNELS];
                for rgb in line.as_chunks::<CHANNELS>().0 {
                    texels.extend_from_slice(rgb);
                    texels.push(1.0);
                }
            }
            // Tile sides are at most 8192 pixels, far below u32::MAX.
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: band as u32,
                        z: 0,
                    },
                    ..self.scan.as_image_copy()
                },
                bytemuck::cast_slice(&texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some((self.width * SCAN_TEXEL_BYTES) as u32),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: self.width as u32,
                    height: rows as u32,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

/// Runs `work` and gives an error of the GPU in it as a result. Without this,
/// wgpu stops the program at the error.
fn with_gpu_errors<T>(
    device: &Device,
    work: impl FnOnce() -> Result<T, GpuError>,
) -> Result<T, GpuError> {
    device.push_error_scope(ErrorFilter::OutOfMemory);
    device.push_error_scope(ErrorFilter::Validation);
    let result = work();
    let validation = pollster::block_on(device.pop_error_scope());
    let memory = pollster::block_on(device.pop_error_scope());
    match validation.or(memory) {
        Some(error) => Err(GpuError::Job(error.to_string())),
        None => result,
    }
}

/// The layout of `convert_view.wgsl` and `print_view.wgsl`. The scan texture
/// is `f32`, which is not filterable without a device feature: the automatic
/// layout of wgpu would ask for a filterable texture.
fn convert_layout(device: &Device) -> BindGroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let buffer = |ty| wgpu::BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("view conversion"),
        entries: &[
            entry(
                0,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            entry(
                1,
                buffer(wgpu::BufferBindingType::Storage { read_only: true }),
            ),
            entry(2, buffer(wgpu::BufferBindingType::Uniform)),
            entry(
                3,
                wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: DISPLAY_FORMAT,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
            ),
        ],
    })
}

/// A conversion pipeline of the view with `layout`.
fn layout_pipeline(
    device: &Device,
    layout: &BindGroupLayout,
    label: &str,
    source: &str,
) -> ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[layout],
        push_constant_ranges: &[],
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    })
}

fn texture_entry(binding: u32, view: &TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn buffer_entry(binding: u32, buffer: &Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

/// Records one pass of `pipeline` over `width` × `height` texels.
fn dispatch(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &ComputePipeline,
    bind_group: &wgpu::BindGroup,
    (width, height): (usize, usize),
) {
    let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    // Tile sides are at most 8192 pixels, far below u32::MAX.
    pass.dispatch_workgroups(
        (width as u32).div_ceil(WORKGROUP_SIDE),
        (height as u32).div_ceil(WORKGROUP_SIDE),
        1,
    );
}

/// The largest power of two that is not larger than `value` (at least 1).
fn largest_power_of_two(value: usize) -> usize {
    1 << value.max(1).ilog2()
}

/// The `f32` value of an IEEE 754 half-precision value.
#[cfg(any(test, feature = "test-utils"))]
fn f16_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    sign * match exponent {
        0 => mantissa * 2.0_f32.powi(-24),
        0x1f if mantissa == 0.0 => f32::INFINITY,
        0x1f => f32::NAN,
        _ => (1.0 + mantissa / 1024.0) * 2.0_f32.powi(exponent - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_values_decode_to_f32() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0x3800), 0.5);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0001), 2.0_f32.powi(-24));
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert_eq!(f16_to_f32(0x7c00), f32::INFINITY);
    }

    #[test]
    fn tile_sides_are_powers_of_two() {
        assert_eq!(largest_power_of_two(8192), 8192);
        assert_eq!(largest_power_of_two(5000), 4096);
        assert_eq!(largest_power_of_two(1), 1);
        assert_eq!(largest_power_of_two(0), 1);
    }
}
