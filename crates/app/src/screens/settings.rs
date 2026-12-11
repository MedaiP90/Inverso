//! App settings screen.

use std::path::PathBuf;

use iced::widget::{button, center, column, text};
use iced::{Center, Element};

use super::Action;
use crate::settings::Settings;

#[derive(Debug)]
pub struct State {
    settings: Settings,
    path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
}

impl State {
    /// Makes the screen for the current `settings`, stored at `path`.
    pub fn new(settings: Settings, path: Option<PathBuf>) -> Self {
        Self { settings, path }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::Back,
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let path = self.path.as_ref().map_or_else(
            || "Settings file: none (no config folder)".to_owned(),
            |path| format!("Settings file: {}", path.display()),
        );
        center(
            column![
                text("Settings").size(24),
                text(format!("Settings version: {}", self.settings.version)),
                text(path),
                button("Back").on_press(Message::Back),
            ]
            .spacing(12)
            .align_x(Center),
        )
        .into()
    }
}
