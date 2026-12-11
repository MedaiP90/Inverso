//! Roll grid: thumbnails of all frames of the roll.

use iced::widget::{button, center, column, row, text};
use iced::{Center, Element};

use super::{Action, Destination};

#[derive(Debug, Default)]
pub struct State;

#[derive(Debug, Clone)]
pub enum Message {
    CloseRoll,
    OpenFrame,
}

impl State {
    pub fn update(&mut self, message: Message) -> Action<Message> {
        Action::Navigate(match message {
            Message::CloseRoll => Destination::Welcome,
            Message::OpenFrame => Destination::FrameView,
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        center(
            column![
                text("Roll grid").size(24),
                row![
                    button("Close roll").on_press(Message::CloseRoll),
                    button("Open frame").on_press(Message::OpenFrame),
                ]
                .spacing(12),
            ]
            .spacing(12)
            .align_x(Center),
        )
        .into()
    }
}
