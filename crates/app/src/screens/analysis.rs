//! Analysis of the roll, with progress.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use iced::futures::Stream;
use iced::futures::channel::mpsc;
use iced::widget::{button, center, column, image, progress_bar, text};
use iced::{Center, Element, Task, task};
use inverso_engine::{Analysis, Engine, Progress, Step};
use inverso_project::Roll;

use super::{Action, Destination};
use crate::preview::encoded_to_rgba;

/// Long side of the roll grid thumbnails in pixels.
const THUMBNAIL_LONG_SIDE: usize = 320;

/// State of the analysis screen.
#[derive(Debug, Default)]
pub struct State {
    progress: Option<Progress>,
    /// The error that stopped the analysis.
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    /// Stops the stream of the analysis when the screen closes, so a late
    /// result cannot reach a newer analysis.
    _task: Option<task::Handle>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Cancel,
    Event(Event),
}

/// Message from the background analysis.
#[derive(Debug, Clone)]
pub enum Event {
    Progress(Progress),
    /// The analysis ended: the analyzed roll, or the text of the error.
    Done(Result<Box<Analyzed>, String>),
}

/// A roll after the analysis, with the thumbnails and the frame errors.
#[derive(Debug, Clone)]
pub struct Analyzed {
    pub roll: Roll,
    /// Thumbnails of the frames that did not fail, with their index.
    pub thumbnails: Vec<(usize, image::Handle)>,
    /// Frames that failed, with their index and the error text.
    pub failures: Vec<(usize, String)>,
}

impl Analyzed {
    fn new(roll: Roll, analysis: Analysis) -> Self {
        let thumbnails = analysis
            .thumbnails
            .iter()
            .map(|(index, thumbnail)| {
                let rgba = encoded_to_rgba(thumbnail);
                let handle = image::Handle::from_rgba(rgba.width, rgba.height, rgba.pixels);
                (*index, handle)
            })
            .collect();
        let failures = analysis
            .failures
            .into_iter()
            .map(|failure| (failure.index, error_text(failure.error)))
            .collect();
        Self {
            roll,
            thumbnails,
            failures,
        }
    }
}

impl State {
    /// Starts the analysis of `roll` in the background.
    pub fn start(roll: Roll) -> (Self, Task<Message>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let stream = analyze(roll, Arc::clone(&cancel));
        let (task, handle) = Task::run(stream, Message::Event).abortable();
        let state = Self {
            cancel,
            _task: Some(handle.abort_on_drop()),
            ..Self::default()
        };
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Cancel => {
                self.cancel.store(true, Ordering::Relaxed);
                Action::Navigate(Destination::RollSettings)
            }
            Message::Event(Event::Progress(progress)) => {
                self.progress = Some(progress);
                Action::None
            }
            Message::Event(Event::Done(Ok(analyzed))) => Action::Analyzed(analyzed),
            Message::Event(Event::Done(Err(error))) => {
                self.error = Some(error);
                Action::None
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let (status, back) = match (&self.error, self.progress) {
            (Some(error), _) => (error.clone(), "Back"),
            (None, Some(progress)) => (progress_text(progress), "Cancel"),
            (None, None) => ("Starting…".to_owned(), "Cancel"),
        };
        let fraction = self.progress.map_or(0.0, |progress| {
            progress.done as f32 / progress.total.max(1) as f32
        });
        center(
            column![
                text("Analysis").size(24),
                progress_bar(0.0..=1.0, fraction),
                text(status),
                button(back).on_press(Message::Cancel),
            ]
            .spacing(12)
            .max_width(480)
            .align_x(Center),
        )
        .into()
    }
}

/// Runs the analysis on its own thread, because the CPU work must not block
/// the async executor of the window. The stream gives the progress and ends
/// with [`Event::Done`].
pub fn analyze(mut roll: Roll, cancel: Arc<AtomicBool>) -> impl Stream<Item = Event> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let result = Engine::default().analyze(
            &mut roll,
            Some(THUMBNAIL_LONG_SIDE),
            // The send fails only when the screen is closed: then nobody
            // needs the event.
            |progress| _ = sender.unbounded_send(Event::Progress(progress)),
            &cancel,
        );
        let done = result
            .map(|analysis| Box::new(Analyzed::new(roll, analysis)))
            .map_err(error_text);
        _ = sender.unbounded_send(Event::Done(done));
    });
    receiver
}

fn progress_text(progress: Progress) -> String {
    let step = match progress.step {
        Step::Decode => "Decoding",
        Step::Detect => "Detecting frames",
        Step::Statistics => "Statistics",
        Step::Thumbnails => "Thumbnails",
        Step::Export => "Exporting",
    };
    format!("{step}: frame {} of {}", progress.done, progress.total)
}

/// The error with all its causes, on one line.
fn error_text(error: impl std::error::Error + Send + Sync + 'static) -> String {
    format!("{:#}", anyhow::Error::new(error))
}

#[cfg(test)]
mod tests {
    use iced::futures::StreamExt;
    use iced::futures::executor::block_on;
    use inverso_core::{LinearImage, OutputColorSpace};
    use inverso_io::TiffOptions;
    use inverso_project::{FilmFormat, FilmType, Frame};

    use super::*;

    /// A roll of two small negatives with a gradient, written as TIFF files.
    fn synthetic_roll(dir: &std::path::Path) -> Roll {
        let (width, height) = (240, 160);
        let frames = (0..2)
            .map(|i| {
                let data = (0..width * height)
                    .flat_map(|p| {
                        let x = (p % width) as f32 / width as f32;
                        [0.2 + 0.6 * x, 0.15 + 0.4 * x, 0.1 + 0.2 * x]
                    })
                    .collect();
                let image = LinearImage::try_new(width, height, data).unwrap();
                let path = dir.join(format!("{i}.tif"));
                inverso_io::export_tiff16(
                    &image,
                    OutputColorSpace::Srgb,
                    &path,
                    &[],
                    TiffOptions::default(),
                )
                .unwrap();
                Frame::new(i + 1, path)
            })
            .collect();
        Roll::new(FilmType::C41, FilmFormat::Mm35, frames)
    }

    #[test]
    fn stream_ends_with_the_analyzed_roll() {
        let dir = std::env::temp_dir().join(format!("inverso-app-analysis-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let roll = synthetic_roll(&dir);

        let events: Vec<Event> =
            block_on(analyze(roll, Arc::new(AtomicBool::new(false))).collect());

        let (last, progress) = events.split_last().unwrap();
        assert!(
            progress
                .iter()
                .all(|event| matches!(event, Event::Progress(_)))
        );
        let Event::Done(Ok(analyzed)) = last else {
            panic!("the stream must end with the roll: {last:?}");
        };
        assert!(analyzed.roll.c41.is_some());
        assert_eq!(analyzed.thumbnails.len(), 2);
        assert!(analyzed.failures.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancel_ends_the_stream_with_an_error() {
        let dir = std::env::temp_dir().join(format!("inverso-app-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let roll = synthetic_roll(&dir);

        let events: Vec<Event> = block_on(analyze(roll, Arc::new(AtomicBool::new(true))).collect());

        assert!(matches!(events.as_slice(), [Event::Done(Err(_))]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
