//! Final tone curve: a filmic S-curve with optional user control points.
//!
//! The input is the normalized density (0.0 = black end point, 1.0 = white
//! end point). The output is a display-encoded tone value in 0.0–1.0.

use serde::{Deserialize, Serialize};

/// Smallest pivot distance from 0.0 and 1.0, so both halves have a width.
const MIN_PIVOT: f32 = 0.01;
/// Contrast range. Below 1.0 the curve is not an S-curve and cannot keep a
/// soft toe and shoulder with the ends fixed at 0.0 and 1.0.
const CONTRAST_RANGE: (f32, f32) = (1.0, 8.0);
/// Smallest toe and shoulder, so the roll-off exponent stays finite.
const MIN_ROLL_OFF: f32 = 0.001;
/// Number of entries in a [`ToneLut`].
const LUT_SIZE: usize = 4096;

/// Soft S-curve that maps 0.0–1.0 to 0.0–1.0.
///
/// The curve goes through `(pivot, pivot)` with the slope `contrast`. Each
/// half is a straight line that rolls off with a power curve into the end
/// point, so the slope changes without a step. The curve is monotonic for
/// all parameter values; values out of range are clamped when evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FilmicCurve {
    /// Slope at the pivot, 1.0–8.0. 1.0 with toe and shoulder 1.0 is the identity.
    pub contrast: f32,
    /// Share of the output below the pivot in the soft toe, 0.0–1.0.
    /// 0.0 clips the shadows hard, 1.0 makes the full lower half a curve.
    pub toe: f32,
    /// Share of the output above the pivot in the soft shoulder, 0.0–1.0.
    pub shoulder: f32,
    /// Mid-gray input value. The curve maps it to itself.
    pub pivot: f32,
}

impl Default for FilmicCurve {
    /// The identity: the conversion adds no contrast until the user asks.
    fn default() -> Self {
        Self {
            contrast: 1.0,
            toe: 1.0,
            shoulder: 1.0,
            pivot: 0.5,
        }
    }
}

impl FilmicCurve {
    /// Evaluates the curve. Inputs outside 0.0–1.0 (and NaN) are clamped,
    /// so the result is always in 0.0–1.0.
    pub fn eval(&self, x: f32) -> f32 {
        let x = clamp_unit(x);
        let pivot = self.pivot.clamp(MIN_PIVOT, 1.0 - MIN_PIVOT);
        let contrast = self.contrast.clamp(CONTRAST_RANGE.0, CONTRAST_RANGE.1);
        if x <= pivot {
            pivot * half_curve(x / pivot, contrast, self.toe)
        } else {
            let mirrored = (1.0 - x) / (1.0 - pivot);
            1.0 - (1.0 - pivot) * half_curve(mirrored, contrast, self.shoulder)
        }
    }
}

/// One half of the S-curve on 0.0–1.0, from `(0, 0)` to `(1, 1)` with the
/// slope `contrast` at 1.0.
///
/// Near 1.0 it is the straight line of slope `contrast`. Below the output
/// value `roll_off` it is the power curve `y = roll_off * (t / start)^k`,
/// with `k` chosen so the slopes agree at the joint. Because `contrast >= 1`,
/// `k >= 1`: the slope rises from zero, with no step.
fn half_curve(t: f32, contrast: f32, roll_off: f32) -> f32 {
    let height = roll_off.clamp(MIN_ROLL_OFF, 1.0);
    // Where the line reaches `height`. It is >= `height` > 0, because contrast >= 1.
    let start = 1.0 - (1.0 - height) / contrast;
    if t >= start {
        1.0 + contrast * (t - 1.0)
    } else {
        height * (t / start).powf(contrast * start / height)
    }
}

/// A user control point of the tone curve, in 0.0–1.0.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub input: f32,
    pub output: f32,
}

impl CurvePoint {
    /// Makes a point from its input and output value.
    pub fn new(input: f32, output: f32) -> Self {
        Self { input, output }
    }
}

/// Final tone curve: the filmic curve, then a spline through the user points.
///
/// The points apply to the filmic output (`spline(filmic(x))`), so they
/// change the tones that the filmic curve gives, the same as a curve tool on
/// a developed image. With no points the spline is the identity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToneCurve {
    pub filmic: FilmicCurve,
    pub points: Vec<CurvePoint>,
}

impl ToneCurve {
    /// Samples the curve into a lookup table. Make a new table each time a
    /// parameter changes.
    pub fn lut(&self) -> ToneLut {
        let spline = MonotoneSpline::new(&self.points);
        let step = 1.0 / (LUT_SIZE - 1) as f32;
        let table = (0..LUT_SIZE)
            .map(|i| spline.eval(self.filmic.eval(i as f32 * step)))
            .collect();
        ToneLut { table }
    }
}

/// Tone curve sampled at equal steps over 0.0–1.0, with linear interpolation.
#[derive(Clone, Debug, PartialEq)]
pub struct ToneLut {
    table: Vec<f32>,
}

impl ToneLut {
    /// The sampled values, for the GPU copy of the curve.
    pub fn table(&self) -> &[f32] {
        &self.table
    }

    /// Evaluates the curve. Inputs outside 0.0–1.0 (and NaN) are clamped.
    pub fn apply(&self, x: f32) -> f32 {
        let position = clamp_unit(x) * (self.table.len() - 1) as f32;
        let index = (position as usize).min(self.table.len() - 2);
        let weight = position - index as f32;
        self.table[index] + (self.table[index + 1] - self.table[index]) * weight
    }
}

/// Monotone cubic Hermite spline (Fritsch–Butland tangents, as in PCHIP).
///
/// It goes through each point. Between points with rising (or falling)
/// output it does not overshoot, so monotonic points give a monotonic curve.
#[derive(Clone, Debug, PartialEq)]
struct MonotoneSpline {
    xs: Vec<f32>,
    ys: Vec<f32>,
    tangents: Vec<f32>,
}

impl MonotoneSpline {
    /// Makes the spline through `points`, clamped to 0.0–1.0 and sorted by
    /// input. When two points have the same input, the last one is kept.
    /// The ends `(0, 0)` and `(1, 1)` are added if no point is at 0.0 or 1.0.
    fn new(points: &[CurvePoint]) -> Self {
        let mut sorted: Vec<(f32, f32)> = points
            .iter()
            .map(|p| (clamp_unit(p.input), clamp_unit(p.output)))
            .collect();
        sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
        sorted.reverse();
        sorted.dedup_by(|later, kept| later.0 == kept.0);
        sorted.reverse();
        if sorted.first().is_none_or(|p| p.0 > 0.0) {
            sorted.insert(0, (0.0, 0.0));
        }
        if sorted.last().is_some_and(|p| p.0 < 1.0) {
            sorted.push((1.0, 1.0));
        }
        let (xs, ys): (Vec<f32>, Vec<f32>) = sorted.into_iter().unzip();
        let tangents = tangents(&xs, &ys);
        Self { xs, ys, tangents }
    }

    fn eval(&self, x: f32) -> f32 {
        // The first point is at 0.0 and the last at 1.0, so `x` is inside.
        let x = clamp_unit(x);
        let k = self
            .xs
            .partition_point(|&xk| xk <= x)
            .clamp(1, self.xs.len() - 1)
            - 1;
        let h = self.xs[k + 1] - self.xs[k];
        let t = (x - self.xs[k]) / h;
        let (t2, t3) = (t * t, t * t * t);
        (2.0 * t3 - 3.0 * t2 + 1.0) * self.ys[k]
            + (t3 - 2.0 * t2 + t) * h * self.tangents[k]
            + (-2.0 * t3 + 3.0 * t2) * self.ys[k + 1]
            + (t3 - t2) * h * self.tangents[k + 1]
    }
}

/// Tangents that keep the spline monotonic on each segment: a weighted
/// harmonic mean of the neighbor slopes, or zero at a local extremum.
fn tangents(xs: &[f32], ys: &[f32]) -> Vec<f32> {
    let widths: Vec<f32> = xs.windows(2).map(|w| w[1] - w[0]).collect();
    let slopes: Vec<f32> = ys
        .windows(2)
        .zip(&widths)
        .map(|(w, h)| (w[1] - w[0]) / h)
        .collect();
    let last = slopes.len() - 1;
    (0..xs.len())
        .map(|k| match k {
            0 => slopes[0],
            k if k > last => slopes[last],
            k => {
                let (before, after) = (slopes[k - 1], slopes[k]);
                if before * after <= 0.0 {
                    return 0.0;
                }
                let w1 = 2.0 * widths[k] + widths[k - 1];
                let w2 = widths[k] + 2.0 * widths[k - 1];
                (w1 + w2) / (w1 / before + w2 / after)
            }
        })
        .collect()
}

/// Clamps to 0.0–1.0 and maps NaN to 0.0.
fn clamp_unit(x: f32) -> f32 {
    if x.is_nan() { 0.0 } else { x.clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLES: usize = 10_000;

    fn sample_inputs() -> impl Iterator<Item = f32> {
        (0..=SAMPLES).map(|i| i as f32 / SAMPLES as f32)
    }

    fn curves() -> Vec<ToneCurve> {
        let filmic = |contrast, toe, shoulder, pivot| FilmicCurve {
            contrast,
            toe,
            shoulder,
            pivot,
        };
        vec![
            ToneCurve::default(),
            ToneCurve {
                filmic: filmic(3.0, 0.2, 0.8, 0.4),
                points: vec![CurvePoint::new(0.25, 0.2), CurvePoint::new(0.7, 0.8)],
            },
            ToneCurve {
                filmic: filmic(1.0, 1.0, 1.0, 0.5),
                points: Vec::new(),
            },
            ToneCurve {
                filmic: filmic(1.2, 0.9, 0.1, 0.6),
                points: vec![CurvePoint::new(0.0, 0.05), CurvePoint::new(0.5, 0.55)],
            },
        ]
    }

    #[test]
    fn filmic_curve_is_monotonic_and_keeps_its_ends() {
        for curve in curves() {
            let filmic = curve.filmic;
            assert_eq!(filmic.eval(0.0), 0.0);
            assert!((filmic.eval(1.0) - 1.0).abs() < 1e-6);
            let values: Vec<f32> = sample_inputs().map(|x| filmic.eval(x)).collect();
            assert!(values.windows(2).all(|w| w[1] >= w[0]), "{filmic:?}");
        }
    }

    #[test]
    fn tone_lut_is_monotonic() {
        for curve in curves() {
            let lut = curve.lut();
            let values: Vec<f32> = sample_inputs().map(|x| lut.apply(x)).collect();
            assert!(values.windows(2).all(|w| w[1] >= w[0]), "{curve:?}");
        }
    }

    #[test]
    fn filmic_curve_keeps_pivot_and_contrast() {
        let filmic = FilmicCurve {
            contrast: 1.5,
            toe: 0.5,
            shoulder: 0.5,
            pivot: 0.5,
        };
        assert!((filmic.eval(filmic.pivot) - filmic.pivot).abs() < 1e-6);
        let h = 1e-3;
        let slope = (filmic.eval(filmic.pivot + h) - filmic.eval(filmic.pivot - h)) / (2.0 * h);
        assert!((slope - filmic.contrast).abs() < 1e-2, "slope is {slope}");
    }

    #[test]
    fn identity_parameters_give_identity_curve() {
        let curve = &curves()[2];
        let lut = curve.lut();
        assert!(sample_inputs().all(|x| (lut.apply(x) - x).abs() < 1e-5));
    }

    #[test]
    fn default_curve_is_the_identity() {
        let lut = ToneCurve::default().lut();
        assert!(sample_inputs().all(|x| (lut.apply(x) - x).abs() < 1e-5));
    }

    #[test]
    fn values_outside_unit_range_give_no_nan() {
        for curve in curves() {
            let lut = curve.lut();
            for x in [-1e9, -2.0, -1e-6, 1.0 + 1e-6, 3.0, 1e9, f32::NAN] {
                for y in [curve.filmic.eval(x), lut.apply(x)] {
                    assert!((0.0..=1.0).contains(&y), "{x} gives {y}");
                }
            }
        }
    }

    #[test]
    fn lut_error_is_below_1e_4() {
        for curve in curves() {
            let spline = MonotoneSpline::new(&curve.points);
            let lut = curve.lut();
            let worst = sample_inputs()
                .map(|x| (lut.apply(x) - spline.eval(curve.filmic.eval(x))).abs())
                .fold(0.0, f32::max);
            assert!(worst < 1e-4, "worst LUT error {worst} for {curve:?}");
        }
    }

    #[test]
    fn spline_goes_through_every_point() {
        let points = vec![
            CurvePoint::new(0.8, 0.9),
            CurvePoint::new(0.1, 0.05),
            CurvePoint::new(0.5, 0.6),
            CurvePoint::new(0.3, 0.2),
        ];
        let spline = MonotoneSpline::new(&points);
        for p in &points {
            assert!((spline.eval(p.input) - p.output).abs() < 1e-6, "{p:?}");
        }
        assert_eq!(spline.eval(0.0), 0.0);
        assert!((spline.eval(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn spline_through_non_monotonic_points_does_not_overshoot() {
        let points = [CurvePoint::new(0.3, 0.7), CurvePoint::new(0.6, 0.4)];
        let spline = MonotoneSpline::new(&points);
        assert!(sample_inputs().all(|x| (0.0..=1.0).contains(&spline.eval(x))));
        assert!((spline.eval(0.3) - 0.7).abs() < 1e-6);
    }

    #[test]
    fn spline_keeps_last_of_duplicate_inputs() {
        let points = [CurvePoint::new(0.5, 0.2), CurvePoint::new(0.5, 0.4)];
        assert!((MonotoneSpline::new(&points).eval(0.5) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn tone_curve_survives_serde_round_trip() {
        let curve = curves().swap_remove(1);
        let json = serde_json::to_string(&curve).unwrap();
        assert_eq!(serde_json::from_str::<ToneCurve>(&json).unwrap(), curve);
    }
}
