//! Powers of 10 for the loops over pixels.
//!
//! `exp(x * ln(10))` is faster than `powf`. The last bits can differ from `powf`
//! and thus from Python. For normal values, the relative difference is less than
//! 1e-13.

/// Calculate `10^x`. Infinity and NaN give the same results as `powf`.
#[inline]
pub fn exp10(x: f64) -> f64 {
    (x * std::f64::consts::LN_10).exp()
}

/// Replace each value `x` of `buf` with `10^x`.
#[inline]
pub fn exp10_inplace(buf: &mut [f64]) {
    for v in buf.iter_mut() {
        *v = exp10(*v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exp10_inplace_agrees_with_powf_for_normal_values() {
        const LIMIT: f64 = 1e-13;
        let exponents: Vec<f64> = (-20_000..=20_000).map(|i| f64::from(i) * 1e-3).collect();
        let mut powers = exponents.clone();
        exp10_inplace(&mut powers);
        for (&x, &power) in exponents.iter().zip(&powers) {
            let expected = 10.0f64.powf(x);
            let difference = ((power - expected) / expected).abs();
            assert!(
                difference < LIMIT,
                "10^{x}: relative difference {difference:e}"
            );
        }
    }

    #[test]
    fn exp10_inplace_keeps_infinity_and_nan() {
        let mut powers = [f64::INFINITY, f64::NEG_INFINITY, f64::NAN];
        exp10_inplace(&mut powers);
        assert_eq!(powers[..2], [f64::INFINITY, 0.0]);
        assert!(powers[2].is_nan());
    }

    #[test]
    fn exp10_agrees_with_exp10_inplace() {
        let mut powers = [-3.25, 0.0, 0.7];
        let expected = powers.map(exp10);
        exp10_inplace(&mut powers);
        assert_eq!(powers, expected);
    }
}
