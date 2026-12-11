//! Decode checks with a real RAW file of the user.
//!
//! Run with: `INVERSO_TEST_RAW=/path/to/file.RAF cargo test -p inverso-io -- --ignored`

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use inverso_core::Matrix3;
use inverso_io::{DecodedFrame, SourceKind, decode};
use rawler::dng::DngPhotometricConversion;
use rawler::dng::convert::{ConvertParams, convert_raw_file};

fn test_raw() -> PathBuf {
    PathBuf::from(std::env::var("INVERSO_TEST_RAW").expect("INVERSO_TEST_RAW is set"))
}

/// Checks the size, the value range, the matrix, and the fixed daylight
/// white balance (green = 1, red and blue boost a camera that sees less
/// red and blue).
fn assert_plausible_frame(frame: &DecodedFrame) {
    let image = &frame.camera_image.image;
    assert!(
        image.width() > 1000 && image.height() > 1000,
        "image is only {}x{}",
        image.width(),
        image.height()
    );
    let [red, green, blue] = frame.white_balance;
    assert_eq!(green, 1.0);
    assert!(
        (1.0..4.0).contains(&red) && (1.0..4.0).contains(&blue),
        "multipliers are {:?}",
        frame.white_balance
    );
    let (min, max) = image
        .rows()
        .flatten()
        .fold((f32::MAX, f32::MIN), |(min, max), &v| {
            (min.min(v), max.max(v))
        });
    let max_multiplier = red.max(blue);
    assert!(
        min >= 0.0 && max <= max_multiplier + 1e-4,
        "values are in {min}..{max}"
    );
    assert!(max > 0.0, "image is black");
    assert_ne!(frame.camera_image.camera_to_xyz, Matrix3::IDENTITY);
}

#[test]
#[ignore = "needs a RAW file in the INVERSO_TEST_RAW environment variable"]
fn decode_raw_gives_linear_image_with_daylight_white_balance() {
    let frame = decode(&test_raw()).unwrap();
    println!("daylight multipliers: {:?}", frame.white_balance);

    assert_eq!(frame.kind, SourceKind::Raw);
    assert_plausible_frame(&frame);
    assert!(frame.source_info.make.is_some(), "{:?}", frame.source_info);
    assert!(
        frame.source_info.capture_date.is_some(),
        "{:?}",
        frame.source_info
    );
}

#[test]
#[ignore = "needs a RAW file in the INVERSO_TEST_RAW environment variable"]
fn decode_reads_mosaic_dng_like_the_raw_file() {
    // rawler cannot write a linear DNG (not implemented); a unit test covers linear DNG with synthetic data.
    let raw = decode(&test_raw()).unwrap();
    let path = std::env::temp_dir().join("inverso-test-mosaic.dng");
    write_mosaic_dng(&test_raw(), &path);

    let dng = decode(&path);
    std::fs::remove_file(&path).unwrap();
    let dng = dng.unwrap();

    assert_eq!(dng.kind, SourceKind::Dng);
    assert_plausible_frame(&dng);
    for (d, r) in dng.white_balance.iter().zip(raw.white_balance) {
        assert!(
            (d - r).abs() < 0.01,
            "DNG multipliers {:?} differ from {:?}",
            dng.white_balance,
            raw.white_balance
        );
    }
}

fn write_mosaic_dng(raw: &Path, dng: &Path) {
    let params = ConvertParams {
        photometric_conversion: DngPhotometricConversion::Original,
        preview: false,
        thumbnail: false,
        ..ConvertParams::default()
    };
    let mut out = BufWriter::new(File::create(dng).unwrap());
    convert_raw_file(raw, &mut out, &params).unwrap();
}
