//! Annotation window: shows one proxy with the crop overlay.

use std::collections::BTreeSet;

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{button, center, column, image, responsive, row, stack, text};
use iced::{ContentFit, Element, Length, Point, Rectangle, Size, Subscription, Task, window};
use inverso_app::widgets::{Crop, CropEvent, CropOverlay};
use inverso_testdata::FrameAnnotation;

use crate::roll::{AnnotationMap, Roll, save_annotations};

/// State of the annotation window.
#[derive(Debug)]
pub struct State {
    roll: Roll,
    annotations: AnnotationMap,
    /// Index of the frame on screen.
    index: usize,
    /// Frames that the user accepted or changed in this session. The state
    /// is not saved: a review is one session, so the file format stays as it is.
    reviewed: BTreeSet<String>,
    overlay: CropOverlay,
    /// Result of the last save, shown to the user.
    status: String,
    /// True after a save failed at close, so a second close quits without saving.
    close_failed: bool,
}

/// Events of the annotation window.
#[derive(Debug, Clone)]
pub enum Message {
    Crop(CropEvent),
    /// Accepts the frame on screen without a change and shows the next one.
    Reviewed,
    Next,
    Previous,
    Save,
    CloseRequested(window::Id),
}

impl State {
    /// Makes the start state with the saved annotations of the roll.
    pub fn new(roll: Roll, annotations: AnnotationMap) -> Self {
        let mut state = Self {
            roll,
            annotations,
            index: 0,
            reviewed: BTreeSet::new(),
            overlay: CropOverlay::default(),
            status: String::new(),
            close_failed: false,
        };
        state.show_frame(0);
        state
    }

    pub fn title(&self) -> String {
        let missing: Vec<&str> = self
            .roll
            .frames
            .iter()
            .map(|frame| frame.name.as_str())
            .filter(|name| !self.reviewed.contains(*name))
            .collect();
        let progress = if missing.is_empty() {
            "all frames reviewed".to_owned()
        } else {
            format!("not reviewed: {}", missing.join(", "))
        };
        format!(
            "annotate — frame {} ({}/{}) — {progress}",
            self.frame_name(),
            self.index + 1,
            self.roll.frames.len()
        )
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Crop(CropEvent::Released) => {}
            Message::Crop(CropEvent::Changed(crop)) => {
                self.overlay.set_crop(crop);
                self.edit(|annotation| {
                    annotation.crop = to_dataset_crop(crop);
                    annotation.rotation_deg = crop.angle_degrees;
                });
            }
            Message::Reviewed => {
                self.edit(|_| {});
                if self.index + 1 < self.roll.frames.len() {
                    self.go_to(self.index + 1);
                } else {
                    self.save();
                }
            }
            Message::Next => self.go_to(self.index + 1),
            Message::Previous => self.go_to(self.index.saturating_sub(1)),
            Message::Save => {
                self.save();
            }
            Message::CloseRequested(id) => {
                if self.save() || self.close_failed {
                    return window::close(id);
                }
                self.close_failed = true;
                self.status.push_str(" Close again to quit without saving.");
            }
        }
        Task::none()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let controls = row![
            button("Previous (←)").on_press(Message::Previous),
            button("Next (→)").on_press(Message::Next),
            button("Reviewed (Enter)").on_press(Message::Reviewed),
            button("Save (S)").on_press(Message::Save),
            text(&self.status),
        ]
        .spacing(12)
        .align_y(iced::Alignment::Center);

        column![responsive(|size| self.image_view(size)), controls]
            .spacing(8)
            .padding(8)
            .into()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            keyboard::listen().filter_map(shortcut),
            window::close_requests().map(Message::CloseRequested),
        ])
    }

    /// Shows the proxy at the largest size that fits, with the crop overlay
    /// on exactly the image area.
    fn image_view(&self, available: Size) -> Element<'_, Message> {
        let frame = &self.roll.frames[self.index];
        let scale =
            (available.width / frame.width as f32).min(available.height / frame.height as f32);
        let image = image(frame.image.clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .content_fit(ContentFit::Fill);
        center(
            stack![image, self.overlay.view().map(Message::Crop)]
                .width(frame.width as f32 * scale)
                .height(frame.height as f32 * scale),
        )
        .into()
    }

    fn frame_name(&self) -> &str {
        &self.roll.frames[self.index].name
    }

    /// Returns the annotation of the frame on screen, or the start values.
    fn current(&self) -> FrameAnnotation {
        self.annotations
            .get(self.frame_name())
            .cloned()
            .unwrap_or_else(|| start_annotation(self.frame_name()))
    }

    /// Changes the annotation of the frame on screen. The frame counts as
    /// annotated and reviewed from its first change.
    fn edit(&mut self, change: impl FnOnce(&mut FrameAnnotation)) {
        let name = self.frame_name().to_owned();
        self.reviewed.insert(name.clone());
        let annotation = self
            .annotations
            .entry(name)
            .or_insert_with_key(|name| start_annotation(name));
        change(annotation);
    }

    /// Saves, then shows the frame at `index` if it exists.
    fn go_to(&mut self, index: usize) {
        if index < self.roll.frames.len() && index != self.index {
            self.save();
            self.show_frame(index);
        }
    }

    fn show_frame(&mut self, index: usize) {
        self.index = index;
        let annotation = self.current();
        self.overlay.set_crop(Crop {
            rect: Rectangle::new(
                Point::new(annotation.crop.x, annotation.crop.y),
                Size::new(annotation.crop.width, annotation.crop.height),
            ),
            angle_degrees: annotation.rotation_deg,
        });
    }

    /// Writes `annotations.json` and returns true on success. A failure keeps
    /// the annotations in memory and shows the error.
    fn save(&mut self) -> bool {
        match save_annotations(&self.roll.annotations_path, &self.annotations) {
            Ok(()) => {
                self.status = format!("Saved {} frames.", self.annotations.len());
                true
            }
            Err(error) => {
                tracing::error!("{error:#}");
                self.status = format!("Save failed: {error:#}.");
                false
            }
        }
    }
}

/// Start values of a frame: the default crop of the overlay.
fn start_annotation(name: &str) -> FrameAnnotation {
    let crop = Crop::default();
    FrameAnnotation {
        frame: name.to_owned(),
        crop: to_dataset_crop(crop),
        rotation_deg: crop.angle_degrees,
    }
}

fn to_dataset_crop(crop: Crop) -> inverso_testdata::Crop {
    inverso_testdata::Crop {
        x: crop.rect.x,
        y: crop.rect.y,
        width: crop.rect.width,
        height: crop.rect.height,
    }
}

/// Maps the keyboard shortcuts: arrows for next/previous, Enter reviewed, S save.
fn shortcut(event: keyboard::Event) -> Option<Message> {
    let keyboard::Event::KeyPressed { key, .. } = event else {
        return None;
    };
    match key.as_ref() {
        Key::Named(Named::ArrowRight | Named::ArrowDown) => Some(Message::Next),
        Key::Named(Named::ArrowLeft | Named::ArrowUp) => Some(Message::Previous),
        Key::Named(Named::Enter) => Some(Message::Reviewed),
        Key::Character(c) if c.eq_ignore_ascii_case("s") => Some(Message::Save),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use iced::widget::image;

    use super::*;
    use crate::roll::Frame;

    fn state(path: &str) -> State {
        let frame = |name: &str| Frame {
            name: name.to_owned(),
            image: image::Handle::from_rgba(1, 1, vec![0; 4]),
            width: 1,
            height: 1,
        };
        let roll = Roll {
            annotations_path: std::env::temp_dir().join(path),
            frames: vec![frame("01"), frame("02")],
        };
        let mut annotations = AnnotationMap::new();
        annotations.insert("01".into(), start_annotation("01"));
        State::new(roll, annotations)
    }

    #[test]
    fn reviewed_accepts_the_frame_without_a_change_and_shows_the_next() {
        let mut state = state("inverso-annotate-reviewed.json");
        let before = state.annotations.clone();
        assert!(state.title().ends_with("not reviewed: 01, 02"));

        let _ = state.update(Message::Reviewed);

        assert_eq!(state.index, 1);
        assert!(state.title().ends_with("not reviewed: 02"));
        assert_eq!(state.annotations["01"], before["01"]);
        // A frame without an annotation gets the start values when accepted.
        let _ = state.update(Message::Reviewed);
        std::fs::remove_file(&state.roll.annotations_path).unwrap();
        assert!(state.title().ends_with("all frames reviewed"));
        assert_eq!(state.annotations["02"], start_annotation("02"));
    }

    #[test]
    fn a_change_marks_the_frame_as_reviewed() {
        let mut state = state("inverso-annotate-changed.json");

        let _ = state.update(Message::Crop(CropEvent::Changed(Crop::default())));

        assert!(state.title().ends_with("not reviewed: 02"));
    }
}
