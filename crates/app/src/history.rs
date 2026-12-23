//! Undo and redo, shared by the roll and the session of digital prints.

use std::collections::VecDeque;

/// Largest number of commands that undo can go back.
pub const MAX_HISTORY: usize = 100;

/// One undoable change of a document.
///
/// A command swaps its values with the values in the document. After the swap
/// the command holds the old values, so the next swap reverts it. Thus one
/// operation does both apply and revert, and the old value is always the one
/// from the moment of the apply. For this, a command writes to each target
/// only one time.
pub trait Edit {
    type Document;

    /// The command changes nothing, so it is no undo step.
    fn is_empty(&self) -> bool;

    /// Swaps the values with `document`. Returns the indices of the images
    /// that look different now.
    fn swap(&mut self, document: &mut Self::Document) -> Vec<usize>;

    /// The two commands write to the same targets, so they can be steps of
    /// one drag.
    fn has_targets_of(&self, other: &Self) -> bool;
}

/// Undo and redo of the commands on one document.
#[derive(Debug)]
pub struct History<C> {
    undo: VecDeque<C>,
    redo: Vec<C>,
    /// The last command is a drag that has not ended.
    dragging: bool,
}

// Not derived: the derive asks for a default command.
impl<C> Default for History<C> {
    fn default() -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            dragging: false,
        }
    }
}

impl<C: Edit> History<C> {
    /// Applies `command` to `document` as a new undo step. Returns the affected
    /// images, or `None` if the command is empty and changes nothing.
    pub fn apply(&mut self, document: &mut C::Document, command: C) -> Option<Vec<usize>> {
        self.dragging = false;
        self.push(document, command)
    }

    /// Applies one step of a continuous drag (a slider or a handle). All
    /// steps until [`Self::end_drag`] become one undo step, which goes back
    /// to the values from before the drag. Returns the affected images, or
    /// `None` if the command is empty.
    pub fn drag(&mut self, document: &mut C::Document, mut command: C) -> Option<Vec<usize>> {
        // An empty step must not join the command before the drag.
        if command.is_empty() {
            return None;
        }
        match self.undo.back() {
            // The undo step keeps the values from before the drag; the
            // values between the steps are not needed.
            Some(last) if self.dragging && last.has_targets_of(&command) => {
                Some(command.swap(document))
            }
            _ => {
                self.dragging = true;
                self.push(document, command)
            }
        }
    }

    /// Ends the drag, so the next command is a new undo step.
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// A drag runs now.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Reverts the last command. Returns the affected images, or `None` if
    /// there is nothing to undo.
    pub fn undo(&mut self, document: &mut C::Document) -> Option<Vec<usize>> {
        self.dragging = false;
        let mut command = self.undo.pop_back()?;
        let affected = command.swap(document);
        self.redo.push(command);
        Some(affected)
    }

    /// Applies the last undone command again. Returns the affected images,
    /// or `None` if there is nothing to redo.
    pub fn redo(&mut self, document: &mut C::Document) -> Option<Vec<usize>> {
        self.dragging = false;
        let mut command = self.redo.pop()?;
        let affected = command.swap(document);
        self.undo.push_back(command);
        Some(affected)
    }

    /// Forgets all commands, for example when another document opens.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(crate) fn undo_steps(&self) -> usize {
        self.undo.len()
    }

    fn push(&mut self, document: &mut C::Document, mut command: C) -> Option<Vec<usize>> {
        // An empty command, for example a reset of no images, is no undo step.
        if command.is_empty() {
            return None;
        }
        let affected = command.swap(document);
        self.redo.clear();
        self.undo.push_back(command);
        if self.undo.len() > MAX_HISTORY {
            self.undo.pop_front();
        }
        Some(affected)
    }
}
