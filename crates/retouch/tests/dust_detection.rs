//! Dust detection and shape filter on synthetic scans.

use std::time::Instant;

use inverso_core::LinearImage;
use inverso_retouch::{DustCandidate, DustMask, DustStrength, detect_dust};

const SPOT_COUNT: usize = 20;

/// Small deterministic random generator (xorshift), so the tests need no
/// extra dependency and give the same image every time.
struct Random(u64);

impl Random {
    /// Uniform value in 0..1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

/// Scan of a negative with a smooth texture and 1 % noise, like a
/// flat-fielded scan before the inversion. The orange mask makes the blue
/// channel dim.
fn textured_scan(width: usize, height: usize) -> Vec<f32> {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut data = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let (fx, fy) = (x as f32, y as f32);
            let texture = 0.4
                + 0.15 * (fx / 37.0).sin() * (fy / 23.0).cos()
                + 0.1 * (fx / 9.0 + fy / 13.0).sin();
            let noise = 1.0 + 0.01 * (random.next() + random.next() + random.next() - 1.5) * 2.0;
            let value = texture * noise;
            data.extend([value, 0.8 * value, 0.3 * value]);
        }
    }
    data
}

/// Darkens the pixels where `inside` is true: 40 % of the light blocked.
fn darken(data: &mut [f32], width: usize, height: usize, inside: impl Fn(f32, f32) -> bool) {
    for y in 0..height {
        for x in 0..width {
            if inside(x as f32, y as f32) {
                for value in &mut data[(y * width + x) * 3..][..3] {
                    *value *= 0.6;
                }
            }
        }
    }
}

/// Adds round dark specks (radius 2 px, 40 % of the light blocked) on a
/// grid, and returns their centers.
fn add_spots(data: &mut [f32], width: usize, height: usize) -> Vec<(usize, usize)> {
    let centers: Vec<(usize, usize)> = (0..SPOT_COUNT)
        .map(|i| {
            (
                width * (i % 5 * 2 + 1) / 10 + i * 3,
                height * (i / 5 * 2 + 1) / 8,
            )
        })
        .collect();
    darken(data, width, height, |x, y| {
        centers.iter().any(|&(cx, cy)| {
            let (dx, dy) = (x - cx as f32, y - cy as f32);
            dx * dx + dy * dy <= 4.5
        })
    });
    centers
}

fn covers(candidate: &DustCandidate, (x, y): (usize, usize)) -> bool {
    let rect = candidate.bounding_box;
    (rect.left..rect.right).contains(&(x as u32)) && (rect.top..rect.bottom).contains(&(y as u32))
}

fn found_spots(mask: &DustMask, centers: &[(usize, usize)]) -> usize {
    centers
        .iter()
        .filter(|&&center| mask.spots.iter().any(|spot| covers(spot, center)))
        .count()
}

fn spotted_scan() -> (LinearImage, Vec<(usize, usize)>) {
    let (width, height) = (1200, 800);
    let mut data = textured_scan(width, height);
    let centers = add_spots(&mut data, width, height);
    (LinearImage::try_new(width, height, data).unwrap(), centers)
}

#[test]
fn finds_most_spots_on_textured_scan() {
    let (image, centers) = spotted_scan();
    for strength in [DustStrength::Low, DustStrength::Medium, DustStrength::High] {
        let found = found_spots(&detect_dust(&image, strength), &centers);
        assert!(
            found >= 18,
            "{strength:?} found {found} of {SPOT_COUNT} spots"
        );
    }
}

#[test]
fn off_finds_nothing() {
    let (image, _) = spotted_scan();
    let mask = detect_dust(&image, DustStrength::Off);
    assert!(mask.spots.is_empty() && mask.runs.is_empty());
}

#[test]
fn higher_strength_never_finds_fewer_spots() {
    let (image, centers) = spotted_scan();
    let found: Vec<usize> = [DustStrength::Low, DustStrength::Medium, DustStrength::High]
        .into_iter()
        .map(|strength| found_spots(&detect_dust(&image, strength), &centers))
        .collect();
    assert!(found.is_sorted(), "spots found by strength: {found:?}");
}

#[test]
fn candidates_describe_their_pixels() {
    let (image, _) = spotted_scan();
    for (index, candidate) in detect_dust(&image, DustStrength::Medium)
        .spots
        .iter()
        .enumerate()
    {
        assert_eq!(candidate.id, index);
        assert_eq!(
            candidate.area,
            candidate.runs.iter().map(|run| run.len()).sum::<usize>()
        );
        assert!(candidate.contrast > 0.0);
    }
}

/// Run with `cargo test --release -p inverso-retouch -- --ignored --nocapture`.
#[test]
#[ignore = "performance measurement, needs a release build"]
fn detects_24_megapixel_scan_in_one_second() {
    let (width, height) = (6000, 4000);
    let mut data = textured_scan(width, height);
    add_spots(&mut data, width, height);
    let image = LinearImage::try_new(width, height, data).unwrap();
    let start = Instant::now();
    let mask = detect_dust(&image, DustStrength::High);
    let elapsed = start.elapsed();
    println!("24 MP detection: {elapsed:?}, {} spots", mask.spots.len());
    assert!(elapsed.as_secs_f32() < 1.0, "took {elapsed:?}");
}

#[test]
fn mask_covers_each_spot_with_a_margin() {
    let (image, _) = spotted_scan();
    let mask = detect_dust(&image, DustStrength::Medium);
    let spot_area: usize = mask.spots.iter().map(|spot| spot.area).sum();
    assert!(mask.area() > spot_area, "the mask grows the spots");
    for spot in &mask.spots {
        for run in &spot.runs {
            assert!(mask.runs.iter().any(|covering| covering.y == run.y
                && covering.x_start <= run.x_start
                && run.x_end <= covering.x_end));
        }
    }
}

/// Scan with the smooth texture, one straight scratch, and one curved hair,
/// both 2 px wide. Returns the image and one point on each line.
fn scratched_scan() -> (LinearImage, [(usize, usize); 2]) {
    let (width, height) = (1200, 800);
    let mut data = textured_scan(width, height);
    darken(&mut data, width, height, |x, y| {
        let scratch = (200.0..320.0).contains(&x) && (y - (300.0 + 0.3 * (x - 200.0))).abs() < 1.0;
        let distance = ((x - 800.0).powi(2) + (y - 500.0).powi(2)).sqrt();
        let hair = (distance - 60.0).abs() < 1.0 && y < 500.0;
        scratch || hair
    });
    let image = LinearImage::try_new(width, height, data).unwrap();
    (image, [(260, 318), (800, 440)])
}

fn keeps_line(mask: &DustMask, point: (usize, usize)) -> bool {
    mask.spots
        .iter()
        .any(|spot| covers(spot, point) && spot.area > 50)
}

#[test]
fn high_keeps_thin_scratches_and_hairs() {
    let (image, points) = scratched_scan();
    let mask = detect_dust(&image, DustStrength::High);
    for point in points {
        assert!(keeps_line(&mask, point), "misses the line at {point:?}");
    }
}

#[test]
fn lower_strengths_keep_no_lines() {
    let (image, points) = scratched_scan();
    for strength in [DustStrength::Low, DustStrength::Medium] {
        let mask = detect_dust(&image, strength);
        for point in points {
            assert!(
                !keeps_line(&mask, point),
                "{strength:?} keeps the line at {point:?}"
            );
        }
    }
}

/// Basket weave with 4 px threads: each thread is bright in its middle and
/// dark at its sides, with 1 % noise. Its many small dark troughs look
/// like dust to the detection.
fn fabric_scan(width: usize, height: usize) -> LinearImage {
    let mut random = Random(0x2545_f491_4f6c_dd1d);
    let mut data = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let horizontal = (x / 4 + y / 4) % 2 == 0;
            let across = if horizontal { y % 4 } else { x % 4 };
            let thread = (std::f32::consts::PI * (across as f32 + 0.5) / 4.0).sin();
            let noise = 1.0 + 0.01 * (random.next() + random.next() + random.next() - 1.5) * 2.0;
            let value = 0.25 * (0.6 + 0.4 * thread) * noise;
            data.extend([value, 0.8 * value, 0.3 * value]);
        }
    }
    LinearImage::try_new(width, height, data).unwrap()
}

#[test]
fn fine_texture_gives_few_false_spots() {
    let image = fabric_scan(1200, 800);
    let count = detect_dust(&image, DustStrength::Medium).spots.len();
    assert!(count < 5, "{count} false spots on the fabric texture");
}
