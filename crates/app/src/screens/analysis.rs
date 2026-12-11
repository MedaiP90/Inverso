//! Analysis of the roll, with progress.

use iced::widget::{button, center, column, row, text};
use iced::{Center, Element};

use super::{Action, Destination};

#[derive(Debug, Default)]
pub struct State;

#[derive(Debug, Clone)]
pub enum Message {
    Cancel,
    ShowRollGrid,
}

impl State {
    pub fn update(&mut self, message: Message) -> Action<Message> {
        Action::Navigate(match message {
            Message::Cancel => Destination::RollSettings,
            Message::ShowRollGrid => Destination::RollGrid,
        })
    }

    pub fn view(&self) -> Element<'_, Message> {
        center(
            column![
                text("Analysis").size(24),
                row![
                    button("Cancel").on_press(Message::Cancel),
                    button("Show roll grid").on_press(Message::ShowRollGrid),
                ]
                .spacing(12),
            ]
            .spacing(12)
            .align_x(Center),
        )
        .into()
    }
}
