//! Frame detection on the real test proxies: a timing check and a report of
//! the sides that the holder limits. Both are ignored, because they read the
//! dataset and print results for a person to check. The proxies are brought
//! to the median scan exposure of their roll, as in the engine analysis.

use std::path::{Path, PathBuf};
use std::time::Instant;

use inverso_core::LinearImage;
use inverso_detect::{
    DetectParams, FrameFit, FrameFormat, FrameGeometry, Gradients, Polarity, Proxy, RollEstimates,
    Side, SideEdges, detect_frame, detect_roll, fit_frame, frame_masks, scan_side,
};
use inverso_testdata::{FrameInfo, Process, RollInfo, read_json, read_proxy};

fn rolls_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/rolls")
}

/// Reads a proxy and brings it to the median scan exposure of its roll
/// folder, as the engine analysis does.
fn read_scan_proxy(path: &Path) -> Result<LinearImage, inverso_testdata::TestdataError> {
    let exposure = |sidecar: &Path| read_json::<FrameInfo>(sidecar).ok()?.exposure;
    let frames_dir = path.parent().unwrap();
    let exposures = std::fs::read_dir(frames_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|file| file.extension().is_some_and(|ext| ext == "json"))
        .map(|sidecar| exposure(&sidecar));
    let reference = inverso_engine::reference_exposure(exposures);
    let gain = inverso_engine::exposure_gain(reference, exposure(&path.with_extension("json")));
    Ok(read_proxy(path)?.scaled(gain))
}

/// Polarity and proxy path of every frame of the dataset.
fn frames() -> Vec<(String, Polarity, PathBuf)> {
    let mut rolls: Vec<PathBuf> = std::fs::read_dir(rolls_dir())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    rolls.sort();
    let mut frames = Vec::new();
    for roll in rolls {
        let info: RollInfo = read_json(&roll.join("roll.json")).unwrap();
        let polarity = match info.process {
            Process::E6 => Polarity::Slide,
            Process::C41 | Process::BlackAndWhite => Polarity::Negative,
        };
        let mut tifs: Vec<PathBuf> = std::fs::read_dir(roll.join("frames"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "tif"))
            .collect();
        tifs.sort();
        for tif in tifs {
            let name = format!(
                "{}/{}",
                roll.file_name().unwrap().to_string_lossy(),
                tif.file_stem().unwrap().to_string_lossy()
            );
            frames.push((name, polarity, tif));
        }
    }
    frames
}

#[test]
#[ignore = "timing only; run with --release --ignored --nocapture"]
fn detect_frame_runs_in_less_than_100_ms() {
    let (name, polarity, path) = frames().into_iter().next().unwrap();
    let image = read_scan_proxy(&path).unwrap();
    let params = DetectParams::default();
    let detect = || {
        detect_frame(
            &image,
            polarity,
            FrameFormat::Mm35,
            &params,
            RollEstimates::default(),
        )
    };
    detect();
    let runs = 10;
    let start = Instant::now();
    for _ in 0..runs {
        detect();
    }
    let per_frame = start.elapsed() / runs;
    println!("{name}: {per_frame:?} per frame");
    assert!(per_frame.as_millis() < 100, "{per_frame:?}");
}

/// Short text of one side fit: weak, holder-limited, or good.
fn state(fit: &FrameFit, side: Side) -> &'static str {
    match fit.sides.iter().find(|s| s.side == side) {
        Some(s) if s.weak => "weak",
        Some(s) if s.holder_limited => "holder",
        _ => "good",
    }
}

#[test]
#[ignore = "report on the real proxies; run with --release --ignored --nocapture"]
fn report_sides_without_rebate() {
    let params = DetectParams::default();
    let (mut weak_before, mut weak_after, mut holder_after) = (0, 0, 0);
    for (name, polarity, path) in frames() {
        let image = read_scan_proxy(&path).unwrap();
        let proxy = Proxy::new(&image, params.proxy_long_side, params.blur_sigma);
        let masks = frame_masks(&proxy, polarity, &params, RollEstimates::default());
        let gradients = Gradients::new(proxy.blurred_density(), proxy.width());
        let edges: Vec<SideEdges> = Side::ALL
            .iter()
            .map(|&side| scan_side(&proxy, &gradients, &masks, polarity, side, &params, None))
            .collect();
        let without_holder: Vec<SideEdges> = edges
            .iter()
            .cloned()
            .map(|side| SideEdges {
                holder_edges: Vec::new(),
                ..side
            })
            .collect();
        let before = fit_frame(&without_holder, &params);
        let after = fit_frame(&edges, &params);
        let geometry = detect_frame(
            &image,
            polarity,
            FrameFormat::Mm35,
            &params,
            RollEstimates::default(),
        );
        for side_edges in edges.iter().filter(|e| e.lines_without_rebate > 0) {
            let side = side_edges.side;
            let (old, new) = (state(&before, side), state(&after, side));
            weak_before += usize::from(old == "weak");
            weak_after += usize::from(new == "weak");
            holder_after += usize::from(new == "holder");
            println!(
                "{name} {side:?}: {} of {} scan lines without rebate ({} holder edges), {old} -> {new}",
                side_edges.lines_without_rebate,
                side_edges.scan_lines,
                side_edges.holder_edges.len(),
            );
        }
        println!(
            "{name}: angle {:?} -> {:?}, crop {:.3?}, flags {:?}",
            before.angle_deg, after.angle_deg, geometry.crop, geometry.flags
        );
    }
    println!(
        "sides with scan lines without rebate: weak {weak_before} -> {weak_after}, holder-limited after: {holder_after}"
    );
}

/// Prints the confidence factors of each frame and the edge strength of the
/// good and the weak sides, to check that the edge-strength factor separates them.
#[test]
#[ignore = "report on the real proxies; run with --release --ignored --nocapture"]
fn report_confidence() {
    let params = DetectParams::default();
    let mut strengths = (Vec::new(), Vec::new());
    for (name, polarity, path) in frames() {
        let image = read_scan_proxy(&path).unwrap();
        let proxy = Proxy::new(&image, params.proxy_long_side, params.blur_sigma);
        let masks = frame_masks(&proxy, polarity, &params, RollEstimates::default());
        let gradients = Gradients::new(proxy.blurred_density(), proxy.width());
        let edges: Vec<SideEdges> = Side::ALL
            .iter()
            .map(|&side| scan_side(&proxy, &gradients, &masks, polarity, side, &params, None))
            .collect();
        for side_fit in fit_frame(&edges, &params).sides {
            if let Some(strength) = side_fit.mean_strength {
                let list = if side_fit.weak {
                    &mut strengths.1
                } else {
                    &mut strengths.0
                };
                list.push(strength);
            }
        }
        let geometry = detect_frame(
            &image,
            polarity,
            FrameFormat::Mm35,
            &params,
            RollEstimates::default(),
        );
        println!(
            "{name}: confidence {:.2}, {:.2?}, flags {:?}",
            geometry.confidence, geometry.confidence_factors, geometry.flags
        );
    }
    for (label, list) in [("good", &mut strengths.0), ("weak", &mut strengths.1)] {
        list.sort_by(f32::total_cmp);
        let at = |share: f32| list[((list.len() - 1) as f32 * share) as usize];
        println!(
            "{label} sides: {} with strength, min {:.3}, p10 {:.3}, median {:.3}, p90 {:.3}, max {:.3}",
            list.len(),
            at(0.0),
            at(0.1),
            at(0.5),
            at(0.9),
            at(1.0)
        );
    }
}

#[test]
#[ignore = "report on the real proxies; run with --release --ignored --nocapture"]
fn report_roll_consensus() {
    let params = DetectParams::default();
    let all = frames();
    let mut rolls: Vec<&str> = all
        .iter()
        .filter_map(|(name, ..)| name.split('/').next())
        .collect();
    rolls.dedup();
    for roll in rolls {
        let frames: Vec<_> = all
            .iter()
            .filter(|(name, ..)| name.starts_with(&format!("{roll}/")))
            .collect();
        let polarity = frames[0].1;
        let load = |index: usize| read_scan_proxy(&frames[index].2).ok();
        let detection = detect_roll(
            frames.len(),
            load,
            polarity,
            FrameFormat::Mm35,
            &params,
            None,
            |_, _| {},
        );
        println!(
            "{roll}: film base {:?}, medians {:?}",
            detection.film_base, detection.medians
        );
        for (index, geometry) in detection.frames.iter().enumerate() {
            let name = &frames[index].0;
            let Some(geometry) = geometry else {
                println!("  {name}: no image");
                continue;
            };
            let first = detect_frame(
                &load(index).unwrap(),
                polarity,
                FrameFormat::Mm35,
                &params,
                RollEstimates::default(),
            );
            println!(
                "  {name}: first {} | final {}",
                summary(&first),
                summary(geometry)
            );
        }
    }
}

/// Rotation, crop center and size, confidence, and flags of a frame.
fn summary(geometry: &FrameGeometry) -> String {
    let crop = geometry.crop;
    format!(
        "{:+.2}° center ({:.3}, {:.3}) size ({:.3}, {:.3}) confidence {:.2} flags {:?}",
        geometry.angle_deg,
        crop.x + crop.width / 2.0,
        crop.y + crop.height / 2.0,
        crop.width,
        crop.height,
        geometry.confidence,
        geometry.flags
    )
}

#[test]
#[ignore = "writes preview images of the real proxies; run with --release --ignored"]
fn preview_roll_consensus() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/detect-previews");
    std::fs::create_dir_all(&out).unwrap();
    let params = DetectParams::default();
    let all = frames();
    let mut rolls: Vec<&str> = all
        .iter()
        .filter_map(|(name, ..)| name.split('/').next())
        .collect();
    rolls.dedup();
    for roll in rolls {
        let frames: Vec<_> = all
            .iter()
            .filter(|(name, ..)| name.starts_with(&format!("{roll}/")))
            .collect();
        let polarity = frames[0].1;
        let load = |index: usize| read_scan_proxy(&frames[index].2).ok();
        let detection = detect_roll(
            frames.len(),
            load,
            polarity,
            FrameFormat::Mm35,
            &params,
            None,
            |_, _| {},
        );
        for (index, geometry) in detection.frames.iter().enumerate() {
            let (Some(geometry), Some(image)) = (geometry, load(index)) else {
                continue;
            };
            let first = detect_frame(
                &image,
                polarity,
                FrameFormat::Mm35,
                &params,
                RollEstimates::default(),
            );
            let mut preview = display(&image);
            draw_crop(&mut preview, &first, [255, 40, 40]);
            draw_crop(&mut preview, geometry, [40, 255, 40]);
            let name = frames[index].0.replace('/', "_");
            preview.save(out.join(format!("{name}.png"))).unwrap();
        }
    }
    println!("previews in {}", out.display());
}

/// 8-bit view of a linear scan: scaled to its 99.5th percentile, gamma 2.2.
fn display(image: &inverso_core::LinearImage) -> image::RgbImage {
    let (width, height) = (image.width(), image.height());
    let mut values: Vec<f32> = image.rows().flatten().copied().collect();
    let index = (values.len() as f32 * 0.995) as usize;
    let white = *values.select_nth_unstable_by(index, f32::total_cmp).1;
    image::RgbImage::from_fn(width as u32, height as u32, |x, y| {
        let rgb = image.pixel(x as usize, y as usize).unwrap();
        image::Rgb(rgb.map(|v| ((v / white).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8))
    })
}

/// Draws the rotated crop of `geometry` as a 2 px outline.
fn draw_crop(preview: &mut image::RgbImage, geometry: &FrameGeometry, color: [u8; 3]) {
    let (width, height) = (preview.width() as f32, preview.height() as f32);
    let crop = geometry.crop;
    let center = (
        (crop.x + crop.width / 2.0) * width,
        (crop.y + crop.height / 2.0) * height,
    );
    let half = (crop.width * width / 2.0, crop.height * height / 2.0);
    let (sin, cos) = geometry.angle_deg.to_radians().sin_cos();
    let corner = |sx: f32, sy: f32| {
        let (lx, ly) = (sx * half.0, sy * half.1);
        (
            center.0 + lx * cos - ly * sin,
            center.1 + lx * sin + ly * cos,
        )
    };
    let corners = [
        corner(-1.0, -1.0),
        corner(1.0, -1.0),
        corner(1.0, 1.0),
        corner(-1.0, 1.0),
    ];
    for (i, &from) in corners.iter().enumerate() {
        let to = corners[(i + 1) % 4];
        let steps = ((to.0 - from.0).hypot(to.1 - from.1) * 2.0) as usize;
        for step in 0..=steps {
            let t = step as f32 / steps.max(1) as f32;
            let (x, y) = (from.0 + t * (to.0 - from.0), from.1 + t * (to.1 - from.1));
            for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)] {
                let (px, py) = ((x + dx) as u32, (y + dy) as u32);
                if px < preview.width() && py < preview.height() {
                    preview.put_pixel(px, py, image::Rgb(color));
                }
            }
        }
    }
}
