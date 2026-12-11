//! Start screen: make a new roll or open a project.

use iced::widget::{button, center, column, text};
use iced::{Center, Element};

use super::{Action, Destination};

#[derive(Debug, Default)]
pub struct State;

#[derive(Debug, Clone)]
pub enum Message {
    NewRoll,
    OpenProject,
    OpenSettings,
}

impl State {
    pub fn update(&mut self, message: Message) -> Action<Message> {
        // shortcut: "Open project" goes to the empty roll grid; it loads a project file when project load exists.
        Action::Navigate(match message {
            Message::NewRoll => Destination::RollSettings,
            Message::OpenProject => Destination::RollGrid,
            Message::OpenSettings => Destination::Settings,
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        center(
            column![
                text("Inverso").size(32),
                button("New roll").on_press(Message::NewRoll),
                button("Open project").on_press(Message::OpenProject),
                button("Settings").on_press(Message::OpenSettings),
            ]
            .spacing(12)
            .align_x(Center),
        )
        .into()
    }
}
