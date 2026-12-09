//! Debug helper: decodes a RAW or TIFF file and writes an 8-bit PNG preview.
//!
//! Usage: `cargo run -p inverso-io --example preview -- <input> <output.png>`
//!
//! The preview uses a plain 2.2 gamma and no color conversion. It is only
//! for a visual check of the decoder.

use std::error::Error;
use std::path::PathBuf;

use image::RgbImage;
use inverso_io::{decode_raw, decode_tiff};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: preview <input> <output.png>".into());
    };

    let is_tiff = input
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("tif") || ext.eq_ignore_ascii_case("tiff"));
    let decoded = if is_tiff {
        decode_tiff(&input)?
    } else {
        decode_raw(&input)?
    };
    let image = decoded.image;

    let bytes: Vec<u8> = image
        .rows()
        .flatten()
        .map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8)
        .collect();
    let preview = RgbImage::from_raw(image.width() as u32, image.height() as u32, bytes)
        .ok_or("preview buffer has the wrong size")?;
    preview.save(&output)?;
    println!(
        "{}x{} -> {}",
        image.width(),
        image.height(),
        output.display()
    );
    Ok(())
}
