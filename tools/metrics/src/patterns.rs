//! Metrics of the rule for repeated spots on synthetic frames, with and
//! without the rule.

use inverso_core::{DefectSettings, FilmBase, Sensitivity};
use inverso_engine::FilmAxis;
use inverso_project::FilmType;
use inverso_retouch::{
    DefectClass, DefectMap, DetectInput, PixelScale, detect_defects,
    detect_defects_without_pattern_rule,
};

use crate::defects::{DUST_MIN_DELTA_D, Labels, film_name, pixels_of, ratio};
use crate::synthetic::{PatternCase, PatternFrame};

const CASES: [(&str, PatternCase, FilmType); 6] = [
    ("colored dots", PatternCase::ColoredDots, FilmType::C41),
    ("neutral dots", PatternCase::NeutralDots, FilmType::C41),
    ("gray dots", PatternCase::NeutralDots, FilmType::Bw),
    ("dense dust", PatternCase::DenseDust, FilmType::C41),
    ("dense dust", PatternCase::DenseDust, FilmType::Bw),
    ("mesh", PatternCase::Mesh, FilmType::Bw),
];

/// Accepted and painted spots of one case.
#[derive(Copy, Clone, Debug, Default)]
struct Accepted {
    pattern: usize,
    pattern_total: usize,
    dust: usize,
    dust_total: usize,
}

impl Accepted {
    /// Adds the painted spots of `frame` that match a dust region of `map`.
    fn add(&mut self, frame: &PatternFrame, map: &DefectMap) {
        let dust = frame.dust.iter().filter(|d| d.delta_d >= DUST_MIN_DELTA_D);
        let dust: Vec<_> = dust.map(|d| d.pixels.clone()).collect();
        self.pattern += matched(&frame.pattern, map);
        self.pattern_total += frame.pattern.len();
        self.dust += matched(&dust, map);
        self.dust_total += dust.len();
    }

    fn dust_recall(self) -> f64 {
        ratio(self.dust, self.dust_total)
    }
}

/// Number of the `spots` that match a dust region.
fn matched(spots: &[Vec<(usize, usize)>], map: &DefectMap) -> usize {
    let labels = Labels::new(spots.iter().cloned(), map.credibility.width());
    let mut found = vec![false; spots.len()];
    let dust = map.regions.iter().filter(|r| r.class == DefectClass::Dust);
    for label in dust.flat_map(|region| labels.matches(&pixels_of(&region.runs))) {
        found[label] = true;
    }
    found.into_iter().filter(|&found| found).count()
}

/// Prints the accepted pattern spots and the dust recall of each case over
/// `seeds` random frames, without and with the rule.
pub fn run(seeds: u64, sensitivity: Sensitivity) -> anyhow::Result<()> {
    let film_base = FilmBase::try_new(PatternFrame::FILM_BASE)?;
    let settings = DefectSettings::all(sensitivity);
    println!(
        "{:<20} {:>7} {:>9} {:>9}  {:>11} {:>11}",
        "case", "spots", "no rule", "rule", "dust, no rule", "dust, rule"
    );
    for (name, case, film) in CASES {
        let (mut without, mut with) = (Accepted::default(), Accepted::default());
        for seed in 0..seeds {
            let frame = PatternFrame::new(case, film, seed);
            let input = DetectInput {
                image: &frame.image,
                film_base: &film_base,
                film_type: film,
                film_axis: FilmAxis::Horizontal,
                scale: PixelScale::from_px_per_mm(PixelScale::REFERENCE_PX_PER_MM),
                settings: &settings,
            };
            without.add(&frame, &detect_defects_without_pattern_rule(&input));
            with.add(&frame, &detect_defects(&input));
        }
        println!(
            "{:<20} {:>7} {:>9} {:>9}  {:>11.3} {:>11.3}",
            format!("{name}, {}", film_name(film)),
            with.pattern_total,
            without.pattern,
            with.pattern,
            without.dust_recall(),
            with.dust_recall()
        );
    }
    Ok(())
}
