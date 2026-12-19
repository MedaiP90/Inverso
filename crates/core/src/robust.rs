//! Robust statistics of sample values.

/// Factor from the median absolute deviation to `σ` of a normal distribution.
pub const MAD_TO_SIGMA: f32 = 1.4826;

/// Middle value (the upper one of an even count). Reorders `values`.
pub fn median_of(values: &mut [f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    let middle = values.len() / 2;
    let (_, value, _) = values.select_nth_unstable_by(middle, f32::total_cmp);
    Some(*value)
}

/// `σ = 1.4826 × MAD`, or `None` without values. Reorders `values`.
pub fn robust_sigma(values: &mut [f32]) -> Option<f32> {
    let median = median_of(values)?;
    for value in values.iter_mut() {
        *value = (*value - median).abs();
    }
    median_of(values).map(|mad| MAD_TO_SIGMA * mad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn median_takes_the_upper_middle_value() {
        assert_eq!(median_of(&mut [3.0, 1.0, 2.0, 4.0]), Some(3.0));
        assert_eq!(median_of(&mut []), None);
    }

    #[test]
    fn robust_sigma_of_a_symmetric_set() {
        let sigma = robust_sigma(&mut [-1.0, 0.0, 1.0]).unwrap();
        assert!((sigma - MAD_TO_SIGMA).abs() < 1e-6);
    }
}
