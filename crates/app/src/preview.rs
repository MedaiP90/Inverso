//! Conversion of a linear image to an 8-bit display preview.

use inverso_core::LinearImage;

/// An 8-bit RGBA image, ready for display.
#[derive(Debug)]
pub struct RgbaPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Makes a display image from linear values with a plain 2.2 gamma, such as
/// a negative in camera RGB. The size does not change.
// shortcut: plain gamma, no color conversion; good enough to see a negative or a proxy.
pub fn to_rgba_preview(image: &LinearImage) -> RgbaPreview {
    to_rgba(image, encode)
}

/// Makes a display image from encoded output values in 0.0–1.0, such as an
/// engine render: no gamma, only the scale to 8 bits. The size does not change.
pub fn encoded_to_rgba(image: &LinearImage) -> RgbaPreview {
    to_rgba(image, quantize)
}

/// Makes the 8-bit display color of one linear value, such as the film
/// base, the same way as [`to_rgba_preview`], so it looks as on the negative.
pub fn to_display_rgb(linear: [f32; 3]) -> [u8; 3] {
    linear.map(encode)
}

fn to_rgba(image: &LinearImage, encode: fn(f32) -> u8) -> RgbaPreview {
    let mut pixels = Vec::with_capacity(image.width() * image.height() * 4);
    for rgb in image.rows().flat_map(|row| row.as_chunks::<3>().0) {
        pixels.extend(rgb.iter().map(|&value| encode(value)));
        pixels.push(u8::MAX);
    }
    RgbaPreview {
        // Scan sizes are far below u32::MAX pixels per side.
        width: image.width() as u32,
        height: image.height() as u32,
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
    fn display_color_matches_the_preview_pixel() {
        let rgb = [0.5, 0.25, 2.0];
        let image = LinearImage::try_new(1, 1, rgb.to_vec()).unwrap();
        assert_eq!(to_display_rgb(rgb), to_rgba_preview(&image).pixels[..3]);
    }

    #[test]
    fn encoded_values_have_no_gamma() {
        let image = LinearImage::try_new(1, 1, vec![0.5, 1.5, -0.1]).unwrap();
        assert_eq!(encoded_to_rgba(&image).pixels, vec![128, 255, 0, 255]);
    }
}
