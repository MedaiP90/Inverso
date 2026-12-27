//! Blur with a sum of Gaussians, with its own widths and weights for each channel.
//!
//! All blurs of the chain use it. The filters come from the film engine, so the
//! result agrees with the CPU path.

use inverso_film_engine::math::gaussian::{
    EXPONENTIAL_GAUSSIAN_FIT, GaussianFilter, RecursiveCoefficients,
};
use wgpu::Buffer;

use crate::film::compute_pass::ComputePass;
use crate::film::{ChainImages, ChainRunner, Result, TILE_SIZE};
use crate::pixels::vec4;
use crate::shaders::film as shaders;

/// Workgroup size of `recursive_gaussian_blur.wgsl`, in image lines.
const LINES_PER_WORKGROUP: u32 = 64;

/// One Gaussian of a mixture. The arrays have one value for each channel.
pub(super) struct GaussianComponent {
    pub(super) sigma_px: [f32; 3],
    pub(super) weight: [f32; 3],
}

/// A Gaussian core plus an exponential tail, as `exponential_filter_channel` of the
/// film engine.
pub(super) fn core_and_tail(
    core_px: [f32; 3],
    tail_px: [f32; 3],
    tail_weight: [f32; 3],
) -> Vec<GaussianComponent> {
    let core = GaussianComponent {
        sigma_px: core_px,
        weight: tail_weight.map(|weight| 1.0 - weight),
    };
    let tail = EXPONENTIAL_GAUSSIAN_FIT
        .iter()
        .map(|(amplitude, sigma_ratio)| GaussianComponent {
            sigma_px: tail_px.map(|decay| decay * *sigma_ratio as f32),
            weight: tail_weight.map(|weight| weight * *amplitude as f32),
        });
    std::iter::once(core).chain(tail).collect()
}

/// Images of one blur.
#[derive(Clone, Copy)]
pub(super) struct MixtureBuffers<'a> {
    pub(super) source: &'a Buffer,
    /// Receives the intermediate results. Its content is lost.
    pub(super) scratch: &'a Buffer,
    /// Receives the sum of the blurred images. It can be `source` only if there is
    /// one Gaussian with one width.
    pub(super) blurred: &'a Buffer,
}

impl<'a> MixtureBuffers<'a> {
    pub(super) fn in_place(image: &'a Buffer, scratch: &'a Buffer) -> Self {
        Self {
            source: image,
            scratch,
            blurred: image,
        }
    }
}

/// Factors of `target = keep * target + gain * source`, for each channel.
pub(super) struct Blend {
    pub(super) keep: [f32; 3],
    pub(super) gain: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct RecursiveBlurParams {
    width: u32,
    height: u32,
    vertical: u32,
    accumulate: u32,
    a: [f32; 4],
    b1: [f32; 4],
    b2: [f32; 4],
    b3: [f32; 4],
    weight: [f32; 4],
}

/// One axis of a blur with a kernel.
struct KernelPass<'a> {
    /// The weights of the three channels. The length is odd.
    kernel: &'a [[f32; 4]],
    vertical: bool,
    /// Add to `output`, and do not overwrite it.
    accumulate: bool,
    input: &'a Buffer,
    output: &'a Buffer,
}

/// The channels of one Gaussian, divided by the filter that they use. A channel
/// that is absent has the weight 0 in the passes of that filter.
#[derive(Default)]
struct ChannelFilters {
    kernels: [Option<Vec<f32>>; 3],
    recursive: [Option<RecursiveCoefficients>; 3],
}

impl ChannelFilters {
    fn new(component: &GaussianComponent) -> Self {
        let mut filters = Self::default();
        for channel in 0..3 {
            if component.weight[channel] == 0.0 {
                continue;
            }
            match GaussianFilter::for_sigma(component.sigma_px[channel]) {
                GaussianFilter::Kernel(kernel) => filters.kernels[channel] = Some(kernel),
                GaussianFilter::Recursive(coefficients) => {
                    filters.recursive[channel] = Some(coefficients);
                }
            }
        }
        filters
    }
}

/// Puts the kernels in the `vec4` layout of the shader, multiplied by `weight`.
/// Zeros pad the shorter kernels on both sides.
fn weighted_kernel(kernels: &[Option<Vec<f32>>; 3], weight: [f32; 3]) -> Vec<[f32; 4]> {
    let length = kernels.iter().flatten().map(Vec::len).max().unwrap_or(1);
    let mut texels = vec![[0.0; 4]; length];
    for (channel, kernel) in kernels.iter().enumerate() {
        let Some(kernel) = kernel else { continue };
        let padding = (length - kernel.len()) / 2;
        for (texel, value) in texels[padding..].iter_mut().zip(kernel) {
            texel[channel] = value * weight[channel];
        }
    }
    texels
}

impl ChainRunner<'_> {
    /// Blurs all channels with one width.
    pub(super) fn run_blur(
        &self,
        images: &ChainImages,
        buffers: MixtureBuffers<'_>,
        sigma_px: f32,
    ) -> Result {
        let component = GaussianComponent {
            sigma_px: [sigma_px; 3],
            weight: [1.0; 3],
        };
        self.run_gaussian_mixture(images, buffers, &[component])
    }

    /// Blurs `buffers.source` with each component and writes the sum to
    /// `buffers.blurred`.
    pub(super) fn run_gaussian_mixture(
        &self,
        images: &ChainImages,
        buffers: MixtureBuffers<'_>,
        components: &[GaussianComponent],
    ) -> Result {
        // The first blur overwrites the old content of `blurred`.
        self.run_components(images, buffers, components, false)
    }

    /// The same as [`Self::run_gaussian_mixture`], but adds the sum to the content of
    /// `buffers.blurred`.
    pub(super) fn add_gaussian_mixture(
        &self,
        images: &ChainImages,
        buffers: MixtureBuffers<'_>,
        components: &[GaussianComponent],
    ) -> Result {
        self.run_components(images, buffers, components, true)
    }

    fn run_components(
        &self,
        images: &ChainImages,
        buffers: MixtureBuffers<'_>,
        components: &[GaussianComponent],
        mut accumulate: bool,
    ) -> Result {
        for component in components {
            let filters = ChannelFilters::new(component);
            let weight = component.weight;
            if filters.kernels.iter().any(Option::is_some) {
                let horizontal = KernelPass {
                    kernel: &weighted_kernel(&filters.kernels, [1.0; 3]),
                    vertical: false,
                    accumulate: false,
                    input: buffers.source,
                    output: buffers.scratch,
                };
                self.run_kernel_pass(images, &horizontal)?;
                let vertical = KernelPass {
                    kernel: &weighted_kernel(&filters.kernels, weight),
                    vertical: true,
                    accumulate,
                    input: buffers.scratch,
                    output: buffers.blurred,
                };
                self.run_kernel_pass(images, &vertical)?;
                accumulate = true;
            }
            if filters.recursive.iter().any(Option::is_some) {
                let params = recursive_blur_params(images, &filters.recursive, weight, accumulate);
                self.run_recursive_blur(images, buffers, params)?;
                accumulate = true;
            }
        }
        Ok(())
    }

    fn run_kernel_pass(&self, images: &ChainImages, pass: &KernelPass<'_>) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            width: u32,
            height: u32,
            radius: u32,
            vertical: u32,
            accumulate: u32,
            padding: [u32; 3],
        }
        let kernel = self.storage_buffer("blur kernel", pass.kernel.as_flattened())?;
        let pass = ComputePass {
            label: "film kernel blur",
            shader: shaders::KERNEL_BLUR,
            params: Params {
                width: images.width,
                height: images.height,
                radius: (pass.kernel.len() / 2) as u32,
                vertical: u32::from(pass.vertical),
                accumulate: u32::from(pass.accumulate),
                padding: [0; 3],
            },
            buffers: &[pass.input, &kernel, pass.output],
            workgroups: (
                images.width.div_ceil(TILE_SIZE),
                images.height.div_ceil(TILE_SIZE),
            ),
        };
        self.run_pass(&pass)
    }

    fn run_recursive_blur(
        &self,
        images: &ChainImages,
        buffers: MixtureBuffers<'_>,
        params: RecursiveBlurParams,
    ) -> Result {
        // A pass must not bind one image to read and to write, and the source can
        // be the output. So the image that a pass does not use is this buffer.
        let unused = self.storage_buffer("unused blur image", &[0.0])?;
        for (vertical, lines, bound) in [
            (0, images.height, [buffers.source, buffers.scratch, &unused]),
            (1, images.width, [&unused, buffers.scratch, buffers.blurred]),
        ] {
            let pass = ComputePass {
                label: "film recursive blur",
                shader: shaders::RECURSIVE_BLUR,
                params: RecursiveBlurParams { vertical, ..params },
                buffers: &bound,
                workgroups: (lines.div_ceil(LINES_PER_WORKGROUP), 1),
            };
            self.run_pass(&pass)?;
        }
        Ok(())
    }

    /// Calculates `target = keep * target + gain * source` for each channel.
    pub(super) fn run_blend(
        &self,
        pixels: u32,
        source: &Buffer,
        target: &Buffer,
        blend: &Blend,
    ) -> Result {
        #[repr(C)]
        #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
        struct Params {
            pixels: u32,
            padding: [u32; 3],
            keep: [f32; 4],
            gain: [f32; 4],
        }
        let pass = ComputePass {
            label: "film blend",
            shader: shaders::BLEND,
            params: Params {
                pixels,
                padding: [0; 3],
                keep: vec4(blend.keep),
                gain: vec4(blend.gain),
            },
            buffers: &[source, target],
            workgroups: self.item_workgroups(pixels),
        };
        self.run_pass(&pass)
    }
}

fn recursive_blur_params(
    images: &ChainImages,
    coefficients: &[Option<RecursiveCoefficients>; 3],
    weight: [f32; 3],
    accumulate: bool,
) -> RecursiveBlurParams {
    let mut params = RecursiveBlurParams {
        width: images.width,
        height: images.height,
        vertical: 0,
        accumulate: u32::from(accumulate),
        a: [0.0; 4],
        b1: [0.0; 4],
        b2: [0.0; 4],
        b3: [0.0; 4],
        weight: [0.0; 4],
    };
    for (channel, coefficients) in coefficients.iter().enumerate() {
        let Some(RecursiveCoefficients { b1, b2, b3, .. }) = *coefficients else {
            continue;
        };
        // Calculated again in f32, so that a constant image keeps its value.
        params.a[channel] = 1.0 - b1 - b2 - b3;
        params.b1[channel] = b1;
        params.b2[channel] = b2;
        params.b3[channel] = b3;
        params.weight[channel] = weight[channel];
    }
    params
}
