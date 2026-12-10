//! Oriented gradients of the blurred density proxy.
//!
//! The detection uses Scharr derivatives and not Canny or Hough, because the
//! sign of the gradient tells the rebate → image area transition from the
//! holder → rebate transition.

use crate::{Polarity, Side};

/// Scharr weights of the center row and of the two outer rows.
const SCHARR_CENTER: f32 = 10.0;
const SCHARR_OUTER: f32 = 3.0;
/// Sum of the weights over the two-pixel distance: it scales the result to
/// density per pixel.
const SCHARR_NORM: f32 = 2.0 * (SCHARR_CENTER + 2.0 * SCHARR_OUTER);

/// Scharr derivatives `Gx` and `Gy` of a row-major plane, in units per pixel.
#[derive(Clone, Debug)]
pub struct Gradients {
    width: usize,
    height: usize,
    gx: Vec<f32>,
    gy: Vec<f32>,
}

impl Gradients {
    /// Calculates the derivatives of `plane` (for example the blurred density).
    /// Edge pixels repeat outward.
    pub fn new(plane: &[f32], width: usize) -> Self {
        let height = plane.len() / width;
        let at = |x: isize, y: isize| {
            let x = x.clamp(0, width as isize - 1) as usize;
            let y = y.clamp(0, height as isize - 1) as usize;
            plane[y * width + x]
        };
        let mut gx = Vec::with_capacity(plane.len());
        let mut gy = Vec::with_capacity(plane.len());
        for y in 0..height as isize {
            for x in 0..width as isize {
                let column = |dx| {
                    SCHARR_OUTER * (at(x + dx, y - 1) + at(x + dx, y + 1))
                        + SCHARR_CENTER * at(x + dx, y)
                };
                let row = |dy| {
                    SCHARR_OUTER * (at(x - 1, y + dy) + at(x + 1, y + dy))
                        + SCHARR_CENTER * at(x, y + dy)
                };
                gx.push((column(1) - column(-1)) / SCHARR_NORM);
                gy.push((row(1) - row(-1)) / SCHARR_NORM);
            }
        }
        Self {
            width,
            height,
            gx,
            gy,
        }
    }

    /// Width in pixels.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Height in pixels.
    pub fn height(&self) -> usize {
        self.height
    }

    /// Derivative at (`x`, `y`) in the inward direction of `side`.
    pub fn inward(&self, side: Side, x: usize, y: usize) -> f32 {
        let index = y * self.width + x;
        match side {
            Side::Left => self.gx[index],
            Side::Right => -self.gx[index],
            Side::Top => self.gy[index],
            Side::Bottom => -self.gy[index],
        }
    }

    /// Strength of a rebate → image area edge at (`x`, `y`). It is positive
    /// when the gradient has the sign of a valid edge: density goes up inward
    /// on negatives (bright → dark) and down inward on slides (dark → bright).
    pub fn edge_strength(&self, side: Side, polarity: Polarity, x: usize, y: usize) -> f32 {
        let inward = self.inward(side, x, y);
        match polarity {
            Polarity::Negative => inward,
            Polarity::Slide => -inward,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plane whose value goes up by `slope` per pixel to the right.
    fn ramp(width: usize, height: usize, slope: f32) -> Vec<f32> {
        (0..width * height)
            .map(|i| (i % width) as f32 * slope)
            .collect()
    }

    #[test]
    fn scharr_gives_the_slope_of_a_ramp() {
        let gradients = Gradients::new(&ramp(8, 6, 0.1), 8);
        assert!((gradients.inward(Side::Left, 4, 3) - 0.1).abs() < 1e-6);
        assert!((gradients.inward(Side::Right, 4, 3) + 0.1).abs() < 1e-6);
        assert!(gradients.inward(Side::Top, 4, 3).abs() < 1e-6);
    }

    #[test]
    fn edge_sign_depends_on_the_polarity() {
        // Density goes up to the right: bright → dark inward from the left.
        let gradients = Gradients::new(&ramp(8, 6, 0.1), 8);
        assert!(gradients.edge_strength(Side::Left, Polarity::Negative, 4, 3) > 0.0);
        assert!(gradients.edge_strength(Side::Left, Polarity::Slide, 4, 3) < 0.0);
        assert!(gradients.edge_strength(Side::Right, Polarity::Slide, 4, 3) > 0.0);
    }

    #[test]
    fn vertical_ramp_sets_the_top_and_bottom_gradients() {
        let plane: Vec<f32> = (0..8 * 6).map(|i| (i / 8) as f32 * 0.2).collect();
        let gradients = Gradients::new(&plane, 8);
        assert!((gradients.inward(Side::Top, 3, 3) - 0.2).abs() < 1e-6);
        assert!((gradients.inward(Side::Bottom, 3, 3) + 0.2).abs() < 1e-6);
    }
}
