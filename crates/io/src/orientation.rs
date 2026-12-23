//! Orientation of the picture from the EXIF data of a file.

/// How to show the decoded pixels upright, as the camera recorded it.
///
/// Give both values to `inverso_core::orient`: first the mirror, then the
/// turn. The default changes nothing.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct ExifOrientation {
    /// Horizontal mirror, before the turn.
    pub mirror: bool,
    /// Quarter turns clockwise, 0 to 3.
    pub quarter_turns: u8,
}

impl ExifOrientation {
    /// Reads the value of the EXIF tag (1 to 8). A missing or invalid value
    /// gives no change.
    pub(crate) fn from_tag(value: Option<u16>) -> Self {
        let (mirror, quarter_turns) = match value {
            Some(2) => (true, 0),
            Some(3) => (false, 2),
            Some(4) => (true, 2),
            Some(5) => (true, 3),
            Some(6) => (false, 1),
            Some(7) => (true, 1),
            Some(8) => (false, 3),
            _ => (false, 0),
        };
        Self {
            mirror,
            quarter_turns,
        }
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::{LinearImage, orient};

    use super::*;

    #[test]
    fn each_tag_value_puts_the_corners_in_the_correct_place() {
        // The stored picture is 3x2 with the corners 1 2 / 3 4. The EXIF standard says which side of the
        // picture the first row and the first column are. Corners: top left, top right, bottom left, bottom right.
        let cases = [
            (1, [1.0, 2.0, 3.0, 4.0]),
            (2, [2.0, 1.0, 4.0, 3.0]),
            (3, [4.0, 3.0, 2.0, 1.0]),
            (4, [3.0, 4.0, 1.0, 2.0]),
            (5, [1.0, 3.0, 2.0, 4.0]),
            (6, [3.0, 1.0, 4.0, 2.0]),
            (7, [4.0, 2.0, 3.0, 1.0]),
            (8, [2.0, 4.0, 1.0, 3.0]),
        ];
        for (tag, want) in cases {
            let data = [1.0, 0.0, 2.0, 3.0, 0.0, 4.0]
                .into_iter()
                .flat_map(|v| [v; 3])
                .collect();
            let stored = LinearImage::try_new(3, 2, data).unwrap();
            let orientation = ExifOrientation::from_tag(Some(tag));

            let shown = orient(stored, orientation.mirror, orientation.quarter_turns);

            let (right, bottom) = (shown.width() - 1, shown.height() - 1);
            let corners = [(0, 0), (right, 0), (0, bottom), (right, bottom)]
                .map(|(x, y)| shown.pixel(x, y).unwrap()[0]);
            assert_eq!(corners, want, "EXIF orientation {tag}");
        }
    }

    #[test]
    fn missing_or_invalid_tag_changes_nothing() {
        for value in [None, Some(0), Some(9), Some(u16::MAX)] {
            assert_eq!(ExifOrientation::from_tag(value), ExifOrientation::default());
        }
    }
}
