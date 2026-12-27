//! A part of a print, for a render with all effects of only this part.

use inverso_core::{CHANNELS, LinearImage};

use crate::backend::GpuNotice;

/// A part of a print with all effects.
#[derive(Clone, Debug)]
pub struct EffectsView {
    /// The part that the picture shows. It is larger than the part that the
    /// caller asked for: near an edge of the picture that is not an edge of the
    /// print, the wide effects are not complete.
    pub part: PrintPart,
    /// Encoded sRGB values. It has fewer pixels than the part if the caller
    /// asked for a smaller scale.
    pub picture: LinearImage,
    /// Why the GPU failed, if the CPU made the picture for this reason.
    pub gpu_notice: Option<GpuNotice>,
}

/// Border around a part on the film in mm. The widest effect is the blur of the
/// couplers, and it ends inside this border.
const BORDER_MM: f32 = 1.5;

/// A part of a print, in pixels of the print at full resolution as the user
/// sees it: after the crop, the mirror, and the turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintPart {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl PrintPart {
    /// The part has pixels, and all of them are on an image of this size.
    pub(crate) fn is_inside(self, (width, height): (usize, usize)) -> bool {
        self.width > 0
            && self.height > 0
            && self.x + self.width <= width
            && self.y + self.height <= height
    }

    /// The same part of the image before it was mirrored and then turned
    /// `quarter_turns` × 90° clockwise. That image has the size `width` ×
    /// `height`.
    pub(crate) fn before_orientation(
        self,
        (width, height): (usize, usize),
        (mirror, quarter_turns): (bool, u8),
    ) -> Self {
        let right = self.x + self.width;
        let bottom = self.y + self.height;
        let (x, y) = match quarter_turns % 4 {
            0 => (self.x, self.y),
            1 => (self.y, height - right),
            2 => (width - right, height - bottom),
            _ => (width - bottom, self.x),
        };
        let (part_width, part_height) = if quarter_turns % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        Self {
            x: if mirror { width - x - part_width } else { x },
            y,
            width: part_width,
            height: part_height,
        }
    }

    /// The part with the border that its effects need. The border ends at the
    /// edge of the image of size `width` × `height`.
    pub(crate) fn with_border(self, (width, height): (usize, usize), pixels_per_mm: f32) -> Self {
        let border = (BORDER_MM * pixels_per_mm).ceil() as usize;
        let x = self.x.saturating_sub(border);
        let y = self.y.saturating_sub(border);
        Self {
            x,
            y,
            width: (self.x + self.width + border).min(width) - x,
            height: (self.y + self.height + border).min(height) - y,
        }
    }

    pub(crate) fn long_side(self) -> usize {
        self.width.max(self.height)
    }

    /// Copies the pixels of the part from `image`, which contains it.
    pub(crate) fn cut(self, image: &LinearImage) -> LinearImage {
        let columns = self.x * CHANNELS..(self.x + self.width) * CHANNELS;
        let rows = image.rows().skip(self.y).take(self.height);
        let data = rows.flat_map(|row| &row[columns.clone()]).copied();
        LinearImage::try_new(self.width, self.height, data.collect())
            .expect("the part is inside the image and has pixels")
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::orient;
    use inverso_core::test_utils::gradient_positive;

    use super::*;

    const SIZE: (usize, usize) = (7, 5);

    #[test]
    fn a_part_before_the_orientation_has_the_same_pixels() {
        let image = gradient_positive(SIZE.0, SIZE.1);
        let part = PrintPart {
            x: 1,
            y: 2,
            width: 3,
            height: 2,
        };
        for mirror in [false, true] {
            for turns in 0..4 {
                let expected = part.cut(&orient(image.clone(), mirror, turns));

                let source = part.before_orientation(SIZE, (mirror, turns));

                let actual = orient(source.cut(&image), mirror, turns);
                assert_eq!(actual, expected, "mirror {mirror}, {turns} turns");
            }
        }
    }

    #[test]
    fn the_border_is_smaller_at_the_edge_of_the_photo() {
        let part = PrintPart {
            x: 10,
            y: 400,
            width: 100,
            height: 100,
        };

        let with_border = part.with_border((1000, 520), 100.0);

        let expected = PrintPart {
            x: 0,
            y: 250,
            width: 260,
            height: 270,
        };
        assert_eq!(with_border, expected);
    }

    #[test]
    fn an_empty_part_and_a_part_past_the_edge_are_not_inside() {
        let part = |x, width| PrintPart {
            x,
            y: 0,
            width,
            height: 5,
        };
        assert!(part(4, 3).is_inside(SIZE));
        assert!(!part(5, 3).is_inside(SIZE));
        assert!(!part(0, 0).is_inside(SIZE));
    }
}
