//! Single-window app: shows one decoded frame with zoom and pan.

use std::path::PathBuf;

use iced::widget::{center, image, text};
use iced::{Element, Event, Length, Subscription, Task, event, window};

use inverso_app::preview::to_rgba_preview;

/// What the window shows.
#[derive(Debug, Default)]
enum Content {
    #[default]
    Empty,
    Loading,
    Loaded(image::Handle),
    Failed(String),
}

/// State of the app window.
#[derive(Debug, Default)]
pub struct State {
    /// The file of the last load request. Results for other files are stale.
    file: Option<PathBuf>,
    content: Content,
}

/// Events of the app.
#[derive(Debug, Clone)]
pub enum Message {
    FileDropped(PathBuf),
    Loaded(PathBuf, Result<image::Handle, String>),
}

impl State {
    /// Makes the start state and loads `file` if there is one.
    pub fn boot(file: Option<PathBuf>) -> (Self, Task<Message>) {
        let mut state = Self::default();
        let task = file.map_or_else(Task::none, |file| state.load(file));
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::FileDropped(file) => self.load(file),
            Message::Loaded(file, result) => {
                if self.file.as_ref() == Some(&file) {
                    self.content = match result {
                        Ok(handle) => Content::Loaded(handle),
                        Err(error) => Content::Failed(error),
                    };
                }
                Task::none()
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        match &self.content {
            Content::Empty => center(text("Drop a RAW or TIFF file here.")).into(),
            Content::Loading => center(text("Loading…")).into(),
            Content::Failed(error) => center(text(error)).into(),
            Content::Loaded(handle) => image::viewer(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        event::listen_with(|event, _status, _window| match event {
            Event::Window(window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
            _ => None,
        })
    }

    /// Starts decoding `file` on a background thread, so the UI stays responsive.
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

fn decode_preview(file: &std::path::Path) -> Result<image::Handle, String> {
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
