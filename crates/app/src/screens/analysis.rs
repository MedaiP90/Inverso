//! Analysis of the roll, with progress. The same screen renders the
//! thumbnails of an opened project, which is already analyzed, and of the
//! photos of a session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use iced::futures::Stream;
use iced::futures::channel::mpsc;
use iced::widget::{button, center, column, image, row, text};
use iced::{Center, Element, Task, task};
use inverso_core::LinearImage;
use inverso_engine::{Analysis, Engine, EngineError, Progress, SessionEngine, Step};
use inverso_project::{PrintSession, Roll};

use super::{Action, Destination, error_text};
use crate::preview::encoded_to_rgba;
use crate::theme::{AMBER, Icon, SANS_SEMIBOLD, icon, readout};
use crate::widgets::film_progress;

/// Long side of the roll grid thumbnails in pixels.
const THUMBNAIL_LONG_SIDE: usize = 320;

/// The work that the screen shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Work {
    /// The analysis of a new roll.
    #[default]
    Analyze,
    /// The thumbnails of an opened, analyzed roll.
    OpenRoll,
    /// The photos of a new session.
    ImportPhotos,
    /// The photos of an opened session.
    OpenSession,
}

impl Work {
    fn title(self) -> &'static str {
        match self {
            Self::Analyze => "Analysis",
            Self::OpenRoll => "Opening the project",
            Self::ImportPhotos => "Loading the photos",
            Self::OpenSession => "Opening the session",
        }
    }

    /// The screen after a cancel: the dialog that started the work keeps its files.
    fn cancel_destination(self) -> Destination {
        match self {
            Self::Analyze => Destination::RollSettings,
            Self::OpenRoll | Self::OpenSession => Destination::Welcome,
            Self::ImportPhotos => Destination::PrintImport,
        }
    }

    /// One image in the progress text.
    fn image_noun(self) -> &'static str {
        match self {
            Self::Analyze | Self::OpenRoll => "frame",
            Self::ImportPhotos | Self::OpenSession => "photo",
        }
    }
}

/// State of the analysis screen.
#[derive(Debug, Default)]
pub struct State {
    progress: Option<Progress>,
    /// The error that stopped the analysis.
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    work: Work,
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
    /// The photos of a session are loaded.
    SessionLoaded(Box<Thumbnails>),
}

/// The thumbnails of one render, in the order of their index.
#[derive(Debug, Clone, Default)]
pub struct Thumbnails {
    /// Images that rendered, with their index.
    pub ready: Vec<(usize, image::Handle)>,
    /// Images that failed, with their index and the error text.
    pub failures: Vec<(usize, String)>,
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
        Self::run(
            analyze(roll, engine, Arc::clone(&cancel)),
            cancel,
            Work::Analyze,
        )
    }

    /// Renders the thumbnails of the analyzed `roll` of an opened project
    /// with `engine` in the background. The analysis does not run again.
    pub fn open(roll: Roll, engine: Engine) -> (Self, Task<Message>) {
        let cancel = Arc::new(AtomicBool::new(false));
        Self::run(
            render_thumbnails(roll, engine, Arc::clone(&cancel)),
            cancel,
            Work::OpenRoll,
        )
    }

    /// Loads the photos of the new `session` in the background and renders
    /// their thumbnails.
    pub fn import_photos(session: PrintSession, engine: SessionEngine) -> (Self, Task<Message>) {
        Self::load_photos(session, engine, Work::ImportPhotos)
    }

    /// Loads the photos of an opened `session` as
    /// [`State::import_photos`] does.
    pub fn open_session(session: PrintSession, engine: SessionEngine) -> (Self, Task<Message>) {
        Self::load_photos(session, engine, Work::OpenSession)
    }

    fn load_photos(
        session: PrintSession,
        engine: SessionEngine,
        work: Work,
    ) -> (Self, Task<Message>) {
        let cancel = Arc::new(AtomicBool::new(false));
        Self::run(
            render_photos(session, engine, Arc::clone(&cancel)),
            cancel,
            work,
        )
    }

    fn run(
        stream: impl Stream<Item = Event> + Send + 'static,
        cancel: Arc<AtomicBool>,
        work: Work,
    ) -> (Self, Task<Message>) {
        let (task, handle) = Task::run(stream, Message::Event).abortable();
        let state = Self {
            cancel,
            work,
            _task: Some(handle.abort_on_drop()),
            ..Self::default()
        };
        (state, task)
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Cancel => {
                self.cancel.store(true, Ordering::Relaxed);
                Action::Navigate(self.work.cancel_destination())
            }
            Message::Event(Event::Progress(progress)) => {
                self.progress = Some(progress);
                Action::None
            }
            Message::Event(Event::Done(Ok(analyzed))) => Action::Analyzed(analyzed),
            Message::Event(Event::SessionLoaded(thumbnails)) => Action::SessionLoaded(thumbnails),
            Message::Event(Event::Done(Err(error))) => {
                self.error = Some(error);
                Action::None
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let (status, back) = match (&self.error, self.progress) {
            (Some(error), _) => (error.clone(), "Back"),
            (None, Some(progress)) => (progress_text(progress, self.work.image_noun()), "Cancel"),
            (None, None) => ("Starting…".to_owned(), "Cancel"),
        };
        let fraction = self.progress.map_or(0.0, |progress| {
            progress.done as f32 / progress.total.max(1) as f32
        });
        let counter = self.progress.map_or_else(
            || "--".to_owned(),
            |progress| format!("{:02} / {:02}", progress.done, progress.total),
        );
        center(
            column![
                text(self.work.title()).size(24).font(SANS_SEMIBOLD),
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
        let outcome = collect_thumbnails(|on_frame| {
            engine.render_thumbnails(
                &roll,
                &frames,
                THUMBNAIL_LONG_SIDE,
                |progress| _ = sender.unbounded_send(Event::Progress(progress)),
                &cancel,
                on_frame,
            )
        });
        let done = outcome.map(|thumbnails| {
            Box::new(Analyzed {
                roll,
                thumbnails: thumbnails.ready,
                failures: thumbnails.failures,
            })
        });
        _ = sender.unbounded_send(Event::Done(done));
    });
    receiver
}

/// Renders a thumbnail of each photo of `session` on its own thread, several
/// photos at the same time. A photo that cannot render does not stop the
/// others. The stream ends with [`Event::SessionLoaded`], or with
/// [`Event::Done`] and an error.
pub fn render_photos(
    session: PrintSession,
    engine: SessionEngine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Event> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let photos: Vec<usize> = (0..session.photos.len()).collect();
        let outcome = collect_thumbnails(|on_photo| {
            engine.render_thumbnails(
                &session,
                &photos,
                THUMBNAIL_LONG_SIDE,
                |progress| _ = sender.unbounded_send(Event::Progress(progress)),
                &cancel,
                on_photo,
            )
        });
        let done = match outcome {
            Ok(thumbnails) => Event::SessionLoaded(Box::new(thumbnails)),
            Err(error) => Event::Done(Err(error)),
        };
        _ = sender.unbounded_send(done);
    });
    receiver
}

/// Receives the index and the result of each image, from many threads.
type OnImage<'a, E> = &'a (dyn Fn(usize, Result<LinearImage, E>) + Sync);

/// Runs `render` and collects its images, sorted by index.
fn collect_thumbnails<E: std::error::Error + Send + Sync + 'static>(
    render: impl FnOnce(OnImage<'_, E>) -> Result<(), EngineError>,
) -> Result<Thumbnails, String> {
    let results = Mutex::new(Vec::new());
    render(&|index, result: Result<LinearImage, E>| {
        let result = result
            .map(|image| thumbnail_handle(&image))
            .map_err(error_text);
        results
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((index, result));
    })
    .map_err(error_text)?;
    let mut results = results.into_inner().unwrap_or_else(PoisonError::into_inner);
    results.sort_unstable_by_key(|(index, _)| *index);
    let mut thumbnails = Thumbnails::default();
    for (index, result) in results {
        match result {
            Ok(thumbnail) => thumbnails.ready.push((index, thumbnail)),
            Err(error) => thumbnails.failures.push((index, error)),
        }
    }
    Ok(thumbnails)
}

/// A thumbnail that rendered again after an edit: its index, the
/// edit generation that the render used, and the thumbnail or the error.
pub type Rerendered = (usize, u64, Result<image::Handle, String>);

/// Renders the thumbnails of `frames` (frame index and edit generation)
/// again with `engine`, several frames at the same time.
pub fn rerender_thumbnails(
    roll: Roll,
    frames: Vec<(usize, u64)>,
    engine: Engine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Rerendered> {
    rerender(frames, move |indices, on_frame| {
        let size = THUMBNAIL_LONG_SIDE;
        engine.render_thumbnails(&roll, indices, size, |_| {}, &cancel, on_frame)
    })
}

/// Renders the thumbnails of `photos` (photo index and edit generation) of
/// `session` again, as [`rerender_thumbnails`] does for a roll.
pub fn rerender_photos(
    session: PrintSession,
    photos: Vec<(usize, u64)>,
    engine: SessionEngine,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Rerendered> {
    rerender(photos, move |indices, on_photo| {
        let size = THUMBNAIL_LONG_SIDE;
        engine.render_thumbnails(&session, indices, size, |_| {}, &cancel, on_photo)
    })
}

/// Runs `render` for `images` on its own thread. Each thumbnail comes as soon
/// as it is ready. A cancelled render stops before the next image.
fn rerender<E: std::error::Error + Send + Sync + 'static>(
    images: Vec<(usize, u64)>,
    render: impl FnOnce(&[usize], OnImage<'_, E>) -> Result<(), EngineError> + Send + 'static,
) -> impl Stream<Item = Rerendered> {
    let (sender, receiver) = mpsc::unbounded();
    thread::spawn(move || {
        let indices: Vec<usize> = images.iter().map(|&(index, _)| index).collect();
        let generations: HashMap<usize, u64> = images.iter().copied().collect();
        let outcome = render(&indices, &|index, result: Result<LinearImage, E>| {
            let thumbnail = result
                .map(|image| thumbnail_handle(&image))
                .map_err(error_text);
            _ = sender.unbounded_send((index, generations[&index], thumbnail));
        });
        // An error of the whole document, for example a flat field that cannot
        // be used, is the error of each thumbnail.
        match outcome {
            Ok(()) | Err(EngineError::Cancelled) => {}
            Err(error) => {
                let error = error_text(error);
                for (index, generation) in images {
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

fn progress_text(progress: Progress, noun: &str) -> String {
    let step = match progress.step {
        Step::Decode => "Decoding",
        Step::Detect => "Detecting frames",
        Step::Statistics => "Statistics",
        Step::Thumbnails => "Thumbnails",
        Step::Export => "Exporting",
        Step::Defects => "Detecting defects",
    };
    format!("{step}: {noun} {} of {}", progress.done, progress.total)
}

/// The error with all its causes, on one line.
#[cfg(test)]
mod tests {
    use iced::futures::StreamExt;
    use iced::futures::executor::block_on;
    use inverso_core::LinearImage;
    use inverso_engine::PRINT_ENGINE;
    use inverso_io::ExportOptions;
    use inverso_project::{FilmFormat, FilmType, Frame, SessionPhoto};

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
                inverso_io::export(&image, &ExportOptions::default(), None, &path, &[]).unwrap();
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

    #[test]
    fn a_photo_that_fails_does_not_stop_the_session() {
        let dir = std::env::temp_dir().join(format!("inverso-app-photos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("photo.png");
        ::image::RgbImage::from_fn(32, 24, |x, _| ::image::Rgb([x as u8 * 8; 3]))
            .save(&png)
            .unwrap();
        let photos = [dir.join("missing.raf"), png].map(SessionPhoto::new);
        let session = PrintSession::new(PRINT_ENGINE, photos.to_vec());

        let events: Vec<Event> = block_on(
            render_photos(session.clone(), SessionEngine::default(), Arc::default()).collect(),
        );
        let cancelled: Vec<Event> = block_on(
            render_photos(
                session,
                SessionEngine::default(),
                Arc::new(AtomicBool::new(true)),
            )
            .collect(),
        );

        let Some(Event::SessionLoaded(thumbnails)) = events.last() else {
            panic!("the stream must end with the photos: {events:?}");
        };
        assert_eq!(thumbnails.ready.len(), 1, "{:?}", thumbnails.failures);
        assert_eq!(thumbnails.ready[0].0, 1);
        assert_eq!(thumbnails.failures.len(), 1);
        assert!(thumbnails.failures[0].1.contains("missing.raf"));
        assert!(matches!(cancelled.as_slice(), [Event::Done(Err(_))]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
