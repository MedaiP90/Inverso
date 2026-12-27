//! Output gamut compression — port of the `cam16ucs` method of upstream spektrafilm's
//! `utils/gamut_compression.compress_rgb`.
//!
//! The scan produces linear RGB in the output color space. Colors
//! outside the output cube would otherwise be hard-clipped to `[0, 1]` at
//! encode. The compressor instead reduces *perceptual chroma*
//! smoothly: linear RGB → XYZ → CAM16-UCS `(L, C, h)`, look up the
//! max in-gamut chroma `C_max(L, h)` for the output cube, apply a Reinhard
//! knee to `C / C_max`, and reconstruct — preserving hue and
//! lightness. A one-sided lightness compression first rolls super-bright
//! highlights (`L > white`) back into range.
//!
//! It supports sRGB, Display P3, and Adobe RGB output.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::math::colorspace::{self, CAT16, CAT16_INVERSE, ColorSpace};
use crate::math::matrix::matrix_vector_product;

use crate::params::OutputGamutCompressParams;

// sRGB linear RGB ↔ XYZ (colour-science's rounded sRGB matrices, D65; no CAT
// since the conversion uses the colourspace's own whitepoint).
const SRGB_RGB_TO_XYZ: [[f64; 3]; 3] = [
    [0.4124, 0.3576, 0.1805],
    [0.2126, 0.7152, 0.0722],
    [0.0193, 0.1192, 0.9505],
];
const SRGB_XYZ_TO_RGB: [[f64; 3]; 3] = [
    [3.2406, -1.5372, -0.4986],
    [-0.9689, 1.8758, 0.0415],
    [0.0557, -0.204, 1.057],
];
// D65 whitepoint as XYZ at Y=1, from the exact xy = (0.3127, 0.329)
// — matches colour's `_xy_to_xyz_unit_y(whitepoint)`. All cubes have this white.
const D65_WHITE_XYZ: [f64; 3] = [0.3127 / 0.329, 1.0, (1.0 - 0.3127 - 0.329) / 0.329];

// C_max(L, h) table grid dims, matching `_OKLCH_CMAX_TABLE_N_*`.
const N_L: usize = 64;
const N_H: usize = 720;
const N_BISECT: usize = 18;
/// Lightness-axis bounds of the `C_max` table.
const L_MIN: f64 = 1.0;
const L_MAX: f64 = 110.0;
/// Upper limit of the chroma search. It is above the chroma of all output cubes.
const CHROMA_UPPER: f64 = 150.0;
/// Number of the CAM16-UCS method in `gamut_compress.wgsl`.
const CAM16UCS_GPU_MODE: u32 = 3;

/// Smooth Reinhard knee on normalized distance: identity below `threshold`,
/// asymptotic at `limit` above it. Matches the ACES RGC v1.3 reference.
#[inline]
pub(crate) fn reinhard_knee(d: f64, threshold: f64, limit: f64, power: f64) -> f64 {
    if d > threshold {
        let scale = limit - threshold;
        let x = (d - threshold) / scale;
        let y = x / (1.0 + x.powf(power)).powf(1.0 / power);
        threshold + scale * y
    } else {
        d
    }
}

#[inline]
fn h_grid(j: usize) -> f64 {
    // linspace(-pi, pi, N_H, endpoint=False)
    -std::f64::consts::PI + (2.0 * std::f64::consts::PI) * (j as f64) / (N_H as f64)
}

/// Output RGB cube of the compressor. All three have the D65 white.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum Cube {
    Srgb,
    DisplayP3,
    AdobeRgb,
}

impl Cube {
    /// The cube of an output color space. `None` if the compressor does not
    /// support the space.
    fn of(color_space: ColorSpace) -> Option<Self> {
        match color_space {
            ColorSpace::Srgb => Some(Self::Srgb),
            ColorSpace::DisplayP3 => Some(Self::DisplayP3),
            ColorSpace::AdobeRgb => Some(Self::AdobeRgb),
            ColorSpace::ProPhotoRgb => None,
        }
    }
    /// Linear RGB → XYZ matrix.
    #[inline]
    fn rgb_to_xyz(self) -> &'static [[f64; 3]; 3] {
        match self {
            Self::Srgb => &SRGB_RGB_TO_XYZ,
            Self::DisplayP3 => &colorspace::DISPLAY_P3_TO_XYZ_F64,
            Self::AdobeRgb => &colorspace::ADOBE_RGB_TO_XYZ_F64,
        }
    }
    /// XYZ → linear RGB matrix.
    #[inline]
    fn xyz_to_rgb(self) -> &'static [[f64; 3]; 3] {
        match self {
            Self::Srgb => &SRGB_XYZ_TO_RGB,
            Self::DisplayP3 => &colorspace::XYZ_TO_DISPLAY_P3_F64,
            Self::AdobeRgb => &colorspace::XYZ_TO_ADOBE_RGB_F64,
        }
    }
    /// Linear RGB → CAM16-UCS `[L, a, b]`.
    #[inline]
    fn rgb_to_lab(self, rgb: [f64; 3]) -> [f64; 3] {
        xyz_to_cam16ucs(matrix_vector_product(self.rgb_to_xyz(), rgb))
    }
    /// CAM16-UCS `[L, a, b]` → linear RGB.
    #[inline]
    fn lab_to_rgb(self, lab: [f64; 3]) -> [f64; 3] {
        matrix_vector_product(self.xyz_to_rgb(), cam16ucs_to_xyz(lab))
    }
}

/// Pre-computed output gamut compressor for a fixed output color space.
#[derive(Clone)]
pub struct OutputGamutCompress {
    /// The output cube. `None` for an output space that the compressor does not
    /// support: the colors then pass through unchanged.
    cube: Option<Cube>,
    knee: (f64, f64, f64),
    lightness: Option<(f64, f64, f64)>,
    /// CAM16-UCS lightness of the output white (~100).
    l_white: f64,
    /// `C_max(L, h)` table, row-major `[N_L][N_H]`. Empty without a cube.
    /// Shared via the process-wide cache — the table depends only on the
    /// output cube, and the ~105 ms bisection would otherwise re-run on every
    /// pipeline build.
    cmax: Arc<Vec<f64>>,
}

impl OutputGamutCompress {
    pub fn is_active(&self) -> bool {
        self.cube.is_some()
    }

    /// Build from params for the given output color space. For a space that is not
    /// sRGB, Display P3, or Adobe RGB, log an error and let the colors pass through.
    pub fn build(params: &OutputGamutCompressParams, output_color_space: ColorSpace) -> Self {
        let cube = Cube::of(output_color_space);
        if cube.is_none() {
            tracing::error!(
                output = ?output_color_space,
                "output gamut compression: only sRGB, Display P3, and Adobe RGB (1998) output are supported; disabling"
            );
        }
        let [threshold, limit, power] = params.knee.map(f64::from);
        Self {
            cube,
            knee: (threshold, limit, power),
            lightness: params
                .lightness_compression
                .map(|l| (l[0] as f64, l[1] as f64, l[2] as f64)),
            // The white is the exact D65 chromaticity (matching Python's
            // `_output_cs_whitepoint_xyz` → `_xy_to_xyz_unit_y`), NOT the
            // rounded sRGB matrix's column sums.
            l_white: xyz_to_cam16ucs(D65_WHITE_XYZ)[0],
            cmax: cube.map(cmax_table_cached).unwrap_or_default(),
        }
    }

    /// GPU-pass inputs for the active compressor (mode id matching
    /// `gamut_compress.wgsl`, knee/lightness coefficients, table geometry,
    /// the baked `C_max` table, and the matrices of the output space). `None`
    /// when the compressor does not support the output space.
    pub fn gpu_params(&self) -> Option<crate::backend::GamutGpuParams<'_>> {
        let cube = self.cube?;
        Some(crate::backend::GamutGpuParams {
            mode: CAM16UCS_GPU_MODE,
            knee: [self.knee.0 as f32, self.knee.1 as f32, self.knee.2 as f32],
            lightness: self
                .lightness
                .map(|(t, l, p)| [t as f32, l as f32, p as f32]),
            l_white: self.l_white as f32,
            l_min: L_MIN as f32,
            l_max: L_MAX as f32,
            cmax: &self.cmax,
            n_l: N_L as u32,
            n_h: N_H as u32,
            rgb_to_xyz: cube.rgb_to_xyz(),
            xyz_to_rgb: cube.xyz_to_rgb(),
        })
    }

    /// Bilinear `C_max(L, h)` lookup (L clamped, h wraps).
    #[inline]
    fn c_max_lookup(&self, l: f64, h: f64) -> f64 {
        let l = l.clamp(L_MIN, L_MAX);
        let h_step = h_grid(1) - h_grid(0);
        let h_idx = (h - h_grid(0)) / h_step;
        let h_floor = h_idx.floor();
        let h_lo = (h_floor as i64).rem_euclid(N_H as i64) as usize;
        let h_hi = (h_lo + 1) % N_H;
        let h_frac = h_idx - h_floor;

        let l_idx = (l - L_MIN) / (L_MAX - L_MIN) * ((N_L - 1) as f64);
        let l_lo = (l_idx.floor() as i64).clamp(0, (N_L - 2) as i64) as usize;
        let l_hi = l_lo + 1;
        let l_frac = l_idx - l_lo as f64;

        let t = &self.cmax;
        let v00 = t[l_lo * N_H + h_lo];
        let v01 = t[l_lo * N_H + h_hi];
        let v10 = t[l_hi * N_H + h_lo];
        let v11 = t[l_hi * N_H + h_hi];
        v00 * (1.0 - l_frac) * (1.0 - h_frac)
            + v01 * (1.0 - l_frac) * h_frac
            + v10 * l_frac * (1.0 - h_frac)
            + v11 * l_frac * h_frac
    }

    /// Compress a single linear output-RGB pixel. Identity when inactive.
    #[inline]
    pub fn compress(&self, rgb: [f64; 3]) -> [f64; 3] {
        let Some(cube) = self.cube else {
            return rgb;
        };
        let lab = cube.rgb_to_lab(rgb);
        // One-sided lightness compression first (so C_max is looked up at the
        // corrected L), normalized by the perceptual white.
        let mut l = lab[0];
        if let Some((t, lim, p)) = self.lightness {
            l = reinhard_knee(l / self.l_white, t, lim, p) * self.l_white;
        }
        let a = lab[1];
        let b = lab[2];
        let c = a.hypot(b);
        let h = b.atan2(a);
        let c_max = self.c_max_lookup(l, h);
        let safe = c_max.max(1e-9);
        let d_comp = reinhard_knee(c / safe, self.knee.0, self.knee.1, self.knee.2);
        let c_new = d_comp * safe;
        cube.lab_to_rgb([l, c_new * h.cos(), c_new * h.sin()])
    }
}

// ─────────────────────────────────────────────────────────────────────────
// CAM16-UCS.
//
// Fixed viewing conditions: XYZ_w = output (D65) white, L_A = 64 cd/m²,
// Y_b = 20, Average surround. Every viewing-condition-dependent quantity is
// therefore constant and precomputed (extracted from colour-science). The
// per-pixel path is the CIECAM16 forward/inverse + the Luo 2006 UCS transform.
// XYZ here is at Y=1; CIECAM16 works in the Y=100 domain, hence the ×/÷100.
// ─────────────────────────────────────────────────────────────────────────
const CAM16_D_RGB: [f64; 3] = [1.0228770275436545, 0.9852074782801457, 0.9285450586783286];
const CAM16_F_L: f64 = 0.6839903845696502;
const CAM16_N: f64 = 0.2;
const CAM16_N_BB: f64 = 1.0003040045593807;
const CAM16_N_CB: f64 = 1.0003040045593807;
const CAM16_Z: f64 = 1.9272135954999579;
const CAM16_A_W: f64 = 37.16907530221132;
const CAM16_C: f64 = 0.69;
const CAM16_N_C: f64 = 1.0;
// Luo 2006 CAM16-UCS coefficients (K_L=1.0, c1, c2).
const UCS_C1: f64 = 0.007;
const UCS_C2: f64 = 0.0228;

#[inline]
fn atan2_deg(y: f64, x: f64) -> f64 {
    y.atan2(x).to_degrees().rem_euclid(360.0)
}

#[inline]
fn cam16_padc_forward(rgb: [f64; 3]) -> [f64; 3] {
    let mut out = [0.0f64; 3];
    for i in 0..3 {
        let flr = (CAM16_F_L * rgb[i].abs() / 100.0).powf(0.42);
        out[i] = 400.0 * rgb[i].signum() * flr / (27.13 + flr) + 0.1;
    }
    out
}

#[inline]
fn cam16_padc_inverse(rgb: [f64; 3]) -> [f64; 3] {
    let mut out = [0.0f64; 3];
    for i in 0..3 {
        let d = rgb[i] - 0.1;
        let base = (27.13 * d.abs()) / (400.0 - d.abs());
        out[i] = d.signum() * 100.0 / CAM16_F_L * base.powf(1.0 / 0.42);
    }
    out
}

/// XYZ (Y=1) → CAM16-UCS `(Jp, ap, bp)`.
fn xyz_to_cam16ucs(xyz: [f64; 3]) -> [f64; 3] {
    let xyz100 = [xyz[0] * 100.0, xyz[1] * 100.0, xyz[2] * 100.0];
    let rgb = matrix_vector_product(&CAT16, xyz100);
    let rgb_c = [
        rgb[0] * CAM16_D_RGB[0],
        rgb[1] * CAM16_D_RGB[1],
        rgb[2] * CAM16_D_RGB[2],
    ];
    let [ra, ga, ba] = cam16_padc_forward(rgb_c);
    let a = ra - 12.0 * ga / 11.0 + ba / 11.0;
    let b = (ra + ga - 2.0 * ba) / 9.0;
    let h = atan2_deg(b, a);
    let e_t = 0.25 * ((2.0 + h * std::f64::consts::PI / 180.0).cos() + 3.8);
    let a_resp = (2.0 * ra + ga + ba / 20.0 - 0.305) * CAM16_N_BB;
    let jj = 100.0 * (a_resp / CAM16_A_W).powf(CAM16_C * CAM16_Z);
    let denom = ra + ga + 21.0 * ba / 20.0;
    let t = if denom != 0.0 {
        (50000.0 / 13.0) * CAM16_N_C * CAM16_N_CB * (e_t * (a * a + b * b).sqrt()) / denom
    } else {
        0.0
    };
    let cc = t.powf(0.9) * (jj / 100.0).powf(0.5) * (1.64 - 0.29f64.powf(CAM16_N)).powf(0.73);
    let m = cc * CAM16_F_L.powf(0.25);
    let jp = (1.0 + 100.0 * UCS_C1) * jj / (1.0 + UCS_C1 * jj);
    let mp = (1.0 / UCS_C2) * (1.0 + UCS_C2 * m).ln();
    let hr = h * std::f64::consts::PI / 180.0;
    [jp, mp * hr.cos(), mp * hr.sin()]
}

/// CAM16-UCS `(Jp, ap, bp)` → XYZ (Y=1).
fn cam16ucs_to_xyz(jab: [f64; 3]) -> [f64; 3] {
    let [jp, ap, bp] = jab;
    let mp = (ap * ap + bp * bp).sqrt();
    let h = atan2_deg(bp, ap);
    let jj = jp / ((1.0 + 100.0 * UCS_C1) - UCS_C1 * jp);
    let m = ((UCS_C2 * mp).exp() - 1.0) / UCS_C2;
    let cc = m / CAM16_F_L.powf(0.25);
    let j_prime = jj.max(f64::EPSILON);
    let t = (cc / ((j_prime / 100.0).sqrt() * (1.64 - 0.29f64.powf(CAM16_N)).powf(0.73)))
        .powf(1.0 / 0.9);
    let e_t = 0.25 * ((2.0 + h * std::f64::consts::PI / 180.0).cos() + 3.8);
    let a_resp = CAM16_A_W * (jj / 100.0).powf(1.0 / (CAM16_C * CAM16_Z));
    let p1 = if t != 0.0 {
        (50000.0 / 13.0) * CAM16_N_C * CAM16_N_CB * e_t / t
    } else {
        0.0
    };
    let p2 = a_resp / CAM16_N_BB + 0.305;
    let p3 = 21.0 / 20.0;
    let (mut a, mut b) = cam16_opponent_inverse(p1, p2, p3, h);
    // Achromatic guard, matching colour's `ab * np.where(t == 0, 0, 1)`:
    // when t == 0 the hue is undefined and the opponent inverse must be zeroed.
    if t == 0.0 {
        a = 0.0;
        b = 0.0;
    }
    let ra = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
    let ga = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
    let ba = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;
    let rgb_c = cam16_padc_inverse([ra, ga, ba]);
    let rgb = [
        rgb_c[0] / CAM16_D_RGB[0],
        rgb_c[1] / CAM16_D_RGB[1],
        rgb_c[2] / CAM16_D_RGB[2],
    ];
    let xyz100 = matrix_vector_product(&CAT16_INVERSE, rgb);
    [xyz100[0] / 100.0, xyz100[1] / 100.0, xyz100[2] / 100.0]
}

/// Inverse opponent dimensions (CIECAM02/16 `opponent_colour_dimensions_inverse`).
fn cam16_opponent_inverse(p1: f64, p2: f64, p3: f64, h: f64) -> (f64, f64) {
    let hr = h * std::f64::consts::PI / 180.0;
    let s = hr.sin();
    let c = hr.cos();
    let nn = p2 * (2.0 + p3) * (460.0 / 1403.0);
    if s.abs() >= c.abs() {
        let p4 = if s != 0.0 { p1 / s } else { 0.0 };
        let b = nn
            / (p4 + (2.0 + p3) * (220.0 / 1403.0) * (c / s) - (27.0 / 1403.0)
                + p3 * (6300.0 / 1403.0));
        (b * (c / s), b)
    } else {
        let p5 = if c != 0.0 { p1 / c } else { 0.0 };
        let a = nn
            / (p5 + (2.0 + p3) * (220.0 / 1403.0)
                - ((27.0 / 1403.0) - p3 * (6300.0 / 1403.0)) * (s / c));
        (a, a * (s / c))
    }
}

type CmaxTables = HashMap<Cube, Arc<Vec<f64>>>;

/// Process-wide `C_max` table cache, one table for each output cube. The build
/// runs outside the lock — a racing double-build is harmless and cheaper than
/// serializing on it.
fn cmax_table_cached(cube: Cube) -> Arc<Vec<f64>> {
    static CACHE: OnceLock<Mutex<CmaxTables>> = OnceLock::new();
    let lock_cache = || {
        CACHE
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .expect("no thread panics while it holds the lock")
    };
    if let Some(table) = lock_cache().get(&cube) {
        return table.clone();
    }
    let table = Arc::new(build_cmax_table(cube));
    lock_cache().insert(cube, table.clone());
    table
}

/// Bisect the max in-gamut chroma at each `(L, h)` grid node for the given
/// output cube, mirroring `_build_polar_perceptual_c_max_table`.
fn build_cmax_table(cube: Cube) -> Vec<f64> {
    use rayon::prelude::*;
    let mut table = vec![0.0f64; N_L * N_H];
    table
        .par_chunks_exact_mut(N_H)
        .enumerate()
        .for_each(|(i, row)| {
            let l = L_MIN + (L_MAX - L_MIN) * (i as f64) / ((N_L - 1) as f64);
            for (j, out) in row.iter_mut().enumerate() {
                let h = h_grid(j);
                let (cos_h, sin_h) = (h.cos(), h.sin());
                let mut lo = 0.0f64;
                let mut hi = CHROMA_UPPER;
                for _ in 0..N_BISECT {
                    let mid = (lo + hi) * 0.5;
                    let rgb = cube.lab_to_rgb([l, mid * cos_h, mid * sin_h]);
                    let in_gamut = rgb.iter().all(|&v| (-1e-6..=1.0 + 1e-6).contains(&v));
                    if in_gamut {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                *out = lo;
            }
        });
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    // Full cross-checks against upstream confirmed bit-identical C_max tables and a
    // per-pixel compress matching Python to ~1.6e-8 over 100+ in/out-of-gamut
    // rows, and the CAM16-UCS conversion matching colour to
    // ~3e-15 (forward) with a ~4e-15 roundtrip. The reference rows below pin
    // that in CI without depending on the generated dumps.

    /// Regression guard: cam16ucs reference rows from
    /// `compress_rgb_cam16ucs_chroma` (same knee/lightness).
    #[test]
    fn cam16ucs_matches_python_reference() {
        let params = OutputGamutCompressParams {
            knee: [0.0, 1.0, 6.0],
            lightness_compression: Some([0.7, 1.0, 2.2]),
        };
        let comp = OutputGamutCompress::build(&params, ColorSpace::Srgb);
        let cases = [
            (
                [0.5, 0.4, 0.3],
                [
                    0.49974636928661886,
                    0.39981273339722234,
                    0.29983897633446865,
                ],
            ),
            (
                [2.0, 0.0, 0.0],
                [0.9987900431158222, 0.32032525739267781, 0.25154805990152163],
            ),
            (
                [0.0, 2.0, 2.0],
                [
                    0.46476658163581974,
                    0.99783501836142674,
                    0.99071804859295698,
                ],
            ),
        ];
        for (rgb, want) in cases {
            let got = comp.compress(rgb);
            for c in 0..3 {
                // 1e-6 bound: bit-faithful tables; the per-pixel chain agrees
                // with Python to ~1.6e-8 at extreme out-of-gamut points
                // (release-build FMA reordering), far below the threshold.
                assert!(
                    (got[c] - want[c]).abs() < 1e-6,
                    "rgb {rgb:?} ch {c}: got {} want {}",
                    got[c],
                    want[c]
                );
            }
        }
    }

    /// Render sRGB first. Then each other space must get its own table, not
    /// the cached sRGB table.
    #[test]
    fn cached_table_of_one_output_space_is_not_used_for_another() {
        const SATURATED_GREEN: [f64; 3] = [-0.2, 0.9, -0.1];
        let params = OutputGamutCompressParams::default();
        let srgb = OutputGamutCompress::build(&params, ColorSpace::Srgb);
        srgb.compress(SATURATED_GREEN);

        for (color_space, cube) in [
            (ColorSpace::DisplayP3, Cube::DisplayP3),
            (ColorSpace::AdobeRgb, Cube::AdobeRgb),
        ] {
            let cached = OutputGamutCompress::build(&params, color_space);
            let fresh = OutputGamutCompress {
                cmax: Arc::new(build_cmax_table(cube)),
                ..cached.clone()
            };

            assert_eq!(
                cached.compress(SATURATED_GREEN),
                fresh.compress(SATURATED_GREEN),
                "{color_space:?} must use its own table"
            );
            assert_ne!(
                cached.cmax, srgb.cmax,
                "{color_space:?} must not use the sRGB table"
            );
        }
    }

    #[test]
    fn gpu_params_have_the_matrices_of_the_output_space() {
        let params = OutputGamutCompressParams::default();
        for (color_space, cube) in [
            (ColorSpace::Srgb, Cube::Srgb),
            (ColorSpace::DisplayP3, Cube::DisplayP3),
            (ColorSpace::AdobeRgb, Cube::AdobeRgb),
        ] {
            let comp = OutputGamutCompress::build(&params, color_space);
            let gpu = comp.gpu_params().expect("the compressor is on");
            assert_eq!(gpu.rgb_to_xyz, cube.rgb_to_xyz(), "{color_space:?}");
            assert_eq!(gpu.xyz_to_rgb, cube.xyz_to_rgb(), "{color_space:?}");
        }
    }

    #[test]
    fn compression_stays_off_for_an_unsupported_output_space() {
        let params = OutputGamutCompressParams::default();

        let compressor = OutputGamutCompress::build(&params, ColorSpace::ProPhotoRgb);

        assert!(!compressor.is_active());
    }
}
