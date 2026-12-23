//! Output of the detector: the credibility map, the regions and the flags.

use crate::components::{BoundingBox, Run};
use crate::mask::{DustCandidate, DustMask, grow};

use super::density::Polarity;

/// Width of the soft border of a dust region in the credibility map.
const DUST_EDGE_PX: u32 = 3;

/// Width of the soft border of a hair or a scratch. A line blends into the
/// image over a wider band than its detected pixels, and a repair that
/// leaves this band shows a faint ghost of the line.
const LINE_EDGE_PX: u32 = 4;

/// Defect class of a region.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq)]
pub enum DefectClass {
    Dust,
    Hair,
    Scratch(ScratchKind),
}

impl DefectClass {
    /// Width of the soft border of a region of this class, in detector
    /// pixels. The dust mask grows the regions by the same distance, so its
    /// pixels are exactly the pixels with a credibility above 0.
    pub fn edge_px(self) -> u32 {
        match self {
            Self::Dust => DUST_EDGE_PX,
            Self::Hair | Self::Scratch(_) => LINE_EDGE_PX,
        }
    }
}

/// Cause of a scratch.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq)]
pub enum ScratchKind {
    /// Dye removed: the scratch removes density and has a sharp edge.
    Emulsion,
    /// Light scatter on the film base: the scratch adds density.
    Base,
}

/// Frame-level note of the detector.
#[derive(Copy, Clone, Debug, Eq, Hash, PartialEq)]
pub enum DefectFlag {
    /// The dust score was lowered in one or more low-density areas with
    /// many small spots (stars).
    StarFieldSuspected,
    /// Many candidates were rejected because of the background texture.
    HighTextureFrame,
    /// One or more dust spots were rejected only because they repeat like
    /// a pattern (fabric, mesh).
    PatternSuspected,
}

/// One accepted defect.
#[derive(Clone, Debug, PartialEq)]
pub struct DefectRegion {
    pub id: u32,
    pub class: DefectClass,
    pub polarity: Polarity,
    /// Score from 0 to 1.
    pub score: f32,
    pub bbox: BoundingBox,
    pub area_px: u32,
    /// Skeleton length of a hair or a scratch.
    pub length_px: Option<f32>,
    /// Run-length mask of the pixels, sorted by row and column.
    pub runs: Vec<Run>,
}

/// Credibility of each pixel: 0..=255 maps to 0.0..=1.0. One byte per
/// pixel, because an `f32` map of a 24 MP frame takes 96 MB.
#[derive(Clone, Debug, PartialEq)]
pub struct CredibilityMap {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

impl CredibilityMap {
    fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![0; width * height],
        }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Row-major values.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn get(&self, x: usize, y: usize) -> u8 {
        self.data[y * self.width + x]
    }

    /// Paints `value` over `runs`, and keeps the higher value where it
    /// overlaps earlier paint.
    fn paint(&mut self, runs: impl Iterator<Item = Run>, value: u8) {
        for run in runs {
            let row = &mut self.data[run.y as usize * self.width..][..self.width];
            for pixel in &mut row[run.x_start as usize..run.x_end as usize] {
                *pixel = (*pixel).max(value);
            }
        }
    }

    /// Paints the score of a region over its pixels, blended down to 0
    /// over `edge` pixels outside it (design 6.8).
    fn paint_region(&mut self, runs: &[Run], score: f32, edge: u32) {
        let (width, height) = (self.width as u32, self.height as u32);
        for margin in (1..=edge).rev() {
            let weight = 1.0 - margin as f32 / (edge + 1) as f32;
            let grown = runs.iter().flat_map(|run| grow(run, margin, width, height));
            self.paint(grown, to_byte(score * weight));
        }
        self.paint(runs.iter().copied(), to_byte(score));
    }
}

/// Maps 0 to 1 to a byte, with clamping.
pub(crate) fn to_byte(value: f32) -> u8 {
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Result of the defect detection of one frame, in the pixels of the image
/// that the detector got.
#[derive(Clone, Debug, PartialEq)]
pub struct DefectMap {
    pub credibility: CredibilityMap,
    pub regions: Vec<DefectRegion>,
    pub flags: Vec<DefectFlag>,
}

impl DefectMap {
    /// Makes the map of `regions` in a `width` × `height` image.
    pub(crate) fn new(
        width: usize,
        height: usize,
        regions: Vec<DefectRegion>,
        flags: Vec<DefectFlag>,
    ) -> Self {
        let mut credibility = CredibilityMap::new(width, height);
        for region in &regions {
            credibility.paint_region(&region.runs, region.score, region.class.edge_px());
        }
        Self {
            credibility,
            regions,
            flags,
        }
    }

    /// The mask that the engine repairs: the pixels with a credibility above
    /// 0, and one spot for each region with its class and score.
    pub fn dust_mask(&self) -> DustMask {
        let spots = self
            .regions
            .iter()
            .enumerate()
            .map(|(id, region)| DustCandidate {
                id,
                runs: region.runs.clone(),
                area: region.area_px as usize,
                bounding_box: region.bbox,
                class: region.class,
                score: region.score,
            })
            .collect();
        let mut mask = DustMask::new(self.credibility.width, self.credibility.height, spots);
        mask.flags.clone_from(&self.flags);
        mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(left: u32, score: f32) -> DefectRegion {
        let runs: Vec<Run> = (10..14)
            .map(|y| Run {
                y,
                x_start: left,
                x_end: left + 4,
            })
            .collect();
        DefectRegion {
            id: 0,
            class: DefectClass::Dust,
            polarity: Polarity::DensityUp,
            score,
            bbox: BoundingBox::of_runs(&runs).unwrap(),
            area_px: 16,
            length_px: None,
            runs,
        }
    }

    #[test]
    fn score_is_painted_with_a_soft_border_and_overlap_keeps_the_maximum() {
        let map = DefectMap::new(40, 30, vec![region(10, 0.6), region(13, 1.0)], vec![]);
        let credibility = &map.credibility;
        assert_eq!(credibility.get(11, 11), to_byte(0.6));
        // The second region covers column 13 with a higher score.
        assert_eq!(credibility.get(13, 11), 255);
        assert_eq!(credibility.get(9, 11), to_byte(0.6 * 3.0 / 4.0));
        assert_eq!(credibility.get(8, 11), to_byte(0.6 * 2.0 / 4.0));
        assert_eq!(credibility.get(7, 11), to_byte(0.6 / 4.0));
        assert_eq!(credibility.get(6, 11), 0);
    }

    #[test]
    fn dust_mask_covers_the_pixels_with_credibility() {
        let flags = vec![DefectFlag::HighTextureFrame];
        let map = DefectMap::new(40, 30, vec![region(10, 0.6), region(25, 0.9)], flags);
        let mask = map.dust_mask();
        assert_eq!(mask.flags, map.flags);
        assert_eq!(mask.scaled(20, 15).flags, map.flags);
        let painted = map.credibility.data().iter().filter(|&&v| v > 0).count();
        assert_eq!(mask.area(), painted);
        assert_eq!(mask.spots.len(), 2);
        assert_eq!(mask.spots[1].score, 0.9);
        assert_eq!(mask.spots[1].class, DefectClass::Dust);
    }
}
