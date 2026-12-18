//! Analysis of the roll, with progress. The same screen renders the
//! thumbnails of an opened project, which is already analyzed.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use iced::futures::Stream;
use iced::futures::channel::mpsc;
use iced::widget::{button, center, column, image, row, text};
use iced::{Center, Element, Task, task};
use inverso_core::LinearImage;
use inverso_engine::{Analysis, Engine, EngineError, Progress, Step};
use inverso_project::Roll;

use super::{Action, Destination, error_text};
use crate::preview::encoded_to_rgba;
use crate::theme::{AMBER, Icon, SANS_SEMIBOLD, icon, readout};
use crate::widgets::film_progress;

/// Long side of the roll grid thumbnails in pixels.
const THUMBNAIL_LONG_SIDE: usize = 320;

/// State of the analysis screen.
#[derive(Debug, Default)]
pub struct State {
    progress: Option<Progress>,
    /// The error that stopped the analysis.
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    /// Cancel goes back to the welcome screen (opened project), not to the
    /// roll settings form (new roll).
    opened_project: bool,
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
            .map(|(index, thumbnail)| (*index, thumbnail_handle(thumbnail)))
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
    /// Starts the analysis of `roll` with `engine` in the background.
    pub fn start(roll: Roll, engine: Engine) -> (Self, Task<Message>) {
        let cancel = Arc::new(AtomicBool::new(false));
        Self::run(analyze(roll, engine, Arc::clone(&cancel)), cancel, false)
    }

    /// Renders the thumbnails of the analyzed `roll` of an opened project
    /// with `engine` in the background. The analysis does not run again.
    pub fn open(roll: Roll, engine: Engine) -> (Self, Task<Message>) {
        let cancel = Arc::new(AtomicBool::new(false));
        Self::run(
            render_thumbnails(roll, engine, Arc::clone(&cancel)),
            cancel,
            true,
        )
    }

    fn run(
        stream: impl Stream<Item = Event> + Send + 'static,
        cancel: Arc<AtomicBool>,
        opened_project: bool,
    ) -> (Self, Task<Message>) {
        let (task, handle) = Task::run(stream, Message::Event).abortable();
        let state = Self {
            cancel,
            opened_project,
            _task: Some(handle.abort_on_drop()),
            ..Self::default()
        };
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Cancel => {
                self.cancel.store(true, Ordering::Relaxed);
                Action::Navigate(if self.opened_project {
                    Destination::Welcome
                } else {
                    Destination::RollSettings
                })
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
        let title = if self.opened_project {
            "Opening the project"
        } else {
            "Analysis"
        };
        let counter = self.progress.map_or_else(
            || "--".to_owned(),
            |progress| format!("{:02} / {:02}", progress.done, progress.total),
        );
        center(
            column![
                text(title).size(24).font(SANS_SEMIBOLD),
                readout(counter, 44.0),
                film_progress(fraction, AMBER),
                text(status),
                button(row![icon(Icon::X), text(back)].spacing(6).align_y(Center))
                    .on_press(Message::Cancel),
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
pub fn analyze(
    mut roll: Roll,
    engine: Engine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Event> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let result = engine.analyze(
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

/// Renders a thumbnail of each frame of the analyzed `roll` on its own
/// thread, several frames at the same time. A frame that cannot render, for
/// example because its scan file is missing, becomes a frame error; the
/// other frames continue.
pub fn render_thumbnails(
    roll: Roll,
    engine: Engine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Event> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let frames: Vec<usize> = (0..roll.frames.len()).collect();
        let results = Mutex::new(Vec::with_capacity(frames.len()));
        let outcome = engine.render_thumbnails(
            &roll,
            &frames,
            THUMBNAIL_LONG_SIDE,
            |progress| _ = sender.unbounded_send(Event::Progress(progress)),
            &cancel,
            |index, result| {
                let result = result
                    .map(|image| thumbnail_handle(&image))
                    .map_err(error_text);
                results
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push((index, result));
            },
        );
        let done = outcome.map_err(error_text).map(|()| {
            let mut results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
            results.sort_unstable_by_key(|(index, _)| *index);
            let mut analyzed = Analyzed {
                roll,
                thumbnails: Vec::new(),
                failures: Vec::new(),
            };
            for (index, result) in results {
                match result {
                    Ok(thumbnail) => analyzed.thumbnails.push((index, thumbnail)),
                    Err(error) => analyzed.failures.push((index, error)),
                }
            }
            Box::new(analyzed)
        });
        _ = sender.unbounded_send(Event::Done(done));
    });
    receiver
}

/// A thumbnail that rendered again after an edit: the frame index, the
/// edit generation that the render used, and the thumbnail or the error.
pub type Rerendered = (usize, u64, Result<image::Handle, String>);

/// Renders the thumbnails of `frames` (frame index and edit generation)
/// again with `engine` on its own thread, several frames at the same time.
/// Each thumbnail comes as soon as it is ready. A set `cancel` stops it
/// before the next frame.
pub fn rerender_thumbnails(
    roll: Roll,
    frames: Vec<(usize, u64)>,
    engine: Engine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Rerendered> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let indices: Vec<usize> = frames.iter().map(|&(index, _)| index).collect();
        let generations: HashMap<usize, u64> = frames.iter().copied().collect();
        let outcome = engine.render_thumbnails(
            &roll,
            &indices,
            THUMBNAIL_LONG_SIDE,
            |_| {},
            &cancel,
            |index, result| {
                let thumbnail = result
                    .map(|image| thumbnail_handle(&image))
                    .map_err(error_text);
                _ = sender.unbounded_send((index, generations[&index], thumbnail));
            },
        );
        // An error of the whole roll, for example a flat field that cannot
        // be used, is the error of each thumbnail.
        match outcome {
            Ok(()) | Err(EngineError::Cancelled) => {}
            Err(error) => {
                let error = error_text(error);
                for (index, generation) in frames {
                    _ = sender.unbounded_send((index, generation, Err(error.clone())));
                }
            }
        }
    });
    receiver
}

/// Uploads an image with encoded output values as a thumbnail.
fn thumbnail_handle(thumbnail: &LinearImage) -> image::Handle {
    let rgba = encoded_to_rgba(thumbnail);
    image::Handle::from_rgba(rgba.width, rgba.height, rgba.pixels)
}

fn progress_text(progress: Progress) -> String {
    let step = match progress.step {
        Step::Decode => "Decoding",
        Step::Detect => "Detecting frames",
        Step::Statistics => "Statistics",
        Step::Thumbnails => "Thumbnails",
        Step::Export => "Exporting",
        Step::Defects => "Detecting defects",
    };
    format!("{step}: frame {} of {}", progress.done, progress.total)
}

/// The error with all its causes, on one line.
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
            block_on(analyze(roll, Engine::default(), Arc::new(AtomicBool::new(false))).collect());

        let (last, progress) = events.split_last().unwrap();
        assert!(
            progress
                .iter()
                .all(|event| matches!(event, Event::Progress(_)))
        );
        let Event::Done(Ok(analyzed)) = last else {
            panic!("the stream must end with the roll: {last:?}");
        };
        assert!(analyzed.roll.negative.is_some());
        assert_eq!(analyzed.thumbnails.len(), 2);
        assert!(analyzed.failures.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cancel_ends_the_stream_with_an_error() {
        let dir = std::env::temp_dir().join(format!("inverso-app-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let roll = synthetic_roll(&dir);

        let events: Vec<Event> =
            block_on(analyze(roll, Engine::default(), Arc::new(AtomicBool::new(true))).collect());

        assert!(matches!(events.as_slice(), [Event::Done(Err(_))]));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_scan_file_on_open_is_a_frame_error() {
        let dir = std::env::temp_dir().join(format!("inverso-app-open-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let events: Vec<Event> = block_on(
            analyze(
                synthetic_roll(&dir),
                Engine::default(),
                Arc::new(AtomicBool::new(false)),
            )
            .collect(),
        );
        let Some(Event::Done(Ok(analyzed))) = events.last() else {
            panic!("the analysis must give a roll: {events:?}");
        };
        let mut roll = analyzed.roll.clone();
        roll.frames[1].source = dir.join("missing.tif");

        let events: Vec<Event> = block_on(
            render_thumbnails(
                roll.clone(),
                Engine::default(),
                Arc::new(AtomicBool::new(false)),
            )
            .collect(),
        );

        let Some(Event::Done(Ok(opened))) = events.last() else {
            panic!("the open must give the roll: {events:?}");
        };
        assert_eq!(opened.roll, roll, "the open must not change the roll");
        assert_eq!(opened.thumbnails.len(), 1);
        assert_eq!(opened.thumbnails[0].0, 0);
        assert_eq!(opened.failures.len(), 1);
        assert_eq!(opened.failures[0].0, 1);
        assert!(
            opened.failures[0].1.contains("missing.tif"),
            "the error must name the file: {}",
            opened.failures[0].1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
