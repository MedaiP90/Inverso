//! Dust removal of one frame: the automatic mask, the manual corrections of
//! the user, and the fill of the masked pixels.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use inverso_core::{DustStrength, LinearImage, NormRect};
use inverso_project::{DustSpot, Frame, Roll};
use inverso_retouch::{Disc, DustMask, detect_dust, inpaint};

use crate::params::{effective_params, frame_dust_strength};
use crate::pipeline::Rendered;

/// Number of automatic masks that the cache keeps. A viewer moves between
/// a few frames, each at the preview and the full size.
const CACHE_SIZE: usize = 16;

/// The values that the automatic mask of a frame depends on.
#[derive(Clone, Debug, PartialEq)]
struct MaskKey {
    source: PathBuf,
    flat_field: Option<PathBuf>,
    crop: Option<(NormRect, f32)>,
    strength: DustStrength,
    width: usize,
    height: usize,
}

/// The last automatic dust masks, because the detection is slow and the
/// mask does not change with the manual corrections or the conversion.
#[derive(Debug, Default)]
pub(crate) struct DustCache {
    masks: Mutex<VecDeque<(MaskKey, Arc<DustMask>)>>,
}

impl DustCache {
    /// Repairs the dust of `rendered`, the cropped frame at its rendered
    /// size, before the conversion. The automatic mask (none if the
    /// strength of the frame is `Off`) loses the spots that the user
    /// removed and gets the spots that the user added. `scan_size` is the
    /// pixel size of the full scan.
    pub fn remove(
        &self,
        roll: &Roll,
        frame: &Frame,
        scan_size: (usize, usize),
        rendered: Rendered,
    ) -> Rendered {
        let strength = frame_dust_strength(roll, frame);
        let manual = &frame.overrides.manual_dust;
        if strength == DustStrength::Off && manual.added.is_empty() {
            return rendered;
        }
        let crop = effective_params(roll, frame).crop;
        let key = MaskKey {
            source: frame.source.clone(),
            flat_field: roll.flat_field.clone(),
            crop,
            strength,
            width: rendered.image.width(),
            height: rendered.image.height(),
        };
        let mask = self.mask(key, &rendered.image);
        let mapping = SpotMapping::new(scan_size, crop, &rendered);
        let discs = |spots: &[DustSpot]| spots.iter().map(|s| mapping.disc(s)).collect::<Vec<_>>();
        let runs = mask.corrected(&discs(&manual.removed), &discs(&manual.added));
        tracing::debug!(
            frame = frame.number,
            ?strength,
            spots = mask.spots.len(),
            "dust removal"
        );
        Rendered {
            image: inpaint(rendered.image, &runs),
            ..rendered
        }
    }

    /// The automatic mask of `key`, from the cache or found in `image`.
    fn mask(&self, key: MaskKey, image: &LinearImage) -> Arc<DustMask> {
        // A panic while the lock is held leaves a valid list, so a
        // poisoned lock is safe to use.
        let lock = || self.masks.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, mask)) = lock().iter().find(|(cached, _)| *cached == key) {
            return Arc::clone(mask);
        }
        // The detection runs without the lock, so other frames can render.
        let mask = Arc::new(detect_dust(image, key.strength));
        let mut masks = lock();
        if masks.len() == CACHE_SIZE {
            masks.pop_front();
        }
        masks.push_back((key, Arc::clone(&mask)));
        mask
    }
}

/// Maps the spots of the user, in normalized scan coordinates, to pixel
/// discs of a rendered frame: through the crop and its rotation, the turn
/// that makes the long side horizontal, and the downscale.
struct SpotMapping {
    scan_width: f32,
    scan_height: f32,
    crop: Option<(NormRect, f32)>,
    /// Pixel size of the crop at full resolution, before the turn.
    crop_width: f32,
    crop_height: f32,
    turned: bool,
    /// Rendered pixels per full-resolution pixel.
    scale: f32,
}

impl SpotMapping {
    fn new(scan_size: (usize, usize), crop: Option<(NormRect, f32)>, rendered: &Rendered) -> Self {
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
            turned: crop_height > crop_width,
            scale: rendered.image.width() as f32 / rendered.full_width as f32,
        }
    }

    fn disc(&self, spot: &DustSpot) -> Disc {
        let (x, y) = (spot.x * self.scan_width, spot.y * self.scan_height);
        let (x, y) = match self.crop {
            Some((rect, angle_deg)) => {
                let center_x = (rect.x + rect.width / 2.0) * self.scan_width;
                let center_y = (rect.y + rect.height / 2.0) * self.scan_height;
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
        // A quarter turn clockwise: the left column becomes the top row.
        let (x, y) = if self.turned {
            (self.crop_height - y, x)
        } else {
            (x, y)
        };
        Disc {
            x: x * self.scale,
            y: y * self.scale,
            radius: spot.radius * self.scan_width.max(self.scan_height) * self.scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::CHANNELS;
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
        }
    }

    fn roll(strength: DustStrength) -> Roll {
        let mut roll = Roll::new(
            FilmType::C41,
            FilmFormat::Mm35,
            vec![inverso_project::Frame::new(1, "1.raf")],
        );
        roll.dust_strength = strength;
        roll
    }

    fn speck_value(roll: &Roll) -> f32 {
        let result =
            DustCache::default().remove(roll, &roll.frames[0], (SIZE, SIZE), rendered(speckled()));
        result.image.pixel(40, 60).unwrap()[0]
    }

    #[test]
    fn the_automatic_mask_repairs_a_speck() {
        assert_eq!(speck_value(&roll(DustStrength::Off)), 0.2);
        assert!((speck_value(&roll(DustStrength::Medium)) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_removed_spot_wins_over_the_automatic_detection() {
        let mut roll = roll(DustStrength::Medium);
        roll.frames[0].overrides.manual_dust.removed.push(DustSpot {
            x: 40.5 / SIZE as f32,
            y: 60.5 / SIZE as f32,
            radius: 1.0 / SIZE as f32,
        });

        assert_eq!(speck_value(&roll), 0.2);
    }

    #[test]
    fn an_added_spot_repairs_with_the_removal_off() {
        let mut roll = roll(DustStrength::Off);
        roll.frames[0].overrides.manual_dust.added.push(DustSpot {
            x: 40.5 / SIZE as f32,
            y: 60.5 / SIZE as f32,
            radius: 3.0 / SIZE as f32,
        });

        assert!((speck_value(&roll) - 0.5).abs() < 1e-3);
    }

    #[test]
    fn spots_follow_the_crop_the_turn_and_the_downscale() {
        // A tall crop of the right half of a 200 × 100 scan, rendered at
        // half size: 50 × 100 crop pixels, turned to 100 × 50, shown 50 × 25.
        let crop = NormRect {
            x: 0.5,
            y: 0.0,
            width: 0.25,
            height: 1.0,
        };
        let image = LinearImage::try_new(50, 25, vec![0.0; 50 * 25 * CHANNELS]).unwrap();
        let rendered = Rendered {
            image,
            full_width: 100,
            full_height: 50,
        };
        let mapping = SpotMapping::new((200, 100), Some((crop, 0.0)), &rendered);

        // Top-left corner of the crop: after the turn, the top-right corner.
        let disc = mapping.disc(&DustSpot {
            x: 0.5,
            y: 0.0,
            radius: 0.01,
        });

        assert_eq!((disc.x, disc.y), (50.0, 0.0));
        assert_eq!(disc.radius, 0.01 * 200.0 * 0.5);
    }
}
