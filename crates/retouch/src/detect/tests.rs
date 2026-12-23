//! Tests of the whole detector on a synthetic textured frame.

use std::time::Instant;

use inverso_core::{
    ClassSettings, DefectSettings, FilmBase, FilmType, LinearImage, Sensitivity, downscale,
};

use super::test_support::{Random, negative};
use super::*;
use crate::components::Run;

const WIDTH: usize = 1600;
const HEIGHT: usize = 1200;

/// The test frame is a tile of a 24 MP scan.
fn scan_scale() -> PixelScale {
    PixelScale::from_scan_size(6000, 4000)
}

fn base() -> FilmBase {
    FilmBase::try_new([0.8, 0.5, 0.3]).unwrap()
}

/// Irregular neutral dust blob with a soft edge of 1 px.
struct Dust {
    x: f32,
    y: f32,
    radius: f32,
    delta: f32,
}

impl Dust {
    /// Fast test that skips the pixels far from the blob.
    fn reaches(&self, x: f32, y: f32) -> bool {
        let reach = 1.2 * self.radius + 1.0;
        (self.x - x).abs() < reach && (self.y - y).abs() < reach
    }

    fn coverage(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x - self.x, y - self.y);
        let lobes = 1.0 + 0.2 * (3.0 * dy.atan2(dx) + self.radius).sin();
        (self.radius * lobes - dx.hypot(dy) + 0.5).clamp(0.0, 1.0)
    }
}

/// Quadratic Bézier line of `width` px with the density change `delta`.
struct Line {
    points: Vec<(f32, f32)>,
    width: f32,
    delta: f32,
}

impl Line {
    fn bezier(
        start: (f32, f32),
        control: (f32, f32),
        end: (f32, f32),
        width: f32,
        delta: f32,
    ) -> Self {
        let points = (0..=400)
            .map(|i| {
                let t = i as f32 / 400.0;
                let u = 1.0 - t;
                (
                    u * u * start.0 + 2.0 * u * t * control.0 + t * t * end.0,
                    u * u * start.1 + 2.0 * u * t * control.1 + t * t * end.1,
                )
            })
            .collect();
        Self {
            points,
            width,
            delta,
        }
    }

    fn straight(start: (f32, f32), end: (f32, f32), width: f32, delta: f32) -> Self {
        let middle = ((start.0 + end.0) / 2.0, (start.1 + end.1) / 2.0);
        Self::bezier(start, middle, end, width, delta)
    }

    fn middle(&self) -> (usize, usize) {
        let (x, y) = self.points[self.points.len() / 2];
        (x as usize, y as usize)
    }

    /// Paints the line into a density change plane, with a soft edge of 1 px.
    fn paint(&self, plane: &mut [f32]) {
        let half = self.width / 2.0;
        for pair in self.points.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let reach = half + 2.0;
            let left = (x0.min(x1) - reach).max(0.0) as usize;
            let right = ((x0.max(x1) + reach) as usize).min(WIDTH - 1);
            let top = (y0.min(y1) - reach).max(0.0) as usize;
            let bottom = ((y0.max(y1) + reach) as usize).min(HEIGHT - 1);
            for y in top..=bottom {
                for x in left..=right {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let (dx, dy) = (x1 - x0, y1 - y0);
                    let t =
                        (((px - x0) * dx + (py - y0) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                    let distance = (px - x0 - t * dx).hypot(py - y0 - t * dy);
                    let value = self.delta * (half - distance + 0.5).clamp(0.0, 1.0);
                    let pixel = &mut plane[y * WIDTH + x];
                    if value.abs() > pixel.abs() {
                        *pixel = value;
                    }
                }
            }
        }
    }
}

/// The synthetic frame: a colored texture with grain, 20 neutral dust spots
/// (`ΔD` 0.3 to 1.5, 3 to 15 px), 3 hairs and 2 emulsion scratches along
/// the horizontal film axis.
struct Frame {
    dust: Vec<Dust>,
    hairs: Vec<Line>,
    scratches: Vec<Line>,
}

impl Frame {
    fn new() -> Self {
        let dust = (0..20)
            .map(|k| Dust {
                x: 100.0 + 175.0 * (k % 5) as f32 + 0.3,
                y: 100.0 + 250.0 * (k / 5) as f32 + 0.6,
                radius: (3.0 + 12.0 * k as f32 / 19.0) / 2.0,
                delta: 0.3 + 1.2 * ((k * 7) % 20) as f32 / 19.0,
            })
            .collect();
        let hairs = vec![
            Line::bezier((950.0, 100.0), (1250.0, 20.0), (1550.0, 250.0), 9.0, 0.5),
            Line::bezier((950.0, 450.0), (1200.0, 650.0), (1500.0, 420.0), 12.0, 0.6),
            Line::bezier((1000.0, 820.0), (1300.0, 700.0), (1550.0, 900.0), 10.0, 0.4),
        ];
        let scratches = vec![
            Line::straight((100.0, 1050.0), (1500.0, 1050.0), 3.0, -0.35),
            Line::straight((200.0, 1120.0), (1400.0, 1141.0), 4.0, -0.35),
        ];
        Self {
            dust,
            hairs,
            scratches,
        }
    }

    /// The negative; `gray` gives the same density to all channels (B&W).
    fn image(&self, gray: bool) -> LinearImage {
        let mut lines = vec![0.0; WIDTH * HEIGHT];
        for line in self.hairs.iter().chain(&self.scratches) {
            line.paint(&mut lines);
        }
        let mut random = Random::new(71);
        negative(WIDTH, HEIGHT, &base(), |x, y, c| {
            let (fx, fy) = (x as f32, y as f32);
            let phase = if gray { 0.0 } else { c as f32 };
            let scene = 0.6
                + 0.15 * (fx / 90.0 + phase).sin() * (fy / 70.0 - phase).cos()
                + 0.04 * (fx / 13.0 + 2.0 * phase).sin() * (fy / 17.0).sin();
            let (px, py) = (fx + 0.5, fy + 0.5);
            let dust: f32 = self
                .dust
                .iter()
                .filter(|d| d.reaches(px, py))
                .map(|d| d.delta * d.coverage(px, py))
                .fold(0.0, f32::max);
            scene + dust + lines[y * WIDTH + x] + 0.012 * random.gaussian()
        })
    }
}

fn holds(region: &DefectRegion, (x, y): (usize, usize)) -> bool {
    region.runs.iter().any(|run: &Run| {
        run.y as usize == y && (run.x_start as usize..run.x_end as usize).contains(&x)
    })
}

/// Number of the `targets` that a region of `class` holds.
fn found(map: &DefectMap, class: DefectClass, targets: &[(usize, usize)]) -> usize {
    targets
        .iter()
        .filter(|&&target| {
            map.regions
                .iter()
                .any(|region| region.class == class && holds(region, target))
        })
        .count()
}

fn detect(image: &LinearImage, film_type: FilmType, settings: &DefectSettings) -> DefectMap {
    detect_at(image, film_type, settings, scan_scale())
}

fn detect_at(
    image: &LinearImage,
    film_type: FilmType,
    settings: &DefectSettings,
    scale: PixelScale,
) -> DefectMap {
    detect_defects(&DetectInput {
        image,
        film_base: &base(),
        film_type,
        film_axis: FilmAxis::Horizontal,
        scale,
        settings,
    })
}

fn all_at(sensitivity: Sensitivity) -> DefectSettings {
    let class = ClassSettings {
        enabled: true,
        sensitivity,
    };
    DefectSettings {
        dust: class,
        hair: class,
        scratch: class,
    }
}

#[test]
fn textured_frame_gives_the_dust_hairs_and_scratches_with_their_class() {
    let frame = Frame::new();
    let map = detect(
        &frame.image(false),
        FilmType::C41,
        &DefectSettings::default(),
    );

    let dust: Vec<(usize, usize)> = frame
        .dust
        .iter()
        .map(|d| (d.x as usize, d.y as usize))
        .collect();
    let hairs: Vec<(usize, usize)> = frame.hairs.iter().map(Line::middle).collect();
    let scratches: Vec<(usize, usize)> = frame.scratches.iter().map(Line::middle).collect();
    let summary = || {
        map.regions
            .iter()
            .map(|r| (r.class, r.bbox, r.score))
            .collect::<Vec<_>>()
    };
    assert!(
        found(&map, DefectClass::Dust, &dust) >= 17,
        "{:?}",
        summary()
    );
    assert_eq!(found(&map, DefectClass::Hair, &hairs), 3, "{:?}", summary());
    let emulsion = DefectClass::Scratch(ScratchKind::Emulsion);
    assert_eq!(found(&map, emulsion, &scratches), 2, "{:?}", summary());
    // Each region is one of the defects: the texture gives no region.
    let targets: Vec<(usize, usize)> = dust
        .iter()
        .chain(&hairs)
        .chain(&scratches)
        .copied()
        .collect();
    let false_regions = map
        .regions
        .iter()
        .filter(|region| !targets.iter().any(|&target| holds(region, target)))
        .count();
    assert!(false_regions <= 2, "{:?}", summary());
    assert!(map.dust_mask().area() > 0);
}

/// A 6x6 frame on a 24 MP scan has 0.43 times the pixels per mm of a 35mm
/// frame. The area average keeps the size in mm of the defects and the grain.
#[test]
fn the_same_film_at_a_smaller_scale_gives_the_same_regions() {
    const FACTOR: f32 = 0.43;
    const AREA_TOLERANCE: f32 = 0.2;
    // The detected footprint has an edge of about 0.7 px at each scale, so
    // the area of a smaller spot does not follow the square of the factor.
    let dust = [
        (200.0, 200.0, 12.0),
        (500.0, 300.0, 13.0),
        (300.0, 700.0, 14.0),
    ];
    let frame = Frame {
        dust: dust
            .map(|(x, y, radius)| Dust {
                x,
                y,
                radius,
                delta: 0.6,
            })
            .into(),
        hairs: vec![Line::bezier(
            (950.0, 450.0),
            (1200.0, 650.0),
            (1500.0, 420.0),
            12.0,
            0.6,
        )],
        scratches: vec![Line::straight(
            (100.0, 1050.5),
            (1500.0, 1050.5),
            6.0,
            -0.35,
        )],
    };
    let full = frame.image(false);
    let small = downscale(&full, (WIDTH as f32 * FACTOR).round() as usize);
    let settings = DefectSettings::default();
    let small_scale = PixelScale::from_px_per_mm(FACTOR * PixelScale::REFERENCE_PX_PER_MM);
    let full_map = detect(&full, FilmType::C41, &settings);
    let small_map = detect_at(&small, FilmType::C41, &settings, small_scale);

    let targets: Vec<(usize, usize)> = frame
        .dust
        .iter()
        .map(|d| (d.x as usize, d.y as usize))
        .chain(frame.hairs.iter().chain(&frame.scratches).map(Line::middle))
        .collect();
    assert_eq!(full_map.regions.len(), targets.len());
    assert_eq!(small_map.regions.len(), targets.len());
    let region_at = |map: &DefectMap, target| {
        let region = map.regions.iter().find(|region| holds(region, target));
        let region = region.unwrap_or_else(|| panic!("no region at {target:?}"));
        (region.class, region.area_px as f32)
    };
    for (x, y) in targets {
        let (full_class, full_area) = region_at(&full_map, (x, y));
        let small_target = ((x as f32 * FACTOR) as usize, (y as f32 * FACTOR) as usize);
        let (small_class, small_area) = region_at(&small_map, small_target);
        assert_eq!(small_class, full_class, "at ({x}, {y})");
        let ratio = small_area / (full_area * FACTOR * FACTOR);
        assert!(
            (ratio - 1.0).abs() <= AREA_TOLERANCE,
            "{full_class:?} at ({x}, {y}): area ratio {ratio}"
        );
    }
}

/// Flat frame of `side` × `side` px with grain and colored `spots`: they
/// change mostly one channel. Colored spots pass without the pattern rule,
/// but a pattern member fails, so the frame shows each wrong member.
fn colored_spot_frame(side: usize, spots: &[Dust]) -> LinearImage {
    const SPOT_COLOR: [f32; 3] = [0.1, 1.0, 0.1];
    let mut random = Random::new(5);
    negative(side, side, &base(), |x, y, c| {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let density = spots.iter().map(|spot| spot.delta * spot.coverage(px, py));
        0.7 + SPOT_COLOR[c] * density.fold(0.0, f32::max) + 0.01 * random.gaussian()
    })
}

/// Square grid of 36 equal dots on a frame of 360 px.
fn dot_pattern_frame() -> LinearImage {
    let dots: Vec<Dust> = (0..36)
        .map(|k| Dust {
            x: 30.0 + 60.0 * (k % 6) as f32,
            y: 30.0 + 60.0 * (k / 6) as f32,
            radius: 5.0,
            delta: 0.8,
        })
        .collect();
    colored_spot_frame(360, &dots)
}

#[test]
fn a_dot_pattern_sets_the_pattern_flag() {
    let settings = DefectSettings::default();
    let map = detect(&dot_pattern_frame(), FilmType::C41, &settings);
    assert_eq!(map.flags, [DefectFlag::PatternSuspected]);
}

#[test]
fn random_spots_do_not_set_the_pattern_flag() {
    const SIDE: usize = 800;
    let mut random = Random::new(7);
    let mut between = |low: f32, high: f32| low + (high - low) * random.uniform();
    let spots: Vec<Dust> = (0..25)
        .map(|_| Dust {
            x: between(20.0, SIDE as f32 - 20.0),
            y: between(20.0, SIDE as f32 - 20.0),
            radius: between(3.0, 8.0),
            delta: between(0.3, 1.2),
        })
        .collect();
    let settings = DefectSettings::default();
    let map = detect(&colored_spot_frame(SIDE, &spots), FilmType::C41, &settings);
    assert!(map.regions.len() >= 20, "{} regions", map.regions.len());
    assert!(!map.flags.contains(&DefectFlag::PatternSuspected));
}

#[test]
fn the_spot_pattern_holds_the_dots_at_each_sensitivity() {
    let image = dot_pattern_frame();
    let base = base();
    let detection_at = |sensitivity| {
        let input = DetectInput {
            image: &image,
            film_base: &base,
            film_type: FilmType::Bw,
            film_axis: FilmAxis::Horizontal,
            scale: scan_scale(),
            settings: &all_at(sensitivity),
        };
        Detection::run(&input, &DetectParams::default()).unwrap()
    };
    let members_at = |sensitivity| {
        let detection = detection_at(sensitivity);
        let scored = detection.scored.iter();
        scored.filter(|s| s.features.pattern == 1.0).count()
    };
    assert_eq!(members_at(Sensitivity::Low), 36);
    assert_eq!(members_at(Sensitivity::High), 36);
}

#[test]
fn class_off_gives_no_region_and_high_finds_at_least_what_low_finds() {
    let image = Frame::new().image(false);
    let low = detect(&image, FilmType::C41, &all_at(Sensitivity::Low));
    let high = detect(&image, FilmType::C41, &all_at(Sensitivity::High));
    assert!(high.regions.len() >= low.regions.len());
    for region in &low.regions {
        assert!(
            high.regions.iter().any(|h| h.runs == region.runs),
            "{region:?}"
        );
    }

    let mut settings = DefectSettings::default();
    settings.dust.enabled = false;
    settings.scratch.enabled = false;
    let hairs_only = detect(&image, FilmType::C41, &settings);
    assert!(!hairs_only.regions.is_empty());
    assert!(
        hairs_only
            .regions
            .iter()
            .all(|region| region.class == DefectClass::Hair)
    );

    settings.hair.enabled = false;
    let none = detect(&image, FilmType::C41, &settings);
    assert!(none.regions.is_empty() && none.credibility.data().iter().all(|&v| v == 0));
}

#[test]
fn black_and_white_finds_the_high_contrast_spots_without_neutrality() {
    let frame = Frame::new();
    let map = detect(&frame.image(true), FilmType::Bw, &DefectSettings::default());
    let strong: Vec<(usize, usize)> = frame
        .dust
        .iter()
        .filter(|d| d.delta >= 0.6)
        .map(|d| (d.x as usize, d.y as usize))
        .collect();
    let count = found(&map, DefectClass::Dust, &strong);
    assert!(
        count + 1 >= strong.len(),
        "{count} of {}: {:?}",
        strong.len(),
        map.regions
            .iter()
            .map(|r| (r.class, r.bbox, r.score))
            .collect::<Vec<_>>()
    );
}

/// Time of the whole detector on a 24 MP frame. Run in release mode:
/// `cargo test --release -p inverso-retouch -- --ignored --nocapture`.
#[test]
#[ignore = "timing on a 24 MP frame; run in release mode"]
fn time_of_the_detector_on_24_megapixels() {
    let mut random = Random::new(43);
    let image = negative(6000, 4000, &base(), |x, y, c| {
        let scene = 0.4 + 0.5 * ((x as f32 / 700.0).sin() * (y as f32 / 500.0).cos()).abs();
        let dust = if (x % 500 < 6) && (y % 400 < 6) {
            0.5
        } else {
            0.0
        };
        scene + 0.1 * c as f32 + dust + 0.015 * random.gaussian()
    });
    let start = Instant::now();
    let map = detect_defects(&DetectInput {
        image: &image,
        film_base: &base(),
        film_type: FilmType::C41,
        film_axis: FilmAxis::Horizontal,
        scale: scan_scale(),
        settings: &DefectSettings::default(),
    });
    println!(
        "total: {:.3} s, {} regions",
        start.elapsed().as_secs_f64(),
        map.regions.len()
    );
}

#[test]
fn debug_images_are_written() {
    let base = base();
    let mut random = Random::new(5);
    let image = negative(200, 160, &base, |x, y, _| {
        let (dx, dy) = (x as f32 - 100.0, y as f32 - 80.0);
        let spot = if dx * dx + dy * dy <= 9.0 { 0.5 } else { 0.0 };
        0.7 + spot + 0.01 * random.gaussian()
    });
    let folder = std::env::temp_dir().join("inverso-retouch-debug-images");
    let _ = std::fs::remove_dir_all(&folder);
    let map = write_debug_images(
        &DetectInput {
            image: &image,
            film_base: &base,
            film_type: FilmType::C41,
            film_axis: FilmAxis::Horizontal,
            scale: scan_scale(),
            settings: &DefectSettings::default(),
        },
        &folder,
    )
    .unwrap();
    assert_eq!(map.regions.len(), 1);
    for name in [
        "density.pgm",
        "z_up.pgm",
        "lines_down.pgm",
        "feature_neutrality.pgm",
    ] {
        assert!(folder.join(name).is_file(), "{name}");
    }
    let credibility = std::fs::read(folder.join("credibility.ppm")).unwrap();
    assert!(credibility.starts_with(b"P6\n200 160\n255\n"));
    assert_eq!(
        credibility.len(),
        "P6\n200 160\n255\n".len() + 200 * 160 * 3
    );
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Side of the frames with a pattern.
const PATTERN_SIDE: usize = 900;
/// Distance between two spots of a pattern.
const PATTERN_SPACING: usize = 60;
/// Distance along a row between two parallel lines of the mesh.
const MESH_LINE_SPACING: usize = 90;
/// Density share of each channel for neutral dots and for colored dots.
const NEUTRAL: [f32; 3] = [1.0; 3];
const COLORED: [f32; 3] = [0.1, 1.0, 0.1];

/// Flat frame with grain, a pattern of spots and random neutral dust.
struct PatternScene {
    pattern: Vec<Dust>,
    pattern_color: [f32; 3],
    /// Density of the lines through the pattern spots, for a mesh.
    line_delta: f32,
    dust: Vec<Dust>,
}

impl PatternScene {
    /// A patch of 8 × 8 equal dots, with dust in and around it.
    fn polka_dots(pattern_color: [f32; 3]) -> Self {
        let pattern = square_grid(8, 5.0, 0.8);
        let dust = scattered_dust(20, (3.0, 8.0), (0.4, 1.4), &pattern);
        Self {
            pattern,
            pattern_color,
            line_delta: 0.0,
            dust,
        }
    }

    /// Dense dust of a similar size and contrast, without a pattern.
    fn dense_dust() -> Self {
        Self {
            pattern: Vec::new(),
            pattern_color: NEUTRAL,
            line_delta: 0.0,
            dust: scattered_dust(100, (4.0, 6.0), (0.5, 0.8), &[]),
        }
    }

    /// Thin diagonal lines with a small knot at each crossing. Stronger
    /// lines are line regions for the detector, and the knots a part of them.
    fn mesh() -> Self {
        const COUNT: usize = PATTERN_SIDE / MESH_LINE_SPACING;
        let step = MESH_LINE_SPACING as f32 / 2.0;
        let pattern = (0..4 * COUNT * COUNT)
            .map(|k| (k % (2 * COUNT), k / (2 * COUNT)))
            .filter(|(column, row)| (column + row) % 2 == 0)
            .map(|(column, row)| Dust {
                x: step * column as f32,
                y: step * row as f32,
                radius: 4.0,
                delta: 0.6,
            })
            .filter(|knot| knot.x > 10.0 && knot.y > 10.0)
            .collect();
        Self {
            pattern,
            pattern_color: NEUTRAL,
            line_delta: 0.01,
            dust: Vec::new(),
        }
    }

    fn image(&self) -> LinearImage {
        let mut random = Random::new(5);
        negative(PATTERN_SIDE, PATTERN_SIDE, &base(), |x, y, c| {
            let pattern = self.pattern_color[c] * density_of(&self.pattern, x, y);
            let diagonals = [x + y, x + PATTERN_SIDE - y];
            let on_line = diagonals.iter().any(|at| at % MESH_LINE_SPACING < 2);
            let line = if on_line { self.line_delta } else { 0.0 };
            0.7 + pattern.max(line).max(density_of(&self.dust, x, y)) + 0.012 * random.gaussian()
        })
    }

    /// Runs the detector on `film_type` with and without the pattern rule.
    fn detect(&self, film_type: FilmType) -> PatternResult {
        let image = self.image();
        let input = DetectInput {
            image: &image,
            film_base: &base(),
            film_type,
            film_axis: FilmAxis::Horizontal,
            scale: scan_scale(),
            settings: &DefectSettings::default(),
        };
        let without_rule = detect_with_params(&input, &DetectParams::without_pattern_rule());
        let with_rule = detect_defects(&input);
        PatternResult {
            pattern: accepted_share(&self.pattern, &with_rule),
            pattern_without_rule: accepted_share(&self.pattern, &without_rule),
            dust: accepted_share(&self.dust, &with_rule),
            dust_without_rule: accepted_share(&self.dust, &without_rule),
        }
    }
}

/// Accepted share of the pattern spots and of the dust in one scene.
#[derive(Debug)]
struct PatternResult {
    pattern: f32,
    pattern_without_rule: f32,
    dust: f32,
    dust_without_rule: f32,
}

impl PatternResult {
    /// The detector accepts the pattern without the rule and rejects it with
    /// the rule. A dot next to a dust speck has no regular spacing and can
    /// stay, so a few accepted dots are correct.
    #[track_caller]
    fn assert_pattern_is_rejected(&self) {
        const MAX_ACCEPTED: f32 = 0.15;
        assert!(self.pattern_without_rule > 0.9, "{self:?}");
        assert!(self.pattern <= MAX_ACCEPTED, "{self:?}");
    }

    /// The rule loses at most the share `max_loss` of the dust.
    #[track_caller]
    fn assert_dust_is_kept(&self, max_loss: f32) {
        assert!(self.dust_without_rule >= 0.95, "{self:?}");
        assert!(self.dust >= self.dust_without_rule - max_loss, "{self:?}");
    }
}

/// Share of the `spots` that a dust region of `map` holds.
fn accepted_share(spots: &[Dust], map: &DefectMap) -> f32 {
    let centers: Vec<_> = spots.iter().map(|s| (s.x as usize, s.y as usize)).collect();
    found(map, DefectClass::Dust, &centers) as f32 / spots.len().max(1) as f32
}

/// `count` × `count` equal spots in a square grid.
fn square_grid(count: usize, radius: f32, delta: f32) -> Vec<Dust> {
    (0..count * count)
        .map(|k| Dust {
            x: (PATTERN_SPACING * (k % count + 1)) as f32,
            y: (PATTERN_SPACING * (k / count + 1)) as f32,
            radius,
            delta,
        })
        .collect()
}

/// Random dust that does not touch other dust or the `taken` spots.
fn scattered_dust(
    count: usize,
    radius: (f32, f32),
    delta: (f32, f32),
    taken: &[Dust],
) -> Vec<Dust> {
    const FREE_PX: f32 = 24.0;
    let mut random = Random::new(7);
    let mut between = |(low, high): (f32, f32)| low + (high - low) * random.uniform();
    let place = (20.0, PATTERN_SIDE as f32 - 20.0);
    let mut dust: Vec<Dust> = Vec::new();
    while dust.len() < count {
        let speck = Dust {
            x: between(place),
            y: between(place),
            radius: between(radius),
            delta: between(delta),
        };
        let is_near = |other: &Dust| (other.x - speck.x).hypot(other.y - speck.y) < FREE_PX;
        if !taken.iter().chain(&dust).any(is_near) {
            dust.push(speck);
        }
    }
    dust
}

fn density_of(spots: &[Dust], x: usize, y: usize) -> f32 {
    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
    spots
        .iter()
        .filter(|spot| spot.reaches(px, py))
        .map(|spot| spot.delta * spot.coverage(px, py))
        .fold(0.0, f32::max)
}

#[test]
fn colored_dots_are_rejected_and_neutral_dust_is_kept() {
    let result = PatternScene::polka_dots(COLORED).detect(FilmType::C41);
    result.assert_pattern_is_rejected();
    result.assert_dust_is_kept(0.0);
}

#[test]
fn neutral_dots_on_color_film_are_rejected_and_dust_is_kept() {
    let result = PatternScene::polka_dots(NEUTRAL).detect(FilmType::C41);
    result.assert_pattern_is_rejected();
    result.assert_dust_is_kept(0.0);
}

#[test]
fn gray_dots_on_black_and_white_are_rejected_and_dust_is_kept() {
    let result = PatternScene::polka_dots(NEUTRAL).detect(FilmType::Bw);
    result.assert_pattern_is_rejected();
    result.assert_dust_is_kept(0.0);
}

#[test]
fn dense_dust_of_a_similar_size_is_kept() {
    for film_type in [FilmType::C41, FilmType::Bw] {
        let result = PatternScene::dense_dust().detect(film_type);
        result.assert_dust_is_kept(0.02);
    }
}

#[test]
fn the_crossings_of_a_mesh_are_not_dust() {
    let result = PatternScene::mesh().detect(FilmType::Bw);
    assert!(result.pattern_without_rule > 0.9, "{result:?}");
    assert_eq!(result.pattern, 0.0, "{result:?}");
}
