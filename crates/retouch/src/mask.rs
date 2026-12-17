//! Dust mask of one frame.

use crate::components::{BoundingBox, Run};
use crate::detect::{DefectClass, DefectFlag};

/// One group of connected pixels that looks like dust, a scratch, or a hair.
#[derive(Clone, Debug, PartialEq)]
pub struct DustCandidate {
    /// Index of the spot in the mask.
    pub id: usize,
    /// Run-length mask of the pixels, in row order.
    pub runs: Vec<Run>,
    /// Number of pixels.
    pub area: usize,
    pub bounding_box: BoundingBox,
    pub class: DefectClass,
    /// Detection score from 0 to 1.
    pub score: f32,
}

/// Pixels to repair in one frame, and the dust spots they come from.
///
/// The defect detector fills this mask with the spots it finds. A frame
/// without detection gets an empty mask, and only the spots that the user
/// adds are repaired.
///
/// Do not store this mask in the project file. The engine always computes
/// it again from the scan and the detection settings, so a better
/// detection also improves old projects. The project stores only the
/// manual corrections of the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DustMask {
    pub width: usize,
    pub height: usize,
    /// Run-length mask of the pixels to repair, in row order, with no
    /// overlap. It is the spots grown by the soft border of their class
    /// ([`DefectClass::edge_px`]), because defects have soft edges.
    pub runs: Vec<Run>,
    /// The kept spots with only their own pixels, for the UI.
    pub spots: Vec<DustCandidate>,
    /// Mask pixels for one detector pixel: it scales the growth of the
    /// spots in `runs`.
    scale: f32,
    /// Frame-level notes of the detector, for the UI.
    pub flags: Vec<DefectFlag>,
}

/// Circle in pixel coordinates of the image. Pixel (x, y) covers the area
/// from x to x + 1 and from y to y + 1.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Disc {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
}

/// Smallest disc radius: half the pixel diagonal, so a disc always holds
/// the pixel under its center, also in a small preview.
const MIN_DISC_RADIUS: f32 = std::f32::consts::FRAC_1_SQRT_2;

impl Disc {
    fn radius(&self) -> f32 {
        self.radius.max(MIN_DISC_RADIUS)
    }

    /// Returns `true` if the center of a pixel of `run` is in the disc.
    fn touches(&self, run: &Run) -> bool {
        let center_x = self
            .x
            .clamp(run.x_start as f32 + 0.5, run.x_end as f32 - 0.5);
        let (dx, dy) = (center_x - self.x, run.y as f32 + 0.5 - self.y);
        dx * dx + dy * dy <= self.radius() * self.radius()
    }

    /// The runs of the pixels with their center in the disc, clipped to a
    /// `width` × `height` image.
    fn runs(&self, width: u32, height: u32) -> impl Iterator<Item = Run> + '_ {
        let radius = self.radius();
        let first = (self.y - radius).floor().max(0.0) as u32;
        let last = ((self.y + radius).ceil().max(0.0) as u32).min(height);
        (first..last).filter_map(move |y| {
            let dy = y as f32 + 0.5 - self.y;
            let half = (radius * radius - dy * dy).sqrt();
            // NaN (the row misses the disc) gives an empty run below.
            let x_start = (self.x - half - 0.5).ceil().max(0.0) as u32;
            let x_end = (((self.x + half - 0.5).floor() + 1.0).max(0.0) as u32).min(width);
            (x_start < x_end).then_some(Run { y, x_start, x_end })
        })
    }
}

/// An area that the user drew to limit the automatic detection: a convex
/// four-sided shape (a rectangle, maybe turned) in pixel coordinates of the
/// image.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MaskArea {
    /// The corners in order around the shape.
    pub corners: [(f32, f32); 4],
    /// `true` for an area where the detection works, `false` for an area
    /// where it does not.
    pub include: bool,
}

impl MaskArea {
    /// Returns `true` if the point (`x`, `y`) is in the area: on the same
    /// side of all four edges.
    fn contains(&self, x: f32, y: f32) -> bool {
        let sides = (0..4).map(|i| {
            let (ax, ay) = self.corners[i];
            let (bx, by) = self.corners[(i + 1) % 4];
            (bx - ax) * (y - ay) - (by - ay) * (x - ax)
        });
        let (mut left, mut right) = (false, false);
        for side in sides {
            left |= side > 0.0;
            right |= side < 0.0;
        }
        !(left && right)
    }

    fn contains_any(areas: &[&Self], x: f32, y: f32) -> bool {
        areas.iter().any(|area| area.contains(x, y))
    }
}

impl DustMask {
    /// Makes the mask of `spots` in a `width` × `height` image at the
    /// resolution of the detector.
    pub fn new(width: usize, height: usize, spots: Vec<DustCandidate>) -> Self {
        Self::with_scale(width, height, spots, 1.0)
    }

    /// An empty mask of `width` × `height` pixels, with `scale` mask pixels
    /// for one pixel of the full-resolution frame. Only the spots that the
    /// user adds are repaired, grown by the same border as detected dust.
    pub fn empty(width: usize, height: usize, scale: f32) -> Self {
        Self::with_scale(width, height, Vec::new(), scale)
    }

    fn with_scale(width: usize, height: usize, spots: Vec<DustCandidate>, scale: f32) -> Self {
        let mut mask = Self {
            width,
            height,
            runs: Vec::new(),
            spots,
            scale,
            flags: Vec::new(),
        };
        mask.runs = merged(mask.grown(mask.spots.iter()).collect());
        mask
    }

    /// The pixels of `spots`, each grown by a disc of its soft border.
    fn grown<'a>(
        &self,
        spots: impl Iterator<Item = &'a DustCandidate>,
    ) -> impl Iterator<Item = Run> {
        let (width, height, scale) = (self.width as u32, self.height as u32, self.scale);
        spots.flat_map(move |spot| {
            let margin = (spot.class.edge_px() as f32 * scale).ceil() as u32;
            spot.runs
                .iter()
                .flat_map(move |run| grow(run, margin, width, height))
        })
    }

    /// Pixels to repair after the manual corrections of the user: only
    /// the spots that [`Self::is_kept`] keeps, and the pixels of the
    /// `added` discs. The runs are in row order, with no overlap.
    ///
    /// The added discs grow by the soft border of dust, like the detected
    /// spots: a mark drawn tight around a defect then leaves room for the
    /// blend of the fill into the image.
    pub fn corrected(&self, removed: &[Disc], added: &[Disc], areas: &[MaskArea]) -> Vec<Run> {
        let (width, height) = (self.width as u32, self.height as u32);
        let kept = self
            .spots
            .iter()
            .filter(|spot| Self::is_kept(spot, removed, areas));
        let grown = self.grown(kept);
        let border = DefectClass::Dust.edge_px() as f32 * self.scale;
        let painted: Vec<Run> = added
            .iter()
            .map(|disc| Disc {
                radius: disc.radius() + border,
                ..*disc
            })
            .flat_map(|disc| disc.runs(width, height).collect::<Vec<_>>())
            .collect();
        merged(grown.chain(painted).collect())
    }

    /// Returns `true` if the app repairs the detected `spot`: no `removed`
    /// disc touches it, and the `areas` keep it.
    pub fn is_kept(spot: &DustCandidate, removed: &[Disc], areas: &[MaskArea]) -> bool {
        !Self::is_removed(spot, removed) && Self::is_in_areas(spot, areas)
    }

    /// Returns `true` if the `areas` keep `spot`. A region is never cut:
    /// a spot that touches an include area counts in full (with no include
    /// area, the whole image counts), and an exclude area drops a spot only
    /// if it holds most of its pixels. So a hair that crosses an exclude
    /// area stays repaired.
    fn is_in_areas(spot: &DustCandidate, areas: &[MaskArea]) -> bool {
        let (includes, excludes): (Vec<&MaskArea>, Vec<&MaskArea>) =
            areas.iter().partition(|area| area.include);
        if !includes.is_empty()
            && !pixel_centers(spot).any(|(x, y)| MaskArea::contains_any(&includes, x, y))
        {
            return false;
        }
        if excludes.is_empty() {
            return true;
        }
        let excluded = pixel_centers(spot)
            .filter(|&(x, y)| MaskArea::contains_any(&excludes, x, y))
            .count();
        2 * excluded <= spot.area
    }

    /// Returns `true` if a `removed` disc touches `spot`: then the spot is
    /// image detail and stays as it is.
    pub fn is_removed(spot: &DustCandidate, removed: &[Disc]) -> bool {
        removed
            .iter()
            .any(|disc| spot.runs.iter().any(|run| disc.touches(run)))
    }

    /// Number of pixels to repair.
    pub fn area(&self) -> usize {
        self.runs.iter().map(Run::len).sum()
    }

    /// The same mask for a `width` × `height` copy of the image, for
    /// example a preview of a frame that was detected at full resolution.
    /// Each spot covers every pixel of the copy that a pixel of the spot
    /// touches, so a small spot keeps at least one pixel.
    pub fn scaled(&self, width: usize, height: usize) -> Self {
        if (width, height) == (self.width, self.height) {
            return self.clone();
        }
        let scale_x = width as f32 / self.width.max(1) as f32;
        let scale_y = height as f32 / self.height.max(1) as f32;
        let (width_px, height_px) = (width as u32, height as u32);
        let to_x = |x: u32| ((x as f32 * scale_x) as u32).min(width_px);
        let to_y = |y: u32| ((y as f32 * scale_y) as u32).min(height_px.saturating_sub(1));
        let end_x = |x: u32| ((x as f32 * scale_x).ceil() as u32).min(width_px);
        let end_y = |y: u32| ((y as f32 * scale_y).ceil() as u32).min(height_px);
        let spots = self
            .spots
            .iter()
            .map(|spot| {
                let runs = merged(
                    spot.runs
                        .iter()
                        .map(|run| {
                            let x_start = to_x(run.x_start).min(width_px.saturating_sub(1));
                            Run {
                                y: to_y(run.y),
                                x_start,
                                x_end: end_x(run.x_end).max(x_start + 1),
                            }
                        })
                        .collect(),
                );
                let bounds = spot.bounding_box;
                let (left, top) = (to_x(bounds.left), to_y(bounds.top));
                DustCandidate {
                    area: runs.iter().map(Run::len).sum(),
                    runs,
                    bounding_box: BoundingBox {
                        left,
                        top,
                        right: end_x(bounds.right).max(left + 1),
                        bottom: end_y(bounds.bottom).max(top + 1),
                    },
                    ..spot.clone()
                }
            })
            .collect();
        Self {
            flags: self.flags.clone(),
            ..Self::with_scale(width, height, spots, self.scale * scale_x.max(scale_y))
        }
    }
}

/// The centers of the pixels of `spot`.
fn pixel_centers(spot: &DustCandidate) -> impl Iterator<Item = (f32, f32)> + '_ {
    spot.runs
        .iter()
        .flat_map(|run| (run.x_start..run.x_end).map(move |x| (x as f32 + 0.5, run.y as f32 + 0.5)))
}

/// The runs that cover `run` grown by a disc of radius `margin`, clipped
/// to the image.
pub(crate) fn grow(
    run: &Run,
    margin: u32,
    width: u32,
    height: u32,
) -> impl Iterator<Item = Run> + '_ {
    let margin = margin as i64;
    (-margin..=margin).filter_map(move |dy| {
        let y = u32::try_from(run.y as i64 + dy)
            .ok()
            .filter(|&y| y < height)?;
        let half = ((margin * margin - dy * dy) as f64).sqrt() as u32;
        Some(Run {
            y,
            x_start: run.x_start.saturating_sub(half),
            x_end: (run.x_end + half).min(width),
        })
    })
}

/// Sorts the runs and joins the runs of a row that overlap or touch.
pub(crate) fn merged(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_unstable_by_key(|run| (run.y, run.x_start));
    let mut result: Vec<Run> = Vec::with_capacity(runs.len());
    for run in runs {
        match result.last_mut() {
            Some(last) if last.y == run.y && run.x_start <= last.x_end => {
                last.x_end = last.x_end.max(run.x_end);
            }
            _ => result.push(run),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spot(runs: Vec<Run>) -> DustCandidate {
        DustCandidate {
            id: 0,
            area: runs.iter().map(Run::len).sum(),
            runs,
            bounding_box: BoundingBox {
                left: 0,
                top: 0,
                right: 1,
                bottom: 1,
            },
            class: DefectClass::Dust,
            score: 1.0,
        }
    }

    #[test]
    fn one_pixel_grows_to_a_disc() {
        let mask = DustMask::new(
            20,
            20,
            vec![spot(vec![Run {
                y: 10,
                x_start: 10,
                x_end: 11,
            }])],
        );
        // Rows 7..=13 with half widths 0, 2, 2, 3, 2, 2, 0.
        assert_eq!(mask.area(), 1 + 5 + 5 + 7 + 5 + 5 + 1);
        assert_eq!(mask.runs.len(), 7);
        assert!(mask.runs.is_sorted_by_key(|run| run.y));
    }

    #[test]
    fn a_removed_disc_drops_the_whole_spot_and_an_added_disc_paints() {
        let one = |x| Run {
            y: 10,
            x_start: x,
            x_end: x + 2,
        };
        let mask = DustMask::new(40, 20, vec![spot(vec![one(5)]), spot(vec![one(30)])]);
        // The disc touches only one pixel of the first spot.
        let removed = Disc {
            x: 5.5,
            y: 10.5,
            radius: 0.5,
        };
        let added = Disc {
            x: 20.0,
            y: 5.0,
            radius: 2.0,
        };

        let runs = mask.corrected(&[removed], &[added], &[]);

        assert!(runs.iter().all(|run| run.x_end <= 4 || run.x_start >= 15));
        assert!(runs.iter().any(|run| run.x_start >= 29));
        let painted: usize = runs.iter().filter(|r| r.x_end <= 25).map(Run::len).sum();
        // The disc grows by the dust border of 3 px: pixel centers within
        // 5 px of (20, 5), 80 pixels.
        assert_eq!(painted, 80);
        assert_eq!(mask.corrected(&[], &[], &[]), mask.runs);
    }

    #[test]
    fn a_scaled_mask_keeps_small_spots_on_their_position() {
        // Two rows of a 4 px spot at (80..84, 40..42) in a 200 × 100 image.
        let runs = (40..42)
            .map(|y| Run {
                y,
                x_start: 80,
                x_end: 84,
            })
            .collect();
        let mut speck = spot(runs);
        speck.bounding_box = BoundingBox {
            left: 80,
            top: 40,
            right: 84,
            bottom: 42,
        };
        let mask = DustMask::new(200, 100, vec![speck]);

        let small = mask.scaled(20, 10);

        assert_eq!((small.width, small.height), (20, 10));
        assert_eq!(
            small.spots[0].runs,
            vec![Run {
                y: 4,
                x_start: 8,
                x_end: 9
            }]
        );
        let bounds = small.spots[0].bounding_box;
        assert_eq!(
            (bounds.left, bounds.top, bounds.right, bounds.bottom),
            (8, 4, 9, 5)
        );
        // The dust border of 3 px becomes 1 px: a disc of radius 1 around the pixel.
        assert_eq!(small.area(), 5);
        assert_eq!(mask.scaled(200, 100), mask);
    }

    #[test]
    fn overlapping_spots_merge_and_clip_to_the_image() {
        let spots = vec![
            spot(vec![Run {
                y: 0,
                x_start: 0,
                x_end: 2,
            }]),
            spot(vec![Run {
                y: 0,
                x_start: 3,
                x_end: 5,
            }]),
        ];
        let mask = DustMask::new(5, 4, spots);
        assert_eq!(
            mask.runs,
            vec![
                Run {
                    y: 0,
                    x_start: 0,
                    x_end: 5
                },
                Run {
                    y: 1,
                    x_start: 0,
                    x_end: 5
                },
                Run {
                    y: 2,
                    x_start: 0,
                    x_end: 5
                },
                Run {
                    y: 3,
                    x_start: 0,
                    x_end: 2
                },
                Run {
                    y: 3,
                    x_start: 3,
                    x_end: 5
                },
            ]
        );
    }

    #[test]
    fn a_line_grows_more_than_dust() {
        let pixel = || {
            vec![Run {
                y: 20,
                x_start: 20,
                x_end: 21,
            }]
        };
        let hair = DustCandidate {
            class: DefectClass::Hair,
            ..spot(pixel())
        };
        let mask = DustMask::new(40, 40, vec![spot(pixel()), hair]);
        let rows = |runs: &[Run]| runs.iter().map(|run| run.y).collect::<Vec<_>>();
        // The hair border of 4 px covers the dust border of 3 px.
        assert_eq!(rows(&mask.runs), (16..=24).collect::<Vec<_>>());
        let scaled = mask.scaled(20, 20);
        assert_eq!(rows(&scaled.runs), (8..=12).collect::<Vec<_>>());
    }

    /// An area from (`left`, `top`) to (`right`, `bottom`).
    fn area(left: f32, top: f32, right: f32, bottom: f32, include: bool) -> MaskArea {
        MaskArea {
            corners: [(left, top), (right, top), (right, bottom), (left, bottom)],
            include,
        }
    }

    #[test]
    fn areas_keep_whole_regions() {
        // A line of 20 px on row 5, from x = 0 to 20.
        let line = spot(vec![Run {
            y: 5,
            x_start: 0,
            x_end: 20,
        }]);
        let kept = |areas: &[MaskArea]| DustMask::is_kept(&line, &[], areas);

        assert!(kept(&[]));
        // Touching an include area keeps all of it.
        assert!(kept(&[area(18.0, 0.0, 30.0, 10.0, true)]));
        assert!(!kept(&[area(25.0, 0.0, 30.0, 10.0, true)]));
        // An exclude area drops it only if it holds most of the pixels.
        assert!(kept(&[area(0.0, 0.0, 8.0, 10.0, false)]));
        assert!(!kept(&[area(0.0, 0.0, 12.0, 10.0, false)]));
        // Exclude wins over include.
        let both = [
            area(0.0, 0.0, 30.0, 10.0, true),
            area(0.0, 0.0, 12.0, 10.0, false),
        ];
        assert!(!kept(&both));
    }

    #[test]
    fn a_turned_area_holds_the_points_inside_its_edges() {
        // A square turned by 45° around (10, 10), in clockwise order.
        let diamond = MaskArea {
            corners: [(10.0, 0.0), (20.0, 10.0), (10.0, 20.0), (0.0, 10.0)],
            include: true,
        };
        assert!(diamond.contains(10.0, 10.0));
        assert!(diamond.contains(14.0, 10.0));
        assert!(!diamond.contains(2.0, 2.0));
        // The same square in the other order.
        let mut reversed = diamond;
        reversed.corners.reverse();
        assert!(reversed.contains(14.0, 10.0));
        assert!(!reversed.contains(18.0, 18.0));
    }
}
