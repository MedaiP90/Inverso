//! Frame detection on the real test proxies: a timing check and a report of
//! the sides that the holder limits. Both are ignored, because they read the
//! dataset and print results for a person to check.

use std::path::{Path, PathBuf};
use std::time::Instant;

use inverso_detect::{
    DetectParams, FrameFit, FrameFormat, Gradients, Polarity, Proxy, RollEstimates, Side,
    SideEdges, detect_frame, fit_frame, frame_masks, scan_side,
};
use inverso_testdata::{Process, RollInfo, read_json, read_proxy};

fn rolls_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/rolls")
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
    let image = read_proxy(&path).unwrap();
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
        let image = read_proxy(&path).unwrap();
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
        let image = read_proxy(&path).unwrap();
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
