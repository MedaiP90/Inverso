//! Analyze and export of a roll of synthetic scans written as TIFF files:
//! a dark holder, the film rebate, and a negative image area.

use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use inverso_core::color::srgb_encode;
use inverso_core::test_utils::{
    ChannelDifference, TextureChannel, gradient_positive, synthetic_negative, textured_image,
};
use inverso_core::{
    CHANNELS, ColorShift, CropGeometry, DensityRange, EndPoints, FilmBase, FilmicCurve,
    LinearImage, NegativeParams, NormRect, OutputColorSpace, ToneCurve, crop_rotate,
    crop_with_geometry,
};
use inverso_engine::{
    Backend, Engine, EngineError, EngineOptions, ExportJob, ExportReport, ExportSettings,
    FileFormat, FrameError, Progress, RenderSize, Step, ViewPipeline,
};
use inverso_gpu::{FrameImage, FrameJob};
use inverso_io::ExportOptions;
use inverso_project::{BwOutput, FilmFormat, FilmType, Frame, FringeRemoval, Orientation, Roll};

mod common;

const EXPOSURES: [f32; 3] = [1.0, 0.8, 0.6];
/// Scan size, and the size of the holder opening and of the image area
/// (ratio 1.5, as 35mm), all centered.
const SCAN: (usize, usize) = (600, 400);
const OPENING: (usize, usize) = (500, 360);
const IMAGE: (usize, usize) = (420, 280);
/// Linear value of the holder: about 2.5 density below the film base.
const HOLDER: f32 = 0.0006;

fn no_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

/// An export with the default settings to `folder`.
fn job(folder: &Path) -> ExportJob {
    ExportJob {
        folder: folder.to_owned(),
        ..ExportJob::default()
    }
}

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
    map(&gradient_positive(IMAGE.0, IMAGE.1), |v| v * exposure)
}

/// Puts `negative` in the center of a scan with the rebate (film base) in
/// the holder opening and the holder outside it.
fn scan(negative: &LinearImage, base: &FilmBase) -> LinearImage {
    let inside = |x: usize, y: usize, (width, height): (usize, usize)| {
        let (left, top) = ((SCAN.0 - width) / 2, (SCAN.1 - height) / 2);
        (x >= left && x < left + width && y >= top && y < top + height).then(|| (x - left, y - top))
    };
    let data = (0..SCAN.1)
        .flat_map(|y| (0..SCAN.0).map(move |x| (x, y)))
        .flat_map(|(x, y)| match inside(x, y, IMAGE) {
            Some((u, v)) => negative.pixel(u, v).unwrap(),
            None if inside(x, y, OPENING).is_some() => base.channels(),
            None => [HOLDER; 3],
        })
        .collect();
    LinearImage::try_new(SCAN.0, SCAN.1, data).unwrap()
}

/// Writes one synthetic scan per exposure as an sRGB TIFF and returns a
/// roll of them with a curve that is the identity.
fn negative_roll(dir: &Path) -> Roll {
    let ranges = [
        DensityRange::new(0.1, 1.9),
        DensityRange::new(0.15, 2.1),
        DensityRange::new(0.2, 2.5),
    ];
    roll_of(dir, FilmType::C41, ranges)
}

/// Same as [`negative_roll`] for any film type and channel ranges. The film
/// base is tinted, also for B&W film (a tinted base or a chromogenic dye).
fn roll_of(dir: &Path, film: FilmType, ranges: [DensityRange; 3]) -> Roll {
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    let frames = EXPOSURES
        .iter()
        .enumerate()
        .map(|(i, &exposure)| {
            let negative = synthetic_negative(&positive(exposure), &base, &ranges);
            let path = dir.join(format!("neg-{i}.tif"));
            inverso_io::export(
                &map(&scan(&negative, &base), srgb_encode),
                &ExportOptions::default(),
                None,
                &path,
                &[],
            )
            .unwrap();
            Frame::new(i as u32 + 1, path)
        })
        .collect();
    let mut roll = Roll::new(film, FilmFormat::Mm35, frames);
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

/// Mean error of `exported` (sRGB-encoded) against the center part of the
/// linear `expected` with the same pixel size: the detected crop is the
/// image area less the inner margin.
fn mean_error(exported: &LinearImage, expected: &LinearImage) -> f32 {
    let width = exported.width() as f32 / expected.width() as f32;
    let height = exported.height() as f32 / expected.height() as f32;
    assert!(width > 0.95 && width <= 1.0, "width ratio {width}");
    assert!(height > 0.95 && height <= 1.0, "height ratio {height}");
    let rect = NormRect {
        x: (1.0 - width) / 2.0,
        y: (1.0 - height) / 2.0,
        width,
        height,
    };
    let expected = crop_rotate(expected, rect, 0.0);
    let errors: Vec<f32> = exported
        .rows()
        .flatten()
        .zip(expected.rows().flatten())
        .map(|(a, b)| (srgb_encode(*a) - b).abs())
        .collect();
    errors.iter().sum::<f32>() / errors.len() as f32
}

#[test]
fn analyze_then_export_restores_the_positives_without_a_manual_crop() {
    let dir = test_dir("round-trip");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();

    let failures = engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap()
        .failures;
    for frame in &roll.frames {
        let geometry = frame.geometry.as_ref().unwrap();
        // A confidence of 0.8 or more makes the rebate color the film base.
        assert!(
            geometry.flags.is_empty() && geometry.confidence >= 0.8,
            "{geometry:?}"
        );
    }
    let base = roll.negative.unwrap().film_base.channels();
    for (found, expected) in base.iter().zip([0.8, 0.5, 0.3]) {
        assert!(
            (found / expected).log10().abs() < 0.01,
            "film base {base:?}"
        );
    }
    // Each frame has its own automatic end points, which level out the
    // exposure differences. One set of end points for all frames keeps them.
    roll.end_points = Some(roll.negative.unwrap().end_points);
    let out_dir = dir.join("out");
    let report = engine
        .export(
            &roll,
            &[0, 1, 2],
            &job(&out_dir),
            |_| {},
            &AtomicBool::new(false),
        )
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

fn samples_per_pixel(path: &Path) -> u32 {
    let mut decoder = tiff::decoder::Decoder::new(fs::File::open(path).unwrap()).unwrap();
    decoder
        .get_tag_u32(tiff::tags::Tag::SamplesPerPixel)
        .unwrap()
}

#[test]
fn bw_roll_exports_gray_files_that_restore_the_positives() {
    let dir = test_dir("bw");
    // A B&W negative has the same density on all channels.
    let mut roll = roll_of(&dir, FilmType::Bw, [DensityRange::new(0.1, 1.9); 3]);
    let engine = Engine::default();

    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let params = roll.negative.unwrap();
    assert!(params.film_base.is_gray() && params.end_points.is_gray());
    roll.end_points = Some(params.end_points);
    let gray = engine
        .export(
            &roll,
            &[0, 1, 2],
            &job(&dir.join("gray")),
            |_| {},
            &no_cancel(),
        )
        .unwrap();
    roll.bw_output = BwOutput::Rgb;
    let rgb = engine
        .export(&roll, &[0], &job(&dir.join("rgb")), |_| {}, &no_cancel())
        .unwrap();

    for (path, &exposure) in gray.written.iter().zip(&EXPOSURES) {
        assert_eq!(samples_per_pixel(path), 1, "{}", path.display());
        let exported = inverso_io::decode(path).unwrap().camera_image.image;
        let error = mean_error(&exported, &positive(exposure));
        assert!(error < 0.02, "{}: mean error {error}", path.display());
    }
    assert_eq!(samples_per_pixel(&rgb.written[0]), 3);
    let exported = inverso_io::decode(&rgb.written[0])
        .unwrap()
        .camera_image
        .image;
    let error = mean_error(&exported, &positive(EXPOSURES[0]));
    assert!(error < 0.02, "RGB export: mean error {error}");
    fs::remove_dir_all(dir).unwrap();
}

/// Linear black point of the synthetic slides: the dark rebate between the
/// holder and the image area.
const SLIDE_BLACK: [f32; 3] = [0.004, 0.006, 0.01];
/// Linear value of a positive 1.0 on the synthetic slides.
const SLIDE_WHITE: [f32; 3] = [0.7, 0.8, 0.6];
/// Lowest positive value of the synthetic slides. Without it the unexposed
/// border of the gradient has the color of the rebate, so the slide has no
/// image edge on that side and the detection cannot find it.
const SLIDE_FLOOR: f32 = 0.1;

/// Writes one synthetic slide scan per exposure (the dark rebate plus each
/// [`slide_positive`] value times the span of its channel) and returns an
/// E-6 roll of them with the identity curve.
fn slide_roll(dir: &Path) -> Roll {
    let black = FilmBase::try_new(SLIDE_BLACK).unwrap();
    let roll = roll_of(dir, FilmType::E6, [DensityRange::new(0.0, 1.0); 3]);
    for (frame, &exposure) in roll.frames.iter().zip(&EXPOSURES) {
        let image = slide_positive(exposure);
        let data = image
            .rows()
            .flatten()
            .enumerate()
            .map(|(i, value)| {
                let c = i % 3;
                SLIDE_BLACK[c] + value * (SLIDE_WHITE[c] - SLIDE_BLACK[c])
            })
            .collect();
        let slide = LinearImage::try_new(image.width(), image.height(), data).unwrap();
        inverso_io::export(
            &map(&scan(&slide, &black), srgb_encode),
            &ExportOptions::default(),
            None,
            &frame.source,
            &[],
        )
        .unwrap();
    }
    roll
}

/// The positive of a slide: [`positive`] above [`SLIDE_FLOOR`].
fn slide_positive(exposure: f32) -> LinearImage {
    map(&positive(exposure), |v| {
        SLIDE_FLOOR + v * (1.0 - SLIDE_FLOOR)
    })
}

/// The positive of a slide in the output encoding: unlike the normalized
/// density of a negative, the slide levels are linear values.
fn encoded_positive(exposure: f32) -> LinearImage {
    map(&slide_positive(exposure), srgb_encode)
}

#[test]
fn e6_roll_exports_the_slides_back() {
    let dir = test_dir("e6");
    let mut roll = slide_roll(&dir);
    let engine = Engine::default();

    let failures = engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap()
        .failures;
    assert!(failures.is_empty(), "{failures:?}");
    for frame in &roll.frames {
        let geometry = frame.geometry.as_ref().unwrap();
        // A confidence of 0.8 or more makes the rebate color the black point.
        assert!(
            geometry.flags.is_empty() && geometry.confidence >= 0.8,
            "{geometry:?}"
        );
    }
    let params = roll.negative.unwrap();
    for (found, expected) in params.film_base.channels().iter().zip(SLIDE_BLACK) {
        assert!(
            (found / expected).log10().abs() < 0.02,
            "black point {:?}",
            params.film_base
        );
    }
    roll.end_points = Some(params.end_points);
    let plain = engine
        .export(
            &roll,
            &[0, 1, 2],
            &job(&dir.join("plain")),
            |_| {},
            &no_cancel(),
        )
        .unwrap();
    for frame in &mut roll.frames {
        frame.overrides.gray_world = Some(true);
    }
    let balanced = engine
        .export(
            &roll,
            &[0],
            &job(&dir.join("gray-world")),
            |_| {},
            &no_cancel(),
        )
        .unwrap();

    for (path, &exposure) in plain.written.iter().zip(&EXPOSURES) {
        let exported = inverso_io::decode(path).unwrap().camera_image.image;
        let error = mean_error(&exported, &encoded_positive(exposure));
        assert!(error < 0.02, "{}: mean error {error}", path.display());
    }
    // The slides are neutral, so the gray world changes nothing.
    let exported = inverso_io::decode(&balanced.written[0])
        .unwrap()
        .camera_image
        .image;
    let error = mean_error(&exported, &encoded_positive(EXPOSURES[0]));
    assert!(error < 0.02, "gray world: mean error {error}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_sampled_film_base_changes_only_the_frames_that_use_it() {
    let dir = test_dir("sample-base");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let automatic = roll.negative.unwrap().film_base;
    // A strip of rebate between the holder opening and the image area.
    let rebate = NormRect {
        x: 55.0 / SCAN.0 as f32,
        y: 0.3,
        width: 30.0 / SCAN.0 as f32,
        height: 0.4,
    };
    let image_area = NormRect {
        x: 0.4,
        y: 0.4,
        width: 0.2,
        height: 0.2,
    };

    let sampled = engine.sample_film_base(&roll, 0, rebate).unwrap();
    let in_image = engine.sample_film_base(&roll, 0, image_area).unwrap();

    for (found, expected) in sampled.channels().iter().zip([0.8, 0.5, 0.3]) {
        assert!(
            (found / expected).log10().abs() < 0.01,
            "sampled {sampled:?}"
        );
    }
    assert!(!sampled.is_far_from(&automatic));
    assert!(in_image.is_far_from(&automatic), "{in_image:?}");

    let pixel = |roll: &Roll, index: usize| {
        let rendered = engine
            .render(roll, index, RenderSize::LongSide(100), |_| {})
            .unwrap();
        rendered.image.pixel(30, 30).unwrap()
    };
    let before = [pixel(&roll, 0), pixel(&roll, 1)];
    roll.frames[0].overrides.film_base = Some(in_image);

    assert_ne!(pixel(&roll, 0), before[0]);
    assert_eq!(pixel(&roll, 1), before[1]);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn manual_end_points_change_only_the_frames_that_use_them() {
    let dir = test_dir("end-points");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let automatic = roll.negative.unwrap().end_points.channels();
    let render = |roll: &Roll, index: usize| {
        engine
            .render_with_histogram(roll, index, RenderSize::LongSide(100), |_| {})
            .unwrap()
    };
    let (before, histogram) = render(&roll, 0);
    let other = render(&roll, 1).0.image.pixel(30, 30);
    // The frame histogram has the scale of the end points.
    let median = histogram.percentile(1, 0.5).unwrap();
    assert!(
        (automatic[1].start..automatic[1].end).contains(&median),
        "{median} {automatic:?}"
    );

    let mut points = automatic;
    points[0].end -= 0.3;
    roll.frames[0].overrides.end_points = Some(EndPoints::Rgb(points));

    assert_ne!(
        render(&roll, 0).0.image.pixel(30, 30),
        before.image.pixel(30, 30)
    );
    assert_eq!(render(&roll, 1).0.image.pixel(30, 30), other);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn each_frame_gets_end_points_at_the_ends_of_its_own_histogram() {
    let dir = test_dir("frame-end-points");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let percentiles = roll.end_point_percentiles;

    for index in 0..roll.frames.len() {
        let points = roll.frames[index].auto_end_points.unwrap();
        let (_, histogram) = engine
            .render_with_histogram(&roll, index, RenderSize::LongSide(200), |_| {})
            .unwrap();
        for (channel, range) in points.channels().iter().enumerate() {
            let low = histogram.percentile(channel, percentiles.low).unwrap();
            let high = histogram.percentile(channel, percentiles.high).unwrap();
            assert!(
                (range.start - low).abs() < 0.05 && (range.end - high).abs() < 0.05,
                "frame {index} channel {channel}: {range:?} vs {low}..{high}"
            );
        }
    }
    // Frames with other exposures get other end points.
    assert_ne!(
        roll.frames[0].auto_end_points,
        roll.frames[1].auto_end_points
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_gives_the_requested_size() {
    let dir = test_dir("render");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();

    let rendered = engine
        .render(&roll, 1, RenderSize::LongSide(60), |_| {})
        .unwrap();

    let image = &rendered.image;
    assert_eq!(image.width(), 60);
    assert!((39..=41).contains(&image.height()), "{}", image.height());
    let full = engine.render(&roll, 1, RenderSize::Full, |_| {}).unwrap();
    assert_eq!(
        (rendered.full_width, rendered.full_height),
        (full.image.width(), full.image.height())
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn render_negative_gives_the_uncropped_scan() {
    let dir = test_dir("negative");
    let roll = negative_roll(&dir);

    let rendered = Engine::default()
        .render_negative(&roll, 0, RenderSize::LongSide(300))
        .unwrap();

    assert_eq!(
        (rendered.image.width(), rendered.image.height()),
        (300, 200)
    );
    assert_eq!((rendered.full_width, rendered.full_height), SCAN);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_engine_decodes_the_flat_field_photo_once() {
    let dir = test_dir("flat-cache");
    let mut roll = negative_roll(&dir);
    let flat_path = dir.join("flat.tif");
    // An even flat field (same aspect ratio as the scans) changes nothing.
    let flat = LinearImage::try_new(SCAN.0, SCAN.1, vec![0.5; SCAN.0 * SCAN.1 * 3]).unwrap();
    inverso_io::export(
        &map(&flat, srgb_encode),
        &ExportOptions::default(),
        None,
        &flat_path,
        &[],
    )
    .unwrap();
    roll.flat_field = Some(flat_path.clone());
    let engine = Engine::default();
    engine
        .render_negative(&roll, 0, RenderSize::LongSide(60))
        .unwrap();

    fs::remove_file(&flat_path).unwrap();

    // The photo is gone, so this works only with the cached flat field.
    engine
        .render_negative(&roll, 1, RenderSize::LongSide(60))
        .unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_crop_taller_than_wide_stays_portrait_until_the_user_turns_it() {
    let dir = test_dir("portrait");
    let mut roll = negative_roll(&dir);
    // 120 × 240 px on the 600 × 400 scan.
    roll.crop = Some(NormRect {
        x: 0.4,
        y: 0.2,
        width: 0.2,
        height: 0.6,
    });
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();

    let rendered = engine.render(&roll, 0, RenderSize::Full, |_| {}).unwrap();
    assert_eq!(
        (rendered.image.width(), rendered.image.height()),
        (120, 240)
    );

    roll.frames[0].overrides.orientation = Some(Orientation::Cw90);
    let turned = engine.render(&roll, 0, RenderSize::Full, |_| {}).unwrap();
    assert_eq!((turned.image.width(), turned.image.height()), (240, 120));
    assert_eq!((turned.full_width, turned.full_height), (240, 120));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn without_detection_the_full_scan_is_used() {
    let dir = test_dir("no-detect");
    let mut roll = negative_roll(&dir);
    let engine = Engine::new(EngineOptions {
        detect_frames: false,
        ..EngineOptions::default()
    });
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();

    let image = engine
        .render(&roll, 0, RenderSize::Full, |_| {})
        .unwrap()
        .image;

    assert!(roll.frames.iter().all(|frame| frame.geometry.is_none()));
    assert_eq!((image.width(), image.height()), SCAN);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_frame_does_not_stop_the_analysis() {
    let dir = test_dir("missing");
    let mut roll = negative_roll(&dir);
    roll.frames.push(Frame::new(4, dir.join("missing.tif")));
    let progress = std::sync::Mutex::new(Vec::new());

    let analysis = Engine::default()
        .analyze(
            &mut roll,
            Some(64),
            |p| progress.lock().unwrap().push(p),
            &no_cancel(),
        )
        .unwrap();
    let failures = analysis.failures;

    assert_eq!(failures.len(), 1);
    assert_eq!(failures[0].index, 3);
    assert!(matches!(failures[0].error, FrameError::Decode(_)));
    assert!(roll.negative.is_some());
    let progress = progress.into_inner().unwrap();
    let decoded = progress.iter().filter(|p| p.step == Step::Decode);
    assert_eq!(decoded.map(|p| p.done).max(), Some(4));
    assert!(progress.iter().any(|p| p.step == Step::Detect));
    let thumbnails: Vec<usize> = analysis.thumbnails.iter().map(|(i, _)| *i).collect();
    assert_eq!(thumbnails, [0, 1, 2]);
    let (_, thumbnail) = &analysis.thumbnails[0];
    assert_eq!(thumbnail.width().max(thumbnail.height()), 64);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn template_export_writes_the_expected_file_names() {
    let dir = test_dir("template");
    let mut roll = negative_roll(&dir);
    roll.metadata.film_stock = "Portra 400".into();
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let settings = ExportSettings {
        format: FileFormat::Jpeg,
        template: "{roll}_{number:02}_{film}".parse().unwrap(),
        long_side: NonZeroU32::new(120),
        ..ExportSettings::default()
    };
    let mut export_job = ExportJob {
        settings,
        folder: dir.join("out"),
        roll_name: "Trieste".into(),
    };

    let named = engine
        .export(&roll, &[0, 1, 2], &export_job, |_| {}, &no_cancel())
        .unwrap();
    export_job.settings.template = "{film}".parse().unwrap();
    let same = engine
        .export(&roll, &[0, 1, 2], &export_job, |_| {}, &no_cancel())
        .unwrap();

    let names = |report: &ExportReport| -> Vec<String> {
        report
            .written
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    assert!(named.failures.is_empty(), "{named:?}");
    assert_eq!(
        names(&named),
        [
            "Trieste_01_Portra 400.jpg",
            "Trieste_02_Portra 400.jpg",
            "Trieste_03_Portra 400.jpg"
        ]
    );
    assert_eq!(
        names(&same),
        ["Portra 400.jpg", "Portra 400_2.jpg", "Portra 400_3.jpg"]
    );
    let image = inverso_io::decode(&named.written[0])
        .unwrap()
        .camera_image
        .image;
    assert_eq!(image.width().max(image.height()), 120);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn prophoto_export_matches_its_embedded_profile() {
    let dir = test_dir("prophoto");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    roll.end_points = Some(roll.negative.unwrap().end_points);
    let mut export_job = job(&dir.join("out"));
    export_job.settings.color_space = OutputColorSpace::ProPhoto;

    let report = engine
        .export(&roll, &[0], &export_job, |_| {}, &no_cancel())
        .unwrap();

    // The decoder reads the embedded profile, so a wrong encoding shows as
    // a color error.
    let exported = inverso_io::decode(&report.written[0])
        .unwrap()
        .camera_image
        .image;
    let error = mean_error(&exported, &positive(EXPOSURES[0]));
    assert!(error < 0.02, "mean error {error}");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_that_cannot_make_a_file_stop_the_export() {
    let dir = test_dir("bad-settings");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let mut export_job = job(&dir.join("out"));
    export_job.settings.format = FileFormat::Jpeg;
    export_job.settings.color_space = OutputColorSpace::ProPhoto;

    let result = engine.export(&roll, &[0], &export_job, |_| {}, &no_cancel());

    assert!(matches!(result, Err(EngineError::ExportSettings(_))));
    assert!(!dir.join("out").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancel_stops_the_export_before_all_frames() {
    let dir = test_dir("cancel");
    let mut roll = negative_roll(&dir);
    let engine = Engine::new(EngineOptions {
        max_parallel_frames: 1,
        ..EngineOptions::default()
    });
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let cancel = AtomicBool::new(false);
    let out_dir = dir.join("out");

    let report = engine
        .export(
            &roll,
            &[0, 1, 2],
            &job(&out_dir),
            |_| cancel.store(true, Ordering::Relaxed),
            &cancel,
        )
        .unwrap();

    assert!(report.cancelled);
    assert_eq!(report.written.len(), 1);
    assert_eq!(fs::read_dir(&out_dir).unwrap().count(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancel_stops_the_analysis_after_the_current_frame() {
    let dir = test_dir("cancel-analysis");
    let mut roll = negative_roll(&dir);
    let engine = Engine::new(EngineOptions {
        max_parallel_frames: 1,
        ..EngineOptions::default()
    });
    let cancel = AtomicBool::new(false);
    let decoded = std::sync::Mutex::new(0);

    let result = engine.analyze(
        &mut roll,
        Some(64),
        |_| {
            *decoded.lock().unwrap() += 1;
            cancel.store(true, Ordering::Relaxed);
        },
        &cancel,
    );

    assert!(matches!(result, Err(EngineError::Cancelled)));
    assert_eq!(decoded.into_inner().unwrap(), 1);
    assert!(roll.negative.is_none());
    assert!(
        roll.frames
            .iter()
            .all(|frame| frame.auto_end_points.is_none())
    );
    fs::remove_dir_all(dir).unwrap();
}

/// The result of a thumbnail render and the result of each frame by index.
type Thumbnails = (
    Result<(), EngineError>,
    Vec<(usize, Result<LinearImage, EngineError>)>,
);

/// Renders the thumbnails of `frames` and gives the result of each frame by index.
fn thumbnails(
    engine: &Engine,
    roll: &Roll,
    frames: &[usize],
    cancel: &AtomicBool,
    progress: impl Fn(Progress) + Sync,
) -> Thumbnails {
    let results = Mutex::new(Vec::new());
    let outcome = engine.render_thumbnails(roll, frames, 64, progress, cancel, |index, result| {
        results.lock().unwrap().push((index, result));
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _)| *index);
    (outcome, results)
}

#[test]
fn parallel_thumbnails_match_single_renders() {
    let dir = test_dir("thumbnails");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();

    let (outcome, results) = thumbnails(&engine, &roll, &[0, 1, 2], &no_cancel(), |_| {});

    outcome.unwrap();
    assert_eq!(results.len(), 3);
    for (index, result) in results {
        let single = engine
            .render(&roll, index, RenderSize::LongSide(64), |_| {})
            .unwrap();
        assert_eq!(result.unwrap(), single.image, "frame {index}");
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cancel_stops_the_thumbnails_before_all_frames() {
    let dir = test_dir("thumbnails-cancel");
    let mut roll = negative_roll(&dir);
    let engine = Engine::new(EngineOptions {
        max_parallel_frames: 1,
        ..EngineOptions::default()
    });
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    let cancel = AtomicBool::new(false);

    let (outcome, results) = thumbnails(&engine, &roll, &[0, 1, 2], &cancel, |_| {
        cancel.store(true, Ordering::Relaxed);
    });

    assert!(
        matches!(outcome, Err(EngineError::Cancelled)),
        "{outcome:?}"
    );
    assert_eq!(results.len(), 1);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_scan_fails_only_its_thumbnail() {
    let dir = test_dir("thumbnails-missing");
    let mut roll = negative_roll(&dir);
    let engine = Engine::default();
    engine
        .analyze(&mut roll, None, |_| {}, &no_cancel())
        .unwrap();
    roll.frames[1].source = dir.join("missing.tif");

    let (outcome, results) = thumbnails(&engine, &roll, &[0, 1, 2], &no_cancel(), |_| {});

    outcome.unwrap();
    let failed: Vec<usize> = results
        .iter()
        .filter(|(_, result)| result.is_err())
        .map(|(index, _)| *index)
        .collect();
    assert_eq!(failed, [1]);
    assert!(matches!(
        results[1].1,
        Err(EngineError::Frame(FrameError::Decode(_)))
    ));
    fs::remove_dir_all(dir).unwrap();
}

/// Largest and mean difference per channel that a GPU render may have
/// against the CPU render, on encoded output values in 0–1.
const GPU_MAX_DIFFERENCE: f32 = 1.0 / 4096.0;
const GPU_MEAN_DIFFERENCE: f32 = 1.0 / 65536.0;

/// Largest difference per channel of the frame view display against the
/// CPU render: the display textures hold `f16` values, which are 1/2048
/// apart near 1.0 (measured: at most 4.9e-4); this leaves room for the GPU
/// math.
const VIEW_MAX_DIFFERENCE: f32 = 1.0 / 1024.0;

/// The frame view conversion on a GPU device (display textures, here in
/// small tiles) shows the CPU render of a viewer, and its CPU preview is
/// that render. Without a usable GPU the test skips itself.
#[test]
fn gpu_view_matches_the_cpu_render_for_every_film_type() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let engine = Engine::default();
    let mut view = ViewPipeline::new(gpu.device()).unwrap().with_tile_side(64);
    let dir = test_dir("gpu-view");
    let film_dir = |name: &str| {
        let path = dir.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    };
    let rolls = [
        negative_roll(&film_dir("c41")),
        roll_of(
            &film_dir("bw"),
            FilmType::Bw,
            [DensityRange::new(0.1, 1.9); 3],
        ),
        slide_roll(&film_dir("e6")),
    ];
    let size = RenderSize::LongSide(320);
    for mut roll in rolls {
        engine
            .analyze(&mut roll, None, |_| {}, &no_cancel())
            .unwrap();
        for index in 0..roll.frames.len() {
            let name = format!("{:?} frame {index}", roll.film);
            let (cpu, _) = engine
                .render_with_histogram(&roll, index, size, |_| {})
                .unwrap();
            let (frame, _) = engine.view(&roll, index, size, |_| {}).unwrap();
            assert_eq!(frame.preview, cpu.image, "{name}");
            view.upload(gpu.device(), gpu.queue(), frame.input.image())
                .unwrap();
            assert!(view.tiles().len() > 1, "{name}: one tile only");
            view.convert(gpu.device(), gpu.queue(), &frame.conversion)
                .unwrap();
            let shown = view.read_display(gpu.device(), gpu.queue()).unwrap();
            let difference = ChannelDifference::between(&cpu.image, &shown);
            println!("{name}: {difference:?}");
            for channel in 0..CHANNELS {
                assert!(
                    difference.max[channel] <= VIEW_MAX_DIFFERENCE,
                    "{name}: {difference:?}"
                );
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}

/// The GPU and the CPU renders of every frame of a C-41, a B&W and an E-6
/// roll are the same within a small tolerance: the full size (one GPU
/// chain) and the preview of a viewer (GPU crop and GPU conversion of the
/// kept input). Without a usable GPU the test skips itself.
#[test]
fn gpu_renders_match_the_cpu_for_every_film_type() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let cpu_engine = Engine::default();
    let gpu_engine = Engine::default().with_backend(Backend::Gpu(gpu));
    let dir = test_dir("gpu-compare");
    let film_dir = |name: &str| {
        let path = dir.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    };
    let rolls = [
        negative_roll(&film_dir("c41")),
        roll_of(
            &film_dir("bw"),
            FilmType::Bw,
            [DensityRange::new(0.1, 1.9); 3],
        ),
        slide_roll(&film_dir("e6")),
    ];
    for mut roll in rolls {
        cpu_engine
            .analyze(&mut roll, None, |_| {}, &no_cancel())
            .unwrap();
        assert_gpu_matches_cpu(&cpu_engine, &gpu_engine, &roll);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// Renders every frame of `roll` at full size and as a viewer preview with
/// both engines, and checks that the images are the same within the
/// tolerance.
#[track_caller]
fn assert_gpu_matches_cpu(cpu_engine: &Engine, gpu_engine: &Engine, roll: &Roll) {
    for index in 0..roll.frames.len() {
        for size in [RenderSize::Full, RenderSize::LongSide(320)] {
            let render = |engine: &Engine| match size {
                RenderSize::Full => engine.render(roll, index, size, |_| {}).unwrap(),
                RenderSize::LongSide(_) => {
                    engine
                        .render_with_histogram(roll, index, size, |_| {})
                        .unwrap()
                        .0
                }
            };
            let cpu = render(cpu_engine);
            let gpu = render(gpu_engine);
            let name = format!("{:?} frame {index} {size:?}", roll.film);
            assert!(gpu.gpu_notice.is_none(), "{name}: {:?}", gpu.gpu_notice);
            let difference = ChannelDifference::between(&cpu.image, &gpu.image);
            println!("{name}: {difference:?}");
            for channel in 0..CHANNELS {
                assert!(
                    difference.max[channel] <= GPU_MAX_DIFFERENCE
                        && difference.mean[channel] <= GPU_MEAN_DIFFERENCE,
                    "{name}: {difference:?}"
                );
            }
        }
    }
}

/// The turned crop with a color shift is the same on the GPU and the CPU,
/// within the tolerance of the renders. Without a usable GPU the test skips
/// itself.
#[test]
fn gpu_crop_with_a_color_shift_matches_the_cpu() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    let scan = scan(&positive(1.0), &base);
    let rect = NormRect {
        x: 0.05,
        y: 0.1,
        width: 0.6,
        height: 0.7,
    };
    let plain = CropGeometry::new(scan.width(), scan.height(), rect, 3.0);
    let shifted = plain.with_color_shift(ColorShift {
        red: 0.01,
        blue: -0.008,
    });
    let cpu = crop_with_geometry(&scan, &shifted);
    assert_ne!(cpu, crop_with_geometry(&scan, &plain));

    let gpu = gpu
        .run(&FrameJob {
            image: FrameImage::Cpu(&scan),
            flat_field: None,
            crop: Some(shifted),
            conversion: None,
        })
        .unwrap();

    let difference = ChannelDifference::between(&cpu, &gpu);
    println!("{difference:?}");
    for channel in 0..CHANNELS {
        assert!(
            difference.max[channel] <= GPU_MAX_DIFFERENCE
                && difference.mean[channel] <= GPU_MEAN_DIFFERENCE,
            "{difference:?}"
        );
    }
}

/// Shift of the scans of [`shifted_roll`].
const SCAN_SHIFT: ColorShift = ColorShift {
    red: -0.0015,
    blue: 0.001,
};

/// Writes a textured scan with the color shift `shift` as an sRGB TIFF.
fn write_textured_scan(path: &Path, shift: ColorShift) {
    let channels = [shift.red, 0.0, shift.blue].map(|shift| TextureChannel {
        shift,
        ..TextureChannel::default()
    });
    let scan = map(&textured_image(900, 600, &channels, 0.0), srgb_encode);
    inverso_io::export(&scan, &ExportOptions::default(), None, path, &[]).unwrap();
}

/// A roll of `film` with one textured scan with the color shift `shift`.
/// The conversion values are set, so it needs no analysis.
fn textured_roll(dir: &Path, film: FilmType, shift: ColorShift) -> Roll {
    let path = dir.join(format!("red-{}.tif", shift.red));
    write_textured_scan(&path, shift);
    let mut roll = Roll::new(film, FilmFormat::Mm35, vec![Frame::new(1, path)]);
    let range = DensityRange::new(-0.2, 1.0);
    roll.negative = Some(if film.is_gray() {
        NegativeParams {
            film_base: FilmBase::try_gray(0.4).unwrap(),
            end_points: EndPoints::Gray(range),
            reference_exposure: None,
        }
    } else {
        NegativeParams {
            film_base: FilmBase::try_new([0.4; 3]).unwrap(),
            end_points: EndPoints::Rgb([range; 3]),
            reference_exposure: None,
        }
    });
    roll
}

fn render_full(roll: &Roll) -> LinearImage {
    Engine::default()
        .render(roll, 0, RenderSize::Full, |_| {})
        .unwrap()
        .image
}

/// Checks that the fringe removal brings the render of a shifted scan near
/// the render of the same scan without a shift. Both use
/// `crop`.
#[track_caller]
fn assert_fringe_removal_reduces_the_color_error(name: &str, crop: Option<NormRect>) {
    let dir = test_dir(name);
    let mut exact = textured_roll(&dir, FilmType::C41, ColorShift::default());
    let mut shifted = textured_roll(&dir, FilmType::C41, SCAN_SHIFT);
    exact.crop = crop;
    shifted.crop = crop;
    let expected = render_full(&exact);
    let error = |roll: &Roll| ChannelDifference::between(&render_full(roll), &expected).mean;

    let before = error(&shifted);
    shifted.fringe_removal = Some(FringeRemoval::new(SCAN_SHIFT));
    let after = error(&shifted);

    println!("{name}: {before:?}, then {after:?}");
    for channel in [0, 2] {
        assert!(
            after[channel] < 0.5 * before[channel],
            "{before:?}, then {after:?}"
        );
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fringe_removal_reduces_the_color_error_of_a_full_scan() {
    assert_fringe_removal_reduces_the_color_error("fringes-full", None);
}

#[test]
fn fringe_removal_reduces_the_color_error_of_a_cropped_frame() {
    // Not in the center of the scan, where the shift is zero.
    let crop = NormRect {
        x: 0.4,
        y: 0.05,
        width: 0.55,
        height: 0.6,
    };
    assert_fringe_removal_reduces_the_color_error("fringes-crop", Some(crop));
}

#[test]
fn a_disabled_fringe_removal_changes_nothing() {
    let dir = test_dir("fringes-disabled");
    let mut roll = textured_roll(&dir, FilmType::C41, SCAN_SHIFT);
    let expected = render_full(&roll);

    roll.fringe_removal = Some(FringeRemoval {
        enabled: false,
        ..FringeRemoval::new(SCAN_SHIFT)
    });

    assert_eq!(render_full(&roll), expected);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn thumbnails_ignore_the_fringe_removal() {
    let dir = test_dir("fringes-thumbnails");
    let mut roll = textured_roll(&dir, FilmType::C41, SCAN_SHIFT);
    let thumbnail = |roll: &Roll| {
        let (_, mut results) = thumbnails(&Engine::default(), roll, &[0], &no_cancel(), |_| {});
        results.remove(0).1.unwrap()
    };
    let expected = thumbnail(&roll);

    roll.fringe_removal = Some(FringeRemoval::new(SCAN_SHIFT));

    assert_eq!(thumbnail(&roll), expected);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn fringe_removal_does_not_change_a_bw_roll() {
    let dir = test_dir("fringes-bw");
    let mut roll = textured_roll(&dir, FilmType::Bw, SCAN_SHIFT);
    let expected = render_full(&roll);

    roll.fringe_removal = Some(FringeRemoval::new(SCAN_SHIFT));

    assert_eq!(render_full(&roll), expected);
    fs::remove_dir_all(dir).unwrap();
}

/// The fringe removal gives the same image on both backends, with and
/// without the fringe rule: without it, the full size is one GPU chain.
#[test]
fn gpu_fringe_removal_matches_the_cpu() {
    let Some(gpu) = common::usable_gpu() else {
        return;
    };
    let cpu_engine = Engine::default();
    let gpu_engine = Engine::default().with_backend(Backend::Gpu(gpu));
    let dir = test_dir("fringes-gpu");
    let mut roll = textured_roll(&dir, FilmType::C41, SCAN_SHIFT);
    for fringe_amount in [1.0, 0.0] {
        roll.fringe_removal = Some(FringeRemoval {
            fringe_amount,
            ..FringeRemoval::new(SCAN_SHIFT)
        });
        assert_gpu_matches_cpu(&cpu_engine, &gpu_engine, &roll);
    }
    fs::remove_dir_all(dir).unwrap();
}

/// A roll with two textured scans that have [`SCAN_SHIFT`], and an
/// unreadable file between them.
fn shifted_roll(dir: &Path) -> Roll {
    let paths = ["first.tif", "broken.tif", "last.tif"].map(|name| dir.join(name));
    fs::write(&paths[1], "not an image").unwrap();
    for path in [&paths[0], &paths[2]] {
        write_textured_scan(path, SCAN_SHIFT);
    }
    let frames = (1..).zip(paths).map(|(n, path)| Frame::new(n, path));
    Roll::new(FilmType::C41, FilmFormat::Mm35, frames.collect())
}

#[test]
fn color_shift_is_measured_without_the_unreadable_frame() {
    let roll = shifted_roll(&test_dir("color-shift"));
    let shift = Engine::default()
        .measure_color_shift(&roll, &no_cancel())
        .unwrap();
    for (value, expected) in [(shift.red, SCAN_SHIFT.red), (shift.blue, SCAN_SHIFT.blue)] {
        assert!(
            (value - expected).abs() <= 0.1 * expected.abs(),
            "measured {value}, expected {expected}"
        );
    }
}

#[test]
fn color_shift_fails_if_no_frame_is_readable() {
    let mut roll = shifted_roll(&test_dir("color-shift-unreadable"));
    roll.frames = vec![roll.frames.swap_remove(1)];
    let result = Engine::default().measure_color_shift(&roll, &no_cancel());
    assert!(matches!(result, Err(EngineError::AllFramesFailed(failures)) if failures.len() == 1));
}

#[test]
fn color_shift_stops_on_cancel() {
    let roll = shifted_roll(&test_dir("color-shift-cancel"));
    let result = Engine::default().measure_color_shift(&roll, &AtomicBool::new(true));
    assert!(matches!(result, Err(EngineError::Cancelled)));
}
