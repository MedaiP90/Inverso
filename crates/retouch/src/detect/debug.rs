//! Debug images of the detector (design 13), for the tuning of the weights.
//!
//! The images are binary PGM (gray) and PPM (color) files: almost every
//! image viewer opens them, and they need no image library.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;

use inverso_core::{DefectSettings, FilmBase, FilmType, LinearImage};

use super::background::FACTOR;
use super::density::PerPolarity;
use super::features::Features;
use super::noise::percentile_of;
use super::params::DetectParams;
use super::plane::Plane;
use super::{DefectClass, DefectMap, Detection, FilmAxis, Input};
use crate::components::{Component, Run};
use crate::mask::{grow, merged};

/// Reads one feature of a region.
type FeatureValue = fn(&Features) -> f32;

/// `z` that maps to white in the z-map images.
const WHITE_Z: f32 = 10.0;

/// Class colors of the credibility image.
const DUST_COLOR: [f32; 3] = [1.0, 0.75, 0.2];
const HAIR_COLOR: [f32; 3] = [0.2, 0.9, 1.0];
const SCRATCH_COLOR: [f32; 3] = [1.0, 0.3, 0.9];

/// Runs the detector like [`super::detect_defects`] and writes its debug
/// images to `folder` (made if missing):
///
/// - `density.pgm`, `background.pgm`: `D_w` and its median background, on
///   the same scale;
/// - `z_up.pgm`, `z_down.pgm`: the z-map of each polarity, 0 to 10;
/// - `spots_up.pgm`, `spots_down.pgm`, `lines_up.pgm`, `lines_down.pgm`:
///   the spot and line candidates;
/// - `feature_<name>.pgm`: each feature of each scored region;
/// - `credibility.ppm`: the credibility map, colored by class (dust amber,
///   hair cyan, scratch magenta);
/// - `regions.tsv`: the box, score and features of each scored region.
///
/// Nothing is written if every class is off.
pub fn write_debug_images(
    image: &LinearImage,
    film_base: &FilmBase,
    film_type: FilmType,
    film_axis: FilmAxis,
    scan_size: (usize, usize),
    settings: &DefectSettings,
    folder: &Path,
) -> io::Result<DefectMap> {
    let input = Input {
        film_type,
        film_axis,
        scan_size,
        settings,
    };
    let Some(detection) = Detection::run(image, film_base, &input, &DetectParams::default()) else {
        return Ok(DefectMap::new(
            image.width(),
            image.height(),
            Vec::new(),
            Vec::new(),
        ));
    };
    fs::create_dir_all(folder)?;
    let candidates = &detection.candidates;
    let (width, height) = (candidates.d_w.width(), candidates.d_w.height());

    let background = candidates
        .background
        .median()
        .upsample(FACTOR, width, height);
    let mut levels = candidates.d_w.data().to_vec();
    let low = percentile_of(&mut levels, 0.01).unwrap_or(0.0);
    let high = percentile_of(&mut levels, 0.99).unwrap_or(1.0);
    let range = (high - low).max(f32::EPSILON);
    let density_byte = |plane: &Plane| {
        plane
            .data()
            .iter()
            .map(|&d| to_byte((d - low) / range))
            .collect()
    };
    write_gray(
        &folder.join("density.pgm"),
        width,
        height,
        density_byte(&candidates.d_w),
    )?;
    write_gray(
        &folder.join("background.pgm"),
        width,
        height,
        density_byte(&background),
    )?;

    for (name, plane) in polarity_pair(&candidates.z_maps) {
        let bytes = plane.data().iter().map(|&z| to_byte(z / WHITE_Z)).collect();
        write_gray(&folder.join(format!("z_{name}.pgm")), width, height, bytes)?;
    }
    for (name, spots) in polarity_pair(&candidates.spots) {
        let mask = paint_runs(
            width,
            height,
            spots.iter().map(|spot| (&spot.runs[..], 1.0)),
        );
        write_gray(
            &folder.join(format!("spots_{name}.pgm")),
            width,
            height,
            mask,
        )?;
    }
    for (name, lines) in polarity_pair(&candidates.lines) {
        let components: Vec<&Component> = lines.iter().map(|line| &line.component).collect();
        let mask = paint_runs(width, height, components.iter().map(|c| (&c.runs[..], 1.0)));
        write_gray(
            &folder.join(format!("lines_{name}.pgm")),
            width,
            height,
            mask,
        )?;
    }

    let features: [(&str, FeatureValue); 10] = [
        ("contrast", |f| f.contrast),
        ("neutrality", |f| f.neutrality.unwrap_or(0.0)),
        ("isolation", |f| f.isolation),
        ("sharpness", |f| f.sharpness),
        ("texture", |f| f.texture),
        ("context", |f| f.context),
        ("shape", |f| f.shape),
        ("axis", |f| f.axis),
        ("length", |f| f.length),
        ("ridge", |f| f.ridge),
    ];
    for (name, value) in features {
        let regions = detection
            .scored
            .iter()
            .map(|scored| (&scored.region.runs[..], value(&scored.features)));
        let heat = paint_runs(width, height, regions);
        write_gray(
            &folder.join(format!("feature_{name}.pgm")),
            width,
            height,
            heat,
        )?;
    }

    write_region_table(&folder.join("regions.tsv"), &detection)?;
    let map = detection.into_map();
    write_credibility(&folder.join("credibility.ppm"), &map)?;
    Ok(map)
}

/// Writes one row per scored region: class, polarity, box, length, score
/// (empty if the gate failed) and each feature, for the tuning of weights.
fn write_region_table(path: &Path, detection: &Detection) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    writeln!(
        file,
        "class\tpolarity\tleft\ttop\tright\tbottom\tlength\tscore\tcontrast\tneutrality\tisolation\tsharpness\ttexture\tcontext\tshape\taxis\tlength_f\tridge"
    )?;
    for scored in &detection.scored {
        let (region, f) = (&scored.region, &scored.features);
        let b = region.bounding_box;
        let score = scored.score.map_or(String::new(), |s| format!("{s:.3}"));
        writeln!(
            file,
            "{:?}\t{:?}\t{}\t{}\t{}\t{}\t{:.0}\t{score}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:.3}",
            region.class,
            region.polarity,
            b.left,
            b.top,
            b.right,
            b.bottom,
            region.length_px.unwrap_or(0.0),
            f.contrast,
            f.neutrality.unwrap_or(-1.0),
            f.isolation,
            f.sharpness,
            f.texture,
            f.context,
            f.shape,
            f.axis,
            f.length,
            f.ridge,
        )?;
    }
    file.flush()
}

fn polarity_pair<T>(values: &PerPolarity<T>) -> [(&'static str, &T); 2] {
    [("up", &values.up), ("down", &values.down)]
}

fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A gray image with each run list painted with its value (0 to 1).
fn paint_runs<'a>(
    width: usize,
    height: usize,
    regions: impl Iterator<Item = (&'a [Run], f32)>,
) -> Vec<u8> {
    let mut bytes = vec![0; width * height];
    for (runs, value) in regions {
        for run in runs {
            let row = &mut bytes[run.y as usize * width..][..width];
            row[run.x_start as usize..run.x_end as usize].fill(to_byte(value));
        }
    }
    bytes
}

fn write_credibility(path: &Path, map: &DefectMap) -> io::Result<()> {
    let credibility = &map.credibility;
    let (width, height) = (credibility.width(), credibility.height());
    let mut color = vec![[0.0f32; 3]; width * height];
    for region in &map.regions {
        let tint = match region.class {
            DefectClass::Dust => DUST_COLOR,
            DefectClass::Hair => HAIR_COLOR,
            DefectClass::Scratch(_) => SCRATCH_COLOR,
        };
        let grown = region
            .runs
            .iter()
            .flat_map(|run| grow(run, region.class.edge_px(), width as u32, height as u32));
        for run in merged(grown.collect()) {
            let start = run.y as usize * width;
            color[start + run.x_start as usize..start + run.x_end as usize].fill(tint);
        }
    }
    let bytes: Vec<u8> = color
        .iter()
        .zip(credibility.data())
        .flat_map(|(tint, &value)| tint.map(|t| to_byte(t * value as f32 / 255.0)))
        .collect();
    write_netpbm(path, "P6", width, height, &bytes)
}

fn write_gray(path: &Path, width: usize, height: usize, bytes: Vec<u8>) -> io::Result<()> {
    write_netpbm(path, "P5", width, height, &bytes)
}

fn write_netpbm(
    path: &Path,
    magic: &str,
    width: usize,
    height: usize,
    bytes: &[u8],
) -> io::Result<()> {
    let mut file = BufWriter::new(File::create(path)?);
    write!(file, "{magic}\n{width} {height}\n255\n")?;
    file.write_all(bytes)?;
    file.flush()
}
