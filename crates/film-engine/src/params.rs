//! Runtime parameters for the film simulation pipeline.
//!
//! Mirrors Python `params_schema.py`. Every field has a sensible default
//! matching the Python implementation.

#[derive(Debug, Clone)]
pub struct CameraParams {
    pub lens_blur_um: f32,
    pub film_format_mm: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        Self {
            lens_blur_um: 0.0,
            film_format_mm: 35.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnlargerParams {
    pub illuminant: String,
    pub print_exposure: f32,
    pub y_filter_shift: f32,
    pub m_filter_shift: f32,
    pub y_filter_neutral: f32,
    pub m_filter_neutral: f32,
    pub c_filter_neutral: f32,
}

impl Default for EnlargerParams {
    fn default() -> Self {
        Self {
            illuminant: "TH-KG3".into(),
            print_exposure: 1.0,
            y_filter_shift: 0.0,
            m_filter_shift: 0.0,
            y_filter_neutral: 55.0,
            m_filter_neutral: 65.0,
            c_filter_neutral: 0.0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScannerParams {
    pub lens_blur: f32,
    pub unsharp_mask: [f32; 2],
}

impl Default for ScannerParams {
    fn default() -> Self {
        Self {
            lens_blur: 0.0,
            unsharp_mask: [0.7, 0.7],
        }
    }
}

#[derive(Debug, Clone)]
pub struct GrainParams {
    pub active: bool,
    // f64 to preserve Python JSON precision through the Poisson/Binomial
    // RNG pipeline — the f32 truncation of these values shifts the
    // Poisson lambda by ~5e-8 and produces a different RNG stream.
    pub agx_particle_area_um2: f64,
    pub agx_particle_scale: [f64; 3],
    pub density_min: [f64; 3],
    pub uniformity: [f64; 3],
    pub blur: f32,
    pub n_sub_layers: u32,
    /// One shared noise field across all channels instead of independent
    /// per-channel RNG streams. Set by the pipeline for B&W films
    /// (upstream n_channels==1 has a single emulsion); not user-facing.
    pub monochrome: bool,
}

impl GrainParams {
    /// The settings that the grain model of the CPU uses.
    pub fn to_model(&self) -> crate::model::grain::Grain {
        crate::model::grain::Grain {
            particle_area_um2: self.agx_particle_area_um2,
            particle_scale: self.agx_particle_scale,
            density_min: self.density_min,
            uniformity: self.uniformity,
            blur: self.blur,
            n_sub_layers: self.n_sub_layers,
            monochrome: self.monochrome,
        }
    }
}

impl Default for GrainParams {
    fn default() -> Self {
        Self {
            active: true,
            agx_particle_area_um2: 0.2,
            agx_particle_scale: [1.6, 1.6, 3.2],
            density_min: [0.03, 0.03, 0.03],
            uniformity: [0.97, 0.99, 0.97],
            blur: 0.65,
            n_sub_layers: 1,
            monochrome: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HalationParams {
    pub active: bool,
    // f64 to match Python's `np.asarray(..., dtype=np.float64)` —
    // f32 storage truncates ~7 decimals which shifts every sigma/lambda
    // by ~3e-8, accumulating through Gaussian/exponential kernels.
    pub scatter_amount: f64,
    pub scatter_spatial_scale: f64,
    pub halation_amount: f64,
    pub halation_spatial_scale: f64,
    pub scatter_core_um: [f64; 3],
    pub scatter_tail_um: [f64; 3],
    pub scatter_tail_weight: [f64; 3],
    pub boost_ev: f32,
    pub boost_range: f32,
    pub protect_ev: f32,
    pub halation_strength: [f64; 3],
    pub halation_first_sigma_um: [f64; 3],
    pub halation_n_bounces: u32,
    pub halation_bounce_decay: f64,
    pub halation_renormalize: bool,
}

impl HalationParams {
    /// The scatter and halation settings, without the highlight boost.
    pub fn to_model(&self) -> crate::model::diffusion::Halation {
        crate::model::diffusion::Halation {
            scatter_amount: self.scatter_amount,
            scatter_spatial_scale: self.scatter_spatial_scale,
            scatter_core_um: self.scatter_core_um,
            scatter_tail_um: self.scatter_tail_um,
            scatter_tail_weight: self.scatter_tail_weight,
            halation_amount: self.halation_amount,
            halation_spatial_scale: self.halation_spatial_scale,
            halation_strength: self.halation_strength,
            halation_first_sigma_um: self.halation_first_sigma_um,
            halation_n_bounces: self.halation_n_bounces,
            halation_bounce_decay: self.halation_bounce_decay,
            halation_renormalize: self.halation_renormalize,
        }
    }
}

impl Default for HalationParams {
    fn default() -> Self {
        Self {
            active: true,
            scatter_amount: 1.0,
            scatter_spatial_scale: 1.0,
            halation_amount: 1.0,
            halation_spatial_scale: 1.0,
            scatter_core_um: [2.2, 2.0, 1.6],
            scatter_tail_um: [9.3, 9.7, 9.1],
            scatter_tail_weight: [0.78, 0.65, 0.67],
            boost_ev: 0.0,
            boost_range: 0.3,
            protect_ev: 4.0,
            halation_strength: [0.05, 0.015, 0.0],
            halation_first_sigma_um: [65.0, 65.0, 65.0],
            halation_n_bounces: 3,
            halation_bounce_decay: 0.5,
            halation_renormalize: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DirCouplersParams {
    pub active: bool,
    // f64 throughout — Python reads these as JSON floats (f64). The
    // f32 truncation of values like 0.341 (→ 0.3409999907... in f32 vs
    // 0.341 = 0.34100000000000003 in f64) shifts every coupler weight
    // and diffusion sigma by ~3e-8 and amplifies through the per-channel
    // density correction.
    pub amount: f64,
    pub inhibition_samelayer: f64,
    pub inhibition_interlayer: f64,
    pub gamma_samelayer_rgb: [f64; 3],
    pub gamma_interlayer_r_to_gb: [f64; 2],
    pub gamma_interlayer_g_to_rb: [f64; 2],
    pub gamma_interlayer_b_to_rg: [f64; 2],
    pub diffusion_size_um: f64,
    pub diffusion_tail_um: f64,
    pub diffusion_tail_weight: f64,
}

impl Default for DirCouplersParams {
    fn default() -> Self {
        Self {
            active: true,
            amount: 1.0,
            inhibition_samelayer: 1.0,
            inhibition_interlayer: 1.0,
            gamma_samelayer_rgb: [0.341, 0.324, 0.273],
            gamma_interlayer_r_to_gb: [0.355, 0.305],
            gamma_interlayer_g_to_rb: [0.154, 0.358],
            gamma_interlayer_b_to_rg: [0.171, 0.225],
            diffusion_size_um: 20.0,
            diffusion_tail_um: 200.0,
            diffusion_tail_weight: 0.06,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GlareParams {
    pub active: bool,
    pub percent: f32,
    pub roughness: f32,
    pub blur: f32,
}

impl Default for GlareParams {
    fn default() -> Self {
        Self {
            active: true,
            percent: 0.03,
            roughness: 0.7,
            blur: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FilmRenderingParams {
    pub density_curve_gamma: f32,
    pub grain: GrainParams,
    pub halation: HalationParams,
    pub dir_couplers: DirCouplersParams,
}

impl Default for FilmRenderingParams {
    fn default() -> Self {
        Self {
            density_curve_gamma: 1.0,
            grain: GrainParams::default(),
            halation: HalationParams::default(),
            dir_couplers: DirCouplersParams::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrintRenderingParams {
    pub density_curve_gamma: f32,
    pub glare: GlareParams,
}

impl Default for PrintRenderingParams {
    fn default() -> Self {
        Self {
            density_curve_gamma: 1.0,
            glare: GlareParams::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct IoParams {
    pub input_color_space: String,
    pub output_color_space: String,
    /// Encode the output with the sRGB curve. This is the only curve that the
    /// pipeline has, and it is not correct for Adobe RGB. For `Display P3` and
    /// `Adobe RGB (1998)`, the caller must set this to `false` and encode the image.
    pub output_cctf_encoding: bool,
    pub scan_film: bool,
    pub output_gamut_compress: OutputGamutCompressParams,
    pub input_gamut_compress: InputGamutCompressParams,
}

impl Default for IoParams {
    fn default() -> Self {
        Self {
            input_color_space: "ProPhoto RGB".into(),
            output_color_space: "sRGB".into(),
            output_cctf_encoding: true,
            scan_film: false,
            output_gamut_compress: OutputGamutCompressParams::default(),
            input_gamut_compress: InputGamutCompressParams::default(),
        }
    }
}

/// Input gamut compression config — mirrors upstream `InputGamutCompressSpec`.
/// Baked into the tc_lut at build time, so the per-pixel path stays
/// compression-agnostic. It is the ACES-RGC-style radial compression toward the
/// spectral locus.
#[derive(Debug, Clone, PartialEq)]
pub struct InputGamutCompressParams {
    pub knee: [f32; 3],
}

impl Default for InputGamutCompressParams {
    fn default() -> Self {
        Self {
            knee: [0.0, 1.0, 6.0],
        }
    }
}

/// Output gamut compression config — mirrors upstream `OutputGamutCompressSpec`.
/// It is the CAM16-UCS chroma knee + one-sided lightness roll-off.
#[derive(Debug, Clone)]
pub struct OutputGamutCompressParams {
    pub knee: [f32; 3],
    pub lightness_compression: Option<[f32; 3]>,
}

impl Default for OutputGamutCompressParams {
    fn default() -> Self {
        Self {
            knee: [0.0, 1.0, 6.0],
            lightness_compression: Some([0.7, 1.0, 2.2]),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsParams {
    pub use_enlarger_lut: bool,
    pub use_scanner_lut: bool,
    pub lut_resolution: u32,
}

impl Default for SettingsParams {
    fn default() -> Self {
        Self {
            use_enlarger_lut: false,
            use_scanner_lut: false,
            lut_resolution: 17,
        }
    }
}

/// Top-level runtime parameters. Combines all sub-parameter groups.
#[derive(Debug, Clone, Default)]
pub struct RuntimeParams {
    pub camera: CameraParams,
    pub enlarger: EnlargerParams,
    pub scanner: ScannerParams,
    pub film_render: FilmRenderingParams,
    pub print_render: PrintRenderingParams,
    pub io: IoParams,
    pub settings: SettingsParams,
}
