//! Undoable edits of the roll parameters: the edit command and the history.
//!
//! A command swaps its values with the values in the roll. After the swap
//! the command holds the old values, so the next swap reverts it. Thus one
//! operation does both apply and revert, and the old value is always the
//! one from the moment of the apply.

use std::collections::VecDeque;
use std::mem;

use inverso_core::{EndPoints, FilmBase, ToneCurve};
use inverso_engine::{crop_offset, effective_params, frame_curve};
use inverso_project::{
    CropOffset, FrameOverrides, FringeRemoval, NormRect, Orientation, Roll, RollMetadata,
};

/// Largest number of commands that undo can go back.
pub const MAX_HISTORY: usize = 100;

/// The roll-level values that the commands change.
#[derive(Clone, Debug, PartialEq)]
struct RollValues {
    crop: Option<NormRect>,
    rotation: f32,
    crop_offset: Option<CropOffset>,
    end_points: Option<EndPoints>,
    curve: ToneCurve,
    fringe_removal: Option<FringeRemoval>,
}

impl RollValues {
    fn of(roll: &Roll) -> Self {
        Self {
            crop: roll.crop,
            rotation: roll.rotation,
            crop_offset: roll.crop_offset,
            end_points: roll.end_points,
            curve: roll.curve.clone(),
            fringe_removal: roll.fringe_removal,
        }
    }

    fn swap(&mut self, roll: &mut Roll) {
        mem::swap(&mut self.crop, &mut roll.crop);
        mem::swap(&mut self.rotation, &mut roll.rotation);
        mem::swap(&mut self.crop_offset, &mut roll.crop_offset);
        mem::swap(&mut self.end_points, &mut roll.end_points);
        mem::swap(&mut self.curve, &mut roll.curve);
        mem::swap(&mut self.fringe_removal, &mut roll.fringe_removal);
    }
}

/// What one change of a command writes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Roll,
    Frame(usize),
    /// The roll metadata, which changes no image.
    Metadata,
}

#[derive(Clone, Debug, PartialEq)]
enum Change {
    Roll(RollValues),
    Frame {
        index: usize,
        overrides: FrameOverrides,
    },
    /// The reviewed state of the detected crop of a frame.
    Reviewed {
        index: usize,
        reviewed: bool,
    },
    Metadata(RollMetadata),
}

impl Change {
    fn target(&self) -> Target {
        match self {
            Self::Roll(_) => Target::Roll,
            Self::Frame { index, .. } | Self::Reviewed { index, .. } => Target::Frame(*index),
            Self::Metadata(_) => Target::Metadata,
        }
    }

    fn swap(&mut self, roll: &mut Roll) {
        match self {
            Self::Roll(values) => values.swap(roll),
            Self::Frame { index, overrides } => {
                if let Some(frame) = roll.frames.get_mut(*index) {
                    mem::swap(overrides, &mut frame.overrides);
                }
            }
            Self::Reviewed { index, reviewed } => {
                if let Some(frame) = roll.frames.get_mut(*index) {
                    mem::swap(reviewed, &mut frame.reviewed);
                }
            }
            Self::Metadata(metadata) => mem::swap(metadata, &mut roll.metadata),
        }
    }
}

/// A copy of the overrides of the frame at `index`; empty if there is no
/// such frame.
fn overrides_of(roll: &Roll, index: usize) -> FrameOverrides {
    roll.frames
        .get(index)
        .map(|frame| frame.overrides.clone())
        .unwrap_or_default()
}

/// Copies the exposure, white balance, and gray-world corrections of
/// `source`.
fn copy_corrections(source: &FrameOverrides, target: &mut FrameOverrides) {
    target.exposure = source.exposure;
    target.temperature = source.temperature;
    target.tint = source.tint;
    target.gray_world = source.gray_world;
}

fn has_corrections(overrides: &FrameOverrides) -> bool {
    overrides.exposure.is_some()
        || overrides.temperature.is_some()
        || overrides.tint.is_some()
        || overrides.gray_world.is_some()
}

/// A stored correction: `None` for zero, so the project file stays short.
fn non_zero(value: f32) -> Option<f32> {
    (value != 0.0).then_some(value)
}

/// Keeps the orientation and the mirror of `own`: they belong to one image,
/// so a paste or a reset does not change them.
fn keep_orientation(own: &FrameOverrides, overrides: &mut FrameOverrides) {
    overrides.orientation = own.orientation;
    overrides.mirror = own.mirror;
}

/// A change of the orientation of a frame, as the user sees the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Left,
    Right,
    FlipHorizontally,
    FlipVertically,
}

impl Turn {
    /// The mirror and the quarter turns clockwise that this change adds to
    /// the frame on screen.
    pub fn on_screen(self) -> (bool, u8) {
        match self {
            Self::Left => (false, 3),
            Self::Right => (false, 1),
            Self::FlipHorizontally => (true, 0),
            // A vertical flip is a horizontal flip and a half turn.
            Self::FlipVertically => (true, 2),
        }
    }

    /// The mirror and the orientation of a frame with `mirror` and
    /// `orientation` after this change.
    fn apply(self, mirror: bool, orientation: Orientation) -> (bool, Orientation) {
        let (flip, turns) = self.on_screen();
        let own = i32::from(orientation.quarter_turns());
        // The engine mirrors first, then turns: a flip of the turned frame
        // also inverts the turn.
        let own = if flip { -own } else { own };
        (
            mirror != flip,
            Orientation::from_quarter_turns(own + i32::from(turns)),
        )
    }
}

/// One undoable change of the roll parameters. Each change in it writes to
/// a different target (the roll or one frame).
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    changes: Vec<Change>,
}

impl Command {
    /// Sets the overrides of each frame in `frames` to `overrides`.
    pub fn set_overrides(
        frames: impl IntoIterator<Item = usize>,
        overrides: &FrameOverrides,
    ) -> Self {
        let mut frames: Vec<usize> = frames.into_iter().collect();
        frames.sort_unstable();
        frames.dedup();
        let changes = frames
            .into_iter()
            .map(|index| Change::Frame {
                index,
                overrides: overrides.clone(),
            })
            .collect();
        Self { changes }
    }

    /// Gives each frame in `frames` the `copied` overrides of another
    /// frame. Each frame keeps its own manual dust spots, defect detection,
    /// orientation, and mirror, because they belong to one image.
    pub fn paste(
        roll: &Roll,
        frames: impl IntoIterator<Item = usize>,
        copied: &FrameOverrides,
    ) -> Self {
        Self::map_frames(roll, frames, |own| {
            let mut overrides = FrameOverrides {
                manual_dust: own.manual_dust.clone(),
                defects: own.defects,
                ..copied.clone()
            };
            keep_orientation(own, &mut overrides);
            overrides
        })
    }

    /// Changes the orientation of each frame in `frames` by `turn`.
    pub fn orient(roll: &Roll, frames: impl IntoIterator<Item = usize>, turn: Turn) -> Self {
        Self::map_frames(roll, frames, |own| {
            let (mirror, orientation) = turn.apply(own.mirror, own.orientation.unwrap_or_default());
            FrameOverrides {
                mirror,
                orientation: (orientation != Orientation::Upright).then_some(orientation),
                ..own.clone()
            }
        })
    }

    /// Gives each frame in `frames` the overrides that `new` makes from its
    /// current overrides.
    fn map_frames(
        roll: &Roll,
        frames: impl IntoIterator<Item = usize>,
        new: impl Fn(&FrameOverrides) -> FrameOverrides,
    ) -> Self {
        let mut frames: Vec<usize> = frames.into_iter().collect();
        frames.sort_unstable();
        frames.dedup();
        let changes = frames
            .into_iter()
            .map(|index| Change::Frame {
                index,
                overrides: new(&overrides_of(roll, index)),
            })
            .collect();
        Self { changes }
    }

    /// Sets the roll metadata. It changes no image.
    pub fn set_metadata(metadata: RollMetadata) -> Self {
        Self {
            changes: vec![Change::Metadata(metadata)],
        }
    }

    /// Marks the detected crop of the frame at `index` as accepted, so the
    /// frame has no "Check" badge. The crop does not change.
    pub fn accept_detection(index: usize) -> Self {
        Self {
            changes: vec![Change::Reviewed {
                index,
                reviewed: true,
            }],
        }
    }

    /// Sets the manual film base of the frame at `index`. A `base` of `None`
    /// goes back to the automatic film base.
    /// A new manual base also clears the manual end points of the frame:
    /// the end points found with the base replace them.
    pub fn set_film_base(roll: &Roll, index: usize, base: Option<FilmBase>) -> Self {
        let mut overrides = overrides_of(roll, index);
        if base.is_some() {
            overrides.end_points = None;
        }
        overrides.film_base = base;
        Self {
            changes: vec![Change::Frame { index, overrides }],
        }
    }

    /// Gives all frames the film base of the frame at `index`: its manual
    /// value, or the automatic film base if it has none. Only the frames
    /// with another value change; `None` if all frames have the same value.
    pub fn apply_film_base_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        let base = roll
            .frames
            .get(index)
            .and_then(|frame| frame.overrides.film_base);
        let changes: Vec<Change> = roll
            .frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.overrides.film_base != base)
            .map(|(index, frame)| {
                let mut overrides = frame.overrides.clone();
                if base.is_some() {
                    overrides.end_points = None;
                }
                overrides.film_base = base;
                Change::Frame { index, overrides }
            })
            .collect();
        (!changes.is_empty()).then_some(Self { changes })
    }

    /// Sets the manual density end points of the frame at `frame`, or of
    /// the roll with `None`. `points` of `None` go back to the automatic end
    /// points (for a frame: to the roll end points).
    pub fn set_end_points(roll: &Roll, frame: Option<usize>, points: Option<EndPoints>) -> Self {
        let change = match frame {
            Some(index) => {
                let mut overrides = overrides_of(roll, index);
                overrides.end_points = points;
                Change::Frame { index, overrides }
            }
            None => Change::Roll(RollValues {
                end_points: points,
                ..RollValues::of(roll)
            }),
        };
        Self {
            changes: vec![change],
        }
    }

    /// Sets the tone curve of the frame at `frame`, or of the roll with
    /// `None`. A `curve` of `None` goes back to the roll curve for a frame,
    /// and to the default curve for the roll.
    pub fn set_curve(roll: &Roll, frame: Option<usize>, curve: Option<ToneCurve>) -> Self {
        let change = match frame {
            Some(index) => {
                let mut overrides = overrides_of(roll, index);
                overrides.curve = curve;
                Change::Frame { index, overrides }
            }
            None => Change::Roll(RollValues {
                curve: curve.unwrap_or_default(),
                ..RollValues::of(roll)
            }),
        };
        Self {
            changes: vec![change],
        }
    }

    /// Sets the color fringe removal of the roll.
    pub fn set_fringe_removal(roll: &Roll, value: FringeRemoval) -> Self {
        Self {
            changes: vec![Change::Roll(RollValues {
                fringe_removal: Some(value),
                ..RollValues::of(roll)
            })],
        }
    }

    /// Gives all frames the tone curve of the frame at `index`: it becomes
    /// the roll curve and the curves of all frames are cleared. `None` if
    /// no frame has its own curve.
    pub fn apply_curve_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        let curve = frame_curve(roll, roll.frames.get(index)?).clone();
        let mut changes: Vec<Change> = roll
            .frames
            .iter()
            .enumerate()
            .filter(|(_, frame)| frame.overrides.curve.is_some())
            .map(|(index, frame)| Change::Frame {
                index,
                overrides: FrameOverrides {
                    curve: None,
                    ..frame.overrides.clone()
                },
            })
            .collect();
        if changes.is_empty() {
            return None;
        }
        changes.insert(
            0,
            Change::Roll(RollValues {
                curve,
                ..RollValues::of(roll)
            }),
        );
        Some(Self { changes })
    }

    /// Sets the exposure correction of the frame at `index` in EV. Zero
    /// clears it.
    pub fn set_exposure(roll: &Roll, index: usize, exposure: f32) -> Self {
        let mut overrides = overrides_of(roll, index);
        overrides.exposure = non_zero(exposure);
        Self {
            changes: vec![Change::Frame { index, overrides }],
        }
    }

    /// Sets the white balance correction of the frame at `index`. Zero
    /// values clear it.
    pub fn set_white_balance(roll: &Roll, index: usize, temperature: f32, tint: f32) -> Self {
        let mut overrides = overrides_of(roll, index);
        overrides.temperature = non_zero(temperature);
        overrides.tint = non_zero(tint);
        Self {
            changes: vec![Change::Frame { index, overrides }],
        }
    }

    /// Turns the gray-world white balance of the slide frame at `index` on
    /// or off. Off clears it.
    pub fn set_gray_world(roll: &Roll, index: usize, on: bool) -> Self {
        let mut overrides = overrides_of(roll, index);
        overrides.gray_world = on.then_some(true);
        Self {
            changes: vec![Change::Frame { index, overrides }],
        }
    }

    /// Gives all frames the gray-world setting of the frame at `index`.
    /// `None` if all frames have the same value.
    pub fn apply_gray_world_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        Self::copy_from_frame(roll, index, 0..roll.frames.len(), |source, target| {
            target.gray_world = source.gray_world;
        })
    }

    /// Gives all frames the exposure correction of the frame at `index`.
    /// `None` if all frames have the same value.
    pub fn apply_exposure_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        Self::copy_from_frame(roll, index, 0..roll.frames.len(), |source, target| {
            target.exposure = source.exposure;
        })
    }

    /// Gives all frames the white balance correction of the frame at
    /// `index`. `None` if all frames have the same values.
    pub fn apply_white_balance_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        Self::copy_from_frame(roll, index, 0..roll.frames.len(), |source, target| {
            (target.temperature, target.tint) = (source.temperature, source.tint);
        })
    }

    /// Gives `frames` the exposure, white balance, and gray-world
    /// corrections of the frame at `index`. `None` if no frame changes.
    pub fn apply_corrections_to(
        roll: &Roll,
        index: usize,
        frames: impl IntoIterator<Item = usize>,
    ) -> Option<Self> {
        Self::copy_from_frame(roll, index, frames, copy_corrections)
    }

    /// Writes the values that `copy` takes from the overrides of the frame
    /// at `index` to each frame in `frames`. Only the frames that change get
    /// a change; `None` if no frame changes.
    fn copy_from_frame(
        roll: &Roll,
        index: usize,
        frames: impl IntoIterator<Item = usize>,
        copy: impl Fn(&FrameOverrides, &mut FrameOverrides),
    ) -> Option<Self> {
        let source = &roll.frames.get(index)?.overrides;
        let changes: Vec<Change> = frames
            .into_iter()
            .filter_map(|target| {
                let current = &roll.frames.get(target)?.overrides;
                let mut overrides = current.clone();
                copy(source, &mut overrides);
                (overrides != *current).then_some(Change::Frame {
                    index: target,
                    overrides,
                })
            })
            .collect();
        (!changes.is_empty()).then_some(Self { changes })
    }

    /// Clears the overrides of `frames`, so they use the roll values and the
    /// detection again. Each frame keeps its orientation and mirror.
    pub fn reset(roll: &Roll, frames: impl IntoIterator<Item = usize>) -> Self {
        Self::map_frames(roll, frames, |own| {
            let mut overrides = FrameOverrides::default();
            keep_orientation(own, &mut overrides);
            overrides
        })
    }

    /// Moves the overridden values of the frame at `index` to the roll and
    /// clears these overrides on all frames. The film base, the exposure,
    /// the white balance, and the gray world have no roll value, so all frames get the
    /// values of the frame instead. `None`
    /// if the frame has no value that the roll can take.
    ///
    /// The crop and the rotation go together. If the frame has a detected
    /// crop and the roll does not use a manual crop for all frames, the roll
    /// gets the difference to the detected crop: each detected frame keeps
    /// its own position. The roll also keeps the absolute crop for the frames
    /// without detection. Otherwise all frames get the absolute crop.
    pub fn apply_to_roll(roll: &Roll, index: usize) -> Option<Self> {
        let frame = roll.frames.get(index)?;
        let source = &frame.overrides;
        let mut values = RollValues::of(roll);
        let mut clear = FrameOverrides::default();
        let has_geometry = source.crop.is_some() || source.rotation.is_some();
        if let Some(edited) = effective_params(roll, frame).crop.filter(|_| has_geometry) {
            let uses_detection = roll.crop.is_none() || roll.crop_offset.is_some();
            values.crop_offset = frame
                .geometry
                .as_ref()
                .filter(|_| uses_detection)
                .map(|detected| crop_offset((detected.crop, detected.angle_deg), edited));
            (values.crop, values.rotation) = (Some(edited.0), edited.1);
            (clear.crop, clear.rotation) = (Some(edited.0), Some(edited.1));
        }
        // These values have no roll value: all frames get the same override.
        clear.film_base = source.film_base;
        copy_corrections(source, &mut clear);
        if let Some(end_points) = source.end_points {
            values.end_points = Some(end_points);
            clear.end_points = Some(end_points);
        }
        if let Some(curve) = &source.curve {
            values.curve = curve.clone();
            clear.curve = Some(curve.clone());
        }
        if clear.is_empty() {
            return None;
        }
        let mut changes = vec![Change::Roll(values)];
        for (index, frame) in roll.frames.iter().enumerate() {
            let mut overrides = frame.overrides.clone();
            // `clear` marks with `Some` the fields that move to the roll.
            if clear.crop.is_some() {
                (overrides.crop, overrides.rotation) = (None, None);
            }
            if clear.film_base.is_some() {
                overrides.film_base = source.film_base;
            }
            if has_corrections(&clear) {
                copy_corrections(source, &mut overrides);
            }
            if clear.end_points.is_some() {
                overrides.end_points = None;
            }
            if clear.curve.is_some() {
                overrides.curve = None;
            }
            if overrides != frame.overrides {
                changes.push(Change::Frame { index, overrides });
            }
        }
        Some(Self { changes })
    }

    /// Writes the command to `roll` and keeps the old values.
    pub fn apply(&mut self, roll: &mut Roll) {
        for change in &mut self.changes {
            change.swap(roll);
        }
    }

    /// Writes the old values back to `roll` and keeps the new values, so
    /// the command can apply again.
    pub fn revert(&mut self, roll: &mut Roll) {
        for change in self.changes.iter_mut().rev() {
            change.swap(roll);
        }
    }

    /// Indices of the frames whose image the command changes. A roll-level
    /// change changes all frames of `roll`.
    pub fn affected_frames(&self, roll: &Roll) -> Vec<usize> {
        if self.targets().any(|target| target == Target::Roll) {
            return (0..roll.frames.len()).collect();
        }
        self.targets()
            .filter_map(|target| match target {
                Target::Frame(index) => Some(index),
                Target::Roll | Target::Metadata => None,
            })
            .collect()
    }

    fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        self.changes.iter().map(Change::target)
    }

    fn has_targets_of(&self, other: &Self) -> bool {
        self.targets().eq(other.targets())
    }
}

/// Undo and redo of the commands on one roll.
#[derive(Debug, Default)]
pub struct History {
    undo: VecDeque<Command>,
    redo: Vec<Command>,
    /// The last command is a drag that has not ended.
    dragging: bool,
}

impl History {
    /// Applies `command` to `roll` as a new undo step. Returns the affected
    /// frames, or `None` if the command is empty and changes nothing.
    pub fn apply(&mut self, roll: &mut Roll, command: Command) -> Option<Vec<usize>> {
        self.dragging = false;
        self.push(roll, command)
    }

    /// Applies one step of a continuous drag (a slider or a handle). All
    /// steps until [`Self::end_drag`] become one undo step, which goes back
    /// to the values from before the drag. Returns the affected frames, or
    /// `None` if the command is empty.
    pub fn drag(&mut self, roll: &mut Roll, mut command: Command) -> Option<Vec<usize>> {
        match self.undo.back() {
            Some(last) if self.dragging && last.has_targets_of(&command) => {
                // The undo step keeps the values from before the drag; the
                // values between the steps are not needed.
                command.apply(roll);
                Some(command.affected_frames(roll))
            }
            _ => {
                self.dragging = true;
                self.push(roll, command)
            }
        }
    }

    /// Ends the drag, so the next command is a new undo step.
    pub fn end_drag(&mut self) {
        self.dragging = false;
    }

    /// Reverts the last command. Returns the affected frames, or `None` if
    /// there is nothing to undo.
    pub fn undo(&mut self, roll: &mut Roll) -> Option<Vec<usize>> {
        self.dragging = false;
        let mut command = self.undo.pop_back()?;
        command.revert(roll);
        let affected = command.affected_frames(roll);
        self.redo.push(command);
        Some(affected)
    }

    /// Applies the last undone command again. Returns the affected frames,
    /// or `None` if there is nothing to redo.
    pub fn redo(&mut self, roll: &mut Roll) -> Option<Vec<usize>> {
        self.dragging = false;
        let mut command = self.redo.pop()?;
        command.apply(roll);
        let affected = command.affected_frames(roll);
        self.undo.push_back(command);
        Some(affected)
    }

    /// Forgets all commands, for example when another roll opens.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn push(&mut self, roll: &mut Roll, mut command: Command) -> Option<Vec<usize>> {
        // An empty command, for example a reset of no frames, is no undo step.
        if command.changes.is_empty() {
            return None;
        }
        command.apply(roll);
        let affected = command.affected_frames(roll);
        self.redo.clear();
        self.undo.push_back(command);
        if self.undo.len() > MAX_HISTORY {
            self.undo.pop_front();
        }
        Some(affected)
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::{ColorShift, DensityRange};
    use inverso_engine::FrameGeometry;
    use inverso_project::{FilmFormat, FilmType, Frame};

    use super::*;

    fn roll(frames: u32) -> Roll {
        let frames = (1..=frames)
            .map(|number| Frame::new(number, format!("{number}.raf")))
            .collect();
        Roll::new(FilmType::C41, FilmFormat::Mm35, frames)
    }

    fn exposure(frame: usize, value: f32) -> Command {
        let overrides = FrameOverrides {
            exposure: Some(value),
            ..FrameOverrides::default()
        };
        Command::set_overrides([frame], &overrides)
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> NormRect {
        NormRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn accept_detection_is_undoable_and_keeps_the_overrides() {
        let mut roll = roll(2);
        let mut history = History::default();
        history.apply(&mut roll, exposure(1, 0.5));
        let overrides = roll.frames[1].overrides.clone();

        let affected = history.apply(&mut roll, Command::accept_detection(1));
        assert_eq!(affected, Some(vec![1]));
        assert!(roll.frames[1].reviewed);
        assert!(!roll.frames[0].reviewed);
        assert_eq!(roll.frames[1].overrides, overrides);

        history.undo(&mut roll);
        assert!(!roll.frames[1].reviewed);
        assert_eq!(roll.frames[1].overrides, overrides);
    }

    #[test]
    fn undo_of_five_commands_returns_to_the_start_and_redo_repeats_them() {
        let mut roll = roll(3);
        let start = roll.clone();
        let mut history = History::default();
        let commands = [
            exposure(0, 0.5),
            exposure(1, -0.5),
            exposure(0, 1.0),
            Command::reset(&roll, [0]),
            Command::set_overrides([1, 2], &FrameOverrides::default()),
        ];
        for command in commands {
            history.apply(&mut roll, command);
        }
        let end = roll.clone();

        for _ in 0..5 {
            assert!(history.undo(&mut roll).is_some());
        }
        assert_eq!(roll, start);
        assert_eq!(history.undo(&mut roll), None);
        for _ in 0..5 {
            assert!(history.redo(&mut roll).is_some());
        }
        assert_eq!(roll, end);
        assert_eq!(history.redo(&mut roll), None);
    }

    #[test]
    fn a_drag_is_one_undo_step() {
        let mut roll = roll(2);
        let mut history = History::default();
        history.apply(&mut roll, exposure(0, 0.25));

        for step in 1..=20 {
            history.drag(&mut roll, exposure(0, step as f32 * 0.1));
        }
        history.end_drag();

        assert_eq!(roll.frames[0].overrides.exposure, Some(2.0));
        assert_eq!(history.undo.len(), 2);
        history.undo(&mut roll);
        assert_eq!(roll.frames[0].overrides.exposure, Some(0.25));
        history.redo(&mut roll);
        assert_eq!(roll.frames[0].overrides.exposure, Some(2.0));
    }

    #[test]
    fn a_drag_on_another_frame_or_after_the_end_is_a_new_step() {
        let mut roll = roll(2);
        let mut history = History::default();

        history.drag(&mut roll, exposure(0, 0.1));
        history.drag(&mut roll, exposure(1, 0.1));
        history.end_drag();
        history.drag(&mut roll, exposure(1, 0.2));

        assert_eq!(history.undo.len(), 3);
    }

    #[test]
    fn paste_to_three_frames_is_one_undo_step() {
        let mut roll = roll(4);
        let mut history = History::default();
        let copied = FrameOverrides {
            tint: Some(0.1),
            ..FrameOverrides::default()
        };

        let affected = history.apply(&mut roll, Command::set_overrides([3, 1, 2], &copied));

        assert_eq!(affected, Some(vec![1, 2, 3]));
        assert!(
            roll.frames[1..]
                .iter()
                .all(|frame| frame.overrides == copied)
        );
        history.undo(&mut roll);
        assert!(roll.frames.iter().all(|frame| frame.overrides.is_empty()));
    }

    #[test]
    fn an_empty_command_is_no_undo_step() {
        let mut roll = roll(1);
        let mut history = History::default();

        let empty = Command::reset(&roll, []);

        assert!(history.apply(&mut roll, empty).is_none());
        assert_eq!(history.undo(&mut roll), None);
    }

    #[test]
    fn a_new_command_clears_the_redo_steps() {
        let mut roll = roll(1);
        let mut history = History::default();
        history.apply(&mut roll, exposure(0, 0.5));
        history.undo(&mut roll);

        history.apply(&mut roll, exposure(0, 1.0));

        assert_eq!(history.redo(&mut roll), None);
    }

    #[test]
    fn history_keeps_at_most_the_max_depth() {
        let mut roll = roll(1);
        let mut history = History::default();
        for step in 0..MAX_HISTORY + 5 {
            history.apply(&mut roll, exposure(0, step as f32));
        }

        let mut undone = 0;
        while history.undo(&mut roll).is_some() {
            undone += 1;
        }

        assert_eq!(undone, MAX_HISTORY);
        assert_eq!(roll.frames[0].overrides.exposure, Some(4.0));
    }

    #[test]
    fn apply_film_base_to_roll_copies_the_frame_value_and_undo_restores_it() {
        let mut roll = roll(3);
        let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
        let mut history = History::default();
        history.apply(&mut roll, exposure(1, 0.5));
        roll.frames[0].overrides.end_points =
            Some(EndPoints::Rgb([DensityRange::new(0.2, 1.5); 3]));
        roll.frames[1].overrides.end_points =
            Some(EndPoints::Rgb([DensityRange::new(0.2, 1.5); 3]));
        let command = Command::set_film_base(&roll, 1, Some(base));
        assert_eq!(history.apply(&mut roll, command), Some(vec![1]));
        assert_eq!(roll.frames[1].overrides.exposure, Some(0.5));
        // The end points found with the picked base replace the manual ones.
        assert_eq!(roll.frames[1].overrides.end_points, None);
        let before = roll.clone();

        let command = Command::apply_film_base_to_roll(&roll, 1).unwrap();
        assert_eq!(history.apply(&mut roll, command), Some(vec![0, 2]));
        assert!(
            roll.frames
                .iter()
                .all(|frame| frame.overrides.film_base == Some(base)
                    && frame.overrides.end_points.is_none())
        );
        history.undo(&mut roll);
        assert_eq!(roll, before);

        // From a frame without a manual value, all frames go back to automatic.
        let command = Command::apply_film_base_to_roll(&roll, 0).unwrap();
        history.apply(&mut roll, command);
        assert!(
            roll.frames
                .iter()
                .all(|frame| frame.overrides.film_base.is_none())
        );
    }

    #[test]
    fn end_point_drag_is_one_undo_step_and_moves_to_the_roll() {
        let mut roll = roll(2);
        let mut history = History::default();
        let points = |end: f32| Some(EndPoints::Gray(DensityRange::new(0.1, end)));

        for end in [1.8, 1.7, 1.6] {
            let command = Command::set_end_points(&roll, Some(1), points(end));
            let affected = history.drag(&mut roll, command);
            assert_eq!(affected, Some(vec![1]));
        }
        history.end_drag();
        assert_eq!(roll.frames[1].overrides.end_points, points(1.6));
        history.undo(&mut roll);
        assert_eq!(roll.frames[1].overrides.end_points, None);
        history.redo(&mut roll);

        let command = Command::apply_to_roll(&roll, 1).unwrap();
        history.apply(&mut roll, command);
        assert_eq!(roll.end_points, points(1.6));
        assert_eq!(roll.frames[1].overrides.end_points, None);

        let command = Command::set_end_points(&roll, None, None);
        history.apply(&mut roll, command);
        assert_eq!(roll.end_points, None);
    }

    fn contrast_curve(contrast: f32) -> ToneCurve {
        let mut curve = ToneCurve::default();
        curve.filmic.contrast = contrast;
        curve
    }

    #[test]
    fn curve_drag_is_one_undo_step_and_reset_goes_back_to_the_roll_curve() {
        let mut roll = roll(2);
        let mut history = History::default();
        for contrast in [2.0, 2.5, 3.0] {
            let command = Command::set_curve(&roll, Some(1), Some(contrast_curve(contrast)));
            history.drag(&mut roll, command);
        }
        history.end_drag();
        assert_eq!(roll.frames[1].overrides.curve, Some(contrast_curve(3.0)));
        history.undo(&mut roll);
        assert_eq!(roll.frames[1].overrides.curve, None);
        history.redo(&mut roll);

        let reset = Command::set_curve(&roll, Some(1), None);
        history.apply(&mut roll, reset);
        assert_eq!(roll.frames[1].overrides.curve, None);
        roll.curve = contrast_curve(4.0);
        let reset = Command::set_curve(&roll, None, None);
        history.apply(&mut roll, reset);
        assert_eq!(roll.curve, ToneCurve::default());
    }

    #[test]
    fn fringe_removal_undoes_and_keeps_the_other_roll_values() {
        let mut roll = roll(2);
        roll.crop = Some(rect(0.1, 0.1, 0.8, 0.8));
        roll.rotation = 1.5;
        roll.curve = contrast_curve(3.0);
        let start = roll.clone();
        let setting = FringeRemoval::new(ColorShift {
            red: -0.001,
            blue: 0.002,
        });
        let mut history = History::default();

        let command = Command::set_fringe_removal(&roll, setting);
        history.apply(&mut roll, command);

        let expected = Roll {
            fringe_removal: Some(setting),
            ..start.clone()
        };
        assert_eq!(roll, expected);
        history.undo(&mut roll);
        assert_eq!(roll, start);
    }

    #[test]
    fn apply_curve_to_roll_moves_the_frame_curve_to_the_roll() {
        let mut roll = roll(3);
        roll.frames[0].overrides.curve = Some(contrast_curve(2.0));
        roll.frames[1].overrides.curve = Some(contrast_curve(3.0));
        let mut history = History::default();

        let command = Command::apply_curve_to_roll(&roll, 1).unwrap();
        let affected = history.apply(&mut roll, command);

        assert_eq!(affected, Some(vec![0, 1, 2]));
        assert_eq!(roll.curve, contrast_curve(3.0));
        assert!(
            roll.frames
                .iter()
                .all(|frame| frame.overrides.curve.is_none())
        );
        assert_eq!(Command::apply_curve_to_roll(&roll, 1), None);
        history.undo(&mut roll);
        assert_eq!(roll.curve, ToneCurve::default());
        assert_eq!(roll.frames[0].overrides.curve, Some(contrast_curve(2.0)));
    }

    #[test]
    fn apply_to_roll_gives_all_frames_the_corrections_of_the_frame() {
        let mut roll = roll(3);
        roll.frames[0].overrides.exposure = Some(0.5);
        roll.frames[1].overrides.exposure = Some(-1.0);
        roll.frames[1].overrides.tint = Some(0.2);
        let before = roll.clone();
        let mut history = History::default();

        let command = Command::apply_to_roll(&roll, 0).unwrap();
        let affected = history.apply(&mut roll, command);

        assert_eq!(affected, Some(vec![0, 1, 2]));
        assert!(
            roll.frames
                .iter()
                .all(|frame| frame.overrides.exposure == Some(0.5))
        );
        assert_eq!(roll.frames[1].overrides.tint, None);
        history.undo(&mut roll);
        assert_eq!(roll, before);
    }

    #[test]
    fn a_zero_correction_is_not_stored() {
        let mut roll = roll(2);
        roll.frames[1].overrides.exposure = Some(0.5);

        let mut command = Command::set_exposure(&roll, 1, 0.0);
        command.apply(&mut roll);

        assert!(roll.frames[1].overrides.is_empty());
    }

    #[test]
    fn apply_white_balance_to_roll_changes_only_the_other_frames() {
        let mut roll = roll(3);
        roll.frames[1].overrides.exposure = Some(1.0);
        Command::set_white_balance(&roll, 1, 0.3, -0.2).apply(&mut roll);
        roll.frames[2].overrides.temperature = Some(0.3);
        roll.frames[2].overrides.tint = Some(-0.2);

        let command = Command::apply_white_balance_to_roll(&roll, 1).unwrap();

        assert_eq!(command.affected_frames(&roll), [0]);
        let mut changed = roll.clone();
        command.clone().apply(&mut changed);
        assert_eq!(changed.frames[0].overrides.tint, Some(-0.2));
        assert_eq!(changed.frames[0].overrides.exposure, None);
    }

    #[test]
    fn apply_corrections_to_the_selection_is_one_undo_step() {
        let mut roll = roll(4);
        roll.frames[0].overrides.exposure = Some(-0.5);
        roll.frames[0].overrides.temperature = Some(0.4);
        let before = roll.clone();
        let mut history = History::default();

        let command = Command::apply_corrections_to(&roll, 0, [0, 2, 3]).unwrap();
        let affected = history.apply(&mut roll, command);

        assert_eq!(affected, Some(vec![2, 3]));
        assert_eq!(roll.frames[3].overrides.temperature, Some(0.4));
        assert!(roll.frames[1].overrides.is_empty());
        history.undo(&mut roll);
        assert_eq!(roll, before);
    }

    #[test]
    fn apply_to_roll_of_a_detected_crop_keeps_the_position_of_each_frame() {
        let mut roll = roll(3);
        roll.frames[0].geometry = Some(FrameGeometry::for_test(rect(0.11, 0.13, 0.78, 0.74), 0.2));
        roll.frames[1].geometry = Some(FrameGeometry::for_test(rect(0.15, 0.13, 0.78, 0.74), 0.0));
        roll.frames[0].overrides.crop = Some(rect(0.1, 0.12, 0.8, 0.76));
        roll.frames[0].overrides.rotation = Some(0.4);

        let mut command = Command::apply_to_roll(&roll, 0).unwrap();
        command.apply(&mut roll);

        assert!(roll.frames[0].overrides.is_empty());
        let (crop, angle) = effective_params(&roll, &roll.frames[1]).crop.unwrap();
        assert!((crop.x - 0.14).abs() < 1e-6 && (crop.width - 0.8).abs() < 1e-6);
        assert!((angle - 0.2).abs() < 1e-6);
        // A frame without detection gets the absolute crop.
        let undetected = effective_params(&roll, &roll.frames[2]).crop;
        assert_eq!(undetected, Some((rect(0.1, 0.12, 0.8, 0.76), 0.4)));
    }

    #[test]
    fn apply_to_roll_without_detection_sets_the_absolute_crop() {
        let mut roll = roll(2);
        roll.frames[0].overrides.crop = Some(rect(0.1, 0.1, 0.8, 0.8));

        Command::apply_to_roll(&roll, 0).unwrap().apply(&mut roll);

        assert_eq!(roll.crop, Some(rect(0.1, 0.1, 0.8, 0.8)));
        assert_eq!(roll.crop_offset, None);
    }

    #[test]
    fn apply_to_roll_without_overrides_does_nothing() {
        let mut roll = roll(1);
        // Manual dust spots belong to one frame, so they are no roll value.
        roll.frames[0]
            .overrides
            .manual_dust
            .added
            .push(inverso_project::DustSpot {
                x: 0.5,
                y: 0.5,
                radius: 0.01,
            });

        assert_eq!(Command::apply_to_roll(&roll, 0), None);
        assert_eq!(Command::apply_to_roll(&roll, 5), None);
    }

    #[test]
    fn paste_keeps_the_manual_dust_spots_of_each_frame() {
        let mut roll = roll(2);
        let spot = |x| inverso_project::DustSpot {
            x,
            y: 0.5,
            radius: 0.01,
        };
        roll.frames[0].overrides.exposure = Some(0.5);
        roll.frames[0].overrides.manual_dust.added.push(spot(0.1));
        roll.frames[1].overrides.manual_dust.added.push(spot(0.9));
        roll.frames[0].overrides.mirror = true;
        roll.frames[1].overrides.orientation = Some(Orientation::Cw90);
        roll.frames[0].overrides.defects = Some(Default::default());
        let copied = roll.frames[0].overrides.clone();

        Command::paste(&roll, [1], &copied).apply(&mut roll);

        let pasted = &roll.frames[1].overrides;
        assert_eq!(pasted.exposure, Some(0.5));
        assert_eq!(pasted.manual_dust.added, vec![spot(0.9)]);
        // The defect detection is per frame too.
        assert_eq!(pasted.defects, None);
        // The orientation and the mirror also belong to one image.
        assert_eq!(
            (pasted.orientation, pasted.mirror),
            (Some(Orientation::Cw90), false)
        );
    }

    #[test]
    fn reset_keeps_the_orientation_and_the_mirror() {
        let mut roll = roll(1);
        let overrides = &mut roll.frames[0].overrides;
        (overrides.exposure, overrides.orientation, overrides.mirror) =
            (Some(0.5), Some(Orientation::Cw270), true);
        overrides.defects = Some(Default::default());
        overrides.manual_dust.added.push(inverso_project::DustSpot {
            x: 0.5,
            y: 0.5,
            radius: 0.01,
        });

        Command::reset(&roll, [0]).apply(&mut roll);

        let reset = &roll.frames[0].overrides;
        assert_eq!(reset.exposure, None);
        // Reset turns the detection off and clears the manual spots.
        assert_eq!(reset.defects, None);
        assert!(reset.manual_dust.is_empty());
        assert_eq!(
            (reset.orientation, reset.mirror),
            (Some(Orientation::Cw270), true)
        );
    }

    #[test]
    fn metadata_edit_undoes_and_changes_no_frame() {
        let mut roll = roll(2);
        let mut history = History::default();
        let metadata = RollMetadata {
            author: "A. Photographer".into(),
            ..RollMetadata::default()
        };

        let affected = history.apply(&mut roll, Command::set_metadata(metadata.clone()));

        assert_eq!(affected, Some(Vec::new()));
        assert_eq!(roll.metadata, metadata);
        assert_eq!(history.undo(&mut roll), Some(Vec::new()));
        assert_eq!(roll.metadata, RollMetadata::default());
    }
}
