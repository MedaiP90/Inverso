//! Gated logistic score of a region (design 7.2, 7.3).
//!
//! The area and length limits of each class are already applied when the
//! region gets its first class, so the only gate here is the contrast.

use inverso_core::{FilmType, Sensitivity};

use super::features::Features;
use super::output::{DefectClass, ScratchKind};

/// Weight changes of the B&W films, where neutrality is not available: its
/// weight moves to the isolation and the edge sharpness, and the bias grows.
const BW_ISOLATION: f32 = 1.5;
const BW_SHARPNESS: f32 = 1.0;
const BW_BIAS: f32 = 0.5;
/// More edge sharpness weight for B&W dust and hairs. Without color, image
/// detail is the main false defect: sky seen through leaves makes bright
/// specks, and grass blades make thin lines. The lens blurs them
/// (sharpness about 0.3), but dust and hairs on the film are sharp (about
/// 0.6). The bias moves by the weight times [`BW_SHARP_EDGE`], so a region
/// with this sharpness keeps its score. Scratches keep the start weights:
/// a soft base scratch is a real defect.
const BW_SOFT_DETAIL_SHARPNESS: f32 = 6.0;
const BW_SHARP_EDGE: f32 = 0.5;
/// Bias added to dust in a star field cell.
const STAR_FIELD_BIAS: f32 = 1.5;
/// Score loss of dust that is a pattern member.
const PATTERN_WEIGHT: f32 = 3.0;
/// Share of the pattern loss that a fully neutral spot does not get. Dust
/// is neutral and colored fabric dots are not, but black-and-white dots are
/// also almost neutral, so a part of the loss stays.
const PATTERN_NEUTRAL_RELIEF: f32 = 0.5;

/// Weights, bias and contrast gate of one class.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Weights {
    contrast: f32,
    neutrality: f32,
    isolation: f32,
    sharpness: f32,
    shape: f32,
    axis: f32,
    length: f32,
    ridge: f32,
    /// Subtracted.
    texture: f32,
    /// Subtracted.
    context: f32,
    /// Subtracted.
    pattern: f32,
    /// Bias `b` at `Medium` sensitivity.
    bias: f32,
    /// Lowest contrast feature `f_z`.
    gate: f32,
}

/// Weight of the two-sidedness of hairs and scratches. The bias grows by
/// the share of a typical defect line, so a line that is a ridge over most
/// of its length keeps its score and an image edge loses.
const RIDGE: f32 = 3.0;
const RIDGE_BIAS: f32 = 0.9 * RIDGE;

// The biases and gates are start values: tune them with the synthetic test
// set (M6-07), together with the weights of design 7.3.
const DUST: Weights = Weights {
    contrast: 2.0,
    neutrality: 3.0,
    isolation: 2.0,
    sharpness: 1.0,
    shape: 1.0,
    axis: 0.0,
    length: 0.0,
    ridge: 0.0,
    texture: 2.0,
    context: 1.5,
    pattern: PATTERN_WEIGHT,
    bias: 4.0,
    gate: 0.5,
};

const HAIR: Weights = Weights {
    contrast: 1.5,
    neutrality: 2.5,
    isolation: 1.0,
    sharpness: 0.5,
    shape: 2.0,
    axis: 0.0,
    length: 2.0,
    ridge: RIDGE,
    texture: 1.5,
    context: 1.0,
    pattern: 0.0,
    bias: 4.2 + RIDGE_BIAS,
    gate: 0.4,
};

const SCRATCH: Weights = Weights {
    contrast: 1.5,
    neutrality: 1.0,
    isolation: 1.0,
    sharpness: 1.0,
    shape: 2.0,
    // Transport scratches run along the film; straight lines across it
    // are mostly image detail (grass, wires). The bias grows by the same
    // amount as this weight (from 1.5 and 3.0), so an aligned line keeps its
    // score and an off-axis line loses.
    axis: 4.5,
    length: 2.0,
    ridge: RIDGE,
    texture: 1.0,
    context: 0.5,
    pattern: 0.0,
    bias: 6.7 + RIDGE_BIAS,
    gate: 0.4,
};

/// Score rule of one class for one frame: the class weights after the film
/// type changes, and the bias after the sensitivity and the hard cases.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct ScoreRule {
    weights: Weights,
}

impl ScoreRule {
    pub(crate) fn new(
        class: DefectClass,
        film_type: FilmType,
        sensitivity: Sensitivity,
        star_field: bool,
    ) -> Self {
        let mut weights = match class {
            DefectClass::Dust => DUST,
            DefectClass::Hair => HAIR,
            DefectClass::Scratch(_) => SCRATCH,
        };
        // An emulsion scratch can remove one dye layer only: not neutral.
        if class == DefectClass::Scratch(ScratchKind::Emulsion) {
            weights.neutrality = 0.0;
        }
        if film_type.is_gray() {
            weights.neutrality = 0.0;
            weights.isolation += BW_ISOLATION;
            weights.sharpness += BW_SHARPNESS;
            weights.bias += BW_BIAS;
            if matches!(class, DefectClass::Dust | DefectClass::Hair) {
                weights.sharpness += BW_SOFT_DETAIL_SHARPNESS;
                weights.bias += BW_SOFT_DETAIL_SHARPNESS * BW_SHARP_EDGE;
            }
        }
        weights.bias += match sensitivity {
            Sensitivity::Low => 1.0,
            Sensitivity::Medium => 0.0,
            Sensitivity::High => -1.0,
        };
        if star_field && class == DefectClass::Dust {
            weights.bias += STAR_FIELD_BIAS;
        }
        Self { weights }
    }

    /// Score from 0 to 1, or `None` if the contrast gate fails.
    pub(crate) fn score(&self, features: &Features) -> Option<f32> {
        let w = &self.weights;
        if features.contrast < w.gate {
            return None;
        }
        let pattern_relief = 1.0 - PATTERN_NEUTRAL_RELIEF * features.neutrality.unwrap_or(0.0);
        let sum = w.contrast * features.contrast
            + w.neutrality * features.neutrality.unwrap_or(0.0)
            + w.isolation * features.isolation
            + w.sharpness * features.sharpness
            + w.shape * features.shape
            + w.axis * features.axis
            + w.length * features.length
            + w.ridge * features.ridge
            - w.texture * features.texture
            - w.context * features.context
            - w.pattern * features.pattern * pattern_relief
            - w.bias;
        Some(1.0 / (1.0 + (-sum).exp()))
    }

    /// Returns `true` if the region is rejected only because of its
    /// background texture: it would pass with no texture.
    pub(crate) fn fails_by_texture(&self, features: &Features, threshold: f32) -> bool {
        let without_texture = Features {
            texture: 0.0,
            ..*features
        };
        self.passes_only_as(&without_texture, features, threshold)
    }

    /// Returns `true` if the region is rejected only because it is a
    /// pattern member: it would pass outside a pattern.
    pub(crate) fn fails_by_pattern(&self, features: &Features, threshold: f32) -> bool {
        let without_pattern = Features {
            pattern: 0.0,
            ..*features
        };
        self.passes_only_as(&without_pattern, features, threshold)
    }

    /// Returns `true` if the region is rejected with its `features`, but
    /// passes with the `changed` ones.
    fn passes_only_as(&self, changed: &Features, features: &Features, threshold: f32) -> bool {
        let rejected = self.score(features).is_some_and(|score| score < threshold);
        rejected && self.score(changed).is_some_and(|score| score >= threshold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn features(contrast: f32, texture: f32) -> Features {
        Features {
            contrast,
            neutrality: Some(0.9),
            isolation: 0.8,
            sharpness: 0.7,
            texture,
            context: 0.0,
            pattern: 0.0,
            shape: 0.8,
            axis: 0.0,
            length: 0.0,
            ridge: 0.9,
        }
    }

    #[test]
    fn higher_sensitivity_gives_a_higher_score() {
        let rule = |sensitivity| {
            ScoreRule::new(DefectClass::Dust, FilmType::C41, sensitivity, false)
                .score(&features(0.6, 0.0))
                .unwrap()
        };
        assert!(rule(Sensitivity::Low) < rule(Sensitivity::Medium));
        assert!(rule(Sensitivity::Medium) < rule(Sensitivity::High));
    }

    #[test]
    fn soft_bw_detail_scores_low_but_sharp_bw_dust_passes() {
        let rule = ScoreRule::new(DefectClass::Dust, FilmType::Bw, Sensitivity::Medium, false);
        // The median features of the specks in tree tops on a B&W test frame.
        let speck = |sharpness| Features {
            sharpness,
            neutrality: None,
            isolation: 0.79,
            context: 0.13,
            shape: 0.73,
            ..features(0.94, 0.14)
        };
        assert!(rule.score(&speck(0.3)).unwrap() < 0.5);
        assert!(rule.score(&speck(0.6)).unwrap() > 0.5);
    }

    #[test]
    fn low_contrast_fails_the_gate() {
        let rule = ScoreRule::new(DefectClass::Dust, FilmType::C41, Sensitivity::High, false);
        assert_eq!(rule.score(&features(0.3, 0.0)), None);
    }

    #[test]
    fn star_field_lowers_only_dust() {
        let score = |class, star_field| {
            ScoreRule::new(class, FilmType::C41, Sensitivity::Medium, star_field)
                .score(&features(0.6, 0.0))
                .unwrap()
        };
        assert!(score(DefectClass::Dust, true) < score(DefectClass::Dust, false));
        assert_eq!(
            score(DefectClass::Hair, true),
            score(DefectClass::Hair, false)
        );
    }

    /// The weighted sum `s` of a region, from its score at `Medium`.
    fn weighted_sum(class: DefectClass, film_type: FilmType, features: &Features) -> f32 {
        let rule = ScoreRule::new(class, film_type, Sensitivity::Medium, false);
        let score = rule.score(features).unwrap();
        (score / (1.0 - score)).ln()
    }

    /// How much `s` falls when the region becomes a pattern member.
    fn pattern_loss(class: DefectClass, film_type: FilmType, neutrality: Option<f32>) -> f32 {
        let sum = |pattern| {
            let region = Features {
                neutrality,
                pattern,
                ..features(0.6, 0.0)
            };
            weighted_sum(class, film_type, &region)
        };
        sum(0.0) - sum(1.0)
    }

    #[track_caller]
    fn assert_close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 1e-3, "{actual} != {expected}");
    }

    #[test]
    fn colored_pattern_member_gets_the_full_loss() {
        let loss = pattern_loss(DefectClass::Dust, FilmType::C41, Some(0.0));
        assert_close(loss, 3.0);
    }

    #[test]
    fn neutral_pattern_member_gets_half_of_the_loss() {
        let loss = pattern_loss(DefectClass::Dust, FilmType::C41, Some(1.0));
        assert_close(loss, 1.5);
    }

    #[test]
    fn bw_pattern_member_gets_the_full_loss() {
        let loss = pattern_loss(DefectClass::Dust, FilmType::Bw, None);
        assert_close(loss, 3.0);
    }

    #[test]
    fn dust_outside_a_pattern_keeps_its_score() {
        // The sum of the other terms and the bias, without a pattern term.
        let sum = weighted_sum(DefectClass::Dust, FilmType::C41, &features(0.6, 0.0));
        assert_close(sum, 3.0);
    }

    #[test]
    fn pattern_does_not_change_lines() {
        for class in [DefectClass::Hair, DefectClass::Scratch(ScratchKind::Base)] {
            assert_eq!(pattern_loss(class, FilmType::C41, Some(0.0)), 0.0);
        }
    }

    #[test]
    fn texture_failure_needs_a_pass_without_texture() {
        let rule = ScoreRule::new(DefectClass::Dust, FilmType::C41, Sensitivity::Low, false);
        let with_neutrality = |texture| Features {
            neutrality: Some(0.3),
            ..features(0.8, texture)
        };
        assert!(!rule.fails_by_texture(&with_neutrality(0.0), 0.5));
        assert!(rule.fails_by_texture(&with_neutrality(1.0), 0.5));
    }

    #[test]
    fn pattern_failure_needs_a_pass_without_pattern() {
        let rule = ScoreRule::new(DefectClass::Dust, FilmType::C41, Sensitivity::Medium, false);
        let with_pattern = |contrast, pattern| Features {
            neutrality: Some(0.3),
            pattern,
            ..features(contrast, 0.0)
        };
        assert!(!rule.fails_by_pattern(&with_pattern(0.8, 0.0), 0.5));
        assert!(rule.fails_by_pattern(&with_pattern(0.8, 1.0), 0.5));
        // The contrast gate rejects this spot also without the pattern.
        assert!(!rule.fails_by_pattern(&with_pattern(0.3, 1.0), 0.5));
    }

    #[test]
    fn emulsion_scratch_and_bw_ignore_neutrality() {
        let mut colored = features(0.8, 0.0);
        colored.neutrality = Some(0.0);
        let mut neutral = colored;
        neutral.neutrality = Some(1.0);
        let emulsion = ScoreRule::new(
            DefectClass::Scratch(ScratchKind::Emulsion),
            FilmType::C41,
            Sensitivity::Medium,
            false,
        );
        assert_eq!(emulsion.score(&colored), emulsion.score(&neutral));
        let base = ScoreRule::new(
            DefectClass::Scratch(ScratchKind::Base),
            FilmType::C41,
            Sensitivity::Medium,
            false,
        );
        assert!(base.score(&colored) < base.score(&neutral));
        let bw = ScoreRule::new(DefectClass::Dust, FilmType::Bw, Sensitivity::Medium, false);
        assert_eq!(bw.score(&colored), bw.score(&neutral));
    }
}
