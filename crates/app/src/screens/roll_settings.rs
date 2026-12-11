//! Roll settings: film type, format, flat field, and metadata of a new roll.

use iced::widget::{button, center, column, row, text};
use iced::{Center, Element};

use super::{Action, Destination};

#[derive(Debug, Default)]
pub struct State;

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    StartAnalysis,
}

impl State {
    pub fn update(&mut self, message: Message) -> Action<Message> {
        Action::Navigate(match message {
            Message::Back => Destination::Welcome,
            Message::StartAnalysis => Destination::Analysis,
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        center(
            column![
                text("Roll settings").size(24),
                row![
                    button("Back").on_press(Message::Back),
                    button("Start analysis").on_press(Message::StartAnalysis),
                ]
                .spacing(12),
            ]
            .spacing(12)
            .align_x(Center),
        )
        .into()
    }
}
