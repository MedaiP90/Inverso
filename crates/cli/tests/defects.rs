//! Runs the defect detection of `inverso-cli` on a grainy synthetic scan
//! with one dark speck.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use inverso_core::color::srgb_encode;
use inverso_core::test_utils::speckled_negative;
use inverso_core::{FilmBase, LinearImage, OutputColorSpace};
use inverso_io::TiffOptions;

const SCAN: (usize, usize) = (1200, 800);
const SPECK: (f32, f32) = (300.5, 300.5);

fn cli() -> Command {
    cargo_bin_cmd!("inverso-cli")
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inverso-cli-defects-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes the scan as an sRGB TIFF to `dir/scans/speck.tif` and returns
/// the folder.
fn write_scan(dir: &Path) -> PathBuf {
    let scans = dir.join("scans");
    fs::create_dir_all(&scans).unwrap();
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    let negative = speckled_negative(SCAN.0, SCAN.1, &base, &[SPECK], 2.0, 1.0);
    let data = negative.rows().flatten().map(|&v| srgb_encode(v)).collect();
    inverso_io::export_tiff16(
        &LinearImage::try_new(SCAN.0, SCAN.1, data).unwrap(),
        OutputColorSpace::Srgb,
        &scans.join("speck.tif"),
        &[],
        TiffOptions::default(),
    )
    .unwrap();
    scans
}

/// Converts the scans without the frame detection (the full scan is the
/// frame) with the extra `args`, and returns the difference of the speck
/// from the mean of a ring around it in the exported file.
fn speck_contrast(dir: &Path, scans: &Path, out: &str, args: &[&str]) -> f32 {
    let out = dir.join(out);
    cli()
        .arg("convert")
        .arg(scans)
        .args(["--type", "c41", "--no-detect", "--out"])
        .arg(&out)
        .args(args)
        .assert()
        .code(0);
    let image = inverso_io::decode(&out.join("speck.tif"))
        .unwrap()
        .camera_image
        .image;
    let (x, y) = (SPECK.0 as usize, SPECK.1 as usize);
    let value = |x: usize, y: usize| image.pixel(x, y).unwrap()[0];
    let ring = (value(x - 12, y) + value(x + 12, y) + value(x, y - 12) + value(x, y + 12)) / 4.0;
    (value(x, y) - ring).abs()
}

#[test]
fn convert_with_defects_repairs_the_speck() {
    let dir = test_dir("convert");
    let scans = write_scan(&dir);

    let kept = speck_contrast(&dir, &scans, "kept", &[]);
    let repaired = speck_contrast(&dir, &scans, "repaired", &["--defects", "medium"]);

    assert!(kept > 0.1, "{kept}");
    assert!(repaired < kept / 10.0, "{repaired} {kept}");
}

#[test]
fn defects_writes_the_debug_images_of_each_frame() {
    let dir = test_dir("debug");
    let scans = write_scan(&dir);
    let project = dir.join("roll.inverso.toml");
    cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "c41", "--no-detect", "--out"])
        .arg(dir.join("out"))
        .arg("--save-project")
        .arg(&project)
        .assert()
        .code(0);
    let debug = dir.join("debug");

    let output = cli()
        .arg("defects")
        .arg(&project)
        .arg("--debug")
        .arg(&debug)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("01 speck.tif: dust 1,"), "{stdout}");
    for image in ["density.pgm", "credibility.ppm"] {
        assert!(debug.join("speck").join(image).is_file(), "{image}");
    }
}
