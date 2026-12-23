//! Automatic defect detection in the render: a grainy synthetic scan with
//! two dark specks, written as a TIFF file.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use inverso_core::color::srgb_encode;
use inverso_core::test_utils::speckled_negative;
use inverso_core::{
    ColorShift, DefectSettings, DensityRange, EndPoints, FilmBase, LinearImage, NegativeParams,
};
use inverso_engine::{Engine, EngineOptions, Progress, RenderSize, Rendered, Step};
use inverso_io::ExportOptions;
use inverso_project::{DustSpot, FilmFormat, FilmType, Frame, FringeRemoval, Roll};

const SCAN: (usize, usize) = (1200, 800);
/// Centers of the specks: the first one for the detection, the second one
/// for a spot of the user.
const SPECK: (f32, f32) = (300.5, 300.5);
const OTHER_SPECK: (f32, f32) = (800.5, 500.5);
const SPECK_RADIUS: f32 = 2.0;
/// Extra density of a speck.
const SPECK_DENSITY: f32 = 1.0;

fn base() -> FilmBase {
    FilmBase::try_new([0.8, 0.5, 0.3]).unwrap()
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inverso-engine-defects-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the scan with the two specks as an sRGB TIFF.
fn write_scan(path: &Path) {
    let (width, height) = SCAN;
    let negative = speckled_negative(
        width,
        height,
        &base(),
        &[SPECK, OTHER_SPECK],
        SPECK_RADIUS,
        SPECK_DENSITY,
    );
    let data = negative.rows().flatten().map(|&v| srgb_encode(v)).collect();
    let encoded = LinearImage::try_new(width, height, data).unwrap();
    inverso_io::export(&encoded, &ExportOptions::default(), None, path, &[]).unwrap();
}

/// A roll of the scan with the conversion values set, so it needs no
/// analysis, and the detection of `frame` set to `defects`.
fn roll(dir: &Path, defects: Option<DefectSettings>) -> Roll {
    let source = dir.join("speck.tif");
    if !source.is_file() {
        write_scan(&source);
    }
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, vec![Frame::new(1, source)]);
    roll.negative = Some(NegativeParams {
        film_base: base(),
        end_points: EndPoints::Rgb([DensityRange::new(0.2, 1.4); 3]),
        reference_exposure: None,
    });
    roll.frames[0].overrides.defects = defects;
    roll
}

fn spot((x, y): (f32, f32)) -> DustSpot {
    DustSpot {
        x: x / SCAN.0 as f32,
        y: y / SCAN.1 as f32,
        radius: 2.0 * SPECK_RADIUS / SCAN.0 as f32,
    }
}

/// Difference of the first channel at `center` from the mean of a ring
/// around it, in the rendered (converted) frame.
fn contrast(rendered: &Rendered, (x, y): (f32, f32)) -> f32 {
    let value = |dx: f32, dy: f32| {
        rendered
            .image
            .pixel((x + dx) as usize, (y + dy) as usize)
            .unwrap()[0]
    };
    let ring: f32 = [(-12.0, 0.0), (12.0, 0.0), (0.0, -12.0), (0.0, 12.0)]
        .iter()
        .map(|&(dx, dy)| value(dx, dy))
        .sum::<f32>()
        / 4.0;
    (value(0.0, 0.0) - ring).abs()
}

/// A speck that stays is much brighter than the grain in the positive.
const SPECK_CONTRAST: f32 = 0.2;

/// Renders the frame at `size` and returns the progress steps it sent.
fn render_at(engine: &Engine, roll: &Roll, size: RenderSize) -> (Rendered, Vec<Progress>) {
    let steps = Mutex::new(Vec::new());
    let rendered = engine
        .render(roll, 0, size, |progress| {
            steps.lock().unwrap().push(progress)
        })
        .unwrap();
    (rendered, steps.into_inner().unwrap())
}

fn render(engine: &Engine, roll: &Roll) -> Rendered {
    render_at(engine, roll, RenderSize::Full).0
}

#[test]
fn detection_repairs_the_speck_and_a_second_render_uses_the_cache() {
    let dir = test_dir("detect");
    let roll = roll(&dir, Some(DefectSettings::default()));
    let engine = Engine::new(EngineOptions::default());

    let (rendered, steps) = render_at(&engine, &roll, RenderSize::Full);

    let detection = |done| Progress {
        step: Step::Defects,
        done,
        total: 1,
    };
    assert_eq!(steps, [detection(0), detection(1)]);
    assert!(contrast(&rendered, SPECK) < SPECK_CONTRAST / 4.0);
    let spots = rendered
        .dust
        .as_ref()
        .unwrap()
        .detected(&inverso_project::ManualDust::default());
    assert!(!spots.is_empty());
    // The cache has the mask, so a preview does not detect again and gets
    // the same regions on the proxy.
    let (preview, steps) = render_at(&engine, &roll, RenderSize::LongSide(600));
    assert!(steps.is_empty());
    assert_eq!(
        preview
            .dust
            .unwrap()
            .detected(&inverso_project::ManualDust::default())
            .len(),
        spots.len()
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_the_shift_amount_of_the_fringe_removal_detects_again() {
    let dir = test_dir("fringes");
    let mut roll = roll(&dir, Some(DefectSettings::default()));
    let mut setting = FringeRemoval::new(ColorShift {
        red: 0.001,
        blue: -0.001,
    });
    roll.fringe_removal = Some(setting);
    let engine = Engine::new(EngineOptions::default());
    render(&engine, &roll);

    setting.fringe_amount = 0.5;
    roll.fringe_removal = Some(setting);
    let (_, steps) = render_at(&engine, &roll, RenderSize::Full);
    assert!(steps.is_empty(), "the strength keeps the mask: {steps:?}");

    setting.shift_amount = 0.5;
    roll.fringe_removal = Some(setting);
    let (_, steps) = render_at(&engine, &roll, RenderSize::Full);
    assert_eq!(steps.len(), 2, "the shift needs a new detection");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_removed_spot_keeps_the_detected_speck() {
    let dir = test_dir("removed");
    let mut roll = roll(&dir, Some(DefectSettings::default()));
    roll.frames[0]
        .overrides
        .manual_dust
        .removed
        .push(spot(SPECK));
    let engine = Engine::new(EngineOptions::default());

    let rendered = render(&engine, &roll);

    assert!(contrast(&rendered, SPECK) > SPECK_CONTRAST);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn without_detection_only_the_added_spots_are_repaired() {
    let dir = test_dir("off");
    let mut roll = roll(&dir, None);
    roll.frames[0]
        .overrides
        .manual_dust
        .added
        .push(spot(OTHER_SPECK));
    let engine = Engine::new(EngineOptions::default());

    let (rendered, steps) = render_at(&engine, &roll, RenderSize::Full);

    assert!(steps.is_empty());
    assert!(contrast(&rendered, SPECK) > SPECK_CONTRAST);
    assert!(contrast(&rendered, OTHER_SPECK) < SPECK_CONTRAST / 4.0);
    assert!(
        rendered
            .dust
            .unwrap()
            .detected(&inverso_project::ManualDust::default())
            .is_empty()
    );
    fs::remove_dir_all(dir).unwrap();
}
