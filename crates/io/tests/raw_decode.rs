//! Decode check with a real RAW file of the user.
//!
//! Run with: `INVERSO_TEST_RAW=/path/to/file.RAF cargo test -p inverso-io -- --ignored`

use std::path::PathBuf;

use inverso_core::Matrix3;
use inverso_io::decode_raw;

#[test]
#[ignore = "needs a RAW file in the INVERSO_TEST_RAW environment variable"]
fn decode_raw_gives_linear_unit_range_image() {
    let path = PathBuf::from(std::env::var("INVERSO_TEST_RAW").expect("INVERSO_TEST_RAW is set"));

    let decoded = decode_raw(&path).unwrap();
    let image = &decoded.image;

    assert!(
        image.width() > 1000 && image.height() > 1000,
        "image is only {}x{}",
        image.width(),
        image.height()
    );
    let (min, max) = image
        .rows()
        .flatten()
        .fold((f32::MAX, f32::MIN), |(min, max), &v| {
            (min.min(v), max.max(v))
        });
    assert!(min >= 0.0 && max <= 1.0, "values are in {min}..{max}");
    assert!(max > 0.0, "image is black");
    assert_ne!(decoded.camera_to_xyz, Matrix3::IDENTITY);
}
