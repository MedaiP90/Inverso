use rayon::prelude::*;

/// Contiguous HxWx3 image buffer, row-major, channel-interleaved.
#[derive(Clone)]
pub struct ImageBuf {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

fn convert_pixel(px: &[f32], convert: impl Fn([f64; 3]) -> [f64; 3]) -> [f32; 3] {
    convert([px[0] as f64, px[1] as f64, px[2] as f64]).map(|value| value as f32)
}

impl ImageBuf {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            data: vec![0.0f32; (width as usize) * (height as usize) * 3],
        }
    }

    pub fn from_data(width: u32, height: u32, data: Vec<f32>) -> Self {
        assert_eq!(data.len(), (width as usize) * (height as usize) * 3);
        Self {
            width,
            height,
            data,
        }
    }

    pub fn pixel_count(&self) -> usize {
        (self.width as usize) * (self.height as usize)
    }

    #[inline]
    pub fn idx(&self, x: u32, y: u32, c: usize) -> usize {
        ((y as usize) * (self.width as usize) + (x as usize)) * 3 + c
    }

    #[inline]
    pub fn get(&self, x: u32, y: u32) -> [f32; 3] {
        let i = self.idx(x, y, 0);
        [self.data[i], self.data[i + 1], self.data[i + 2]]
    }

    #[inline]
    pub fn set(&mut self, x: u32, y: u32, rgb: [f32; 3]) {
        let i = self.idx(x, y, 0);
        self.data[i] = rgb[0];
        self.data[i + 1] = rgb[1];
        self.data[i + 2] = rgb[2];
    }

    pub fn pixels(&self) -> impl Iterator<Item = &[f32]> {
        let (pixels, _) = self.data.as_chunks::<3>();
        pixels.iter().map(|pixel| pixel.as_slice())
    }

    pub fn pixels_mut(&mut self) -> impl Iterator<Item = &mut [f32]> {
        let (pixels, _) = self.data.as_chunks_mut::<3>();
        pixels.iter_mut().map(|pixel| pixel.as_mut_slice())
    }

    pub fn par_pixels_mut(&mut self) -> rayon::slice::ChunksExactMut<'_, f32> {
        self.data.par_chunks_exact_mut(3)
    }

    /// A new image with `convert` applied to each pixel in f64.
    pub fn mapped_pixels(&self, convert: impl Fn([f64; 3]) -> [f64; 3] + Sync) -> ImageBuf {
        let mut mapped = ImageBuf::new(self.width, self.height);
        mapped
            .par_pixels_mut()
            .zip(self.data.par_chunks_exact(3))
            .for_each(|(out, px)| out.copy_from_slice(&convert_pixel(px, &convert)));
        mapped
    }

    /// Apply `convert` to each pixel in f64.
    pub fn map_pixels(&mut self, convert: impl Fn([f64; 3]) -> [f64; 3] + Sync) {
        self.par_pixels_mut()
            .for_each(|px| px.copy_from_slice(&convert_pixel(px, &convert)));
    }

    pub fn extract_channel(&self, c: usize) -> Vec<f32> {
        assert!(c < 3);
        self.data.iter().skip(c).step_by(3).copied().collect()
    }

    pub fn write_channel(&mut self, c: usize, chan: &[f32]) {
        assert!(c < 3);
        assert_eq!(chan.len(), self.pixel_count());
        for (i, &v) in chan.iter().enumerate() {
            self.data[i * 3 + c] = v;
        }
    }
}

impl std::fmt::Debug for ImageBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "ImageBuf({}x{}, {} pixels)",
            self.width,
            self.height,
            self.pixel_count()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_and_dimensions() {
        let img = ImageBuf::new(4, 3);
        assert_eq!(img.width, 4);
        assert_eq!(img.height, 3);
        assert_eq!(img.data.len(), 4 * 3 * 3);
        assert_eq!(img.pixel_count(), 12);
    }

    #[test]
    fn test_get_set_pixel() {
        let mut img = ImageBuf::new(2, 2);
        img.set(1, 0, [0.5, 0.6, 0.7]);
        let px = img.get(1, 0);
        assert_eq!(px, [0.5, 0.6, 0.7]);
    }

    #[test]
    fn test_pixels_iter() {
        let img = ImageBuf::from_data(2, 1, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let pixels: Vec<&[f32]> = img.pixels().collect();
        assert_eq!(pixels.len(), 2);
        assert_eq!(pixels[0], &[1.0, 2.0, 3.0]);
        assert_eq!(pixels[1], &[4.0, 5.0, 6.0]);
    }

    #[test]
    fn test_extract_write_channel() {
        let mut img = ImageBuf::from_data(2, 1, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let g = img.extract_channel(1);
        assert_eq!(g, vec![2.0, 5.0]);
        img.write_channel(1, &[10.0, 20.0]);
        assert_eq!(img.get(0, 0), [1.0, 10.0, 3.0]);
        assert_eq!(img.get(1, 0), [4.0, 20.0, 6.0]);
    }
}
