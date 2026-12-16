//! Density image of the linear scan, and the defect polarity.

use inverso_core::{CHANNELS, FilmBase, LinearImage};
use rayon::iter::{IndexedParallelIterator, ParallelIterator};
use rayon::slice::ParallelSliceMut;

use super::plane::Plane;

/// Lowest transmission. It limits the density to 4, so the noise of
/// almost opaque areas does not grow without limit.
const MIN_TRANSMISSION: f32 = 1e-4;

/// Direction of the density change that a defect makes.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum Polarity {
    /// The defect adds density: dust, hair, base scratches.
    DensityUp,
    /// The defect removes density: emulsion scratches.
    DensityDown,
}

impl Polarity {
    /// Sign that turns a density difference into a defect contrast.
    pub(crate) fn sign(self) -> f32 {
        match self {
            Self::DensityUp => 1.0,
            Self::DensityDown => -1.0,
        }
    }
}

/// One value for each polarity.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PerPolarity<T> {
    pub up: T,
    pub down: T,
}

impl<T> PerPolarity<T> {
    /// Makes both values with `value(polarity)`.
    pub(crate) fn from_fn(mut value: impl FnMut(Polarity) -> T) -> Self {
        Self {
            up: value(Polarity::DensityUp),
            down: value(Polarity::DensityDown),
        }
    }

    pub(crate) fn get(&self, polarity: Polarity) -> &T {
        match polarity {
            Polarity::DensityUp => &self.up,
            Polarity::DensityDown => &self.down,
        }
    }
}

/// Per-channel density `D_c = -log10(value_c / base_c)` of a frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Density {
    channels: [Plane; CHANNELS],
}

impl Density {
    /// Converts the linear scan to density, after the division by the film base.
    pub(crate) fn new(image: &LinearImage, base: &FilmBase) -> Self {
        let base = base.channels();
        let (width, height) = (image.width(), image.height());
        let mut planes: [Vec<f32>; CHANNELS] = std::array::from_fn(|_| vec![0.0; width * height]);
        let [red, green, blue] = &mut planes;
        red.par_chunks_mut(width)
            .zip(green.par_chunks_mut(width))
            .zip(blue.par_chunks_mut(width))
            .zip(image.par_rows())
            .for_each(|(((red, green), blue), row)| {
                let outputs = [red, green, blue];
                for (x, rgb) in row.as_chunks::<CHANNELS>().0.iter().enumerate() {
                    for c in 0..CHANNELS {
                        outputs[c][x] = -(rgb[c] / base[c]).max(MIN_TRANSMISSION).log10();
                    }
                }
            });
        let channels = planes.map(|data| Plane::from_data(width, height, data));
        Self { channels }
    }

    pub(crate) fn channels(&self) -> &[Plane; CHANNELS] {
        &self.channels
    }

    pub(crate) fn width(&self) -> usize {
        self.channels[0].width()
    }

    pub(crate) fn height(&self) -> usize {
        self.channels[0].height()
    }

    /// Weighted mean of the channels: the combined density `D_w`.
    /// `weights` must add up to 1.
    pub(crate) fn weighted(&self, weights: [f32; CHANNELS]) -> Plane {
        let [red, green, blue] = &self.channels;
        Plane::from_fn(self.width(), self.height(), |x, y| {
            weights[0] * red.get(x, y) + weights[1] * green.get(x, y) + weights[2] * blue.get(x, y)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_is_minus_log10_of_value_over_base() {
        let image = LinearImage::try_new(2, 1, vec![0.5, 0.05, 0.4, 0.0, 0.5, 0.4]).unwrap();
        let base = FilmBase::try_new([0.5, 0.5, 0.4]).unwrap();
        let density = Density::new(&image, &base);
        let [red, green, blue] = density.channels();
        assert!((red.get(0, 0)).abs() < 1e-6);
        assert!((green.get(0, 0) - 1.0).abs() < 1e-6);
        assert!((blue.get(0, 0)).abs() < 1e-6);
        // Zero transmission stops at the lowest transmission.
        assert!((red.get(1, 0) - 4.0).abs() < 1e-6);
    }

    #[test]
    fn weighted_density_is_the_weighted_mean() {
        let image = LinearImage::try_new(1, 1, vec![0.1, 0.01, 1.0]).unwrap();
        let base = FilmBase::try_new([1.0, 1.0, 1.0]).unwrap();
        let d_w = Density::new(&image, &base).weighted([0.5, 0.25, 0.25]);
        assert!((d_w.get(0, 0) - 1.0).abs() < 1e-6);
    }
}
