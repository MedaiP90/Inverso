//! Dust detection on synthetic scans.

use std::time::Instant;

use inverso_core::LinearImage;
use inverso_retouch::{DustCandidate, Strength, detect_dust};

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
    for &(cx, cy) in &centers {
        for y in cy - 2..=cy + 2 {
            for x in cx - 2..=cx + 2 {
                let (dx, dy) = (x as f32 - cx as f32, y as f32 - cy as f32);
                if dx * dx + dy * dy <= 4.5 {
                    for value in &mut data[(y * width + x) * 3..][..3] {
                        *value *= 0.6;
                    }
                }
            }
        }
    }
    centers
}

fn found_spots(candidates: &[DustCandidate], centers: &[(usize, usize)]) -> usize {
    centers
        .iter()
        .filter(|&&(x, y)| {
            candidates.iter().any(|candidate| {
                let rect = candidate.bounding_box;
                (rect.left..rect.right).contains(&(x as u32))
                    && (rect.top..rect.bottom).contains(&(y as u32))
            })
        })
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
    for strength in [Strength::Low, Strength::Medium, Strength::High] {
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
    assert!(detect_dust(&image, Strength::Off).is_empty());
}

#[test]
fn higher_strength_never_finds_fewer_spots() {
    let (image, centers) = spotted_scan();
    let found: Vec<usize> = [Strength::Low, Strength::Medium, Strength::High]
        .into_iter()
        .map(|strength| found_spots(&detect_dust(&image, strength), &centers))
        .collect();
    assert!(found.is_sorted(), "spots found by strength: {found:?}");
}

#[test]
fn candidates_describe_their_pixels() {
    let (image, _) = spotted_scan();
    for (index, candidate) in detect_dust(&image, Strength::Medium).iter().enumerate() {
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
    let candidates = detect_dust(&image, Strength::High);
    let elapsed = start.elapsed();
    println!(
        "24 MP detection: {elapsed:?}, {} candidates",
        candidates.len()
    );
    assert!(elapsed.as_secs_f32() < 1.0, "took {elapsed:?}");
}
