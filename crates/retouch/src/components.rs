//! Connected components of marked pixels, as run-length masks.

/// Horizontal run of marked pixels in one row: the pixels from `x_start`
/// to `x_end` (exclusive) in row `y`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub y: u32,
    pub x_start: u32,
    pub x_end: u32,
}

impl Run {
    /// Number of pixels in the run.
    pub fn len(&self) -> usize {
        (self.x_end - self.x_start) as usize
    }

    /// Returns `true` if the run has no pixels.
    pub fn is_empty(&self) -> bool {
        self.x_end == self.x_start
    }

    /// Returns `true` if the two runs are in neighbor rows and touch
    /// (diagonal contact included).
    fn touches(&self, below: &Self) -> bool {
        below.x_start <= self.x_end && self.x_start <= below.x_end
    }
}

/// Pixel rectangle: columns `left..right` and rows `top..bottom` (end exclusive).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct BoundingBox {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}

impl BoundingBox {
    fn of_run(run: &Run) -> Self {
        Self {
            left: run.x_start,
            top: run.y,
            right: run.x_end,
            bottom: run.y + 1,
        }
    }

    fn include(&mut self, run: &Run) {
        self.left = self.left.min(run.x_start);
        self.top = self.top.min(run.y);
        self.right = self.right.max(run.x_end);
        self.bottom = self.bottom.max(run.y + 1);
    }

    /// Box of `runs`; `None` without runs.
    pub(crate) fn of_runs(runs: &[Run]) -> Option<Self> {
        let (first, rest) = runs.split_first()?;
        let mut bounds = Self::of_run(first);
        rest.iter().for_each(|run| bounds.include(run));
        Some(bounds)
    }

    pub fn width(&self) -> u32 {
        self.right - self.left
    }

    pub fn height(&self) -> u32 {
        self.bottom - self.top
    }

    pub(crate) fn center(&self) -> (f32, f32) {
        (
            (self.left + self.right) as f32 / 2.0,
            (self.top + self.bottom) as f32 / 2.0,
        )
    }

    /// Returns `true` if the boxes are at most `gap` pixels apart.
    pub(crate) fn is_near(&self, other: &Self, gap: u32) -> bool {
        self.left <= other.right + gap
            && other.left <= self.right + gap
            && self.top <= other.bottom + gap
            && other.top <= self.bottom + gap
    }
}

/// Returns `true` if the two run lists share a pixel. Both lists are sorted
/// by row and column, with no overlap inside a list.
pub(crate) fn runs_overlap(first: &[Run], second: &[Run]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < first.len() && j < second.len() {
        let (a, b) = (first[i], second[j]);
        if a.y == b.y && a.x_start < b.x_end && b.x_start < a.x_end {
            return true;
        }
        if (a.y, a.x_end) < (b.y, b.x_end) {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

/// Run with the highest contrast of its pixels.
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct MarkedRun {
    pub run: Run,
    pub peak: f32,
}

/// One 8-connected group of marked runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Component {
    pub runs: Vec<Run>,
    pub area: usize,
    pub bounding_box: BoundingBox,
    pub peak: f32,
}

/// Groups the runs of all rows (one list per row, in row order) into
/// 8-connected components, in the order of their first pixel.
pub(crate) fn connected_components(rows: &[Vec<MarkedRun>]) -> Vec<Component> {
    let runs: Vec<MarkedRun> = rows.iter().flatten().copied().collect();
    let mut sets = DisjointSets::new(runs.len());
    let mut row_start = 0;
    for pair in rows.windows(2) {
        let (above, below) = (&pair[0], &pair[1]);
        join_touching(above, below, row_start, row_start + above.len(), &mut sets);
        row_start += above.len();
    }

    let mut index_of_root = vec![usize::MAX; runs.len()];
    let mut components: Vec<Component> = Vec::new();
    for (index, marked) in runs.iter().enumerate() {
        let root = sets.find(index);
        if index_of_root[root] == usize::MAX {
            index_of_root[root] = components.len();
            components.push(Component {
                runs: Vec::new(),
                area: 0,
                bounding_box: BoundingBox::of_run(&marked.run),
                peak: marked.peak,
            });
        }
        let component = &mut components[index_of_root[root]];
        component.runs.push(marked.run);
        component.area += marked.run.len();
        component.bounding_box.include(&marked.run);
        component.peak = component.peak.max(marked.peak);
    }
    components
}

/// Joins each run of `above` with the runs of the next row that touch it.
/// Both rows are sorted by `x_start`, so one pass over each is enough.
fn join_touching(
    above: &[MarkedRun],
    below: &[MarkedRun],
    above_start: usize,
    below_start: usize,
    sets: &mut DisjointSets,
) {
    let (mut a, mut b) = (0, 0);
    while a < above.len() && b < below.len() {
        if above[a].run.touches(&below[b].run) {
            sets.union(above_start + a, below_start + b);
        }
        if above[a].run.x_end < below[b].run.x_end {
            a += 1;
        } else {
            b += 1;
        }
    }
}

/// Union-find with path halving.
struct DisjointSets {
    parent: Vec<usize>,
}

impl DisjointSets {
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }

    fn find(&mut self, mut index: usize) -> usize {
        while self.parent[index] != index {
            self.parent[index] = self.parent[self.parent[index]];
            index = self.parent[index];
        }
        index
    }

    fn union(&mut self, first: usize, second: usize) {
        let (first, second) = (self.find(first), self.find(second));
        // The smaller index stays the root, so roots follow the pixel order.
        self.parent[first.max(second)] = first.min(second);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(y: u32, x_start: u32, x_end: u32) -> MarkedRun {
        MarkedRun {
            run: Run { y, x_start, x_end },
            peak: y as f32,
        }
    }

    #[test]
    fn diagonal_runs_join_and_separate_runs_do_not() {
        let rows = vec![
            vec![marked(0, 0, 2), marked(0, 10, 12)],
            vec![marked(1, 2, 3)],
            vec![marked(2, 11, 12)],
        ];
        let components = connected_components(&rows);
        assert_eq!(components.len(), 3);
        assert_eq!(components[0].area, 3);
        assert_eq!(
            components[0].bounding_box,
            BoundingBox {
                left: 0,
                top: 0,
                right: 3,
                bottom: 2
            }
        );
        assert_eq!(components[0].peak, 1.0);
        assert_eq!(components[1].area, 2);
        assert_eq!(components[2].area, 1);
    }

    #[test]
    fn u_shape_is_one_component() {
        let rows = vec![
            vec![marked(0, 0, 1), marked(0, 4, 5)],
            vec![marked(1, 0, 1), marked(1, 4, 5)],
            vec![marked(2, 0, 5)],
        ];
        let components = connected_components(&rows);
        assert_eq!(components.len(), 1);
        assert_eq!(components[0].area, 9);
        assert_eq!(components[0].runs.len(), 5);
    }
}
