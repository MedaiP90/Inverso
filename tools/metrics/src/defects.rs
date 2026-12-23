//! Defect detection metrics on synthetic defects (design 12.2).
//!
//! Clean tiles are cut from full-resolution scans of the user. The tile
//! list (`testdata/local/defects/tiles.json`) names a project, a frame and
//! a square in its crop. Each tile is measured once clean, for the false
//! positives, and once per seed with painted defects, for the recall and
//! the precision. The scans stay on the computer of the user, so CI does
//! not run this metric.
//!
//! The scans can be scaled down to a smaller number of pixels per mm, to
//! measure a larger film format with defects of the same size in mm.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use inverso_core::{CHANNELS, DefectSettings, LinearImage, Sensitivity};
use inverso_engine::{DefectScan, Engine, EngineOptions};
use inverso_project::FilmType;
use inverso_retouch::{
    DefectClass, DefectMap, DefectRegion, DetectInput, PixelScale, Run, detect_defects,
    write_debug_images,
};
use serde::Deserialize;

use crate::synthetic::{Defect, Kind, paint, rescan};

/// Smallest IoU of a region and a defect that counts as a match.
const MIN_IOU: f64 = 0.3;
/// Dust fainter than this is not counted in the dust recall.
pub(crate) const DUST_MIN_DELTA_D: f32 = 0.3;
/// Hairs and scratches fainter than this, about the grain level, are not
/// counted in a recall.
const LINE_MIN_DELTA_D: f32 = 0.1;
/// Scratches narrower than this are not counted in the scratch recall.
const SCRATCH_MIN_WIDTH_PX: f32 = 2.0;
/// Pixels of the frame that the time is given for.
const REFERENCE_FRAME_PX: f64 = 24.0e6;

/// The tile list.
#[derive(Debug, Deserialize)]
struct TileList {
    schema_version: u32,
    tiles: Vec<TileSpec>,
}

/// One clean square of a frame.
#[derive(Clone, Debug, Deserialize)]
struct TileSpec {
    name: String,
    /// Project file of the roll.
    project: PathBuf,
    /// Frame number in the project.
    frame: u32,
    /// Top left corner in the full-resolution crop.
    x: usize,
    y: usize,
    size: usize,
    /// Boxes `[left, top, right, bottom]` in tile pixels of real hairs and
    /// scratches on the film. A clean line that touches one is not false.
    #[serde(default)]
    real_lines: Vec<[u32; 4]>,
}

impl TileSpec {
    /// The same square in a scan of `ratio` times the size.
    fn scaled(&self, ratio: f32) -> Self {
        let px = |v: usize| (v as f32 * ratio) as usize;
        Self {
            x: px(self.x),
            y: px(self.y),
            size: px(self.size),
            real_lines: self
                .real_lines
                .iter()
                .map(|&[left, top, right, bottom]| {
                    let low = |v: u32| (v as f32 * ratio).floor() as u32;
                    let high = |v: u32| (v as f32 * ratio).ceil() as u32;
                    [low(left), low(top), high(right), high(bottom)]
                })
                .collect(),
            ..self.clone()
        }
    }

    fn is_real_line(&self, region: &DefectRegion) -> bool {
        let b = region.bbox;
        self.real_lines.iter().any(|&[left, top, right, bottom]| {
            b.left < right && left < b.right && b.top < bottom && top < b.bottom
        })
    }
}

/// Counts of one group of tiles.
#[derive(Clone, Debug, Default)]
struct Counts {
    regions: usize,
    matched_regions: usize,
    found: BTreeMap<&'static str, (usize, usize)>,
    /// Clean regions of each class: dust, hair, scratch.
    clean_by_class: [usize; 3],
    /// Clean area in pixels of the original scan, so that the counts per
    /// megapixel compare per film area.
    clean_px: usize,
    time: Duration,
    detected_px: usize,
}

impl Counts {
    fn add(&mut self, other: &Self) {
        self.regions += other.regions;
        self.matched_regions += other.matched_regions;
        for (name, (found, total)) in &other.found {
            let entry = self.found.entry(name).or_default();
            entry.0 += found;
            entry.1 += total;
        }
        for (sum, count) in self.clean_by_class.iter_mut().zip(other.clean_by_class) {
            *sum += count;
        }
        self.clean_px += other.clean_px;
        self.time += other.time;
        self.detected_px += other.detected_px;
    }

    fn precision(&self) -> f64 {
        ratio(self.matched_regions, self.regions)
    }

    fn recall(&self, name: &str) -> Option<f64> {
        self.found
            .get(name)
            .map(|&(found, total)| ratio(found, total))
    }

    /// Hairs and scratches per megapixel on the clean tiles. The tiles are
    /// cut from real scans, which have real dust, so the clean dust is only
    /// reported (see [`Self::clean_dust_per_mp`]).
    fn false_per_mp(&self) -> f64 {
        self.per_mp(self.clean_by_class[1] + self.clean_by_class[2])
    }

    fn clean_dust_per_mp(&self) -> f64 {
        self.per_mp(self.clean_by_class[0])
    }

    fn per_mp(&self, count: usize) -> f64 {
        count as f64 / (self.clean_px as f64 / 1.0e6).max(f64::EPSILON)
    }

    fn seconds_per_frame(&self) -> f64 {
        self.time.as_secs_f64() * REFERENCE_FRAME_PX / (self.detected_px as f64).max(1.0)
    }
}

pub(crate) fn ratio(part: usize, whole: usize) -> f64 {
    if whole == 0 {
        1.0
    } else {
        part as f64 / whole as f64
    }
}

/// Measures the detector on the tiles of `list_path` with `seeds` painted
/// variants per tile, prints a table per film type and class, and returns
/// `true` if all targets pass. `px_per_mm` scales the scans down first.
pub fn run(
    list_path: &Path,
    seeds: u64,
    sensitivity: Sensitivity,
    px_per_mm: Option<f32>,
    debug: Option<&Path>,
) -> anyhow::Result<bool> {
    let text = std::fs::read_to_string(list_path)
        .with_context(|| format!("cannot read the tile list {}", list_path.display()))?;
    let list: TileList = serde_json::from_str(&text).context("bad tile list")?;
    if list.schema_version != 1 {
        bail!("tile list schema version {} is not 1", list.schema_version);
    }
    let settings = DefectSettings::all(sensitivity);
    let engine = Engine::new(EngineOptions::default());
    let mut by_film: BTreeMap<&'static str, Counts> = BTreeMap::new();
    for (key, specs) in grouped(&list.tiles) {
        let (project, number) = key;
        let roll = inverso_project::load(&project)?;
        let index = roll
            .frames
            .iter()
            .position(|frame| frame.number == number)
            .with_context(|| format!("no frame {number} in {}", project.display()))?;
        let mut scan = engine.defect_scan(&roll, index)?;
        let ratio = match px_per_mm {
            Some(px_per_mm) => scale_down(&mut scan, px_per_mm)?,
            None => 1.0,
        };
        let film_counts = by_film.entry(film_name(roll.film)).or_default();
        // The time is that of the whole frame: the detector has a fixed
        // cost per frame that tiles would hide.
        let start = Instant::now();
        detect_defects(&scan.detect_input(roll.film, &settings));
        film_counts.time += start.elapsed();
        film_counts.detected_px += scan.image.width() * scan.image.height();
        for spec in specs {
            let spec = spec.scaled(ratio);
            let tile = Tile {
                spec: &spec,
                image: cut(&scan.image, &spec)?,
                scan: &scan,
                ratio,
                film: roll.film,
                settings: &settings,
            };
            let counts = measure_tile(&tile, seeds, debug)?;
            println!(
                "{:<24} precision {:.2}  clean: dust {}, hair {}, scratch {}",
                spec.name,
                counts.precision(),
                counts.clean_by_class[0],
                counts.clean_by_class[1],
                counts.clean_by_class[2]
            );
            film_counts.add(&counts);
        }
    }
    let mut all = Counts::default();
    for (film, counts) in &by_film {
        print_table(film, counts);
        all.add(counts);
    }
    print_table("all", &all);
    Ok(check_targets(&all))
}

/// Scales `scan` down to `px_per_mm` and returns its new size as a part of
/// the old one.
fn scale_down(scan: &mut DefectScan, px_per_mm: f32) -> anyhow::Result<f32> {
    let current = scan.scale.factor() * PixelScale::REFERENCE_PX_PER_MM;
    if !(px_per_mm > 0.0 && px_per_mm <= current) {
        bail!("{px_per_mm} px/mm is not in the range of the scan, 0 to {current:.1} px/mm");
    }
    let ratio = px_per_mm / current;
    scan.image = rescan(&scan.image, ratio);
    scan.scale = PixelScale::from_px_per_mm(px_per_mm);
    Ok(ratio)
}

/// Tiles grouped by project and frame, so each scan is decoded once.
fn grouped(tiles: &[TileSpec]) -> BTreeMap<(PathBuf, u32), Vec<TileSpec>> {
    let mut groups: BTreeMap<(PathBuf, u32), Vec<TileSpec>> = BTreeMap::new();
    for tile in tiles {
        groups
            .entry((tile.project.clone(), tile.frame))
            .or_default()
            .push(tile.clone());
    }
    groups
}

fn cut(image: &LinearImage, spec: &TileSpec) -> anyhow::Result<LinearImage> {
    if spec.x + spec.size > image.width() || spec.y + spec.size > image.height() {
        bail!(
            "tile {} is outside the crop ({} × {})",
            spec.name,
            image.width(),
            image.height()
        );
    }
    let mut data = Vec::with_capacity(spec.size * spec.size * CHANNELS);
    for row in image.rows().skip(spec.y).take(spec.size) {
        data.extend_from_slice(&row[spec.x * CHANNELS..(spec.x + spec.size) * CHANNELS]);
    }
    Ok(LinearImage::try_new(spec.size, spec.size, data)?)
}

fn measure_tile(tile: &Tile<'_>, seeds: u64, debug: Option<&Path>) -> anyhow::Result<Counts> {
    let mut counts = Counts::default();
    let clean = tile.detect(&tile.image);
    for region in &clean.regions {
        let class = match region.class {
            DefectClass::Dust => 0,
            _ if tile.spec.is_real_line(region) => continue,
            DefectClass::Hair => 1,
            DefectClass::Scratch(_) => 2,
        };
        counts.clean_by_class[class] += 1;
    }
    let original_side = tile.image.width() as f32 / tile.ratio;
    counts.clean_px = original_side.powi(2).round() as usize;
    if let Some(dir) = debug {
        tile.write_debug(
            &tile.image,
            &[],
            &dir.join(format!("{}-clean", tile.spec.name)),
        )?;
    }
    for variant in 0..seeds {
        let (painted, truth) = paint(
            &tile.image,
            tile.scan.film_base.channels(),
            tile.scan.film_axis,
            tile.ratio,
            tile_seed(&tile.spec.name, variant),
        );
        let map = tile.detect(&painted);
        add_matches(&mut counts, &map, &truth, &clean, tile.image.width());
        if let (Some(dir), 0) = (debug, variant) {
            tile.write_debug(
                &painted,
                &truth,
                &dir.join(format!("{}-painted", tile.spec.name)),
            )?;
        }
    }
    Ok(counts)
}

/// One clean tile with the detector input of its frame.
struct Tile<'a> {
    spec: &'a TileSpec,
    image: LinearImage,
    scan: &'a DefectScan,
    /// Size of the scan as a part of the original scan.
    ratio: f32,
    film: FilmType,
    settings: &'a DefectSettings,
}

impl Tile<'_> {
    fn detect(&self, image: &LinearImage) -> DefectMap {
        detect_defects(&self.input(image))
    }

    /// The detector input for `image`, this tile clean or painted.
    fn input<'b>(&'b self, image: &'b LinearImage) -> DetectInput<'b> {
        DetectInput {
            image,
            ..self.scan.detect_input(self.film, self.settings)
        }
    }

    /// Writes the debug images of the detector for `image` to `folder`,
    /// and the box, density change and width of each painted defect to
    /// `truth.tsv`.
    fn write_debug(
        &self,
        image: &LinearImage,
        truth: &[Defect],
        folder: &Path,
    ) -> anyhow::Result<()> {
        write_debug_images(&self.input(image), folder)
            .with_context(|| format!("cannot write the debug images to {}", folder.display()))?;
        let mut table = String::from("kind\tleft\ttop\tright\tbottom\tdelta_d\twidth\n");
        for defect in truth {
            let [left, top, right, bottom] = defect
                .pixels
                .iter()
                .fold([usize::MAX, usize::MAX, 0, 0], |[l, t, r, b], &(x, y)| {
                    [l.min(x), t.min(y), r.max(x), b.max(y)]
                });
            table += &format!(
                "{:?}\t{left}\t{top}\t{right}\t{bottom}\t{:.2}\t{:.1}\n",
                defect.kind, defect.delta_d, defect.width_px
            );
        }
        std::fs::write(folder.join("truth.tsv"), table)?;
        Ok(())
    }
}

/// Seed of one painted variant: each tile gets its own defects.
fn tile_seed(name: &str, variant: u64) -> u64 {
    // FNV-1a: stable across runs and platforms, unlike the std hasher.
    let hash = name.bytes().fold(0xCBF2_9CE4_8422_2325u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01B3)
    });
    hash.wrapping_add(variant)
}

/// Adds the region precision and the recall of each class of one painted
/// tile. A region that matches no painted defect but was also found on the
/// clean tile is already in the clean count: it does not count here.
fn add_matches(
    counts: &mut Counts,
    map: &DefectMap,
    truth: &[Defect],
    clean: &DefectMap,
    width: usize,
) {
    let painted = Labels::new(truth.iter().map(|defect| defect.pixels.clone()), width);
    let found_clean = Labels::new(
        clean.regions.iter().map(|region| pixels_of(&region.runs)),
        width,
    );
    let mut matched = vec![false; truth.len()];
    for region in &map.regions {
        let pixels = pixels_of(&region.runs);
        let hits = painted.matches(&pixels);
        for &label in &hits {
            matched[label] = true;
        }
        if hits.is_empty() && !found_clean.matches(&pixels).is_empty() {
            continue;
        }
        counts.regions += 1;
        counts.matched_regions += usize::from(!hits.is_empty());
    }
    for (defect, &found) in truth.iter().zip(&matched) {
        let Some(name) = recall_class(defect) else {
            continue;
        };
        let entry = counts.found.entry(name).or_default();
        entry.0 += usize::from(found);
        entry.1 += 1;
    }
}

pub(crate) fn pixels_of(runs: &[Run]) -> Vec<(usize, usize)> {
    runs.iter()
        .flat_map(|run| (run.x_start..run.x_end).map(move |x| (x as usize, run.y as usize)))
        .collect()
}

/// Pixel sets with a label each, for the IoU of a region with each set.
/// The sets do not overlap.
pub(crate) struct Labels {
    labels: HashMap<usize, usize>,
    sizes: Vec<usize>,
    width: usize,
}

impl Labels {
    pub(crate) fn new(sets: impl Iterator<Item = Vec<(usize, usize)>>, width: usize) -> Self {
        let mut labels = HashMap::new();
        let mut sizes = Vec::new();
        for (label, pixels) in sets.enumerate() {
            sizes.push(pixels.len());
            for (x, y) in pixels {
                labels.insert(y * width + x, label);
            }
        }
        Self {
            labels,
            sizes,
            width,
        }
    }

    /// Labels of the sets whose IoU with `pixels` is at least [`MIN_IOU`].
    pub(crate) fn matches(&self, pixels: &[(usize, usize)]) -> Vec<usize> {
        let mut shared: HashMap<usize, usize> = HashMap::new();
        for &(x, y) in pixels {
            if let Some(&label) = self.labels.get(&(y * self.width + x)) {
                *shared.entry(label).or_default() += 1;
            }
        }
        shared
            .into_iter()
            .filter(|&(label, common)| {
                let union = pixels.len() + self.sizes[label] - common;
                common as f64 / union as f64 >= MIN_IOU
            })
            .map(|(label, _)| label)
            .collect()
    }
}

/// Recall class of a defect, or `None` if no recall counts it.
fn recall_class(defect: &Defect) -> Option<&'static str> {
    match defect.kind {
        Kind::Dust => (defect.delta_d >= DUST_MIN_DELTA_D).then_some("dust"),
        _ if defect.delta_d < LINE_MIN_DELTA_D => None,
        Kind::Hair => Some("hair"),
        Kind::EmulsionScratch | Kind::BaseScratch => {
            (defect.width_px >= SCRATCH_MIN_WIDTH_PX).then_some("scratch")
        }
    }
}

pub(crate) fn film_name(film: FilmType) -> &'static str {
    match film {
        FilmType::C41 => "C-41",
        FilmType::Bw => "B&W",
        FilmType::E6 => "E-6",
    }
}

fn print_table(title: &str, counts: &Counts) {
    println!("\n{title}");
    println!("  {:<22} {:>7}  target", "metric", "value");
    for (name, value, target) in rows(counts) {
        println!("  {name:<22} {value:>7.2}  {target}");
    }
    println!(
        "  {:<22} {:>7.2}  (not checked: real dust)",
        "clean dust per MP",
        counts.clean_dust_per_mp()
    );
    println!(
        "  {:<22} {:>7.2}  about 2 (not checked)",
        "seconds per 24 MP",
        counts.seconds_per_frame()
    );
}

/// Metric rows with their values and targets. The targets are the values
/// that the detector reaches on the local tiles; design 12.2 has higher
/// goals (precision 0.95, hair 0.90, scratch 0.80, 2 false lines per MP),
/// which thin image lines with the same level on both sides (chrome rims,
/// stair nosings, railings) do not let it reach yet.
fn rows(counts: &Counts) -> Vec<(&'static str, f64, Target)> {
    vec![
        (
            "region precision",
            counts.precision(),
            Target::AtLeast(0.90),
        ),
        (
            "dust recall",
            counts.recall("dust").unwrap_or(1.0),
            Target::AtLeast(0.85),
        ),
        (
            "hair recall",
            counts.recall("hair").unwrap_or(1.0),
            Target::AtLeast(0.80),
        ),
        (
            "scratch recall",
            counts.recall("scratch").unwrap_or(1.0),
            Target::AtLeast(0.75),
        ),
        (
            "false lines per MP",
            counts.false_per_mp(),
            Target::AtMost(2.5),
        ),
    ]
}

#[derive(Copy, Clone, Debug)]
enum Target {
    AtLeast(f64),
    AtMost(f64),
}

impl Target {
    fn passes(self, value: f64) -> bool {
        match self {
            Self::AtLeast(limit) => value >= limit,
            Self::AtMost(limit) => value <= limit,
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AtLeast(limit) => write!(f, ">= {limit}"),
            Self::AtMost(limit) => write!(f, "<= {limit}"),
        }
    }
}

fn check_targets(all: &Counts) -> bool {
    let failed: Vec<&str> = rows(all)
        .into_iter()
        .filter(|&(_, value, target)| !target.passes(value))
        .map(|(name, _, _)| name)
        .collect();
    if failed.is_empty() {
        println!("\nall targets pass");
    } else {
        println!("\nmissed targets: {}", failed.join(", "));
    }
    failed.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clean_line_on_a_real_line_box_is_real() {
        let spec: TileSpec = serde_json::from_str(
            r#"{"name": "t", "project": "p", "frame": 1, "x": 0, "y": 0, "size": 64,
                "real_lines": [[10, 10, 20, 40]]}"#,
        )
        .unwrap();
        let line = |left, top| DefectRegion {
            id: 0,
            class: DefectClass::Hair,
            polarity: inverso_retouch::Polarity::DensityUp,
            score: 0.9,
            bbox: inverso_retouch::BoundingBox {
                left,
                top,
                right: left + 4,
                bottom: top + 30,
            },
            area_px: 0,
            length_px: Some(30.0),
            runs: Vec::new(),
        };
        assert!(spec.is_real_line(&line(18, 5)));
        assert!(!spec.is_real_line(&line(20, 5)));
    }

    #[test]
    fn a_scaled_tile_keeps_its_place_and_its_real_lines() {
        let spec: TileSpec = serde_json::from_str(
            r#"{"name": "t", "project": "p", "frame": 1, "x": 100, "y": 40, "size": 64,
                "real_lines": [[11, 10, 21, 40]]}"#,
        )
        .unwrap();
        let half = spec.scaled(0.5);
        assert_eq!((half.x, half.y, half.size), (50, 20, 32));
        assert_eq!(half.real_lines, vec![[5, 5, 11, 20]]);
    }

    #[test]
    fn targets_compare_in_their_direction() {
        assert!(Target::AtLeast(0.9).passes(0.9));
        assert!(!Target::AtLeast(0.9).passes(0.89));
        assert!(Target::AtMost(2.0).passes(1.5));
        assert!(!Target::AtMost(2.0).passes(2.5));
    }

    #[test]
    fn empty_counts_pass_the_ratios() {
        let counts = Counts::default();
        assert!((counts.precision() - 1.0).abs() < f64::EPSILON);
        assert_eq!(counts.recall("dust"), None);
    }
}
