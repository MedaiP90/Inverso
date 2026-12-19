//! Dust removal of one frame: the manual corrections of the user and the
//! fill of the masked pixels.

use std::sync::Arc;

use inverso_core::NormRect;
use inverso_project::{AreaKind, DetectionArea, DustSpot, Frame, ManualDust, Roll};
use inverso_retouch::{DefectClass, DefectFlag, Disc, DustMask, MaskArea, Run, inpaint};

use crate::params::effective_params;
use crate::pipeline::Rendered;

/// Returns `true` if [`remove_dust`] can change pixels of `frame`: its
/// defect detection is on, or the user added spots. Without both, the mask
/// is empty, so the removed spots and the areas change nothing.
pub(crate) fn needs_dust_fill(frame: &Frame) -> bool {
    frame.overrides.defects.is_some() || !frame.overrides.manual_dust.added.is_empty()
}

/// Repairs the dust of `rendered`, the cropped frame at its rendered size,
/// before the conversion: the `detected` regions (the mask of the full
/// crop, or `None` if the detection is off) that the manual corrections
/// keep (see [`DustMask::is_kept`]), and the spots that the user added.
/// `scan_size` is the pixel size of the full scan. The result keeps the
/// spots for a viewer.
pub(crate) fn remove_dust(
    roll: &Roll,
    frame: &Frame,
    scan_size: (usize, usize),
    detected: Option<&DustMask>,
    rendered: Rendered,
) -> Rendered {
    let params = effective_params(roll, frame);
    let mapping = SpotMapping::new(
        scan_size,
        params.crop,
        params.mirror,
        params.orientation.quarter_turns(),
        &rendered,
    );
    let (width, height) = (rendered.image.width(), rendered.image.height());
    // Without detection, an empty mask: its size clips the added spots.
    let scale = width as f32 / rendered.full_width.max(1) as f32;
    let mask = Arc::new(detected.map_or_else(
        || DustMask::empty(width, height, scale),
        |mask| mask.scaled(width, height),
    ));
    let manual = &frame.overrides.manual_dust;
    let discs = |spots: &[DustSpot]| spots.iter().map(|s| mapping.disc(s)).collect::<Vec<_>>();
    let areas: Vec<MaskArea> = manual.areas.iter().map(|a| mapping.mask_area(a)).collect();
    let runs = mask.corrected(&discs(&manual.removed), &discs(&manual.added), &areas);
    tracing::debug!(
        frame = frame.number,
        detected = mask.spots.len(),
        added = manual.added.len(),
        removed = manual.removed.len(),
        "dust removal"
    );
    Rendered {
        image: inpaint(rendered.image, &runs),
        dust: Some(DustSpots { mapping, mask }),
        ..rendered
    }
}

/// The dust spots of a rendered frame, for the mask overlay and the brush
/// of a viewer. Positions and radii are in pixels of the frame at full
/// resolution, after the crop and the turn: the size that
/// [`Rendered::full_width`] and [`Rendered::full_height`] give.
#[derive(Clone, Debug, PartialEq)]
pub struct DustSpots {
    mapping: SpotMapping,
    mask: Arc<DustMask>,
}

impl DustSpots {
    /// The automatically detected regions, each with its pixels and a disc
    /// around it, and whether the `manual` corrections keep it.
    pub fn detected(&self, manual: &ManualDust) -> Vec<DetectedSpot> {
        let removed: Vec<Disc> = manual
            .removed
            .iter()
            .map(|s| self.mapping.disc(s))
            .collect();
        let areas: Vec<MaskArea> = manual
            .areas
            .iter()
            .map(|area| self.mapping.mask_area(area))
            .collect();
        self.mask
            .spots
            .iter()
            .map(|spot| {
                let bounds = &spot.bounding_box;
                let width = (bounds.right - bounds.left) as f32;
                let height = (bounds.bottom - bounds.top) as f32;
                let disc = Disc {
                    x: bounds.left as f32 + width / 2.0,
                    y: bounds.top as f32 + height / 2.0,
                    radius: width.hypot(height) / 2.0,
                };
                DetectedSpot {
                    disc: self.mapping.to_full(disc),
                    pixels: spot
                        .runs
                        .iter()
                        .map(|run| self.mapping.run_rect(run))
                        .collect(),
                    class: spot.class,
                    repaired: DustMask::is_kept(spot, &removed, &areas),
                }
            })
            .collect()
    }

    /// The same spots for a frame with `mirror` and `quarter_turns`. The
    /// turn is the last step, so the fill of the spots does not change.
    pub(crate) fn with_orientation(mut self, mirror: bool, quarter_turns: u8) -> Self {
        self.mapping.mirror = mirror;
        self.mapping.quarter_turns = quarter_turns % 4;
        self
    }

    /// Frame-level notes of the defect detection; empty if it is off.
    pub fn flags(&self) -> &[DefectFlag] {
        &self.mask.flags
    }

    /// The disc of a spot that the user marked.
    pub fn disc(&self, spot: &DustSpot) -> Disc {
        self.mapping.to_full(self.mapping.disc(spot))
    }

    /// The spot of the user for a disc at (`x`, `y`) with `radius`.
    pub fn spot_at(&self, x: f32, y: f32, radius: f32) -> DustSpot {
        self.mapping.spot(x, y, radius)
    }

    /// The area of `kind` for the rectangle from `from` to `to`, two
    /// opposite corners in pixels of the frame on screen.
    pub fn area_at(&self, kind: AreaKind, from: (f32, f32), to: (f32, f32)) -> DetectionArea {
        let corners = [
            (from.0, from.1),
            (to.0, from.1),
            (to.0, to.1),
            (from.0, to.1),
        ];
        DetectionArea {
            kind,
            corners: corners.map(|(x, y)| {
                let (x, y) = self.mapping.to_source(x, y);
                [x, y]
            }),
        }
    }

    /// The corners of `area` in pixels of the frame on screen.
    pub fn area_corners(&self, area: &DetectionArea) -> [(f32, f32); 4] {
        area.corners.map(|[x, y]| {
            let (x, y) = self.mapping.to_rendered(x, y);
            self.mapping
                .orient(x / self.mapping.scale, y / self.mapping.scale)
        })
    }
}

/// One automatically detected region of a rendered frame, in pixels of
/// the frame at full resolution on screen, as [`DustSpots`] gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectedSpot {
    /// The disc around the region.
    pub disc: Disc,
    /// The pixels of the region, as rectangles. A hair or a scratch is
    /// long and thin, so only these show its shape.
    pub pixels: Vec<PixelRect>,
    pub class: DefectClass,
    /// `false` if a removed spot of the user drops the region.
    pub repaired: bool,
}

/// Rectangle in pixel coordinates of the image.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PixelRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[cfg(any(test, feature = "test-utils"))]
impl DustSpots {
    /// The spots of a frame at full resolution without automatic
    /// detection, for the tests of a viewer.
    pub fn undetected(scan_size: (usize, usize), crop: Option<(NormRect, f32)>) -> Self {
        let pixel = inverso_core::LinearImage::try_new(1, 1, vec![0.0; inverso_core::CHANNELS])
            .expect("one pixel is a valid image");
        let rendered = Rendered {
            image: pixel,
            full_width: 1,
            full_height: 1,
            dust: None,
            gpu_notice: None,
        };
        Self {
            mapping: SpotMapping::new(scan_size, crop, false, 0, &rendered),
            mask: Arc::default(),
        }
    }
}

/// Maps the spots of the user, in normalized scan coordinates, to pixel
/// discs of a rendered frame: through the crop and its rotation, and the
/// downscale. The dust step comes before the mirror and the turn of the
/// frame, so only a viewer position goes through them too.
#[derive(Clone, Debug, PartialEq)]
struct SpotMapping {
    scan_width: f32,
    scan_height: f32,
    crop: Option<(NormRect, f32)>,
    /// Pixel size of the crop at full resolution, before the turn.
    crop_width: f32,
    crop_height: f32,
    /// Mirror and quarter turns clockwise of the frame for a viewer.
    mirror: bool,
    quarter_turns: u8,
    /// Rendered pixels per full-resolution pixel.
    scale: f32,
}

impl SpotMapping {
    fn new(
        scan_size: (usize, usize),
        crop: Option<(NormRect, f32)>,
        mirror: bool,
        quarter_turns: u8,
        rendered: &Rendered,
    ) -> Self {
        let (scan_width, scan_height) = (scan_size.0 as f32, scan_size.1 as f32);
        // The same size as the crop step gives.
        let (crop_width, crop_height) = crop.map_or((scan_width, scan_height), |(rect, _)| {
            (
                (rect.width * scan_width).round().max(1.0),
                (rect.height * scan_height).round().max(1.0),
            )
        });
        Self {
            scan_width,
            scan_height,
            crop,
            crop_width,
            crop_height,
            mirror,
            quarter_turns: quarter_turns % 4,
            scale: rendered.image.width() as f32 / rendered.full_width as f32,
        }
    }

    /// Center of the crop in scan pixels.
    fn crop_center(rect: NormRect, scan_width: f32, scan_height: f32) -> (f32, f32) {
        (
            (rect.x + rect.width / 2.0) * scan_width,
            (rect.y + rect.height / 2.0) * scan_height,
        )
    }

    /// The pixel disc of `spot` in the rendered frame, before the mirror
    /// and the turn.
    fn disc(&self, spot: &DustSpot) -> Disc {
        let (x, y) = self.to_rendered(spot.x, spot.y);
        Disc {
            x,
            y,
            radius: spot.radius * self.scan_width.max(self.scan_height) * self.scale,
        }
    }

    /// The area in pixels of the rendered frame, before the mirror and the
    /// turn.
    fn mask_area(&self, area: &DetectionArea) -> MaskArea {
        MaskArea {
            corners: area.corners.map(|[x, y]| self.to_rendered(x, y)),
            include: area.kind == AreaKind::Include,
        }
    }

    /// The point at (`x`, `y`) in normalized scan coordinates, in pixels of
    /// the rendered frame before the mirror and the turn.
    fn to_rendered(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x * self.scan_width, y * self.scan_height);
        let (x, y) = match self.crop {
            Some((rect, angle_deg)) => {
                let (center_x, center_y) =
                    Self::crop_center(rect, self.scan_width, self.scan_height);
                let (dx, dy) = (x - center_x, y - center_y);
                // The inverse of the rotation of the crop step.
                let (sin, cos) = angle_deg.to_radians().sin_cos();
                (
                    dx * cos + dy * sin + self.crop_width / 2.0,
                    -dx * sin + dy * cos + self.crop_height / 2.0,
                )
            }
            None => (x, y),
        };
        (x * self.scale, y * self.scale)
    }

    /// The opposite of [`Self::to_full`] and [`Self::disc`] for a disc in
    /// full-resolution pixels of the frame on screen: back through the turn,
    /// the mirror, and the rotation of the crop.
    fn spot(&self, x: f32, y: f32, radius: f32) -> DustSpot {
        let (x, y) = self.to_source(x, y);
        DustSpot {
            x,
            y,
            radius: radius / self.scan_width.max(self.scan_height),
        }
    }

    /// The point at (`x`, `y`) in full-resolution pixels of the frame on
    /// screen, in normalized scan coordinates.
    fn to_source(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = self.unorient(x, y);
        let (x, y) = match self.crop {
            Some((rect, angle_deg)) => {
                let (center_x, center_y) =
                    Self::crop_center(rect, self.scan_width, self.scan_height);
                let (u, v) = (x - self.crop_width / 2.0, y - self.crop_height / 2.0);
                let (sin, cos) = angle_deg.to_radians().sin_cos();
                (center_x + u * cos - v * sin, center_y + u * sin + v * cos)
            }
            None => (x, y),
        };
        (x / self.scan_width, y / self.scan_height)
    }

    /// A disc of the rendered frame in full-resolution pixels of the frame
    /// on screen, after the mirror and the turn.
    fn to_full(&self, disc: Disc) -> Disc {
        let (x, y) = self.orient(disc.x / self.scale, disc.y / self.scale);
        Disc {
            x,
            y,
            radius: disc.radius / self.scale,
        }
    }

    /// The pixels of a mask run of the rendered frame, in full-resolution
    /// pixels of the frame on screen.
    fn run_rect(&self, run: &Run) -> PixelRect {
        let (x0, y0) = self.orient(run.x_start as f32 / self.scale, run.y as f32 / self.scale);
        let (x1, y1) = self.orient(
            run.x_end as f32 / self.scale,
            (run.y + 1) as f32 / self.scale,
        );
        PixelRect {
            x: x0.min(x1),
            y: y0.min(y1),
            width: (x1 - x0).abs(),
            height: (y1 - y0).abs(),
        }
    }

    /// Moves a point of the crop at full resolution through the mirror,
    /// then the quarter turns clockwise.
    fn orient(&self, x: f32, y: f32) -> (f32, f32) {
        let (mut x, mut y) = (if self.mirror { self.crop_width - x } else { x }, y);
        let mut height = self.crop_height;
        let mut width = self.crop_width;
        for _ in 0..self.quarter_turns {
            // The left column becomes the top row.
            (x, y) = (height - y, x);
            (width, height) = (height, width);
        }
        (x, y)
    }

    /// The opposite of [`Self::orient`].
    fn unorient(&self, x: f32, y: f32) -> (f32, f32) {
        let (mut x, mut y) = (x, y);
        // Size of the image after each turn, from the last turn back.
        let (mut width, mut height) = if self.quarter_turns % 2 == 1 {
            (self.crop_height, self.crop_width)
        } else {
            (self.crop_width, self.crop_height)
        };
        for _ in 0..self.quarter_turns {
            (x, y) = (y, width - x);
            (width, height) = (height, width);
        }
        (if self.mirror { self.crop_width - x } else { x }, y)
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::{CHANNELS, LinearImage};
    use inverso_project::{FilmFormat, FilmType};

    use super::*;

    const SIZE: usize = 128;

    /// A gray scan with a dark speck of radius 2 px at (40, 60).
    fn speckled() -> LinearImage {
        let data = (0..SIZE * SIZE)
            .flat_map(|i| {
                let (x, y) = ((i % SIZE) as f32 + 0.5, (i / SIZE) as f32 + 0.5);
                let in_speck = (x - 40.5).powi(2) + (y - 60.5).powi(2) <= 4.0;
                [if in_speck { 0.2 } else { 0.5 }; CHANNELS]
            })
            .collect();
        LinearImage::try_new(SIZE, SIZE, data).unwrap()
    }

    fn rendered(image: LinearImage) -> Rendered {
        Rendered {
            full_width: image.width(),
            full_height: image.height(),
            image,
            dust: None,
            gpu_notice: None,
        }
    }

    fn roll() -> Roll {
        Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![inverso_project::Frame::new(1, "1.raf")],
        )
    }

    fn render(roll: &Roll) -> Rendered {
        remove_dust(
            roll,
            &roll.frames[0],
            (SIZE, SIZE),
            None,
            rendered(speckled()),
        )
    }

    fn speck_value(roll: &Roll) -> f32 {
        render(roll).image.pixel(40, 60).unwrap()[0]
    }

    fn speck_spot(radius_px: f32) -> DustSpot {
        DustSpot {
            x: 40.5 / SIZE as f32,
            y: 60.5 / SIZE as f32,
            radius: radius_px / SIZE as f32,
        }
    }

    #[test]
    fn without_added_spots_the_render_does_not_change() {
        let mut roll = roll();
        // A removed spot alone changes nothing either.
        roll.frames[0]
            .overrides
            .manual_dust
            .removed
            .push(speck_spot(3.0));

        let result = render(&roll);

        assert_eq!(result.image, speckled());
        assert!(
            result
                .dust
                .unwrap()
                .detected(&ManualDust::default())
                .is_empty()
        );
    }

    #[test]
    fn an_added_spot_is_repaired() {
        let mut roll = roll();
        roll.frames[0]
            .overrides
            .manual_dust
            .added
            .push(speck_spot(3.0));

        assert!((speck_value(&roll) - 0.5).abs() < 1e-3);
    }

    /// A tall crop of the right half of a 200 × 100 scan: 50 × 100 crop
    /// pixels, rendered at half size (25 × 50), with `quarter_turns`.
    fn tall_crop_mapping(mirror: bool, quarter_turns: u8) -> SpotMapping {
        let crop = NormRect {
            x: 0.5,
            y: 0.0,
            width: 0.25,
            height: 1.0,
        };
        let image = LinearImage::try_new(25, 50, vec![0.0; 25 * 50 * CHANNELS]).unwrap();
        let rendered = Rendered {
            image,
            full_width: 50,
            full_height: 100,
            dust: None,
            gpu_notice: None,
        };
        SpotMapping::new(
            (200, 100),
            Some((crop, 0.0)),
            mirror,
            quarter_turns,
            &rendered,
        )
    }

    #[test]
    fn spots_follow_the_crop_the_downscale_and_for_a_viewer_the_turn() {
        let top_left = DustSpot {
            x: 0.5,
            y: 0.0,
            radius: 0.01,
        };

        // The dust step comes before the turn: the same disc for all turns.
        for (mirror, quarter_turns) in [(false, 0), (false, 1), (true, 3)] {
            let disc = tall_crop_mapping(mirror, quarter_turns).disc(&top_left);
            assert_eq!((disc.x, disc.y), (0.0, 0.0));
            assert_eq!(disc.radius, 0.01 * 200.0 * 0.5);
        }
        // On screen, a quarter turn moves the top-left corner of the crop
        // to the top-right corner of the 100 × 50 frame.
        let mapping = tall_crop_mapping(false, 1);
        let shown = mapping.to_full(mapping.disc(&top_left));
        assert_eq!((shown.x, shown.y), (100.0, 0.0));
        // A mirror first moves it to the top-right corner of the crop, and
        // the quarter turn then to the bottom-right corner.
        let mapping = tall_crop_mapping(true, 1);
        let shown = mapping.to_full(mapping.disc(&top_left));
        assert_eq!((shown.x, shown.y), (100.0, 50.0));
    }

    #[test]
    fn a_mask_run_turns_with_the_frame() {
        // Two rendered pixels at the top left are 4 × 2 full pixels; a
        // quarter turn makes them a 2 × 4 column at the top right.
        let run = Run {
            y: 0,
            x_start: 0,
            x_end: 2,
        };
        let rect = tall_crop_mapping(false, 1).run_rect(&run);
        assert_eq!(
            rect,
            PixelRect {
                x: 98.0,
                y: 0.0,
                width: 2.0,
                height: 4.0
            }
        );
    }

    #[test]
    fn a_spot_from_the_brush_maps_back_to_the_same_disc() {
        // A tall crop of a 200 × 100 scan: 60 × 80 crop pixels, rendered
        // at half size.
        let crop = NormRect {
            x: 0.2,
            y: 0.1,
            width: 0.3,
            height: 0.8,
        };
        let image = LinearImage::try_new(30, 40, vec![0.0; 30 * 40 * CHANNELS]).unwrap();
        let rendered = Rendered {
            image,
            full_width: 60,
            full_height: 80,
            dust: None,
            gpu_notice: None,
        };
        for mirror in [false, true] {
            for quarter_turns in 0..4 {
                let mapping = SpotMapping::new(
                    (200, 100),
                    Some((crop, 2.5)),
                    mirror,
                    quarter_turns,
                    &rendered,
                );

                let disc = mapping.to_full(mapping.disc(&mapping.spot(30.0, 20.0, 4.0)));

                assert!(
                    (disc.x - 30.0).abs() < 1e-3,
                    "{mirror} {quarter_turns} {disc:?}"
                );
                assert!(
                    (disc.y - 20.0).abs() < 1e-3,
                    "{mirror} {quarter_turns} {disc:?}"
                );
                assert!((disc.radius - 4.0).abs() < 1e-3, "{disc:?}");
            }
        }
    }

    #[test]
    fn a_manual_spot_stays_on_its_scan_position_after_a_turn_and_a_mirror() {
        let mut roll = roll();
        let frame = &mut roll.frames[0];
        frame.overrides.manual_dust.added.push(speck_spot(3.0));
        frame.overrides.orientation = Some(inverso_project::Orientation::Cw90);
        frame.overrides.mirror = true;

        assert!((speck_value(&roll) - 0.5).abs() < 1e-3);
        // The brush on the frame on screen gives back the same spot.
        let spots = render(&roll).dust.unwrap();
        let added = roll.frames[0].overrides.manual_dust.added[0];
        let disc = spots.disc(&added);
        let back = spots.spot_at(disc.x, disc.y, disc.radius);
        assert!((back.x - added.x).abs() < 1e-5, "{back:?}");
        assert!((back.y - added.y).abs() < 1e-5, "{back:?}");
    }

    #[test]
    fn the_render_spots_mark_the_removed_ones() {
        use inverso_retouch::{BoundingBox, DustCandidate};

        let rendered = rendered(speckled());
        let mapping = SpotMapping::new((SIZE, SIZE), None, false, 0, &rendered);
        let spot = DustCandidate {
            id: 0,
            runs: vec![Run {
                y: 60,
                x_start: 39,
                x_end: 42,
            }],
            area: 3,
            bounding_box: BoundingBox {
                left: 39,
                top: 60,
                right: 42,
                bottom: 61,
            },
            class: DefectClass::Dust,
            score: 1.0,
        };
        let spots = DustSpots {
            mapping,
            mask: Arc::new(DustMask::new(SIZE, SIZE, vec![spot])),
        };

        let detected = spots.detected(&ManualDust::default());
        assert_eq!(detected.len(), 1);
        let DetectedSpot {
            disc,
            ref pixels,
            class,
            repaired,
        } = detected[0];
        assert!(repaired);
        assert_eq!(class, DefectClass::Dust);
        assert_eq!((disc.x, disc.y), (40.5, 60.5));
        assert_eq!(
            pixels,
            &[PixelRect {
                x: 39.0,
                y: 60.0,
                width: 3.0,
                height: 1.0
            }]
        );

        let removed = spots.spot_at(disc.x, disc.y, 1.0);
        let manual = ManualDust {
            removed: vec![removed],
            ..ManualDust::default()
        };
        assert!(!spots.detected(&manual)[0].repaired);

        // An exclude area over the region drops it; an include area
        // elsewhere drops it too.
        for (kind, from, to) in [
            (AreaKind::Exclude, (30.0, 50.0), (50.0, 70.0)),
            (AreaKind::Include, (0.0, 0.0), (20.0, 20.0)),
        ] {
            let manual = ManualDust {
                areas: vec![spots.area_at(kind, from, to)],
                ..ManualDust::default()
            };
            assert!(!spots.detected(&manual)[0].repaired, "{kind:?}");
        }
    }

    #[test]
    fn an_area_maps_back_to_the_same_corners_on_screen() {
        // A tall crop of a 200 × 100 scan with a rotation, rendered at half
        // size, as in the spot test.
        let crop = NormRect {
            x: 0.2,
            y: 0.1,
            width: 0.3,
            height: 0.8,
        };
        let image = LinearImage::try_new(30, 40, vec![0.0; 30 * 40 * CHANNELS]).unwrap();
        let rendered = Rendered {
            image,
            full_width: 60,
            full_height: 80,
            dust: None,
            gpu_notice: None,
        };
        for mirror in [false, true] {
            for quarter_turns in 0..4 {
                let spots = DustSpots {
                    mapping: SpotMapping::new(
                        (200, 100),
                        Some((crop, 2.5)),
                        mirror,
                        quarter_turns,
                        &rendered,
                    ),
                    mask: Arc::default(),
                };

                let area = spots.area_at(AreaKind::Include, (10.0, 12.0), (30.0, 25.0));
                let corners = spots.area_corners(&area);

                let wanted = [(10.0, 12.0), (30.0, 12.0), (30.0, 25.0), (10.0, 25.0)];
                for (corner, want) in corners.iter().zip(wanted) {
                    assert!(
                        (corner.0 - want.0).abs() < 1e-3 && (corner.1 - want.1).abs() < 1e-3,
                        "{mirror} {quarter_turns} {corners:?}"
                    );
                }
            }
        }
    }
}
