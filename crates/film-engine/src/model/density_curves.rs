//! Minimum and maximum of the H-D (Hurter-Driffield) density curves.

use std::ops::Sub;

/// Normalize density curves by subtracting the per-channel minimum.
pub fn normalize_density_curves<T>(curves: &[[T; 3]]) -> Vec<[T; 3]>
where
    T: Copy + From<f32> + Into<f64> + PartialOrd + Sub<Output = T>,
{
    let min = channel_extreme(curves, f32::INFINITY, |value, min| value < min);
    curves
        .iter()
        .map(|row| [row[0] - min[0], row[1] - min[1], row[2] - min[2]])
        .collect()
}

/// Get max density per channel from curves. The grain uses the f64 curves, as Python does.
pub fn max_density<T>(curves: &[[T; 3]]) -> [T; 3]
where
    T: Copy + From<f32> + Into<f64> + PartialOrd,
{
    channel_extreme(curves, f32::NEG_INFINITY, |value, max| value > max)
}

/// The finite value of each channel that `is_better` than all others, or `start`.
fn channel_extreme<T>(curves: &[[T; 3]], start: f32, is_better: fn(T, T) -> bool) -> [T; 3]
where
    T: Copy + From<f32> + Into<f64>,
{
    let mut extreme = [T::from(start); 3];
    for row in curves {
        for (extreme, &value) in extreme.iter_mut().zip(row) {
            if value.into().is_finite() && is_better(value, *extreme) {
                *extreme = value;
            }
        }
    }
    extreme
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_density_curves() {
        let curves = vec![[1.0, 2.0, 3.0], [2.0, 3.0, 4.0]];
        let norm = normalize_density_curves(&curves);
        assert_eq!(norm[0], [0.0, 0.0, 0.0]);
        assert_eq!(norm[1], [1.0, 1.0, 1.0]);
    }

    #[test]
    fn test_max_density() {
        let curves = vec![[0.1, 0.2, 0.3], [2.0, 1.5, 1.0], [1.5, 1.8, 0.8]];
        let max = max_density(&curves);
        assert_eq!(max, [2.0, 1.8, 1.0]);
    }
}
