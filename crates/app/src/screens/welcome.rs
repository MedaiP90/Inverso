//! Start screen: make a new roll or open a project.

use std::path::PathBuf;

use iced::widget::{button, center, column, text};
use iced::{Center, Element, Task};
use inverso_project::PROJECT_FILE_NAME;

use super::{Action, Destination};

#[derive(Debug, Default)]
pub struct State {
    /// Project files that the user opened or saved, the last one first.
    recent_projects: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub enum Message {
    NewRoll,
    OpenProject,
    /// The file that the user chose in the dialog, `None` on cancel.
    ProjectChosen(Option<PathBuf>),
    OpenSettings,
}

impl State {
    /// Makes the welcome screen with the list of `recent_projects`.
    pub fn new(recent_projects: Vec<PathBuf>) -> Self {
        Self { recent_projects }
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::NewRoll => Action::Navigate(Destination::RollSettings),
            Message::OpenProject => Action::Run(Task::perform(
                async {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Open a project")
                        .add_filter("Inverso project", &["toml"])
                        .set_file_name(PROJECT_FILE_NAME)
                        .pick_file()
                        .await?;
                    Some(file.path().to_path_buf())
                },
                Message::ProjectChosen,
            )),
            Message::ProjectChosen(None) => Action::None,
            Message::ProjectChosen(Some(file)) => Action::OpenProject(file),
            Message::OpenSettings => Action::Navigate(Destination::Settings),
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let mut content = column![
            text("Inverso").size(32),
            button("New roll").on_press(Message::NewRoll),
            button("Open project…").on_press(Message::OpenProject),
            button("Settings").on_press(Message::OpenSettings),
        ]
        .spacing(12)
        .align_x(Center);
        if !self.recent_projects.is_empty() {
            content = content.push(text("Recent projects").size(20));
        }
        for file in &self.recent_projects {
            content = content.push(
                button(text(file.display().to_string()))
                    .style(button::text)
                    .on_press(Message::ProjectChosen(Some(file.clone()))),
            );
        }
        center(content).into()
    }
}
