//! Dust mask of one frame.

use crate::components::Run;
use crate::dust::DustCandidate;

/// Pixels to repair in one frame, and the dust spots they come from.
///
/// Do not store this mask in the project file. The engine always computes
/// it again from the scan and the dust parameters, so a better detection
/// also improves old projects. The project stores only the manual
/// corrections of the user.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DustMask {
    pub width: usize,
    pub height: usize,
    /// Run-length mask of the pixels to repair, in row order, with no
    /// overlap. It is the spots grown by a small margin, because dust has
    /// soft edges.
    pub runs: Vec<Run>,
    /// The kept spots with only their own pixels, for the UI.
    pub spots: Vec<DustCandidate>,
}

impl DustMask {
    /// Makes the mask of `spots` in a `width` × `height` image, grown by a
    /// disc of `margin` pixels.
    pub(crate) fn new(width: usize, height: usize, spots: Vec<DustCandidate>, margin: u32) -> Self {
        let grown = spots
            .iter()
            .flat_map(|spot| &spot.runs)
            .flat_map(|run| grow(run, margin, width as u32, height as u32));
        Self {
            width,
            height,
            runs: merged(grown.collect()),
            spots,
        }
    }

    /// Number of pixels to repair.
    pub fn area(&self) -> usize {
        self.runs.iter().map(Run::len).sum()
    }
}

/// The runs that cover `run` grown by a disc of radius `margin`, clipped
/// to the image.
fn grow(run: &Run, margin: u32, width: u32, height: u32) -> impl Iterator<Item = Run> + '_ {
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
fn merged(mut runs: Vec<Run>) -> Vec<Run> {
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
    use crate::components::BoundingBox;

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
            contrast: 0.1,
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
            2,
        );
        // Rows 8..=12 with half widths 0, 1, 2, 1, 0.
        assert_eq!(mask.area(), 1 + 3 + 5 + 3 + 1);
        assert_eq!(mask.runs.len(), 5);
        assert!(mask.runs.is_sorted_by_key(|run| run.y));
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
        let mask = DustMask::new(5, 3, spots, 1);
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
                    x_end: 2
                },
                Run {
                    y: 1,
                    x_start: 3,
                    x_end: 5
                },
            ]
        );
    }
}
