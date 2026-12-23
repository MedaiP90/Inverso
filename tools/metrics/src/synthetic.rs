//! Synthetic defects painted in density on a clean tile (design 12.1),
//! with their ground truth. Seeded, so a run is reproducible.
//!
//! The sizes of the defects are in pixels of the original scan. On a scan
//! that is scaled down, the defects keep their size in mm; the optics blur
//! keeps its size in pixels, as in a real scan of a larger format.

mod pattern;

use std::ops::Range;

use inverso_core::{CHANNELS, LinearImage, downscale};
use inverso_engine::FilmAxis;

pub use pattern::{PatternCase, PatternFrame};

/// Defects of each kind on one tile.
const DUST_PER_TILE: usize = 10;
const HAIRS_PER_TILE: usize = 2;
const SCRATCHES_PER_KIND: usize = 1;
/// Free space kept between two defects.
const SPACING_PX: f32 = 16.0;
/// Tries to place one defect before it is dropped.
const PLACE_TRIES: usize = 60;
/// Distance between two stamps along a line.
const LINE_STEP_PX: f32 = 0.5;
/// Blur of the scan optics, as a Gaussian `σ` in pixels. It gives the
/// painted dust the same edge sharpness as the real dust of the tiles.
const OPTICS_SIGMA_PX: f32 = 1.2;
/// Share of its peak coverage from which a pixel belongs to the ground
/// truth of a defect: the visible footprint after the blur.
const TRUTH_COVERAGE: f32 = 0.25;

/// Scales a scan down to `ratio` of its size, as a scan of the same film
/// with fewer pixels per mm. The blur of the optics shrinks with the image,
/// so the missing part is added again.
pub fn rescan(image: &LinearImage, ratio: f32) -> LinearImage {
    let long_side = image.width().max(image.height()) as f32 * ratio;
    let small = downscale(image, long_side.round() as usize);
    let missing = OPTICS_SIGMA_PX * (1.0 - ratio * ratio).max(0.0).sqrt();
    if missing <= 0.0 {
        return small;
    }
    let kernel = gaussian_kernel(missing);
    let (width, height) = (small.width(), small.height());
    let rows = convolve(small.data(), &kernel, (width, height), CHANNELS);
    let columns = convolve(&rows, &kernel, (width, height), width * CHANNELS);
    LinearImage::try_new(width, height, columns).expect("same size as the scaled image")
}

/// Normalized Gaussian weights from `-3σ` to `3σ`.
fn gaussian_kernel(sigma: f32) -> Vec<f32> {
    let reach = (3.0 * sigma).ceil() as usize;
    let weights: Vec<f32> = (0..=2 * reach)
        .map(|i| (-((i as f32 - reach as f32) / sigma).powi(2) / 2.0).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    weights.iter().map(|weight| weight / total).collect()
}

/// Convolves interleaved RGB rows of `size` with `kernel` in one direction:
/// `stride` is the distance in values between two neighbors, one pixel for
/// the rows and one row for the columns. Edge pixels repeat outward.
fn convolve(
    data: &[f32],
    kernel: &[f32],
    (width, height): (usize, usize),
    stride: usize,
) -> Vec<f32> {
    let reach = kernel.len() / 2;
    let along_row = stride == CHANNELS;
    let length = if along_row { width } else { height };
    (0..data.len())
        .map(|index| {
            let pixel = index / CHANNELS;
            let at = if along_row {
                pixel % width
            } else {
                pixel / width
            };
            let line_start = index - at * stride;
            kernel
                .iter()
                .enumerate()
                .map(|(i, weight)| {
                    let neighbor = (at + i).saturating_sub(reach).min(length - 1);
                    weight * data[line_start + neighbor * stride]
                })
                .sum()
        })
        .collect()
}

/// Kind of a synthetic defect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Dust,
    Hair,
    EmulsionScratch,
    BaseScratch,
}

/// One synthetic defect with its ground truth.
#[derive(Clone, Debug)]
pub struct Defect {
    pub kind: Kind,
    /// Mean painted density change of the strongest channel.
    pub delta_d: f32,
    /// Width in pixels of the original scan.
    pub width_px: f32,
    /// Pixels with at least a quarter of the peak coverage, after the blur.
    pub pixels: Vec<(usize, usize)>,
}

/// Small seeded generator (SplitMix64).
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform value in `low..high`.
    fn range(&mut self, low: f32, high: f32) -> f32 {
        let unit = (self.next() >> 40) as f32 / (1u64 << 24) as f32;
        low + (high - low) * unit
    }

    /// Standard normal value (Box-Muller).
    fn gaussian(&mut self) -> f32 {
        let radius = (-2.0 * self.range(f32::MIN_POSITIVE, 1.0).ln()).sqrt();
        radius * self.range(0.0, std::f32::consts::TAU).cos()
    }

    fn chance(&mut self, probability: f32) -> bool {
        self.range(0.0, 1.0) < probability
    }
}

/// The tile that gets the defects.
#[derive(Copy, Clone, Debug)]
struct Canvas {
    size: (usize, usize),
    /// Size of the tile as a part of the original.
    ratio: f32,
}

impl Canvas {
    /// Size of the tile in pixels of the original scan.
    fn original_size(self) -> (f32, f32) {
        (
            self.size.0 as f32 / self.ratio,
            self.size.1 as f32 / self.ratio,
        )
    }

    /// Stamp of a line of `half_width` through `points` with a soft edge of
    /// `edge`, all in pixels of the original scan. The edge on the tile is
    /// at least one pixel.
    fn line(self, points: &[(f32, f32)], half_width: f32, edge: f32) -> Option<Stamp> {
        let points: Vec<(f32, f32)> = points
            .iter()
            .map(|&(x, y)| (x * self.ratio, y * self.ratio))
            .collect();
        let edge = (edge * self.ratio).max(1.0);
        Stamp::line(&points, half_width * self.ratio, edge, self.size)
    }
}

/// Coverage of one defect in a box of the tile, from 0 to 1.
struct Stamp {
    left: usize,
    top: usize,
    width: usize,
    height: usize,
    coverage: Vec<f32>,
}

impl Stamp {
    /// An empty stamp over the box `left..right`, `top..bottom` of a tile
    /// of `size`, clipped to the tile; `None` if nothing is inside.
    fn empty(bounds: [f32; 4], size: (usize, usize)) -> Option<Self> {
        let clip = |v: f32, max: usize| (v.floor().max(0.0) as usize).min(max);
        let (left, top) = (clip(bounds[0], size.0), clip(bounds[1], size.1));
        let (right, bottom) = (clip(bounds[2] + 1.0, size.0), clip(bounds[3] + 1.0, size.1));
        (right > left && bottom > top).then(|| Self {
            left,
            top,
            width: right - left,
            height: bottom - top,
            coverage: vec![0.0; (right - left) * (bottom - top)],
        })
    }

    /// Keeps the larger coverage of `cover(x, y)` at each pixel, where
    /// `x`, `y` are the pixel center.
    fn paint(&mut self, cover: impl Fn(f32, f32) -> f32) {
        for row in 0..self.height {
            for column in 0..self.width {
                let (x, y) = (
                    (self.left + column) as f32 + 0.5,
                    (self.top + row) as f32 + 0.5,
                );
                let cell = &mut self.coverage[row * self.width + column];
                *cell = cell.max(cover(x, y));
            }
        }
    }

    /// Coverage of a line of `half_width` through `points`, with a soft
    /// edge of `edge` pixels.
    fn line(
        points: &[(f32, f32)],
        half_width: f32,
        edge: f32,
        size: (usize, usize),
    ) -> Option<Self> {
        let reach = half_width + edge + 1.0;
        let bounds = points.iter().fold(
            [f32::MAX, f32::MAX, f32::MIN, f32::MIN],
            |[l, t, r, b], &(x, y)| {
                [
                    l.min(x - reach),
                    t.min(y - reach),
                    r.max(x + reach),
                    b.max(y + reach),
                ]
            },
        );
        let mut stamp = Self::empty(bounds, size)?;
        for &(px, py) in points {
            let left = ((px - reach).floor().max(stamp.left as f32) as usize).max(stamp.left);
            let top = ((py - reach).floor().max(stamp.top as f32) as usize).max(stamp.top);
            let right = ((px + reach).ceil() as usize).min(stamp.left + stamp.width);
            let bottom = ((py + reach).ceil() as usize).min(stamp.top + stamp.height);
            for y in top..bottom {
                for x in left..right {
                    let distance =
                        ((x as f32 + 0.5 - px).powi(2) + (y as f32 + 0.5 - py).powi(2)).sqrt();
                    let cover = ((half_width + edge / 2.0 - distance) / edge).clamp(0.0, 1.0);
                    let cell = &mut stamp.coverage[(y - stamp.top) * stamp.width + x - stamp.left];
                    *cell = cell.max(cover);
                }
            }
        }
        Some(stamp)
    }

    /// The coverage after the blur of the scan optics, in a box grown by
    /// three `σ` and clipped to the tile of `size`.
    fn blurred(&self, size: (usize, usize)) -> Self {
        let kernel = gaussian_kernel(OPTICS_SIGMA_PX);
        let reach = kernel.len() / 2;
        let left = self.left.saturating_sub(reach);
        let top = self.top.saturating_sub(reach);
        let right = (self.left + self.width + reach).min(size.0);
        let bottom = (self.top + self.height + reach).min(size.1);
        let (width, height) = (right - left, bottom - top);
        let source = |x: usize, y: usize| -> f32 {
            let (Some(column), Some(row)) = (x.checked_sub(self.left), y.checked_sub(self.top))
            else {
                return 0.0;
            };
            if column < self.width && row < self.height {
                self.coverage[row * self.width + column]
            } else {
                0.0
            }
        };
        let blur = |at: usize, sample: &dyn Fn(usize) -> f32| -> f32 {
            kernel
                .iter()
                .enumerate()
                .filter_map(|(i, k)| (at + i).checked_sub(reach).map(|p| k * sample(p)))
                .sum()
        };
        let mut rows = vec![0.0; width * height];
        for row in 0..height {
            for column in 0..width {
                rows[row * width + column] = blur(left + column, &|x| source(x, top + row));
            }
        }
        let mut coverage = vec![0.0; width * height];
        for row in 0..height {
            for column in 0..width {
                coverage[row * width + column] = blur(top + row, &|y| {
                    y.checked_sub(top)
                        .filter(|&r| r < height)
                        .map_or(0.0, |r| rows[r * width + column])
                });
            }
        }
        Self {
            left,
            top,
            width,
            height,
            coverage,
        }
    }

    /// Pixels with at least [`TRUTH_COVERAGE`] of the peak coverage: the
    /// visible footprint of the defect. The tails of a strong defect stay
    /// above the grain, so the half-maximum footprint is too small.
    fn truth(&self) -> Vec<(usize, usize)> {
        let peak = self.coverage.iter().fold(0.0f32, |m, &c| m.max(c));
        if peak <= 0.0 {
            return Vec::new();
        }
        (0..self.height)
            .flat_map(|row| (0..self.width).map(move |column| (column, row)))
            .filter(|&(column, row)| {
                self.coverage[row * self.width + column] >= TRUTH_COVERAGE * peak
            })
            .map(|(column, row)| (self.left + column, self.top + row))
            .collect()
    }

    /// Box grown by `spacing`, as `[left, top, right, bottom]`.
    fn spaced_box(&self, spacing: f32) -> [f32; 4] {
        [
            self.left as f32 - spacing,
            self.top as f32 - spacing,
            (self.left + self.width) as f32 + spacing,
            (self.top + self.height) as f32 + spacing,
        ]
    }

    /// Multiplies each pixel by `10^(sign · ΔD_c · coverage)` per channel:
    /// a density change of `delta[c]` at full coverage. A density drop
    /// stops at the film base, where the film has no density left.
    fn apply(
        &self,
        image: &mut [f32],
        width: usize,
        delta: [f32; CHANNELS],
        base: [f32; CHANNELS],
    ) {
        for row in 0..self.height {
            for column in 0..self.width {
                let cover = self.coverage[row * self.width + column];
                if cover <= 0.0 {
                    continue;
                }
                let index = ((self.top + row) * width + self.left + column) * CHANNELS;
                for c in 0..CHANNELS {
                    let value = image[index + c] * 10f32.powf(-delta[c] * cover);
                    image[index + c] = if delta[c] < 0.0 {
                        value.min(base[c].max(image[index + c]))
                    } else {
                        value
                    };
                }
            }
        }
    }
}

/// Paints the synthetic defects of one `seed` on `tile` and returns the
/// changed tile with the ground truth. `film_base` is the linear value of
/// the clear film; `axis` the film transport direction; `ratio` the size of
/// the tile as a part of the original scan.
pub fn paint(
    tile: &LinearImage,
    film_base: [f32; CHANNELS],
    axis: FilmAxis,
    ratio: f32,
    seed: u64,
) -> (LinearImage, Vec<Defect>) {
    let mut random = Random::new(seed);
    let mut painter = Painter::new(tile, film_base, ratio, SPACING_PX);
    let plan = [
        (Kind::Dust, DUST_PER_TILE),
        (Kind::Hair, HAIRS_PER_TILE),
        (Kind::EmulsionScratch, SCRATCHES_PER_KIND),
        (Kind::BaseScratch, SCRATCHES_PER_KIND),
    ];
    for (kind, count) in plan {
        for _ in 0..count {
            painter.place(kind, |canvas| {
                Shape::random(kind, &mut random, canvas, axis)
            });
        }
    }
    painter.finish()
}

/// A tile while it gets its defects.
struct Painter {
    canvas: Canvas,
    data: Vec<f32>,
    film_base: [f32; CHANNELS],
    /// Free space around each defect, in pixels of the original scan.
    spacing: f32,
    /// Boxes of the defects with their free space.
    placed: Vec<[f32; 4]>,
    defects: Vec<Defect>,
}

impl Painter {
    fn new(tile: &LinearImage, film_base: [f32; CHANNELS], ratio: f32, spacing: f32) -> Self {
        Self {
            canvas: Canvas {
                size: (tile.width(), tile.height()),
                ratio,
            },
            data: tile.clone().into_data(),
            film_base,
            spacing,
            placed: Vec::new(),
            defects: Vec::new(),
        }
    }

    /// Paints the first shape of `next_shape` that has enough free space.
    /// After too many tries, it paints nothing.
    fn place(&mut self, kind: Kind, mut next_shape: impl FnMut(Canvas) -> Option<Shape>) {
        for _ in 0..PLACE_TRIES {
            if let Some(shape) = next_shape(self.canvas)
                && self.paint(kind, &shape)
            {
                break;
            }
        }
    }

    /// Paints `shape`, or returns `false` if it has no free space or no
    /// pixel on the tile.
    fn paint(&mut self, kind: Kind, shape: &Shape) -> bool {
        let size = self.canvas.size;
        let spaced = shape.stamp.spaced_box(self.spacing * self.canvas.ratio);
        if self.placed.iter().any(|other| overlaps(other, &spaced)) {
            return false;
        }
        let seen = shape.stamp.blurred(size);
        let pixels = seen.truth();
        if pixels.is_empty() {
            return false;
        }
        let before = self.data.clone();
        seen.apply(&mut self.data, size.0, shape.delta, self.film_base);
        for (stamp, delta) in &shape.side_lines {
            stamp
                .blurred(size)
                .apply(&mut self.data, size.0, *delta, self.film_base);
        }
        self.placed.push(spaced);
        self.defects.push(Defect {
            kind,
            delta_d: painted_delta(&before, &self.data, &pixels, size.0),
            width_px: shape.width_px,
            pixels,
        });
        true
    }

    fn finish(self) -> (LinearImage, Vec<Defect>) {
        let (width, height) = self.canvas.size;
        let image = LinearImage::try_new(width, height, self.data).expect("same size as the tile");
        (image, self.defects)
    }
}

/// Mean over `pixels` of the largest density change of a channel between
/// `before` and `after`. A density drop can be smaller than planned, where
/// the film base stops it.
fn painted_delta(before: &[f32], after: &[f32], pixels: &[(usize, usize)], width: usize) -> f32 {
    let sum: f32 = pixels
        .iter()
        .map(|&(x, y)| {
            let index = (y * width + x) * CHANNELS;
            (0..CHANNELS)
                .map(|c| {
                    (before[index + c] / after[index + c].max(f32::MIN_POSITIVE))
                        .log10()
                        .abs()
                })
                .fold(0.0, f32::max)
        })
        .sum();
    sum / pixels.len().max(1) as f32
}

fn overlaps(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// One random defect before it is placed.
struct Shape {
    stamp: Stamp,
    delta: [f32; CHANNELS],
    width_px: f32,
    /// Weak lines next to a base scratch, with their density change.
    side_lines: Vec<(Stamp, [f32; CHANNELS])>,
}

impl Shape {
    fn random(kind: Kind, random: &mut Random, canvas: Canvas, axis: FilmAxis) -> Option<Self> {
        match kind {
            Kind::Dust => Self::dust(random, canvas),
            Kind::Hair => Self::hair(random, canvas),
            Kind::EmulsionScratch => Self::emulsion_scratch(random, canvas, axis),
            Kind::BaseScratch => Self::base_scratch(random, canvas, axis),
        }
    }

    /// An irregular blob of 2 to 15 px with a soft edge of 1 px and a
    /// neutral density rise of 0.1 to 1.5.
    fn dust(random: &mut Random, canvas: Canvas) -> Option<Self> {
        Self::blob(random, canvas, 1.0..7.5, 0.1..1.5)
    }

    /// An irregular neutral blob with a radius and a density rise in the
    /// given ranges.
    fn blob(
        random: &mut Random,
        canvas: Canvas,
        radius: Range<f32>,
        delta: Range<f32>,
    ) -> Option<Self> {
        let original_radius = random.range(radius.start, radius.end);
        let radius = original_radius * canvas.ratio;
        let (cx, cy) = (
            random.range(0.0, canvas.size.0 as f32),
            random.range(0.0, canvas.size.1 as f32),
        );
        let harmonics = [
            (
                random.range(0.0, 0.25),
                random.range(0.0, std::f32::consts::TAU),
            ),
            (
                random.range(0.0, 0.15),
                random.range(0.0, std::f32::consts::TAU),
            ),
        ];
        let reach = radius * 1.5 + 1.0;
        let mut stamp = Stamp::empty(
            [cx - reach, cy - reach, cx + reach, cy + reach],
            canvas.size,
        )?;
        stamp.paint(|x, y| {
            let (dx, dy) = (x - cx, y - cy);
            let angle = dy.atan2(dx);
            let edge = radius
                * (1.0
                    + harmonics[0].0 * (2.0 * angle + harmonics[0].1).sin()
                    + harmonics[1].0 * (3.0 * angle + harmonics[1].1).sin());
            (edge - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
        });
        let delta = random.range(delta.start, delta.end);
        Some(Self {
            stamp,
            delta: [delta; CHANNELS],
            width_px: 2.0 * original_radius,
            side_lines: Vec::new(),
        })
    }

    /// A Bézier curve of 60 px up to the tile size, 3 to 15 px wide (lint
    /// to human hair at 24 MP), with a neutral density rise.
    fn hair(random: &mut Random, canvas: Canvas) -> Option<Self> {
        let size = canvas.original_size();
        let length = random.range(60.0, size.0.max(size.1));
        let start = (random.range(0.0, size.0), random.range(0.0, size.1));
        let angle = random.range(0.0, std::f32::consts::TAU);
        let (dx, dy) = (angle.cos(), angle.sin());
        let bend = |t: f32, random: &mut Random| {
            let offset = random.range(-0.3, 0.3) * length;
            (
                start.0 + dx * t * length - dy * offset,
                start.1 + dy * t * length + dx * offset,
            )
        };
        let controls = [
            start,
            bend(1.0 / 3.0, random),
            bend(2.0 / 3.0, random),
            bend(1.0, random),
        ];
        let inside = |&(x, y): &(f32, f32)| x >= 0.0 && y >= 0.0 && x < size.0 && y < size.1;
        if !controls.iter().all(inside) {
            return None;
        }
        let steps = (length * 1.5 / LINE_STEP_PX) as usize;
        let points: Vec<(f32, f32)> = (0..=steps)
            .map(|i| bezier(&controls, i as f32 / steps as f32))
            .collect();
        let width = random.range(3.0, 15.0);
        let stamp = canvas.line(&points, width / 2.0, 1.0)?;
        let delta = random.range(0.15, 1.0);
        Some(Self {
            stamp,
            delta: [delta; CHANNELS],
            width_px: width,
            side_lines: Vec::new(),
        })
    }

    /// A straight line along the film axis (±2°), 1 to 6 px wide, that
    /// lowers the density of one or more channels.
    fn emulsion_scratch(random: &mut Random, canvas: Canvas, axis: FilmAxis) -> Option<Self> {
        let width = random.range(1.0, 6.0);
        let points = straight_points(random, canvas.original_size(), axis);
        let stamp = canvas.line(&points, width / 2.0, 1.0)?;
        let depth = random.range(0.1, 0.6);
        let mut delta = [0.0; CHANNELS];
        let first = (random.range(0.0, CHANNELS as f32) as usize).min(CHANNELS - 1);
        for (c, value) in delta.iter_mut().enumerate() {
            if c == first || random.chance(0.4) {
                *value = -depth;
            }
        }
        Some(Self {
            stamp,
            delta,
            width_px: width,
            side_lines: Vec::new(),
        })
    }

    /// A straight line along the film axis (±2°), 2 to 8 px wide, with a
    /// soft edge and a neutral density rise; half of them have a weak
    /// density drop on one side.
    fn base_scratch(random: &mut Random, canvas: Canvas, axis: FilmAxis) -> Option<Self> {
        let width = random.range(2.0, 8.0);
        let points = straight_points(random, canvas.original_size(), axis);
        let stamp = canvas.line(&points, width / 2.0, 3.0)?;
        let delta = random.range(0.05, 0.4);
        let mut side_lines = Vec::new();
        if random.chance(0.5) {
            let (dx, dy) = direction(&points);
            let shift = width;
            let side: Vec<(f32, f32)> = points
                .iter()
                .map(|&(x, y)| (x - dy * shift, y + dx * shift))
                .collect();
            if let Some(side) = canvas.line(&side, 1.0, 2.0) {
                side_lines.push((side, [-0.3 * delta; CHANNELS]));
            }
        }
        Some(Self {
            stamp,
            delta: [delta; CHANNELS],
            width_px: width,
            side_lines,
        })
    }
}

/// Points of a straight line along the film axis within ±2°, 30% to all
/// of the tile long.
fn straight_points(random: &mut Random, size: (f32, f32), axis: FilmAxis) -> Vec<(f32, f32)> {
    let tilt = random.range(-2.0, 2.0).to_radians();
    let (along, across) = match axis {
        FilmAxis::Horizontal => (size.0, size.1),
        FilmAxis::Vertical => (size.1, size.0),
    };
    let length = random.range(0.3, 1.0) * along;
    let start = random.range(0.0, along - length);
    let offset = random.range(0.0, across);
    let steps = (length / LINE_STEP_PX) as usize;
    (0..=steps)
        .map(|i| {
            let t = start + i as f32 * LINE_STEP_PX;
            let s = offset + (t - start) * tilt.tan();
            match axis {
                FilmAxis::Horizontal => (t, s),
                FilmAxis::Vertical => (s, t),
            }
        })
        .collect()
}

fn direction(points: &[(f32, f32)]) -> (f32, f32) {
    let (first, last) = (points[0], points[points.len() - 1]);
    let (dx, dy) = (last.0 - first.0, last.1 - first.1);
    let length = (dx * dx + dy * dy).sqrt().max(f32::EPSILON);
    (dx / length, dy / length)
}

fn bezier(p: &[(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    (
        w.iter().zip(p).map(|(w, p)| w * p.0).sum(),
        w.iter().zip(p).map(|(w, p)| w * p.1).sum(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gray_tile() -> LinearImage {
        LinearImage::try_new(256, 256, vec![0.2; 256 * 256 * CHANNELS]).unwrap()
    }

    #[test]
    fn the_same_seed_paints_the_same_defects() {
        let (a, truth_a) = paint(&gray_tile(), [0.8; CHANNELS], FilmAxis::Horizontal, 1.0, 7);
        let (b, truth_b) = paint(&gray_tile(), [0.8; CHANNELS], FilmAxis::Horizontal, 1.0, 7);
        assert_eq!(a, b);
        assert_eq!(truth_a.len(), truth_b.len());
        assert!(truth_a.iter().any(|d| d.kind == Kind::Dust));
    }

    #[test]
    fn a_shape_at_half_the_scale_has_half_the_size() {
        let shape = |kind, ratio: f32| {
            let side = (1024.0 * ratio) as usize;
            let canvas = Canvas {
                size: (side, side),
                ratio,
            };
            Shape::random(kind, &mut Random::new(7), canvas, FilmAxis::Horizontal).unwrap()
        };
        for kind in [Kind::Dust, Kind::EmulsionScratch] {
            let (full, half) = (shape(kind, 1.0), shape(kind, 0.5));
            assert!((full.width_px - half.width_px).abs() < 1e-4);
            let area = |shape: &Shape| shape.stamp.coverage.iter().sum::<f32>();
            let ratio = area(&half) / area(&full);
            assert!((ratio - 0.25).abs() < 0.03, "{kind:?}: {ratio}");
        }
    }

    #[test]
    fn a_rescan_keeps_the_mean_and_adds_the_optics_blur() {
        let mut data = vec![0.0; 80 * 80 * CHANNELS];
        for y in 40..42 {
            for x in 40..42 {
                data[(y * 80 + x) * CHANNELS..][..CHANNELS].fill(1.0);
            }
        }
        let image = LinearImage::try_new(80, 80, data).unwrap();
        let small = rescan(&image, 0.5);
        assert_eq!((small.width(), small.height()), (40, 40));
        let green = |x, y| small.pixel(x, y).unwrap()[1];
        let total: f32 = small.data().iter().skip(1).step_by(CHANNELS).sum();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
        assert!(green(20, 20) > green(21, 20) && green(21, 20) > 0.05);
        assert!((green(21, 20) - green(20, 21)).abs() < 1e-6);
        assert_eq!(rescan(&image, 1.0), image);
    }

    #[test]
    fn a_density_rise_darkens_and_a_drop_stops_at_the_film_base() {
        let mut data = vec![0.5; 4 * 4 * CHANNELS];
        let stamp = Stamp {
            left: 0,
            top: 0,
            width: 2,
            height: 1,
            coverage: vec![1.0, 1.0],
        };
        stamp.apply(&mut data, 4, [1.0, -1.0, 0.0], [0.6; CHANNELS]);
        assert!((data[0] - 0.05).abs() < 1e-6);
        assert!((data[1] - 0.6).abs() < 1e-6);
        assert!((data[2] - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_blur_keeps_the_total_coverage_inside_the_tile() {
        let stamp = Stamp {
            left: 50,
            top: 50,
            width: 3,
            height: 3,
            coverage: vec![1.0; 9],
        };
        let blurred = stamp.blurred((200, 200));
        let total: f32 = blurred.coverage.iter().sum();
        assert!((total - 9.0).abs() < 0.01, "{total}");
        assert!(blurred.coverage.iter().all(|&c| c < 1.0));
    }

    #[test]
    fn defects_keep_their_spacing() {
        let (_, truth) = paint(&gray_tile(), [0.8; CHANNELS], FilmAxis::Vertical, 1.0, 3);
        let boxes: Vec<[usize; 4]> = truth
            .iter()
            .map(|d| {
                d.pixels
                    .iter()
                    .fold([usize::MAX, usize::MAX, 0, 0], |[l, t, r, b], &(x, y)| {
                        [l.min(x), t.min(y), r.max(x), b.max(y)]
                    })
            })
            .collect();
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                let apart = a[2] < b[0] || b[2] < a[0] || a[3] < b[1] || b[3] < a[1];
                assert!(apart, "{a:?} {b:?}");
            }
        }
    }
}
