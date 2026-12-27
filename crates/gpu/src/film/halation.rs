//! Scatter and halation in the film.

use inverso_film_engine::film_chain::HalationGpuParams;
use wgpu::CommandEncoder;

use crate::film::blur::{Blend, GaussianComponent, MixtureBuffers, core_and_tail};
use crate::film::{ChainImages, Recorder};

impl Recorder<'_> {
    /// Scatter and halation in place in `b` (exposure). `a` is the scratch image of
    /// the blur.
    ///
    /// CPU equivalent: `apply_halation_um`.
    pub(super) fn encode_halation(
        &self,
        encoder: &mut CommandEncoder,
        halation: &HalationGpuParams,
        images: &ChainImages,
    ) {
        let blurred = self.image_buffer("blurred halation", images.b.size());
        let buffers = MixtureBuffers {
            source: &images.b,
            scratch: &images.a,
            blurred: &blurred,
        };
        let mut blur_and_blend = |components: &[GaussianComponent], blend: &Blend| {
            self.encode_gaussian_mixture(encoder, images, buffers, components);
            self.encode_blend(encoder, images.pixels(), &blurred, &images.b, blend);
        };

        if halation.scatter_amount > 0.0 {
            let scatter = core_and_tail(
                halation.scatter_core_px,
                halation.scatter_tail_px,
                halation.scatter_tail_weight,
            );
            let blend = Blend {
                keep: [1.0 - halation.scatter_amount; 3],
                gain: [halation.scatter_amount; 3],
            };
            blur_and_blend(&scatter, &blend);
        }
        let has_halation = halation.halation_a_tot.iter().any(|total| *total > 0.0);
        if halation.halation_n_bounces > 0 && has_halation {
            blur_and_blend(&halation_bounces(halation), &halation_blend(halation));
        }
    }
}

/// One Gaussian for each bounce. The weights decay and have a sum of 1.
fn halation_bounces(halation: &HalationGpuParams) -> Vec<GaussianComponent> {
    let decay = |bounce: u32| halation.halation_bounce_decay.powi(bounce as i32);
    let bounces = 0..halation.halation_n_bounces;
    let sum: f32 = bounces.clone().map(decay).sum();
    bounces
        .map(|bounce| GaussianComponent {
            sigma_px: halation
                .halation_first_sigma_px
                .map(|sigma| sigma * (bounce as f32 + 1.0).sqrt()),
            weight: [decay(bounce) / sum; 3],
        })
        .collect()
}

/// `image = (image + strength * blurred) / (1 + strength)`, or without the
/// division when the renormalization is off.
fn halation_blend(halation: &HalationGpuParams) -> Blend {
    let strength = halation.halation_a_tot;
    let keep = strength.map(|strength| {
        if halation.halation_renormalize {
            1.0 / (1.0 + strength)
        } else {
            1.0
        }
    });
    // As on the CPU, a channel without a blur width gets no halation.
    let gain = std::array::from_fn(|channel| {
        if halation.halation_first_sigma_px[channel] > 0.0 {
            strength[channel] * keep[channel]
        } else {
            0.0
        }
    });
    Blend { keep, gain }
}
