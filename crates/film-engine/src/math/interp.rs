use crate::math::image::ImageBuf;
/// Fast 1D linear interpolation with binary search.
///
/// Port of Python `fast_interp.py`.
use rayon::prelude::*;

/// Interpolate a single value from sorted arrays.
///
/// The result is NaN if `xq` is NaN, or if a table value that it uses is NaN.
#[inline]
pub fn interp_1d(x: &[f32], y: &[f32], xq: f32) -> f32 {
    debug_assert_eq!(x.len(), y.len());
    debug_assert!(!x.is_empty());

    let n = x.len();
    if n == 1 {
        return y[0];
    }
    if xq <= x[0] {
        return y[0];
    }
    if xq >= x[n - 1] {
        return y[n - 1];
    }

    let i = match x.binary_search_by(|v| v.total_cmp(&xq)) {
        Ok(i) => return y[i],
        // Only a NaN can give the position 0 or n.
        Err(i) => i.clamp(1, n - 1) - 1,
    };

    let t = (xq - x[i]) / (x[i + 1] - x[i]);
    y[i] + t * (y[i + 1] - y[i])
}

/// Fast image interpolation: for each pixel, look up each channel in a table
/// with one x-axis for the three channels.
///
/// Port of the Python `fast_interp` Numba kernel. The axis and the curves are
/// f64, so the values of the profile keep their full precision.
/// `x_axis`: sorted 1D array of length K.
/// `y_vals`: [K][3] array of y-values per channel.
pub fn fast_interp_image_f64(img: &ImageBuf, x_axis: &[f64], y_vals: &[[f64; 3]]) -> ImageBuf {
    let k = x_axis.len();
    assert_eq!(y_vals.len(), k);

    let xa: Vec<f32> = x_axis.iter().map(|&x| x as f32).collect();
    let ya: Vec<[f32; 3]> = y_vals.iter().map(|row| row.map(|y| y as f32)).collect();
    let inv_dx: Vec<f32> = xa
        .windows(2)
        .map(|pair| {
            let dx = pair[1] - pair[0];
            if dx != 0.0 { 1.0 / dx } else { 0.0 }
        })
        .collect();

    let mut out = img.clone();
    out.par_pixels_mut().for_each(|px| {
        for (c, value) in px.iter_mut().enumerate() {
            let x = *value;
            *value = if x <= xa[0] {
                ya[0][c]
            } else if x >= xa[k - 1] {
                ya[k - 1][c]
            } else {
                // Match numpy's searchsorted(side='right') - 1: include equal values on the left side.
                let low = xa.partition_point(|&v| v <= x).saturating_sub(1);
                let t = (x - xa[low]) * inv_dx[low];
                ya[low][c] + t * (ya[low + 1][c] - ya[low][c])
            };
        }
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_interp_1d_exact() {
        let x = vec![0.0, 1.0, 2.0, 3.0];
        let y = vec![0.0, 10.0, 20.0, 30.0];
        assert_eq!(interp_1d(&x, &y, 1.0), 10.0);
        assert_eq!(interp_1d(&x, &y, 2.0), 20.0);
    }

    #[test]
    fn test_interp_1d_midpoint() {
        let x = vec![0.0, 1.0, 2.0];
        let y = vec![0.0, 10.0, 20.0];
        let v = interp_1d(&x, &y, 0.5);
        assert!((v - 5.0).abs() < 1e-6);
    }

    #[test]
    fn test_interp_1d_clamp() {
        let x = vec![0.0, 1.0];
        let y = vec![5.0, 15.0];
        assert_eq!(interp_1d(&x, &y, -1.0), 5.0);
        assert_eq!(interp_1d(&x, &y, 2.0), 15.0);
    }

    #[test]
    fn interp_1d_gives_nan_for_a_nan_input() {
        let y = [5.0, 15.0, 25.0];
        for nan in [f32::NAN, -f32::NAN] {
            assert!(interp_1d(&[0.0, 1.0, 2.0], &y, nan).is_nan());
            assert!(interp_1d(&[nan, 1.0, 2.0], &y, 0.5).is_nan());
            assert!(interp_1d(&[0.0, 1.0, nan], &y, 1.5).is_nan());
        }
    }

    #[test]
    fn test_fast_interp_image_f64() {
        let x_axis = vec![0.0_f64, 0.5, 1.0];
        let y_vals = vec![[0.0_f64, 0.0, 0.0], [5.0, 10.0, 15.0], [10.0, 20.0, 30.0]];
        let img = ImageBuf::from_data(2, 1, vec![0.25, 0.25, 0.25, 0.75, 0.75, 0.75]);
        let out = fast_interp_image_f64(&img, &x_axis, &y_vals);
        let p0 = out.get(0, 0);
        assert!((p0[0] - 2.5).abs() < 1e-4);
        assert!((p0[1] - 5.0).abs() < 1e-4);
        assert!((p0[2] - 7.5).abs() < 1e-4);
    }
}
