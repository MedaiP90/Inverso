//! Single-frame view. For now it shows one decoded scan file with zoom and pan.

use std::path::{Path, PathBuf};

use iced::widget::{button, center, column, image, row, text};
use iced::{Element, Length, Task};

use super::{Action, Destination};
use crate::preview::to_rgba_preview;

/// What the screen shows.
#[derive(Debug, Default)]
enum Content {
    #[default]
    Empty,
    Loading,
    Loaded(image::Handle),
}

#[derive(Debug, Default)]
pub struct State {
    /// The file of the last load request. Results for other files are stale.
    file: Option<PathBuf>,
    content: Content,
}

#[derive(Debug, Clone)]
pub enum Message {
    BackToGrid,
    Loaded(PathBuf, Result<image::Handle, String>),
}

impl State {
    /// Makes the screen and starts to decode `file` on a background thread,
    /// so the UI stays responsive.
    pub fn open(file: PathBuf) -> (Self, Task<Message>) {
        let mut state = Self::default();
        let task = state.load(file);
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::BackToGrid => Action::Navigate(Destination::RollGrid),
            Message::Loaded(file, _) if self.file.as_ref() != Some(&file) => Action::None,
            Message::Loaded(_, Ok(handle)) => {
                self.content = Content::Loaded(handle);
                Action::None
            }
            Message::Loaded(_, Err(error)) => {
                self.content = Content::Empty;
                Action::Error(error)
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let content: Element<'_, Message> = match &self.content {
            Content::Empty => center(text("No frame.")).into(),
            Content::Loading => center(text("Loading…")).into(),
            Content::Loaded(handle) => image::viewer(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        };
        let toolbar = row![button("Back to roll grid").on_press(Message::BackToGrid)];
        column![toolbar, content].spacing(8).padding(8).into()
    }
}

impl State {
    /// Starts to decode `file` on a background thread, so the UI stays responsive.
    fn load(&mut self, file: PathBuf) -> Task<Message> {
        tracing::info!(file = %file.display(), "loading frame");
        self.file = Some(file.clone());
        self.content = Content::Loading;
        let task_file = file.clone();
        Task::perform(async move { decode_preview(&task_file) }, move |result| {
            Message::Loaded(file, result)
        })
    }
}

// shortcut: shows the decoded scan, not the converted positive; use the engine render when the app has an analyzed roll.
fn decode_preview(file: &Path) -> Result<image::Handle, String> {
    let frame = inverso_engine::load_frame(file).map_err(|error| {
        let message = format!("{:#}", anyhow::Error::new(error));
        tracing::error!("{message}");
        message
    })?;
    let preview = to_rgba_preview(&frame.camera_image.image);
    Ok(image::Handle::from_rgba(
        preview.width,
        preview.height,
        preview.pixels,
    ))
}
