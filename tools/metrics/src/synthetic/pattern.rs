//! Synthetic frames with a pattern of repeated spots, or with dense dust.
//! They have no scan content, so everyone can make them.

use inverso_core::{CHANNELS, LinearImage};
use inverso_project::FilmType;

use super::{Defect, Kind, OPTICS_SIGMA_PX, Painter, Random, Shape, convolve, gaussian_kernel};

/// Side of a frame, in pixels of a 24 MP scan.
const SIDE: usize = 1024;
const DENSITY: f32 = 0.7;
/// Grain noise in density, before the blur of the scan optics.
const GRAIN: f32 = 0.04;
/// Random dust on a frame with a pattern.
const DUST_COUNT: usize = 20;
/// Dust on a frame with dense dust, about 100 per megapixel.
const DENSE_DUST_COUNT: usize = 100;
/// Largest move of a dot from its grid place, as a part of the spacing: a
/// fabric is not a perfect grid.
const GRID_JITTER: f32 = 0.03;
/// Density of the threads of the mesh. A thread with a higher density is a
/// line for the detector, and its crossings are then a part of the line.
const THREAD_DELTA_D: f32 = 0.01;
/// Free space around a spot. A larger value makes the distances between
/// random dust more regular than they are on a film.
const SPACING_PX: f32 = 3.0;
const THREAD_WIDTH_PX: f32 = 2.0;

/// The content of a pattern frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PatternCase {
    /// Dots that change mostly one channel, and dust.
    ColoredDots,
    /// Dots that change all channels, and dust.
    NeutralDots,
    /// Dust of a similar size and contrast, without a pattern.
    DenseDust,
    /// Diagonal threads with a knot at each crossing, without dust.
    Mesh,
}

/// One synthetic frame with its ground truth.
pub struct PatternFrame {
    pub image: LinearImage,
    /// Pixels of each spot of the pattern. The detector must reject them.
    pub pattern: Vec<Vec<(usize, usize)>>,
    pub dust: Vec<Defect>,
}

impl PatternFrame {
    /// Linear value of the clear film.
    pub const FILM_BASE: [f32; CHANNELS] = [0.8, 0.5, 0.3];

    /// The frame of `case` with the random sizes and places of `seed`.
    pub fn new(case: PatternCase, film: FilmType, seed: u64) -> Self {
        let mut random = Random::new(seed);
        let dots = Dots::random(&mut random, case);
        let threads = (case == PatternCase::Mesh).then(|| dots.thread_spacing());
        let background = background(&mut random, film, threads);
        let mut painter = Painter::new(&background, Self::FILM_BASE, 1.0, SPACING_PX);

        if case != PatternCase::DenseDust {
            for (x, y) in dots.centers(&mut random, case) {
                painter.paint(Kind::Dust, &dots.shape(x, y));
            }
        }
        let pattern_count = painter.defects.len();
        let dust_count = match case {
            PatternCase::ColoredDots | PatternCase::NeutralDots => DUST_COUNT,
            PatternCase::DenseDust => DENSE_DUST_COUNT,
            PatternCase::Mesh => 0,
        };
        for _ in 0..dust_count {
            painter.place(Kind::Dust, |canvas| match case {
                PatternCase::DenseDust => Shape::blob(&mut random, canvas, 4.0..6.0, 0.5..0.8),
                _ => Shape::dust(&mut random, canvas),
            });
        }

        let (image, mut spots) = painter.finish();
        let dust = spots.split_off(pattern_count);
        Self {
            image,
            pattern: spots.into_iter().map(|spot| spot.pixels).collect(),
            dust,
        }
    }
}

/// The equal dots of one pattern.
struct Dots {
    radius: f32,
    spacing: f32,
    delta: [f32; CHANNELS],
}

impl Dots {
    fn random(random: &mut Random, case: PatternCase) -> Self {
        let delta = random.range(0.4, 1.2);
        let share = match case {
            PatternCase::ColoredDots => [0.1, 1.0, 0.1],
            _ => [1.0; CHANNELS],
        };
        Self {
            radius: random.range(3.0, 7.0),
            spacing: random.range(60.0, 100.0),
            delta: share.map(|part| part * delta),
        }
    }

    /// Distance along a row between two parallel threads of the mesh, so
    /// that the crossings have the spacing of the dots.
    fn thread_spacing(&self) -> f32 {
        self.spacing * std::f32::consts::SQRT_2
    }

    /// Dots fill a patch in the middle of the frame. The knots of a mesh
    /// fill the frame, on the crossings of its diagonal threads.
    fn centers(&self, random: &mut Random, case: PatternCase) -> Vec<(f32, f32)> {
        let side = SIDE as f32;
        if case == PatternCase::Mesh {
            let spacing = self.thread_spacing();
            let count = (2.0 * side / spacing) as i32;
            return (0..=count)
                .flat_map(|sum| (-count..=count).map(move |difference| (sum, difference)))
                .map(|(sum, difference)| {
                    let (sum, difference) = (sum as f32, difference as f32);
                    let half = spacing / 2.0;
                    ((sum + difference) * half, (sum - difference) * half)
                })
                .filter(|(x, y)| (0.0..side).contains(x) && (0.0..side).contains(y))
                .collect();
        }
        let count = (0.6 * side / self.spacing) as usize;
        let start = 0.2 * side;
        let jitter = GRID_JITTER * self.spacing;
        (0..count * count)
            .map(|index| {
                let (column, row) = ((index % count) as f32, (index / count) as f32);
                (
                    start + column * self.spacing + random.range(-jitter, jitter),
                    start + row * self.spacing + random.range(-jitter, jitter),
                )
            })
            .collect()
    }

    fn shape(&self, x: f32, y: f32) -> Shape {
        let half_width = self.radius - 0.5;
        let stamp = super::Stamp::line(&[(x, y)], half_width, 1.0, (SIDE, SIDE));
        Shape {
            stamp: stamp.expect("the center is on the frame"),
            delta: self.delta,
            width_px: 2.0 * self.radius,
            side_lines: Vec::new(),
        }
    }
}

/// Flat frame with grain, and with the threads of a mesh if `thread_spacing`
/// is given. B&W grain is the same in all channels.
fn background(random: &mut Random, film: FilmType, thread_spacing: Option<f32>) -> LinearImage {
    let mut density = Vec::with_capacity(SIDE * SIDE * CHANNELS);
    for index in 0..SIDE * SIDE {
        let (x, y) = ((index % SIDE) as f32, (index / SIDE) as f32);
        let thread = thread_spacing.is_some_and(|spacing| on_thread(x, y, spacing));
        let level = DENSITY + if thread { THREAD_DELTA_D } else { 0.0 };
        let gray = random.gaussian();
        for _ in 0..CHANNELS {
            let grain = if film == FilmType::Bw {
                gray
            } else {
                random.gaussian()
            };
            density.push(level + GRAIN * grain);
        }
    }
    let kernel = gaussian_kernel(OPTICS_SIGMA_PX);
    let rows = convolve(&density, &kernel, (SIDE, SIDE), CHANNELS);
    let mut data = convolve(&rows, &kernel, (SIDE, SIDE), SIDE * CHANNELS);
    for (index, value) in data.iter_mut().enumerate() {
        *value = PatternFrame::FILM_BASE[index % CHANNELS] * 10f32.powf(-*value);
    }
    LinearImage::try_new(SIDE, SIDE, data).expect("three values for each pixel")
}

/// Returns `true` on the diagonal threads through the origin that are
/// `spacing` apart along the rows.
fn on_thread(x: f32, y: f32, spacing: f32) -> bool {
    [x + y, x - y]
        .iter()
        .any(|along: &f32| (along + THREAD_WIDTH_PX / 2.0).rem_euclid(spacing) < THREAD_WIDTH_PX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dots_and_dust_are_separate_and_repeat_with_the_seed() {
        let frame = |seed| PatternFrame::new(PatternCase::NeutralDots, FilmType::Bw, seed);
        let first = frame(1);
        assert!(first.pattern.len() >= 25, "{}", first.pattern.len());
        assert_eq!(first.dust.len(), DUST_COUNT);
        assert_eq!(first.image, frame(1).image);
        assert_ne!(first.image, frame(2).image);
    }

    #[test]
    fn only_dense_dust_has_no_pattern_and_only_the_mesh_has_no_dust() {
        let dense = PatternFrame::new(PatternCase::DenseDust, FilmType::C41, 1);
        assert!(dense.pattern.is_empty() && !dense.dust.is_empty());
        let mesh = PatternFrame::new(PatternCase::Mesh, FilmType::Bw, 1);
        assert!(!mesh.pattern.is_empty() && mesh.dust.is_empty());
    }
}
