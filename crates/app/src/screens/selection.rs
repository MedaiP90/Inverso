//! The selection of images in a grid, with the mouse and the arrow keys.

use std::collections::BTreeSet;

use iced::keyboard::{Modifiers, key::Named};

use super::light_table::FRAMES_PER_STRIP;

/// The selected images, by index. The functions with `order` take the indices
/// of the visible images in display order.
#[derive(Debug, Default)]
pub struct Selection {
    selected: BTreeSet<usize>,
    /// Start of a Shift range: the last image selected without Shift.
    anchor: Option<usize>,
    /// The image that the arrow keys move from.
    focus: Option<usize>,
    /// Modifier keys that are pressed now. A mouse click has no modifiers.
    modifiers: Modifiers,
}

impl Selection {
    /// Indices of the selected images.
    pub fn images(&self) -> &BTreeSet<usize> {
        &self.selected
    }

    pub fn to_vec(&self) -> Vec<usize> {
        self.selected.iter().copied().collect()
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn set_modifiers(&mut self, modifiers: Modifiers) {
        self.modifiers = modifiers;
    }

    /// Selects no image. The arrow keys still start from the last one.
    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }

    /// Selects `image` as a click does with the modifier keys that are pressed.
    pub fn click(&mut self, order: &[usize], image: usize) {
        self.select(order, image, self.modifiers);
    }

    /// Moves the focus by `step` images and selects the new image. Shift
    /// extends the range; Ctrl has no effect on the arrow keys.
    pub fn move_focus(&mut self, order: &[usize], step: isize, modifiers: Modifiers) {
        let Some(last) = order.len().checked_sub(1) else {
            return;
        };
        let position = self
            .focus
            .and_then(|focus| order.iter().position(|&image| image == focus))
            .map_or(0, |position| {
                // A move out of the grid keeps the focus.
                position
                    .checked_add_signed(step)
                    .filter(|&next| next <= last)
                    .unwrap_or(position)
            });
        self.select(order, order[position], modifiers & Modifiers::SHIFT);
    }

    /// Selects one image, toggles it with Ctrl (Cmd on macOS), or selects a
    /// range from the anchor with Shift.
    fn select(&mut self, order: &[usize], image: usize, modifiers: Modifiers) {
        self.focus = Some(image);
        if modifiers.shift()
            && let Some(range) = self.anchor.and_then(|anchor| range(order, anchor, image))
        {
            self.selected = range;
            return;
        }
        if modifiers.command() {
            if !self.selected.remove(&image) {
                self.selected.insert(image);
            }
        } else {
            self.selected = BTreeSet::from([image]);
        }
        self.anchor = Some(image);
    }
}

/// The step of an arrow key in a grid of strips; `None` for another key.
pub fn arrow_step(key: Named) -> Option<isize> {
    let columns = FRAMES_PER_STRIP as isize;
    match key {
        Named::ArrowLeft => Some(-1),
        Named::ArrowRight => Some(1),
        Named::ArrowUp => Some(-columns),
        Named::ArrowDown => Some(columns),
        _ => None,
    }
}

/// The images from `from` to `to` in display order. `None` if one of them is
/// hidden.
fn range(order: &[usize], from: usize, to: usize) -> Option<BTreeSet<usize>> {
    let start = order.iter().position(|&image| image == from)?;
    let end = order.iter().position(|&image| image == to)?;
    Some(
        order[start.min(end)..=start.max(end)]
            .iter()
            .copied()
            .collect(),
    )
}
