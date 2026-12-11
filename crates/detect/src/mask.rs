//! Binary pixel mask with morphology and connected components.

use std::collections::VecDeque;

/// Binary mask of a proxy, row-major. `true` marks a pixel.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    width: usize,
    height: usize,
    data: Vec<bool>,
}

/// Morphological operation of a square window.
#[derive(Clone, Copy)]
enum Operation {
    Dilate,
    Erode,
}

impl Operation {
    /// Result for a window of `size` pixels with `count` marked pixels.
    fn apply(self, count: usize, size: usize) -> bool {
        match self {
            Operation::Dilate => count > 0,
            Operation::Erode => count == size,
        }
    }
}

/// Number of pixels of the window of `radius` around `position` that are
/// inside `0..len`.
fn window(position: usize, radius: usize, len: usize) -> usize {
    (position + radius).min(len - 1) - position.saturating_sub(radius) + 1
}

impl Mask {
    /// Makes a mask with no marked pixel.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            data: vec![false; width * height],
        }
    }

    /// Makes a mask that marks each row-major pixel index where `marked` is `true`.
    pub fn from_fn(width: usize, height: usize, marked: impl Fn(usize) -> bool) -> Self {
        Self {
            width,
            height,
            data: (0..width * height).map(marked).collect(),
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

    /// Returns `true` if the pixel (`x`, `y`) is marked. Outside pixels are not marked.
    pub fn get(&self, x: usize, y: usize) -> bool {
        x < self.width && y < self.height && self.data[y * self.width + x]
    }

    /// Returns `true` if the pixel with the row-major `index` is marked.
    pub fn contains(&self, index: usize) -> bool {
        self.data.get(index).copied().unwrap_or(false)
    }

    /// Number of marked pixels.
    pub fn count(&self) -> usize {
        self.data.iter().filter(|&&marked| marked).count()
    }

    /// Returns `true` if no pixel is marked.
    pub fn is_empty(&self) -> bool {
        !self.data.contains(&true)
    }

    /// Returns `true` if the masks have the same size.
    pub fn same_size(&self, other: &Self) -> bool {
        (self.width, self.height) == (other.width, other.height)
    }

    /// Marks each pixel that has a marked pixel within `radius` (square window).
    pub fn dilate(&self, radius: usize) -> Self {
        self.morph(radius, Operation::Dilate)
    }

    /// Keeps each pixel whose square window of `radius` has only marked pixels.
    /// Pixels outside the mask do not count, so the border does not erode.
    pub fn erode(&self, radius: usize) -> Self {
        self.morph(radius, Operation::Erode)
    }

    /// Erosion, then dilation: removes parts thinner than the window.
    pub fn open(&self, radius: usize) -> Self {
        self.erode(radius).dilate(radius)
    }

    /// Dilation, then erosion: fills gaps thinner than the window.
    pub fn close(&self, radius: usize) -> Self {
        self.dilate(radius).erode(radius)
    }

    /// Keeps only the connected components (4-connected) for which `keep`
    /// returns `true`. `keep` gets the row-major indices of the component.
    pub fn keep_components(&self, keep: impl Fn(&[usize]) -> bool) -> Self {
        let mut result = Self::new(self.width, self.height);
        let mut visited = vec![false; self.data.len()];
        for start in 0..self.data.len() {
            if !self.data[start] || visited[start] {
                continue;
            }
            let component = self.flood(start, &mut visited);
            if keep(&component) {
                for &index in &component {
                    result.data[index] = true;
                }
            }
        }
        result
    }

    /// Returns `true` if the pixel with the row-major `index` is on the mask border.
    pub fn is_border(&self, index: usize) -> bool {
        let (x, y) = (index % self.width, index / self.width);
        x == 0 || y == 0 || x + 1 == self.width || y + 1 == self.height
    }

    /// Row-major indices of the 4-connected neighbors of `index`.
    pub fn neighbors(&self, index: usize) -> impl Iterator<Item = usize> {
        let (x, y) = (index % self.width, index / self.width);
        let (width, height) = (self.width, self.height);
        [
            (x > 0).then(|| index - 1),
            (x + 1 < width).then_some(index + 1),
            (y > 0).then(|| index - width),
            (y + 1 < height).then_some(index + width),
        ]
        .into_iter()
        .flatten()
    }

    /// Collects the component of `start` with a breadth-first search.
    fn flood(&self, start: usize, visited: &mut [bool]) -> Vec<usize> {
        let mut component = Vec::new();
        let mut queue = VecDeque::from([start]);
        visited[start] = true;
        while let Some(index) = queue.pop_front() {
            component.push(index);
            for neighbor in self.neighbors(index) {
                if self.data[neighbor] && !visited[neighbor] {
                    visited[neighbor] = true;
                    queue.push_back(neighbor);
                }
            }
        }
        component
    }

    /// Square-window morphology as two 1D passes (rows, then columns).
    fn morph(&self, radius: usize, operation: Operation) -> Self {
        if radius == 0 {
            return self.clone();
        }
        let rows = self.morph_1d(radius, operation, (1, 0));
        rows.morph_1d(radius, operation, (0, 1))
    }

    /// One 1D pass with a running count of the marked pixels in each
    /// window, so the cost does not grow with the radius. The column pass
    /// keeps one count per column and walks the rows in memory order.
    fn morph_1d(&self, radius: usize, operation: Operation, step: (usize, usize)) -> Self {
        let (width, height) = (self.width, self.height);
        let mut data = vec![false; self.data.len()];
        if step.0 == 1 {
            for (row, out) in self
                .data
                .chunks_exact(width)
                .zip(data.chunks_exact_mut(width))
            {
                let mut count = row[..=radius.min(width - 1)].iter().filter(|&&m| m).count();
                for (x, pixel) in out.iter_mut().enumerate() {
                    *pixel = operation.apply(count, window(x, radius, width));
                    count += usize::from(row.get(x + radius + 1) == Some(&true));
                    count -= usize::from(x >= radius && row[x - radius]);
                }
            }
        } else {
            let row = |y: usize| &self.data[y * width..(y + 1) * width];
            let mut counts = vec![0usize; width];
            for y in 0..=radius.min(height - 1) {
                counts
                    .iter_mut()
                    .zip(row(y))
                    .for_each(|(c, &m)| *c += usize::from(m));
            }
            for (y, out) in data.chunks_exact_mut(width).enumerate() {
                let size = window(y, radius, height);
                out.iter_mut()
                    .zip(&counts)
                    .for_each(|(pixel, &count)| *pixel = operation.apply(count, size));
                if y + radius + 1 < height {
                    counts
                        .iter_mut()
                        .zip(row(y + radius + 1))
                        .for_each(|(c, &m)| *c += usize::from(m));
                }
                if y >= radius {
                    counts
                        .iter_mut()
                        .zip(row(y - radius))
                        .for_each(|(c, &m)| *c -= usize::from(m));
                }
            }
        }
        Self {
            width,
            height,
            data,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_pixel(width: usize, height: usize, x: usize, y: usize) -> Mask {
        Mask::from_fn(width, height, |index| index == y * width + x)
    }

    #[test]
    fn dilate_grows_a_pixel_to_a_square() {
        let mask = single_pixel(9, 9, 4, 4).dilate(2);
        assert_eq!(mask.count(), 25);
        assert!(mask.get(2, 2) && mask.get(6, 6) && !mask.get(7, 4));
    }

    #[test]
    fn open_removes_small_spots_and_keeps_large_areas() {
        let mask = Mask::from_fn(20, 20, |index| index % 20 >= 10 || index == 22);
        let opened = mask.open(2);
        assert!(!opened.get(2, 1));
        assert_eq!(opened.count(), 200);
    }

    #[test]
    fn close_fills_a_thin_gap_and_keeps_the_border() {
        let mask = Mask::from_fn(10, 10, |index| index % 10 != 4);
        assert_eq!(mask.close(1).count(), 100);
    }

    #[test]
    fn keep_components_selects_by_component() {
        let mask = Mask::from_fn(10, 1, |index| index != 3);
        let large = mask.keep_components(|component| component.len() > 3);
        assert_eq!(large.count(), 6);
        assert!(large.get(9, 0) && !large.get(0, 0));
    }
}
