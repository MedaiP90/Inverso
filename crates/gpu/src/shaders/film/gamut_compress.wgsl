// From spektrafilm-rs, license GPL-3.0-only. See the module `film`.

// Output gamut compression in CAM16-UCS (full CIECAM16 + Luo 2006 UCS).
//
// CPU equivalent: `OutputGamutCompress::compress`. It changes the scan output in
// place (linear RGB, not clamped). The CPU calculates the `C_max(L, h)` table.

struct Params {
    n_pixels: u32,
    n_l: u32,
    n_h: u32,
    _pad: u32,
    // x=threshold, y=limit, z=power (Reinhard knee on normalized chroma).
    knee: vec4<f32>,
    // x=threshold, y=limit, z=power, w=enable. One-sided lightness
    // compression applied before the C_max lookup.
    lightness: vec4<f32>,
    // x=l_white (perceptual white), y=l_min, z=l_max (table L-axis bounds).
    lspace: vec4<f32>,
    // Linear RGB of the output color space ↔ XYZ.
    rgb_to_xyz: mat3x3<f32>,
    xyz_to_rgb: mat3x3<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> cmax: array<f32>;       // [n_l*n_h]
@group(0) @binding(2) var<storage, read_write> img: array<f32>;  // [H*W*3]

const PI: f32 = 3.141592653589793;

// CAM16 viewing-condition constants (L_A = 64 cd/m², Y_b = 20, Average).
const CAM16_M16_R0 = vec3<f32>(0.401288, 0.650173, -0.051461);
const CAM16_M16_R1 = vec3<f32>(-0.250268, 1.204414, 0.045854);
const CAM16_M16_R2 = vec3<f32>(-0.002079, 0.048952, 0.953127);
const CAM16_M16I_R0 = vec3<f32>(1.8620678551, -1.0112546305, 0.1491867754);
const CAM16_M16I_R1 = vec3<f32>(0.3875265432, 0.6214474419, -0.0089739852);
const CAM16_M16I_R2 = vec3<f32>(-0.0158414988, -0.0341229380, 1.0499644369);
const CAM16_D_RGB = vec3<f32>(1.0228770275, 0.9852074783, 0.9285450587);
const CAM16_F_L: f32 = 0.6839903846;
const CAM16_N_BB: f32 = 1.0003040046;
const CAM16_CZ: f32 = 0.69 * 1.9272135955; // c * z
const CAM16_A_W: f32 = 37.1690753022;
// (50000/13) * N_c * N_cb with N_c = 1, N_cb = N_BB.
const CAM16_ECC: f32 = 3846.1538461538 * 1.0003040046;
// (1.64 - 0.29^n)^0.73 and F_L^0.25 — const-folded at shader compile.
const CAM16_CC_F: f32 = pow(1.64 - pow(0.29, 0.2), 0.73);
const CAM16_F_L_4: f32 = pow(0.6839903846, 0.25);
const UCS_C1: f32 = 0.007;
const UCS_C2: f32 = 0.0228;

fn mv(r0: vec3<f32>, r1: vec3<f32>, r2: vec3<f32>, v: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(dot(r0, v), dot(r1, v), dot(r2, v));
}

// Smooth Reinhard knee: identity below threshold, asymptotic at limit.
fn reinhard_knee(d: f32, threshold: f32, limit: f32, power: f32) -> f32 {
    if d <= threshold {
        return d;
    }
    let scale = limit - threshold;
    let x = (d - threshold) / scale;
    let y = x / pow(1.0 + pow(x, power), 1.0 / power);
    return threshold + scale * y;
}

// atan2 in degrees, wrapped to ~[0, 360) (f32 rounding can yield exactly
// 360 for tiny negative angles — harmless, every consumer is periodic).
// atan2(0, 0) is indeterminate in WGSL and would propagate NaN through the
// whole CAM16 chain (the t == 0 rescue doesn't catch NaN); Rust's f64
// atan2(0, 0) returns 0, so match that explicitly.
fn atan2_deg(y: f32, x: f32) -> f32 {
    if y == 0.0 && x == 0.0 {
        return 0.0;
    }
    let d = degrees(atan2(y, x));
    return select(d, d + 360.0, d < 0.0);
}

fn cam16_padc_forward(rgb: vec3<f32>) -> vec3<f32> {
    let flr = pow(CAM16_F_L * abs(rgb) / 100.0, vec3<f32>(0.42));
    return 400.0 * sign(rgb) * flr / (27.13 + flr) + 0.1;
}

fn cam16_padc_inverse(rgb: vec3<f32>) -> vec3<f32> {
    let d = rgb - 0.1;
    let base = (27.13 * abs(d)) / (400.0 - abs(d));
    return sign(d) * 100.0 / CAM16_F_L * pow(base, vec3<f32>(1.0 / 0.42));
}

// XYZ (Y=1) → CAM16-UCS (Jp, ap, bp).
fn xyz_to_cam16ucs(xyz: vec3<f32>) -> vec3<f32> {
    let rgb = mv(CAM16_M16_R0, CAM16_M16_R1, CAM16_M16_R2, xyz * 100.0);
    let p = cam16_padc_forward(rgb * CAM16_D_RGB);
    let a = p.x - 12.0 * p.y / 11.0 + p.z / 11.0;
    let b = (p.x + p.y - 2.0 * p.z) / 9.0;
    let h = atan2_deg(b, a);
    let e_t = 0.25 * (cos(2.0 + radians(h)) + 3.8);
    let a_resp = (2.0 * p.x + p.y + p.z / 20.0 - 0.305) * CAM16_N_BB;
    let jj = 100.0 * pow(a_resp / CAM16_A_W, CAM16_CZ);
    let denom = p.x + p.y + 21.0 * p.z / 20.0;
    var t = 0.0;
    if denom != 0.0 {
        t = CAM16_ECC * (e_t * sqrt(a * a + b * b)) / denom;
    }
    let cc = pow(t, 0.9) * sqrt(jj / 100.0) * CAM16_CC_F;
    let m = cc * CAM16_F_L_4;
    let jp = (1.0 + 100.0 * UCS_C1) * jj / (1.0 + UCS_C1 * jj);
    let mp = (1.0 / UCS_C2) * log(1.0 + UCS_C2 * m);
    let hr = radians(h);
    return vec3<f32>(jp, mp * cos(hr), mp * sin(hr));
}

// CAM16-UCS (Jp, ap, bp) → XYZ (Y=1).
fn cam16ucs_to_xyz(jab: vec3<f32>) -> vec3<f32> {
    let jp = jab.x;
    let mp = length(jab.yz);
    let h = atan2_deg(jab.z, jab.y);
    let jj = jp / ((1.0 + 100.0 * UCS_C1) - UCS_C1 * jp);
    let m = (exp(UCS_C2 * mp) - 1.0) / UCS_C2;
    let cc = m / CAM16_F_L_4;
    let j_prime = max(jj, 1.1920929e-7);
    let t = pow(cc / (sqrt(j_prime / 100.0) * CAM16_CC_F), 1.0 / 0.9);
    let e_t = 0.25 * (cos(2.0 + radians(h)) + 3.8);
    let a_resp = CAM16_A_W * pow(jj / 100.0, 1.0 / CAM16_CZ);
    var p1 = 0.0;
    if t != 0.0 {
        p1 = CAM16_ECC * e_t / t;
    }
    let p2 = a_resp / CAM16_N_BB + 0.305;
    // Inverse opponent dimensions (p3 = 21/20).
    let hr = radians(h);
    let sh = sin(hr);
    let ch = cos(hr);
    let nn = p2 * (2.0 + 21.0 / 20.0) * (460.0 / 1403.0);
    var a = 0.0;
    var b = 0.0;
    if abs(sh) >= abs(ch) {
        var p4 = 0.0;
        if sh != 0.0 {
            p4 = p1 / sh;
        }
        b = nn
            / (p4 + (2.0 + 21.0 / 20.0) * (220.0 / 1403.0) * (ch / sh) - (27.0 / 1403.0)
                + (21.0 / 20.0) * (6300.0 / 1403.0));
        a = b * (ch / sh);
    } else {
        var p5 = 0.0;
        if ch != 0.0 {
            p5 = p1 / ch;
        }
        a = nn
            / (p5 + (2.0 + 21.0 / 20.0) * (220.0 / 1403.0)
                - ((27.0 / 1403.0) - (21.0 / 20.0) * (6300.0 / 1403.0)) * (sh / ch));
        b = a * (sh / ch);
    }
    // Achromatic guard: hue is undefined at t == 0.
    if t == 0.0 {
        a = 0.0;
        b = 0.0;
    }
    let ra = (460.0 * p2 + 451.0 * a + 288.0 * b) / 1403.0;
    let ga = (460.0 * p2 - 891.0 * a - 261.0 * b) / 1403.0;
    let ba = (460.0 * p2 - 220.0 * a - 6300.0 * b) / 1403.0;
    let rgb = cam16_padc_inverse(vec3<f32>(ra, ga, ba)) / CAM16_D_RGB;
    return mv(CAM16_M16I_R0, CAM16_M16I_R1, CAM16_M16I_R2, rgb) / 100.0;
}

// Bilinear C_max(L, h) lookup — L clamped to the table bounds, h wraps.
fn c_max_lookup(l_in: f32, h: f32) -> f32 {
    let l_min = params.lspace.y;
    let l_max = params.lspace.z;
    let n_l = i32(params.n_l);
    let n_h = i32(params.n_h);
    let l = clamp(l_in, l_min, l_max);

    let h_step = 2.0 * PI / f32(n_h);
    let h_idx = (h + PI) / h_step;
    let h_floor = floor(h_idx);
    let h_lo = ((i32(h_floor) % n_h) + n_h) % n_h;
    let h_hi = (h_lo + 1) % n_h;
    let h_frac = h_idx - h_floor;

    let l_idx = (l - l_min) / (l_max - l_min) * f32(n_l - 1);
    let l_lo = clamp(i32(floor(l_idx)), 0, n_l - 2);
    let l_hi = l_lo + 1;
    let l_frac = l_idx - f32(l_lo);

    let v00 = cmax[l_lo * n_h + h_lo];
    let v01 = cmax[l_lo * n_h + h_hi];
    let v10 = cmax[l_hi * n_h + h_lo];
    let v11 = cmax[l_hi * n_h + h_hi];
    return v00 * (1.0 - l_frac) * (1.0 - h_frac)
        + v01 * (1.0 - l_frac) * h_frac
        + v10 * l_frac * (1.0 - h_frac)
        + v11 * l_frac * h_frac;
}

fn compress(rgb: vec3<f32>) -> vec3<f32> {
    let lab = xyz_to_cam16ucs(params.rgb_to_xyz * rgb);
    // One-sided lightness compression first (so C_max is looked up at the
    // corrected L), normalized by the perceptual white.
    var l = lab.x;
    let l_white = params.lspace.x;
    if params.lightness.w != 0.0 {
        l = reinhard_knee(l / l_white, params.lightness.x, params.lightness.y, params.lightness.z)
            * l_white;
    }
    let c = length(lab.yz);
    // Guard h at c == 0: atan2(0, 0) is indeterminate in WGSL and would
    // propagate NaN through cos/sin (Rust's f64 atan2(0,0) returns 0).
    var h = 0.0;
    if c > 0.0 {
        h = atan2(lab.z, lab.y);
    }
    let safe = max(c_max_lookup(l, h), 1e-9);
    let d_comp = reinhard_knee(c / safe, params.knee.x, params.knee.y, params.knee.z);
    let c_new = d_comp * safe;
    let lab_new = vec3<f32>(l, c_new * cos(h), c_new * sin(h));
    return params.xyz_to_rgb * cam16ucs_to_xyz(lab_new);
}

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let pixel_idx = item_index(gid);
    if pixel_idx >= params.n_pixels {
        return;
    }
    let base = pixel_idx * 3u;
    let rgb = vec3<f32>(img[base], img[base + 1u], img[base + 2u]);
    let out = compress(rgb);
    img[base] = out.x;
    img[base + 1u] = out.y;
    img[base + 2u] = out.z;
}
