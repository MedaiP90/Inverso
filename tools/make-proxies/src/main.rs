//! Converts full-resolution scans into small proxies for the test dataset.
//!
//! Each input file becomes `frames/<n>.tif` (16-bit linear RGB, Deflate) and
//! `frames/<n>.json` (source file name and camera matrix). The files are
//! numbered in the sorted order of the input file names.

mod resize;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use clap::Parser;
use inverso_core::{LinearImage, Matrix3};
use inverso_testdata::{FrameInfo, SCHEMA_VERSION};
use rayon::prelude::*;
use tiff::encoder::colortype::RGB16;
use tiff::encoder::{Compression, DeflateLevel, Predictor, TiffEncoder};

use crate::resize::{proxy_size, resize_area};

/// Converts full-resolution scans (RAW or TIFF) into proxies for `testdata/rolls/`.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Folder with the scans of one roll. It must contain only scan files.
    input_dir: PathBuf,
    /// Roll folder to write, for example `testdata/rolls/c41-35mm-portra400-01`.
    output_roll_dir: PathBuf,
    /// Length of the long side of each proxy, in pixels.
    #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..))]
    long_side: u32,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt::init();
    let args = Args::parse();

    let inputs = list_inputs(&args.input_dir)?;
    ensure!(
        !inputs.is_empty(),
        "no input files in {}",
        args.input_dir.display()
    );

    let frames_dir = args.output_roll_dir.join("frames");
    ensure_no_frames(&frames_dir)?;
    std::fs::create_dir_all(&frames_dir)
        .with_context(|| format!("cannot create {}", frames_dir.display()))?;

    let digits = inputs.len().to_string().len().max(2);
    inputs
        .par_iter()
        .enumerate()
        .try_for_each(|(index, input)| {
            let name = format!("{:0digits$}", index + 1);
            make_proxy(input, &frames_dir, &name, args.long_side as usize)
                .with_context(|| format!("cannot make proxy {name} from {}", input.display()))
        })?;

    println!("Wrote {} proxies to {}", inputs.len(), frames_dir.display());
    Ok(())
}

/// Lists the files of the input folder, sorted by name. Hidden files are left out.
fn list_inputs(input_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut inputs = Vec::new();
    let entries = std::fs::read_dir(input_dir)
        .with_context(|| format!("cannot read {}", input_dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        let hidden = path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'));
        if path.is_file() && !hidden {
            inputs.push(path);
        }
    }
    inputs.sort();
    Ok(inputs)
}

/// Stops if the roll already has frames, so a second run cannot mix or overwrite proxies.
fn ensure_no_frames(frames_dir: &Path) -> anyhow::Result<()> {
    if let Ok(mut entries) = std::fs::read_dir(frames_dir) {
        ensure!(
            entries.next().is_none(),
            "{} is not empty; remove it first to make the proxies again",
            frames_dir.display()
        );
    }
    Ok(())
}

/// Decodes one scan and writes its proxy TIFF and sidecar.
fn make_proxy(input: &Path, frames_dir: &Path, name: &str, long_side: usize) -> anyhow::Result<()> {
    let decoded = inverso_engine::load_frame(input)?;
    let frame = decoded.camera_image;
    let (width, height) = proxy_size(frame.image.width(), frame.image.height(), long_side);
    // White balance multipliers push values above 1.0, and the 16-bit proxy clips there.
    // Scale down by the largest multiplier; the matrix gets the inverse scale.
    let headroom = decoded.white_balance.into_iter().fold(1.0, f32::max);
    let resized = resize_area(&frame.image, width, height);
    let scaled = resized
        .rows()
        .flatten()
        .map(|value| value / headroom)
        .collect();
    let proxy = LinearImage::try_new(width, height, scaled)?;

    write_tiff16(&frames_dir.join(format!("{name}.tif")), &proxy)?;
    let info = FrameInfo {
        schema_version: SCHEMA_VERSION,
        source_file: input
            .file_name()
            .map(|file| file.to_string_lossy().into_owned())
            .unwrap_or_default(),
        camera_to_xyz: (frame.camera_to_xyz * Matrix3::diagonal([headroom; 3])).0,
    };
    inverso_testdata::write_json(&frames_dir.join(format!("{name}.json")), &info)?;
    tracing::info!(%name, source = %input.display(), width, height, "wrote proxy");
    Ok(())
}

/// Writes a 16-bit linear RGB TIFF. Deflate with the horizontal predictor
/// keeps the data lossless and makes the file smaller.
///
/// Values are clipped to 0.0–1.0, the range of the decoders.
fn write_tiff16(path: &Path, image: &LinearImage) -> anyhow::Result<()> {
    let data: Vec<u16> = image
        .rows()
        .flatten()
        .map(|&value| (value.clamp(0.0, 1.0) * f32::from(u16::MAX)).round() as u16)
        .collect();
    let file = File::create(path).with_context(|| format!("cannot create {}", path.display()))?;
    TiffEncoder::new(BufWriter::new(file))?
        .with_compression(Compression::Deflate(DeflateLevel::Best))
        .with_predictor(Predictor::Horizontal)
        .write_image::<RGB16>(
            u32::try_from(image.width())?,
            u32::try_from(image.height())?,
            &data,
        )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_tiff_is_read_back_by_the_proxy_reader() {
        let values = vec![0.0, 0.25, 0.5, 0.75, 1.0, 2.0];
        let image = LinearImage::try_new(2, 1, values).unwrap();
        let path = std::env::temp_dir().join("inverso-make-proxies-test.tif");

        write_tiff16(&path, &image).unwrap();
        let decoded = inverso_testdata::read_proxy(&path);
        std::fs::remove_file(&path).unwrap();

        let decoded = decoded.unwrap();
        let expected = [[0.0, 0.25, 0.5], [0.75, 1.0, 1.0]];
        for (x, want) in expected.iter().enumerate() {
            let got = decoded.pixel(x, 0).unwrap();
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() < 1e-4, "pixel {x}: {got:?} != {want:?}");
            }
        }
    }
}
