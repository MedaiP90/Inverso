//! Synthetic test frames for the detection tests.

use inverso_core::{CHANNELS, FilmBase, LinearImage};

/// Small seeded random generator (SplitMix64), so the tests repeat.
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    /// Uniform value in `0.0..1.0`.
    pub(crate) fn uniform(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    /// Standard normal value (Box-Muller).
    pub(crate) fn gaussian(&mut self) -> f32 {
        let u = self.uniform().max(f32::MIN_POSITIVE);
        let v = self.uniform();
        (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
    }
}

/// Makes a linear negative with the density `density(x, y, channel)`,
/// row by row, so a random `density` gives the same frame each time.
pub(crate) fn negative(
    width: usize,
    height: usize,
    base: &FilmBase,
    mut density: impl FnMut(usize, usize, usize) -> f32,
) -> LinearImage {
    let base = base.channels();
    let mut data = Vec::with_capacity(width * height * CHANNELS);
    for y in 0..height {
        for x in 0..width {
            for (c, base) in base.iter().enumerate() {
                data.push(base * 10f32.powf(-density(x, y, c)));
            }
        }
    }
    LinearImage::try_new(width, height, data).unwrap()
}
