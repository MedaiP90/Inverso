//! Analyze and export of a roll of synthetic negatives written as TIFF files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use inverso_core::color::srgb_encode;
use inverso_core::test_utils::{gradient_positive, synthetic_negative};
use inverso_core::{DensityRange, FilmBase, FilmicCurve, LinearImage, OutputColorSpace, ToneCurve};
use inverso_engine::{Engine, EngineOptions, FrameError, Progress, RenderSize};
use inverso_io::TiffOptions;
use inverso_project::{FilmFormat, FilmType, Frame, Roll};

const EXPOSURES: [f32; 3] = [1.0, 0.8, 0.6];

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inverso-engine-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn map(image: &LinearImage, f: impl Fn(f32) -> f32) -> LinearImage {
    let data = image.rows().flatten().map(|&v| f(v)).collect();
    LinearImage::try_new(image.width(), image.height(), data).unwrap()
}

/// The positive of each frame: a neutral gradient at a different exposure.
fn positive(exposure: f32) -> LinearImage {
    map(&gradient_positive(120, 80), |v| v * exposure)
}

/// Writes one synthetic negative per exposure as an sRGB TIFF and returns
/// a roll of them with a curve that is the identity.
fn negative_roll(dir: &Path) -> Roll {
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    let ranges = [
        DensityRange::new(0.1, 1.9),
        DensityRange::new(0.15, 2.1),
        DensityRange::new(0.2, 2.5),
    ];
    let frames = EXPOSURES
        .iter()
        .enumerate()
        .map(|(i, &exposure)| {
            let negative = synthetic_negative(&positive(exposure), &base, &ranges);
            let path = dir.join(format!("neg-{i}.tif"));
            inverso_io::export_tiff16(
                &map(&negative, srgb_encode),
                OutputColorSpace::Srgb,
                &path,
                &[],
                TiffOptions::default(),
            )
            .unwrap();
            Frame::new(i as u32 + 1, path)
        })
        .collect();
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
    roll.curve = ToneCurve {
        filmic: FilmicCurve {
            contrast: 1.0,
            toe: 1.0,
            shoulder: 1.0,
            pivot: 0.5,
        },
        points: Vec::new(),
    };
    roll
}

fn mean_error(exported: &LinearImage, expected: &LinearImage) -> f32 {
    assert_eq!(
        (exported.width(), exported.height()),
        (expected.width(), expected.height())
    );
    let errors: Vec<f32> = exported
        .rows()
        .flatten()
        .zip(expected.rows().flatten())
        .map(|(a, b)| (srgb_encode(*a) - b).abs())
        .collect();
    errors.iter().sum::<f32>() / errors.len() as f32
}

#[test]
fn analyze_then_export_restores_the_positives() {
    let dir = test_dir("round-trip");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();

    let failures = engine.analyze(&mut roll, |_| {}).unwrap();
    let out_dir = dir.join("out");
    let report = engine
        .export(&roll, &[0, 1, 2], &out_dir, |_| {}, &AtomicBool::new(false))
        .unwrap();

    assert!(failures.is_empty(), "{failures:?}");
    assert!(
        report.failures.is_empty() && !report.cancelled,
        "{report:?}"
    );
    assert_eq!(report.written.len(), EXPOSURES.len());
    for (path, &exposure) in report.written.iter().zip(&EXPOSURES) {
        // The decoder gives linear values; the export holds sRGB-encoded values.
        let exported = inverso_io::decode(path).unwrap().camera_image.image;
        let error = mean_error(&exported, &positive(exposure));
        assert!(error < 0.02, "{}: mean error {error}", path.display());
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_gives_the_requested_size() {
    let dir = test_dir("render");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine.analyze(&mut roll, |_| {}).unwrap();

    let image = engine.render(&roll, 1, RenderSize::LongSide(60)).unwrap();

    assert_eq!((image.width(), image.height()), (60, 40));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_frame_does_not_stop_the_analysis() {
    let dir = test_dir("missing");
    let mut roll = negative_roll(&dir);
    roll.frames.push(Frame::new(4, dir.join("missing.tif")));
    let progress = std::sync::Mutex::new(Vec::new());

    let failures = Engine::default()
        .analyze(&mut roll, |p| progress.lock().unwrap().push(p))
        .unwrap();

    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].index, 3);
    assert!(matches!(failures[0].error, FrameError::Decode(_)));
    assert!(roll.c41.is_some());
    let mut done: Vec<Progress> = progress.into_inner().unwrap();
    done.sort_by_key(|p| p.done);
    assert_eq!(done.last(), Some(&Progress { done: 4, total: 4 }));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancel_stops_the_export_before_all_frames() {
    let dir = test_dir("cancel");
    let mut roll = negative_roll(&dir);
    let engine = Engine::new(EngineOptions {
        max_parallel_frames: 1,
    });
    engine.analyze(&mut roll, |_| {}).unwrap();
    let cancel = AtomicBool::new(false);
    let out_dir = dir.join("out");

    let report = engine
        .export(
            &roll,
            &[0, 1, 2],
            &out_dir,
            |_| cancel.store(true, Ordering::Relaxed),
            &cancel,
        )
        .unwrap();

    assert!(report.cancelled);
    assert_eq!(report.written.len(), 1);
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}
