//! App settings dialog. It opens over any screen and shows the settings of
//! the app state directly, so it has no state of its own: each change saves
//! the settings at once.

use std::path::{Path, PathBuf};

use iced::widget::{Row, button, column, row, space, text, toggler};
use iced::{Element, Fill, Task};

use inverso_engine::GpuMode;

use super::{Action, Destination, file_dialog};
use crate::settings::Settings;
use crate::theme::{self, Icon, MONO, MUTED, icon, icon_button, section_label};

/// Width of the dialog.
const WIDTH: f32 = 560.0;
/// Width of the Off / Auto / On control.
const GPU_MODE_WIDTH: f32 = 180.0;

#[derive(Debug, Clone)]
pub enum Message {
    Close,
    AutoSaveToggled(bool),
    CheckFirstToggled(bool),
    /// Opens the dialog that chooses the default folder.
    ChooseFolder,
    /// The folder that the user chose, `None` on cancel.
    FolderChosen(Option<PathBuf>),
    /// The file dialogs start where the system chooses.
    FolderCleared,
    GpuModeChosen(GpuMode),
    /// Opens the dialog that edits the preset library.
    ManagePresets,
    /// Opens the "About Inverso" dialog.
    About,
}

/// Applies `message` to a copy of `settings`. A change asks the app to save
/// the copy.
pub fn update(message: Message, settings: &Settings) -> Action<Message> {
    let mut changed = settings.clone();
    match message {
        Message::Close => return Action::Back,
        Message::AutoSaveToggled(auto_save) => changed.auto_save = auto_save,
        Message::CheckFirstToggled(first) => changed.frames_to_check_first = first,
        Message::ChooseFolder => {
            let dialog = file_dialog("Default folder", settings.default_folder.as_deref());
            return Action::Run(Task::perform(dialog.pick_folder(), |folder| {
                Message::FolderChosen(folder.map(|folder| folder.path().to_path_buf()))
            }));
        }
        Message::FolderChosen(None) => return Action::None,
        Message::FolderChosen(Some(folder)) => changed.default_folder = Some(folder),
        Message::FolderCleared => changed.default_folder = None,
        Message::GpuModeChosen(mode) => changed.gpu = mode,
        Message::ManagePresets => return Action::Navigate(Destination::Presets),
        Message::About => return Action::Navigate(Destination::About),
    }
    Action::SaveSettings(changed)
}

/// The dialog for `settings`, stored at `path`. `gpu_status` tells which
/// GPU the app uses, or why it uses the CPU.
pub fn view<'a>(
    settings: &'a Settings,
    path: Option<&'a Path>,
    gpu_status: String,
) -> Element<'a, Message> {
    let order = if settings.frames_to_check_first {
        "Frames to check first, then the other frames."
    } else {
        "Roll order. The \"Check\" badge marks the frames to check."
    };
    let options = column![
        section_label("Project"),
        option(
            "Save the project automatically",
            "Saves the open roll 1 s after each change.",
            settings.auto_save,
            Message::AutoSaveToggled,
        ),
        default_folder(settings.default_folder.as_deref()),
        space().height(14),
        section_label("Roll grid"),
        option(
            "Show the frames to check first",
            order,
            settings.frames_to_check_first,
            Message::CheckFirstToggled,
        ),
        space().height(14),
        section_label("Processing"),
        gpu_mode(settings.gpu, gpu_status),
        space().height(14),
        section_label("Metadata"),
        manage_presets(),
    ];

    let file = path.map_or_else(
        || "Not saved: the system has no config folder".to_owned(),
        |path| format!("{} · v{}", path.display(), settings.version),
    );
    let footer = row![
        text(file).font(MONO).size(12).color(MUTED).width(Fill),
        icon_button(Icon::Info, "About", Some(Message::About)),
        button("Done")
            .style(button::primary)
            .on_press(Message::Close),
    ]
    .spacing(12)
    .align_y(iced::Center);

    theme::dialog(Icon::Settings, "Settings", WIDTH, options, footer)
}

/// The default folder of the file dialogs, with the buttons that choose it
/// and that go back to the system choice.
fn default_folder(folder: Option<&Path>) -> Element<'_, Message> {
    let shown = folder.map_or_else(
        || "The system chooses where the file dialogs start.".to_owned(),
        |folder| folder.display().to_string(),
    );
    let clear = folder.map(|_| {
        button(icon(Icon::X))
            .style(button::text)
            .on_press(Message::FolderCleared)
    });
    column![
        row![
            column![
                text("Default folder").size(14),
                text(shown).font(MONO).size(12).color(MUTED),
            ]
            .spacing(2)
            .width(Fill),
        ]
        .push(clear)
        .push(icon_button(
            Icon::FolderOpen,
            "Choose",
            Some(Message::ChooseFolder)
        ))
        .spacing(8)
        .align_y(iced::Center)
        .padding([12, 0]),
        theme::rule(),
    ]
    .into()
}

/// The button that opens the preset library.
fn manage_presets<'a>() -> Element<'a, Message> {
    row![
        column![
            text("Presets").size(14),
            text("The cameras, lenses, films, and labs that the metadata form suggests.")
                .size(12)
                .color(MUTED),
        ]
        .spacing(2)
        .width(Fill),
        icon_button(
            Icon::BookMarked,
            "Manage presets",
            Some(Message::ManagePresets)
        ),
    ]
    .spacing(16)
    .align_y(iced::Center)
    .padding([12, 0])
    .into()
}

/// The GPU processing choice, with the GPU in use or the reason for the CPU.
fn gpu_mode<'a>(mode: GpuMode, status: String) -> Element<'a, Message> {
    let choices = GpuMode::ALL.map(|choice| {
        let label = match choice {
            GpuMode::Off => "Off",
            GpuMode::Auto => "Auto",
            GpuMode::On => "On",
        };
        theme::segment(label, choice == mode, Message::GpuModeChosen(choice))
    });
    column![
        row![
            column![
                text("GPU processing").size(14),
                text(status).size(12).color(MUTED),
            ]
            .spacing(2)
            .width(Fill),
            Row::with_children(choices).spacing(4).width(GPU_MODE_WIDTH),
        ]
        .spacing(16)
        .align_y(iced::Center)
        .padding([12, 0]),
        theme::rule(),
    ]
    .into()
}

/// One on/off setting with a short description and a separator under it.
fn option<'a>(
    label: &'a str,
    description: &'a str,
    value: bool,
    on_toggle: fn(bool) -> Message,
) -> Element<'a, Message> {
    column![
        row![
            column![
                text(label).size(14),
                text(description).size(12).color(MUTED)
            ]
            .spacing(2)
            .width(Fill),
            toggler(value).on_toggle(on_toggle),
        ]
        .spacing(16)
        .align_y(iced::Center)
        .padding([12, 0]),
        theme::rule(),
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_saves_a_changed_copy() {
        let settings = Settings::default();
        let Action::SaveSettings(changed) = update(Message::CheckFirstToggled(true), &settings)
        else {
            panic!("a toggle must save the settings");
        };
        assert!(changed.frames_to_check_first);
        assert!(!settings.frames_to_check_first);
    }

    #[test]
    fn a_chosen_folder_is_saved_and_clear_removes_it() {
        let settings = Settings::default();
        let folder = PathBuf::from("/scans");
        let Action::SaveSettings(chosen) =
            update(Message::FolderChosen(Some(folder.clone())), &settings)
        else {
            panic!("a chosen folder must save the settings");
        };
        assert_eq!(chosen.default_folder, Some(folder));
        assert!(matches!(
            update(Message::FolderChosen(None), &settings),
            Action::None
        ));
        let Action::SaveSettings(cleared) = update(Message::FolderCleared, &chosen) else {
            panic!("clear must save the settings");
        };
        assert_eq!(cleared.default_folder, None);
    }

    #[test]
    fn a_chosen_gpu_mode_is_saved() {
        let Action::SaveSettings(changed) =
            update(Message::GpuModeChosen(GpuMode::Off), &Settings::default())
        else {
            panic!("a GPU mode must save the settings");
        };
        assert_eq!(changed.gpu, GpuMode::Off);
    }
}
