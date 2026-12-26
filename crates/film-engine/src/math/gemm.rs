//! f64 matrix multiplication for the spectral reductions.

use rayon::prelude::*;

/// Tells `dgemm` how to read the matrix B.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transpose {
    /// B is stored as `[K×N]`.
    None,
    /// B is stored as `[N×K]`.
    Ordinary,
}

/// Single-call dgemm `C[M×N] = A[M×K] · op(B)` in row-major layout.
///
/// The loop is parallel over the rows.
///
/// # Panics
///
/// Panics if the length of a slice does not agree with `m`, `n`, and `k`.
pub fn dgemm(
    a: &[f64],
    b: &[f64],
    c: &mut [f64],
    m: usize,
    n: usize,
    k: usize,
    trans_b: Transpose,
) {
    assert_eq!(a.len(), m * k, "dgemm: a.len() != m*k");
    assert_eq!(b.len(), k * n, "dgemm: b.len() != k*n");
    assert_eq!(c.len(), m * n, "dgemm: c.len() != m*n");

    c.par_chunks_exact_mut(n)
        .enumerate()
        .for_each(|(row, c_row)| match trans_b {
            Transpose::None => {
                let a_row = &a[row * k..(row + 1) * k];
                // The constant lets the compiler unroll the inner loop. Without
                // it, this loop order is not faster than a dot product.
                if n == 3 {
                    row_times_matrix(a_row, b, c_row, 3);
                } else {
                    row_times_matrix(a_row, b, c_row, n);
                }
            }
            Transpose::Ordinary => {
                for (col, out) in c_row.iter_mut().enumerate() {
                    let mut sum = 0.0f64;
                    for i in 0..k {
                        sum += a[row * k + i] * b[col * k + i];
                    }
                    *out = sum;
                }
            }
        });
}

/// Calculate one output row `c_row[N] = a_row[K] · b[K×N]`.
///
/// This loop order reads `b` row by row. The additions keep the order of a dot
/// product, so the bits of the sums are the same.
#[inline(always)]
fn row_times_matrix(a_row: &[f64], b: &[f64], c_row: &mut [f64], n: usize) {
    let c_row = &mut c_row[..n];
    c_row.fill(0.0);
    for (&a_value, b_row) in a_row.iter().zip(b.chunks_exact(n)) {
        for (out, &b_value) in c_row.iter_mut().zip(b_row) {
            *out += a_value * b_value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A_2X3: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
    const PRODUCT_2X2: [f64; 4] = [58.0, 64.0, 139.0, 154.0];

    #[test]
    fn dgemm_multiplies_by_b() {
        let b_3x2 = [7.0, 8.0, 9.0, 10.0, 11.0, 12.0];
        let mut c = [0.0; 4];
        dgemm(&A_2X3, &b_3x2, &mut c, 2, 2, 3, Transpose::None);
        assert_eq!(c, PRODUCT_2X2);
    }

    #[test]
    fn dgemm_replaces_old_output_for_three_columns() {
        let b_3x3 = [7.0, 8.0, 1.0, 9.0, 10.0, 0.0, 11.0, 12.0, 2.0];
        let mut c = [5.0; 6];
        dgemm(&A_2X3, &b_3x3, &mut c, 2, 3, 3, Transpose::None);
        assert_eq!(c, [58.0, 64.0, 7.0, 139.0, 154.0, 16.0]);
    }

    #[test]
    fn dgemm_multiplies_by_transposed_b() {
        let b_2x3 = [7.0, 9.0, 11.0, 8.0, 10.0, 12.0];
        let mut c = [0.0; 4];
        dgemm(&A_2X3, &b_2x3, &mut c, 2, 2, 3, Transpose::Ordinary);
        assert_eq!(c, PRODUCT_2X2);
    }
}
