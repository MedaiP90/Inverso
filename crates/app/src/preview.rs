//! Conversion of a linear image to an 8-bit display preview.

use inverso_core::LinearImage;

/// Longest side of the preview in pixels.
const MAX_SIDE: usize = 2000;

/// An 8-bit RGBA image, ready for display.
#[derive(Debug)]
pub struct RgbaPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Makes a display preview: nearest-pixel downscale to at most `MAX_SIDE`
/// pixels and a plain 2.2 gamma.
// shortcut: nearest-pixel downscale and plain gamma, no color conversion; replace with the engine preview pipeline when it exists.
pub fn to_rgba_preview(image: &LinearImage) -> RgbaPreview {
    to_rgba(image, encode)
}

/// Makes a display image from encoded output values in 0.0–1.0, such as an
/// engine render: no gamma, only the scale to 8 bits. Images larger than
/// `MAX_SIDE` are downscaled as in [`to_rgba_preview`].
pub fn encoded_to_rgba(image: &LinearImage) -> RgbaPreview {
    to_rgba(image, quantize)
}

fn to_rgba(image: &LinearImage, encode: fn(f32) -> u8) -> RgbaPreview {
    let step = image.width().max(image.height()).div_ceil(MAX_SIDE);
    let width = image.width().div_ceil(step);
    let height = image.height().div_ceil(step);
    let mut pixels = Vec::with_capacity(width * height * 4);
    for row in image.rows().step_by(step) {
        for rgb in row.as_chunks::<3>().0.iter().step_by(step) {
            pixels.extend(rgb.iter().map(|&value| encode(value)));
            pixels.push(u8::MAX);
        }
    }
    RgbaPreview {
        // Sizes fit in u32: they are at most MAX_SIDE.
        width: width as u32,
        height: height as u32,
        pixels,
    }
}

fn encode(linear: f32) -> u8 {
    quantize(linear.clamp(0.0, 1.0).powf(1.0 / 2.2))
}

fn quantize(value: f32) -> u8 {
    // The value is clamped to 0–255 first, so the cast cannot truncate.
    (value.clamp(0.0, 1.0) * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_image_keeps_size_and_encodes_gamma() {
        let image = LinearImage::try_new(2, 1, vec![0.0, 1.0, 2.0, 0.5, -1.0, 0.25]).unwrap();
        let preview = to_rgba_preview(&image);
        assert_eq!((preview.width, preview.height), (2, 1));
        assert_eq!(preview.pixels, vec![0, 255, 255, 255, 186, 0, 136, 255]);
    }

    #[test]
    fn encoded_values_have_no_gamma() {
        let image = LinearImage::try_new(1, 1, vec![0.5, 1.5, -0.1]).unwrap();
        assert_eq!(encoded_to_rgba(&image).pixels, vec![128, 255, 0, 255]);
    }

    #[test]
    fn large_image_is_downscaled_to_max_side() {
        let image = LinearImage::try_new(4001, 10, vec![0.5; 4001 * 10 * 3]).unwrap();
        let preview = to_rgba_preview(&image);
        assert_eq!((preview.width, preview.height), (1334, 4));
        assert_eq!(preview.pixels.len(), 1334 * 4 * 4);
    }
}
