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
    OpenFile,
    OpenFolder,
    /// Result of a file dialog: `None` if the user cancelled it.
    Picked(Option<Result<PathBuf, String>>),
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
            // shortcut: temporary file and folder buttons, so files open on Wayland (no drag and drop); the roll import replaces them.
            Message::OpenFile => Action::Run(Task::perform(
                async {
                    let file = rfd::AsyncFileDialog::new()
                        .set_title("Open a scan")
                        .pick_file()
                        .await?;
                    Some(Ok(file.path().to_path_buf()))
                },
                Message::Picked,
            )),
            Message::OpenFolder => Action::Run(Task::perform(
                async {
                    let folder = rfd::AsyncFileDialog::new()
                        .set_title("Open the first scan of a folder")
                        .pick_folder()
                        .await?;
                    Some(first_scan(folder.path()))
                },
                Message::Picked,
            )),
            Message::Picked(None) => Action::None,
            Message::Picked(Some(Ok(file))) => Action::Run(self.load(file)),
            Message::Picked(Some(Err(error))) => Action::Error(error),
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
            Content::Empty => center(text("Open a scan file or a folder.")).into(),
            Content::Loading => center(text("Loading…")).into(),
            Content::Loaded(handle) => image::viewer(handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        };
        let toolbar = row![
            button("Back to roll grid").on_press(Message::BackToGrid),
            button("Open file…").on_press(Message::OpenFile),
            button("Open folder…").on_press(Message::OpenFolder),
        ]
        .spacing(8);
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

/// Returns the first file in `folder`, sorted by name, with the extension of a
/// supported scan format.
fn first_scan(folder: &Path) -> Result<PathBuf, String> {
    let entries = std::fs::read_dir(folder)
        .map_err(|error| format!("cannot read the folder {}: {error}", folder.display()))?;
    entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_file() && inverso_engine::has_supported_extension(path))
        .min()
        .ok_or_else(|| format!("no supported scan file in {}", folder.display()))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_scan_takes_first_supported_file_by_name() {
        let dir = std::env::temp_dir().join(format!("inverso-first-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a-folder.tif")).unwrap();
        for name in ["notes.txt", "frame-02.RAF", "frame-03.tif"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        assert_eq!(first_scan(&dir), Ok(dir.join("frame-02.RAF")));

        std::fs::remove_file(dir.join("frame-02.RAF")).unwrap();
        std::fs::remove_file(dir.join("frame-03.tif")).unwrap();
        assert!(first_scan(&dir).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
