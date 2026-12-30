//! Export dialog over the grid of a roll or a session: a preset, the file
//! settings, the file names, the size, the output folder, and the images. The
//! export runs in the same dialog with progress and cancel, and ends with a
//! summary.

mod source;

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use iced::futures::Stream;
use iced::futures::channel::mpsc;
use iced::widget::{
    Row, button, column, container, pick_list, row, scrollable, slider, text, text_input,
};
use iced::{Center, Element, Fill, Task};
use inverso_engine::{
    BitDepth, EngineError, ExportJob, ExportPreset, ExportPresets, ExportReport, ExportSettings,
    FileFormat, MAX_PRINT_PIXELS, OutputColorSpace, Progress, TiffCompression,
};
use serde::{Deserialize, Serialize};

use source::LargeImage;
pub use source::Source;

use super::{Action, error_text, file_dialog, open_directory};
use crate::theme::{
    self, AMBER, Icon, MONO, MUTED, icon, icon_button, icon_only_button, readout, section_label,
};
use crate::widgets::film_progress;

/// Width of the dialog.
const WIDTH: f32 = 640.0;
/// Width of the labels in front of the settings.
const LABEL_WIDTH: f32 = 130.0;
/// Height of the list of failed images in the summary.
const FAILURES_HEIGHT: f32 = 160.0;
/// Largest height of the list of large photos: the settings above it need the
/// space.
const LARGE_IMAGES_HEIGHT: f32 = 66.0;
/// Width of the image names in these lists.
const NAME_WIDTH: f32 = 180.0;
/// Measured memory of the print of one pixel.
const PRINT_BYTES_PER_PIXEL: f64 = 100.0;
/// Time between two updates of the elapsed time.
const TICK: Duration = Duration::from_secs(1);
/// Name of the default output folder, next to the project file.
const DEFAULT_FOLDER_NAME: &str = "export";

/// The images to export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Selected,
}

/// The last export of a roll or a session, as the project file keeps it.
#[derive(Debug, Serialize, Deserialize)]
struct LastExport {
    #[serde(flatten)]
    settings: ExportSettings,
    folder: Option<PathBuf>,
}

/// The color space of the last export in `table`. `None` if the table is not
/// valid.
pub(super) fn last_color_space(table: &toml::Table) -> Option<OutputColorSpace> {
    let last: LastExport = table.clone().try_into().ok()?;
    Some(last.settings.color_space)
}

/// State of the export dialog.
#[derive(Debug)]
pub struct State {
    source: Source,
    /// Images that need much memory, by index.
    large: Vec<(usize, LargeImage)>,
    /// Indices of the images selected in the grid, in document order.
    selection: Vec<usize>,
    scope: Scope,
    settings: ExportSettings,
    folder: PathBuf,
    presets: ExportPresets,
    /// The preset that the settings come from; `None` after a change.
    preset: Option<String>,
    /// Name for "Save as preset".
    preset_name: String,
    /// Text of the file name template. `settings.template` keeps the last
    /// valid template.
    template_text: String,
    template_error: Option<String>,
    /// Text of the long side; empty for the full size.
    long_side_text: String,
    long_side_valid: bool,
    run: Run,
}

/// Where the export is.
#[derive(Debug)]
enum Run {
    Idle,
    Running {
        progress: Option<Progress>,
        /// When the last image ended, or the start of the export.
        last_step: Instant,
        cancel: Arc<AtomicBool>,
    },
    Done(Summary),
}

/// Result of an export for the summary.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    written: usize,
    /// Name and error text of each failed image.
    failures: Vec<(String, String)>,
    cancelled: bool,
    /// Why the GPU failed, if the CPU did its work.
    gpu_notice: Option<String>,
    /// The error that stopped the export before any image.
    error: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    PresetPicked(String),
    FormatPicked(FileFormat),
    BitsPicked(BitDepth),
    ColorSpacePicked(OutputColorSpace),
    QualityChanged(u8),
    CompressionPicked(TiffCompression),
    TemplateTyped(String),
    LongSideTyped(String),
    ChooseFolder,
    /// The folder that the user chose, `None` on cancel.
    FolderChosen(Option<PathBuf>),
    ScopePicked(Scope),
    PresetNameTyped(String),
    SavePreset,
    DeletePreset,
    Export,
    Cancel,
    OpenFolder,
    Close,
    Event(Event),
}

/// Message from the background export.
#[derive(Debug, Clone)]
pub enum Event {
    Progress(Progress),
    /// Some time went by, so the elapsed time is old.
    Tick,
    Done(Summary),
}

impl State {
    /// Makes the dialog for `source`, saved in the project file `file`, with the
    /// images at `selection` selected. It starts with the last export of the
    /// document, or with the default settings and the folder `export` next to
    /// the project file.
    pub fn new(source: Source, file: &Path, selection: Vec<usize>, presets: ExportPresets) -> Self {
        let last = source.last_export().cloned().and_then(|table| {
            table
                .try_into::<LastExport>()
                .inspect_err(|error| {
                    tracing::warn!(%error, "invalid last export settings, using the defaults");
                })
                .ok()
        });
        let (settings, folder) = last.map_or_else(
            || (ExportSettings::default(), None),
            |last| (last.settings, last.folder),
        );
        let folder = folder.unwrap_or_else(|| {
            file.parent()
                .unwrap_or(Path::new("."))
                .join(DEFAULT_FOLDER_NAME)
        });
        let scope = if selection.is_empty() {
            Scope::All
        } else {
            Scope::Selected
        };
        let mut state = Self {
            large: source.large_images(),
            source,
            selection,
            scope,
            settings: ExportSettings::default(),
            folder,
            presets,
            preset: None,
            preset_name: String::new(),
            template_text: String::new(),
            template_error: None,
            long_side_text: String::new(),
            long_side_valid: true,
            run: Run::Idle,
        };
        state.load(settings);
        state
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        if matches!(self.run, Run::Running { .. }) {
            return self.update_running(message);
        }
        match message {
            Message::PresetPicked(name) => {
                if let Some(settings) = self.presets.find(&name) {
                    self.load(settings);
                    self.preset_name.clone_from(&name);
                    self.preset = Some(name);
                }
                return Action::None;
            }
            Message::FormatPicked(format) => self.change(|s| s.format = format),
            Message::BitsPicked(bits) => self.change(|s| s.bits = bits),
            Message::ColorSpacePicked(space) => {
                if self.source.offers(space) {
                    self.change(|s| s.color_space = space);
                }
            }
            Message::QualityChanged(quality) => self.change(|s| s.quality = quality),
            Message::CompressionPicked(compression) => {
                self.change(|s| s.compression = compression);
            }
            Message::TemplateTyped(text) => {
                match text.parse() {
                    Ok(template) => {
                        self.settings.template = template;
                        self.template_error = None;
                    }
                    Err(error) => self.template_error = Some(error.to_string()),
                }
                self.template_text = text;
            }
            Message::LongSideTyped(text) => {
                let long_side = parse_long_side(&text);
                self.long_side_valid = long_side.is_some();
                if let Some(long_side) = long_side {
                    self.settings.long_side = long_side;
                }
                self.long_side_text = text;
            }
            Message::ChooseFolder => {
                let dialog = file_dialog("Output folder", Some(&self.folder));
                return Action::Run(Task::perform(dialog.pick_folder(), |folder| {
                    Message::FolderChosen(folder.map(|folder| folder.path().to_path_buf()))
                }));
            }
            Message::FolderChosen(folder) => {
                if let Some(folder) = folder {
                    self.folder = folder;
                }
                return Action::None;
            }
            Message::ScopePicked(scope) => {
                if scope == Scope::All || !self.selection.is_empty() {
                    self.scope = scope;
                }
                return Action::None;
            }
            Message::PresetNameTyped(name) => {
                self.preset_name = name;
                return Action::None;
            }
            Message::SavePreset => return self.save_preset(),
            Message::DeletePreset => return self.delete_preset(),
            Message::Export => return self.start(),
            Message::OpenFolder => {
                open_directory(&self.folder);
                return Action::None;
            }
            Message::Close => return Action::Back,
            Message::Cancel | Message::Event(_) => return Action::None,
        }
        // A changed setting no longer matches the preset.
        self.preset = None;
        Action::None
    }

    /// While the export runs, only cancel and the export events work.
    fn update_running(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Cancel => {
                if let Run::Running { cancel, .. } = &self.run {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            Message::Event(Event::Progress(new)) => {
                if let Run::Running {
                    progress,
                    last_step,
                    ..
                } = &mut self.run
                {
                    *progress = Some(new);
                    *last_step = Instant::now();
                }
            }
            Message::Event(Event::Done(summary)) => self.run = Run::Done(summary),
            _ => {}
        }
        Action::None
    }

    /// Shows `settings` in the fields.
    fn load(&mut self, settings: ExportSettings) {
        self.template_text = settings.template.to_string();
        self.template_error = None;
        self.long_side_text = settings
            .long_side
            .map(|side| side.to_string())
            .unwrap_or_default();
        self.long_side_valid = true;
        self.settings = settings;
    }

    /// Applies `change` only if the result can make a file, so an invalid
    /// combination cannot be selected.
    fn change(&mut self, change: impl FnOnce(&mut ExportSettings)) {
        let mut settings = self.settings.clone();
        change(&mut settings);
        if self.is_valid(&settings) {
            self.settings = settings;
        }
    }

    /// Tells if `change` gives settings that can make a file.
    fn allows(&self, change: impl FnOnce(&mut ExportSettings)) -> bool {
        let mut settings = self.settings.clone();
        change(&mut settings);
        self.is_valid(&settings)
    }

    /// The format can hold the color space. A color space that the source does
    /// not offer counts as not selected yet, so it limits no format.
    fn is_valid(&self, settings: &ExportSettings) -> bool {
        !self.source.offers(settings.color_space)
            || settings.export_format().supports(settings.color_space)
    }

    /// A color space is selected. A preset or the last export can have one that
    /// the source does not offer; the user then selects another one.
    fn has_color_space(&self) -> bool {
        self.source.offers(self.settings.color_space)
    }

    /// The typed template and size are valid, and a color space is selected.
    fn fields_valid(&self) -> bool {
        self.template_error.is_none() && self.long_side_valid && self.has_color_space()
    }

    /// Indices of the images in the scope, in document order.
    fn in_scope(&self) -> Vec<usize> {
        match self.scope {
            Scope::All => (0..self.source.count()).collect(),
            Scope::Selected => self.selection.clone(),
        }
    }

    /// Indices of the images to export: the scope without the images that are
    /// too large.
    fn images(&self) -> Vec<usize> {
        let mut images = self.in_scope();
        images.retain(|index| {
            !self
                .large
                .iter()
                .any(|(large, size)| large == index && matches!(size, LargeImage::TooLarge { .. }))
        });
        images
    }

    /// The file name of the first image to export, with its extension.
    /// `None` if there is no image.
    pub fn example_name(&self) -> Option<String> {
        let values = self.source.name_values(*self.images().first()?)?;
        let extension = self.settings.export_format().extension();
        Some(format!(
            "{}.{extension}",
            self.settings.template.render(&values)
        ))
    }

    /// Saves the settings as a user preset with the typed name. A user
    /// preset with the same name gets the new settings.
    fn save_preset(&mut self) -> Action<Message> {
        let name = self.preset_name.trim().to_owned();
        if name.is_empty() || !self.fields_valid() {
            return Action::None;
        }
        let preset = ExportPreset {
            name: name.clone(),
            settings: self.settings.clone(),
        };
        match self.user_preset(&name) {
            Some(index) => self.presets.user[index] = preset,
            None => self.presets.user.push(preset),
        }
        self.preset = Some(name);
        Action::SaveExportPresets(self.presets.clone())
    }

    /// Deletes the selected user preset. Built-in presets stay.
    fn delete_preset(&mut self) -> Action<Message> {
        let Some(index) = self
            .preset
            .as_deref()
            .and_then(|name| self.user_preset(name))
        else {
            return Action::None;
        };
        self.presets.user.remove(index);
        self.preset = None;
        Action::SaveExportPresets(self.presets.clone())
    }

    /// Index of the user preset `name`, without case and outer spaces.
    fn user_preset(&self, name: &str) -> Option<usize> {
        let name = name.trim();
        self.presets
            .user
            .iter()
            .position(|preset| preset.name.trim().eq_ignore_ascii_case(name))
    }

    /// Starts the export in the background and asks the app to keep the
    /// settings as the last export of the document.
    fn start(&mut self) -> Action<Message> {
        let images = self.images();
        if images.is_empty() || !self.fields_valid() || !self.is_valid(&self.settings) {
            return Action::None;
        }
        let last = LastExport {
            settings: self.settings.clone(),
            folder: Some(self.folder.clone()),
        };
        let last = match toml::Table::try_from(last) {
            Ok(table) => table,
            Err(error) => return Action::Error(error_text(error)),
        };
        let job = ExportJob {
            settings: self.settings.clone(),
            folder: self.folder.clone(),
            roll_name: self.source.roll_name(),
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let stream = export(self.source.clone(), images, job, Arc::clone(&cancel));
        self.run = Run::Running {
            progress: None,
            last_step: Instant::now(),
            cancel,
        };
        Action::StartExport(last, Task::run(stream, Message::Event))
    }

    pub fn view(&self) -> Element<'_, Message> {
        match &self.run {
            Run::Idle => self.settings_view(),
            Run::Running {
                progress,
                last_step,
                cancel,
            } => {
                let done = progress.map_or(0, |progress| progress.done);
                self.progress_view(done, last_step.elapsed(), cancel.load(Ordering::Relaxed))
            }
            Run::Done(summary) => self.summary_view(summary),
        }
    }

    fn settings_view(&self) -> Element<'_, Message> {
        let settings = &self.settings;
        let mut body = column![
            section_label("Preset"),
            self.preset_row(),
            section_label("File"),
            field("Format", self.format_choices()),
        ]
        .spacing(10);
        if settings.format != FileFormat::Jpeg {
            body = body.push(field("Bit depth", self.bits_choices()));
        }
        body = match settings.format {
            FileFormat::Tiff => body.push(field("Compression", self.compression_choices())),
            FileFormat::Jpeg => body.push(field(
                "Quality",
                row![
                    slider(1..=100, settings.quality, Message::QualityChanged),
                    text(settings.quality).font(MONO).width(32),
                ]
                .spacing(10)
                .align_y(Center),
            )),
            FileFormat::Png => body,
        };
        let body = body
            .push(field("Color space", self.color_space_field()))
            .push(section_label("Names and size"))
            .push(field("File name", self.template_field()))
            .push(field(
                "Long side (px)",
                text_input("Full size", &self.long_side_text)
                    .on_input(Message::LongSideTyped)
                    .font(MONO),
            ))
            .push(self.long_side_hint())
            .push(section_label("Output"))
            .push(field("Folder", self.folder_field()))
            .push(field(self.source.noun().title, self.scope_choices()))
            .push(self.large_images_list())
            .push(section_label("Save as preset"))
            .push(self.save_preset_row());
        let export = (!self.images().is_empty() && self.fields_valid()).then_some(Message::Export);
        let footer = row![
            text("").width(Fill),
            button("Cancel")
                .style(button::text)
                .on_press(Message::Close),
            button(
                row![icon(Icon::Download), text("Export")]
                    .spacing(6)
                    .align_y(Center)
            )
            .style(button::primary)
            .on_press_maybe(export),
        ]
        .spacing(12)
        .align_y(Center);
        theme::dialog(Icon::Download, "Export", WIDTH, body, footer)
    }

    fn preset_row(&self) -> Element<'_, Message> {
        let mut names = self.presets.names();
        // A user preset with the name of a built-in preset replaces it.
        let mut seen = Vec::<String>::new();
        names.retain(|name| {
            let key = name.trim().to_lowercase();
            let new = !seen.contains(&key);
            seen.push(key);
            new
        });
        let delete = self
            .preset
            .as_deref()
            .and_then(|name| self.user_preset(name))
            .map(|_| Message::DeletePreset);
        row![
            pick_list(names, self.preset.clone(), Message::PresetPicked)
                .placeholder("Custom settings")
                .width(Fill),
            icon_only_button(Icon::Trash2, "Delete preset", delete),
        ]
        .spacing(8)
        .align_y(Center)
        .into()
    }

    fn format_choices(&self) -> Element<'_, Message> {
        let choices = [
            (FileFormat::Tiff, "TIFF"),
            (FileFormat::Png, "PNG"),
            (FileFormat::Jpeg, "JPEG"),
        ]
        .map(|(format, label)| {
            let allowed = self.allows(|s| s.format = format);
            let message = allowed.then_some(Message::FormatPicked(format));
            theme::segment(label, self.settings.format == format, message)
        });
        Row::with_children(choices).spacing(4).into()
    }

    fn bits_choices(&self) -> Element<'_, Message> {
        let choices =
            [(BitDepth::Eight, "8-bit"), (BitDepth::Sixteen, "16-bit")].map(|(bits, label)| {
                let allowed = self.allows(|s| s.bits = bits);
                let message = allowed.then_some(Message::BitsPicked(bits));
                theme::segment(label, self.settings.bits == bits, message)
            });
        Row::with_children(choices).spacing(4).into()
    }

    fn compression_choices(&self) -> Element<'_, Message> {
        let choices = [
            (TiffCompression::Deflate, "Deflate"),
            (TiffCompression::Lzw, "LZW"),
            (TiffCompression::None, "None"),
        ]
        .map(|(compression, label)| {
            theme::segment(
                label,
                self.settings.compression == compression,
                Message::CompressionPicked(compression),
            )
        });
        Row::with_children(choices).spacing(4).into()
    }

    /// The color spaces, with a message while none is selected.
    fn color_space_field(&self) -> Element<'_, Message> {
        let choices = OutputColorSpace::ALL.map(|space| {
            let offered = self.source.offers(space);
            let allowed = offered && self.allows(|s| s.color_space = space);
            let message = allowed.then_some(Message::ColorSpacePicked(space));
            let selected = offered && self.settings.color_space == space;
            theme::segment(color_space_label(space), selected, message)
        });
        let missing = (!self.has_color_space()).then(|| {
            let space = color_space_label(self.settings.color_space);
            text(format!(
                "Select a color space: {space} is not available for digital prints"
            ))
            .size(12)
            .color(AMBER)
        });
        column![Row::with_children(choices).spacing(4), missing]
            .spacing(4)
            .into()
    }

    /// The template, with the name of the first image or the template error.
    fn template_field(&self) -> Element<'_, Message> {
        let hint = match (&self.template_error, self.example_name()) {
            (Some(error), _) => text(error.clone()).size(12).color(AMBER),
            (None, Some(name)) => text(format!("Example: {name}"))
                .font(MONO)
                .size(12)
                .color(MUTED),
            (None, None) => text(format!("No {} to export", self.source.noun().plural))
                .size(12)
                .color(MUTED),
        };
        column![
            text_input("{original}", &self.template_text)
                .on_input(Message::TemplateTyped)
                .font(MONO),
            hint,
            text(self.source.placeholders())
                .font(MONO)
                .size(11)
                .color(MUTED),
        ]
        .spacing(4)
        .into()
    }

    fn long_side_hint(&self) -> Element<'_, Message> {
        let hint = if self.long_side_valid {
            let images = self.source.noun().plural;
            text(format!("Smaller {images} are not enlarged.")).color(MUTED)
        } else {
            text("Type a whole number of pixels, or nothing for the full size.").color(AMBER)
        };
        row![text("").width(LABEL_WIDTH), hint.size(12)]
            .spacing(12)
            .into()
    }

    fn folder_field(&self) -> Element<'_, Message> {
        row![
            text(self.folder.display().to_string())
                .font(MONO)
                .size(12)
                .width(Fill),
            icon_button(Icon::FolderOpen, "Choose", Some(Message::ChooseFolder)),
        ]
        .spacing(8)
        .align_y(Center)
        .into()
    }

    fn scope_choices(&self) -> Element<'_, Message> {
        let selected = self.selection.len();
        let images = self.source.noun().plural;
        let selected_message = (selected > 0).then_some(Message::ScopePicked(Scope::Selected));
        row![
            theme::segment(
                format!("All {images} ({})", self.source.count()),
                self.scope == Scope::All,
                Message::ScopePicked(Scope::All),
            ),
            theme::segment(
                format!("Selected {images} ({selected})"),
                self.scope == Scope::Selected,
                selected_message,
            ),
        ]
        .spacing(4)
        .into()
    }

    /// The images in the scope that need much memory, or `None` if there are none.
    fn large_images_list(&self) -> Option<Element<'_, Message>> {
        let scope = self.in_scope();
        let lines: Vec<_> = self
            .large
            .iter()
            .filter(|(index, _)| scope.contains(index))
            .map(|(index, size)| image_line(self.source.label(*index), large_image_text(*size)))
            .collect();
        (!lines.is_empty()).then(|| {
            column![
                section_label("Large photos"),
                container(scrollable(column(lines).spacing(6))).max_height(LARGE_IMAGES_HEIGHT),
            ]
            .spacing(6)
            .into()
        })
    }

    fn save_preset_row(&self) -> Element<'_, Message> {
        let save = (!self.preset_name.trim().is_empty() && self.fields_valid())
            .then_some(Message::SavePreset);
        row![
            text_input("Preset name", &self.preset_name)
                .on_input(Message::PresetNameTyped)
                .width(Fill),
            icon_button(Icon::BookmarkPlus, "Save as preset", save),
        ]
        .spacing(8)
        .align_y(Center)
        .into()
    }

    /// The progress after `done` images. `step_time` is the time since the last
    /// image ended.
    fn progress_view(
        &self,
        done: usize,
        step_time: Duration,
        cancelling: bool,
    ) -> Element<'_, Message> {
        let images = self.images();
        let total = images.len();
        let status = self.status(&images, done, cancelling);
        // One photo can take many seconds: the time shows that the app works.
        let elapsed = self.source.is_sequential().then(|| {
            text(format!("{} s", step_time.as_secs()))
                .font(MONO)
                .size(12)
                .color(MUTED)
        });
        let body = column![
            readout(format!("{done:02} / {total:02}"), 44.0),
            film_progress(done as f32 / total.max(1) as f32, AMBER),
            text(status),
            elapsed,
        ]
        .spacing(12)
        .align_x(Center);
        let cancel = (!cancelling).then_some(Message::Cancel);
        let footer = row![
            text(self.folder.display().to_string())
                .font(MONO)
                .size(12)
                .color(MUTED)
                .width(Fill),
            icon_button(Icon::X, "Cancel", cancel),
        ]
        .spacing(12)
        .align_y(Center);
        theme::dialog(Icon::Download, "Exporting", WIDTH, body, footer)
    }

    /// The status line of the running export of `images`.
    fn status(&self, images: &[usize], done: usize, cancelling: bool) -> String {
        let sequential = self.source.is_sequential();
        if cancelling && !self.source.completes_image_on_cancel() {
            return "Cancelling…".to_owned();
        }
        if cancelling && sequential {
            return "Cancelling… The print of the current photo must end first.".to_owned();
        }
        if cancelling {
            return "Cancelling: the frames that started are completed…".to_owned();
        }
        let total = images.len();
        let position = (done + 1).min(total);
        let status = format!("{} {position} of {total}", self.source.noun().singular);
        match images.get(done) {
            Some(&index) if sequential => format!("{status}: {}", self.source.label(index)),
            _ => status,
        }
    }

    fn summary_view<'a>(&'a self, summary: &'a Summary) -> Element<'a, Message> {
        let total = self.images().len();
        let images = self.source.noun().plural;
        let headline = match (&summary.error, summary.cancelled) {
            (Some(_), _) => "The export did not start.".to_owned(),
            (None, true) => format!(
                "Cancelled: {} of {total} {images} exported.",
                summary.written
            ),
            (None, false) => format!("{} of {total} {images} exported.", summary.written),
        };
        let mut body = column![
            readout(format!("{:02} / {total:02}", summary.written), 44.0),
            text(headline),
        ]
        .spacing(10);
        if let Some(error) = &summary.error {
            body = body.push(text(error).color(AMBER));
        }
        if let Some(notice) = &summary.gpu_notice {
            body = body.push(text(notice).color(AMBER));
        }
        if !summary.failures.is_empty() {
            let failures = summary.failures.iter();
            let failures = failures.map(|(name, error)| image_line(name.clone(), error.clone()));
            body = body
                .push(section_label(self.source.noun().errors_title))
                .push(scrollable(column(failures).spacing(6)).height(FAILURES_HEIGHT));
        }
        let footer = row![
            text("").width(Fill),
            icon_button(
                Icon::FolderOpen,
                "Open output folder",
                self.folder.is_dir().then_some(Message::OpenFolder),
            ),
            button("Done")
                .style(button::primary)
                .on_press(Message::Close),
        ]
        .spacing(12)
        .align_y(Center);
        theme::dialog(Icon::Download, "Export", WIDTH, body, footer)
    }
}

/// One line of a list of images: the name and a message.
fn image_line<'a>(name: String, message: String) -> Element<'a, Message> {
    row![
        text(name).font(MONO).size(12).width(NAME_WIDTH),
        text(message).size(12).width(Fill),
    ]
    .spacing(8)
    .into()
}

fn large_image_text(image: LargeImage) -> String {
    let megapixels = |pixels: usize| pixels as f64 / 1e6;
    match image {
        LargeImage::Risky { pixels } => format!(
            "{:.1} megapixels: the print needs about {:.0} GB of memory",
            megapixels(pixels),
            pixels as f64 * PRINT_BYTES_PER_PIXEL / 1e9,
        ),
        LargeImage::TooLarge { pixels } => format!(
            "{:.1} megapixels: too large, not exported (the limit is {:.0})",
            megapixels(pixels),
            megapixels(MAX_PRINT_PIXELS),
        ),
    }
}

/// The long side of a typed text: `Some(None)` for an empty text (full
/// size), `None` if the text is not a positive whole number.
fn parse_long_side(text: &str) -> Option<Option<NonZeroU32>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    text.parse().ok().map(Some)
}

fn color_space_label(space: OutputColorSpace) -> &'static str {
    match space {
        OutputColorSpace::Srgb => "sRGB",
        OutputColorSpace::DisplayP3 => "Display P3",
        OutputColorSpace::AdobeRgb => "Adobe RGB",
        OutputColorSpace::ProPhoto => "ProPhoto",
    }
}

/// One setting: a label in front of its control.
fn field<'a>(label: &'a str, control: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    row![text(label).width(LABEL_WIDTH), control.into()]
        .spacing(12)
        .align_y(Center)
        .into()
}

/// Runs the export on its own thread, because the CPU work must not block
/// the async executor of the window. The stream gives the progress, a tick
/// each second, and [`Event::Done`] at the end.
fn export(
    source: Source,
    images: Vec<usize>,
    job: ExportJob,
    cancel: Arc<AtomicBool>,
) -> impl Stream<Item = Event> {
    let (sender, receiver) = mpsc::unbounded();
    let ticks = sender.clone();
    let worker = thread::spawn(move || {
        let result = source.export(
            &images,
            &job,
            // The send fails only when the dialog is closed: then nobody
            // needs the event.
            |progress| _ = sender.unbounded_send(Event::Progress(progress)),
            &cancel,
        );
        _ = sender.unbounded_send(Event::Done(Summary::new(&source, result)));
    });
    thread::spawn(move || {
        while !worker.is_finished() {
            thread::sleep(TICK);
            _ = ticks.unbounded_send(Event::Tick);
        }
    });
    receiver
}

impl Summary {
    fn new(source: &Source, result: Result<ExportReport, EngineError>) -> Self {
        match result {
            Ok(report) => Self {
                written: report.written.len(),
                failures: report
                    .failures
                    .into_iter()
                    .map(|failure| (source.label(failure.index), error_text(failure.error)))
                    .collect(),
                cancelled: report.cancelled,
                gpu_notice: report.gpu_notice.map(|notice| notice.text().to_owned()),
                error: None,
            },
            Err(error) => Self {
                written: 0,
                failures: Vec::new(),
                cancelled: matches!(error, EngineError::Cancelled),
                gpu_notice: None,
                error: Some(error_text(error)),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use inverso_engine::{Engine, SessionEngine};
    use inverso_project::{
        FilmFormat, FilmType, Frame, PrintSession, Roll, SessionPhoto, save_session,
    };

    use super::*;
    use crate::screens::{Project, SessionProject};

    fn project() -> Project {
        let frames = (1..=3)
            .map(|number| Frame::new(number, format!("/scans/roll/DSCF000{number}.RAF")))
            .collect();
        Project {
            roll: Roll::new(FilmType::C41, FilmFormat::Mm35, frames),
            file: PathBuf::from("/scans/roll/roll.inverso.toml"),
        }
    }

    fn roll_dialog(project: &Project, selection: Vec<usize>) -> State {
        let source = Source::roll(project, Engine::default());
        State::new(source, &project.file, selection, ExportPresets::default())
    }

    fn dialog(selection: Vec<usize>) -> State {
        roll_dialog(&project(), selection)
    }

    /// A session of three photos in `dir`.
    fn session_project(dir: &Path) -> SessionProject {
        let photos = ["a.tif", "b.tif", "c.tif"].map(|name| SessionPhoto::new(dir.join(name)));
        SessionProject {
            session: PrintSession::new("engine", photos.to_vec()),
            file: dir.join("prints.inverso.toml"),
        }
    }

    fn session_dialog(project: &SessionProject, selection: Vec<usize>) -> State {
        let source = Source::session(project, SessionEngine::default());
        State::new(source, &project.file, selection, ExportPresets::default())
    }

    fn photos_dialog(selection: Vec<usize>) -> State {
        session_dialog(&session_project(Path::new("/photos")), selection)
    }

    /// The running export starts and gives its last export table.
    fn start(state: &mut State) -> toml::Table {
        match state.update(Message::Export) {
            Action::StartExport(last, _) => last,
            _ => panic!("the export must start"),
        }
    }

    #[test]
    fn a_new_roll_starts_with_the_defaults_and_the_export_folder() {
        let state = dialog(vec![]);
        assert_eq!(state.settings, ExportSettings::default());
        assert_eq!(state.folder, PathBuf::from("/scans/roll/export"));
        assert_eq!(state.scope, Scope::All);
        assert_eq!(dialog(vec![1]).scope, Scope::Selected);
    }

    #[test]
    fn invalid_combinations_are_not_selectable() {
        let mut state = dialog(vec![]);
        let _ = state.update(Message::PresetPicked("Archive TIFF".into()));
        assert_eq!(state.settings.color_space, OutputColorSpace::ProPhoto);
        // ProPhoto needs 16 bits: no JPEG and no 8-bit.
        assert!(!state.allows(|s| s.format = FileFormat::Jpeg));
        let _ = state.update(Message::FormatPicked(FileFormat::Jpeg));
        let _ = state.update(Message::BitsPicked(BitDepth::Eight));
        assert_eq!(state.settings.format, FileFormat::Tiff);
        assert_eq!(state.settings.bits, BitDepth::Sixteen);
        // A JPEG cannot be ProPhoto.
        let _ = state.update(Message::ColorSpacePicked(OutputColorSpace::Srgb));
        let _ = state.update(Message::FormatPicked(FileFormat::Jpeg));
        assert_eq!(state.settings.format, FileFormat::Jpeg);
        let _ = state.update(Message::ColorSpacePicked(OutputColorSpace::ProPhoto));
        assert_eq!(state.settings.color_space, OutputColorSpace::Srgb);
    }

    #[test]
    fn selected_frames_need_a_selection() {
        let mut state = dialog(vec![]);
        let _ = state.update(Message::ScopePicked(Scope::Selected));
        assert_eq!(state.scope, Scope::All);
        assert_eq!(state.images(), [0, 1, 2]);
        let mut state = dialog(vec![2]);
        assert_eq!(state.images(), [2]);
        let _ = state.update(Message::ScopePicked(Scope::All));
        assert_eq!(state.images(), [0, 1, 2]);
    }

    #[test]
    fn presets_save_load_and_delete() {
        let mut state = dialog(vec![]);
        let _ = state.update(Message::FormatPicked(FileFormat::Png));
        let _ = state.update(Message::LongSideTyped("1200".into()));
        let _ = state.update(Message::PresetNameTyped(" Small PNG ".into()));
        let Action::SaveExportPresets(saved) = state.update(Message::SavePreset) else {
            panic!("save must store the presets");
        };
        let small = saved.find("small png").unwrap();
        assert_eq!(small.format, FileFormat::Png);
        assert_eq!(small.long_side, NonZeroU32::new(1200));

        let _ = state.update(Message::PresetPicked("Web JPEG".into()));
        assert_eq!(
            state.settings,
            ExportPresets::default().find("Web JPEG").unwrap()
        );
        assert_eq!(state.long_side_text, "2048");
        // A built-in preset cannot be deleted.
        assert!(matches!(state.update(Message::DeletePreset), Action::None));

        let _ = state.update(Message::PresetPicked("Small PNG".into()));
        assert_eq!(state.settings, small);
        let Action::SaveExportPresets(left) = state.update(Message::DeletePreset) else {
            panic!("delete must store the presets");
        };
        assert!(left.user.is_empty());
        assert_eq!(state.preset, None);
    }

    #[test]
    fn a_change_clears_the_preset() {
        let mut state = dialog(vec![]);
        let _ = state.update(Message::PresetPicked("Web JPEG".into()));
        let _ = state.update(Message::QualityChanged(60));
        assert_eq!(state.preset, None);
    }

    #[test]
    fn the_template_example_updates() {
        let mut state = dialog(vec![1]);
        assert_eq!(state.example_name().unwrap(), "DSCF0002.tif");
        let _ = state.update(Message::TemplateTyped("{roll}_{number:03}".into()));
        assert_eq!(state.example_name().unwrap(), "roll_002.tif");
        let _ = state.update(Message::FormatPicked(FileFormat::Png));
        assert_eq!(state.example_name().unwrap(), "roll_002.png");
        // An invalid template keeps the last valid one and blocks the export.
        let _ = state.update(Message::TemplateTyped("{lens}".into()));
        assert!(state.template_error.is_some());
        assert_eq!(state.example_name().unwrap(), "roll_002.png");
        assert!(matches!(state.update(Message::Export), Action::None));
    }

    #[test]
    fn an_invalid_long_side_blocks_the_export() {
        let mut state = dialog(vec![]);
        let _ = state.update(Message::LongSideTyped("0".into()));
        assert!(!state.long_side_valid);
        assert!(matches!(state.update(Message::Export), Action::None));
        let _ = state.update(Message::LongSideTyped(String::new()));
        assert!(state.long_side_valid);
        assert_eq!(state.settings.long_side, None);
    }

    #[test]
    fn the_roll_reopens_with_its_last_export() {
        let mut project = project();
        let last = LastExport {
            settings: ExportPresets::default().find("Web JPEG").unwrap(),
            folder: Some(PathBuf::from("/out")),
        };
        project.roll.last_export = Some(toml::Table::try_from(last).unwrap());
        let state = roll_dialog(&project, vec![]);
        assert_eq!(state.settings.format, FileFormat::Jpeg);
        assert_eq!(state.folder, PathBuf::from("/out"));
        assert_eq!(state.long_side_text, "2048");
    }

    #[test]
    fn a_bad_last_export_gives_the_defaults() {
        let mut project = project();
        project.roll.last_export = Some(toml::from_str("bits = 12\n").unwrap());
        let state = roll_dialog(&project, vec![]);
        assert_eq!(state.settings, ExportSettings::default());
    }

    #[test]
    fn the_running_export_takes_only_cancel_and_events() {
        let mut state = dialog(vec![]);
        let cancel = Arc::new(AtomicBool::new(false));
        state.run = Run::Running {
            progress: None,
            last_step: Instant::now(),
            cancel: Arc::clone(&cancel),
        };
        assert!(matches!(state.update(Message::Close), Action::None));
        let _ = state.update(Message::Cancel);
        assert!(cancel.load(Ordering::Relaxed));
        let summary = Summary {
            written: 1,
            failures: vec![("Frame 2".into(), "bad".into())],
            cancelled: true,
            gpu_notice: None,
            error: None,
        };
        let _ = state.update(Message::Event(Event::Done(summary.clone())));
        assert!(matches!(&state.run, Run::Done(done) if *done == summary));
        assert!(matches!(state.update(Message::Close), Action::Back));
    }

    #[test]
    fn a_session_starts_with_its_own_folder_names_and_scope() {
        let mut state = photos_dialog(vec![1]);
        assert_eq!(state.folder, PathBuf::from("/photos/export"));
        assert_eq!(state.images(), [1]);
        assert_eq!(state.example_name().unwrap(), "b.tif");
        let _ = state.update(Message::TemplateTyped("{roll}{number:02} {film}".into()));
        assert_eq!(state.example_name().unwrap(), "02 Kodak Portra 400.tif");
        let _ = state.update(Message::ScopePicked(Scope::All));
        assert_eq!(state.images(), [0, 1, 2]);
        assert_eq!(photos_dialog(vec![]).scope, Scope::All);
    }

    #[test]
    fn a_session_with_a_prophoto_preset_waits_for_a_color_space() {
        let mut state = photos_dialog(vec![]);
        let _ = state.update(Message::ColorSpacePicked(OutputColorSpace::ProPhoto));
        assert_eq!(state.settings.color_space, OutputColorSpace::Srgb);

        let _ = state.update(Message::PresetPicked("Archive TIFF".into()));
        let archive = ExportPresets::default().find("Archive TIFF").unwrap();
        assert_eq!(state.settings, archive, "the other values stay");
        assert!(!state.has_color_space());
        assert!(matches!(state.update(Message::Export), Action::None));
        assert!(matches!(state.update(Message::SavePreset), Action::None));

        // No color space is selected, so each format is possible.
        let _ = state.update(Message::FormatPicked(FileFormat::Jpeg));
        assert_eq!(state.settings.format, FileFormat::Jpeg);
        assert!(!state.has_color_space());

        let _ = state.update(Message::ColorSpacePicked(OutputColorSpace::AdobeRgb));
        assert_eq!(state.settings.color_space, OutputColorSpace::AdobeRgb);
        assert_eq!(state.presets, ExportPresets::default());
        start(&mut state);
    }

    #[test]
    fn a_photo_that_is_too_large_is_not_exported() {
        let mut state = photos_dialog(vec![]);
        state.large = vec![
            (
                0,
                LargeImage::TooLarge {
                    pixels: 151_000_000,
                },
            ),
            (1, LargeImage::Risky { pixels: 61_000_000 }),
        ];
        assert_eq!(state.images(), [1, 2]);
        assert!(state.large_images_list().is_some());
        state.selection = vec![2];
        state.scope = Scope::Selected;
        assert!(state.large_images_list().is_none());
        state.selection = vec![0];
        assert!(matches!(state.update(Message::Export), Action::None));

        assert_eq!(
            large_image_text(LargeImage::TooLarge {
                pixels: 151_000_000
            }),
            "151.0 megapixels: too large, not exported (the limit is 100)"
        );
        assert_eq!(
            large_image_text(LargeImage::Risky { pixels: 61_000_000 }),
            "61.0 megapixels: the print needs about 6 GB of memory"
        );
    }

    #[test]
    fn the_status_names_the_photo_and_shows_a_cancel_at_once() {
        let mut state = photos_dialog(vec![0, 2]);
        assert_eq!(state.status(&[0, 2], 1, false), "Photo 2 of 2: c.tif");
        assert_eq!(dialog(vec![]).status(&[0, 1, 2], 1, false), "Frame 2 of 3");

        start(&mut state);
        let _ = state.update(Message::Cancel);
        let Run::Running { cancel, .. } = &state.run else {
            panic!("the dialog waits for the end of the export");
        };
        let cancelling = cancel.load(Ordering::Relaxed);
        assert!(
            state
                .status(&[0, 2], 1, cancelling)
                .starts_with("Cancelling…")
        );
    }

    #[test]
    fn a_failed_photo_is_in_the_summary_by_name() {
        let dir = std::env::temp_dir().join("inverso-app-export-failure");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // The photos do not exist.
        let project = session_project(&dir);
        let job = ExportJob {
            folder: dir.join("export"),
            ..ExportJob::default()
        };
        let source = Source::session(&project, SessionEngine::default());
        let events = export(source, vec![1], job, Arc::default());
        let events: Vec<Event> = iced::futures::executor::block_on_stream(events).collect();

        let summary = events.iter().find_map(|event| match event {
            Event::Done(summary) => Some(summary),
            Event::Progress(_) | Event::Tick => None,
        });
        let summary = summary.expect("the export ends with a summary");
        assert_eq!((summary.written, summary.failures.len()), (0, 1));
        assert_eq!(summary.failures[0].0, "b.tif");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_session_reopens_with_its_last_export() {
        let dir = std::env::temp_dir().join("inverso-app-export-last");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut project = session_project(&dir);
        let mut state = session_dialog(&project, vec![]);
        let _ = state.update(Message::PresetPicked("Web JPEG".into()));
        let _ = state.update(Message::ColorSpacePicked(OutputColorSpace::DisplayP3));
        let _ = state.update(Message::FolderChosen(Some(PathBuf::from("/out"))));
        project.session.last_export = Some(start(&mut state));
        save_session(&project.session, &project.file).unwrap();

        project.session = crate::screens::load_session(&project.file).unwrap().session;
        let reopened = session_dialog(&project, vec![]);

        assert_eq!(reopened.settings, state.settings);
        assert_eq!(reopened.folder, PathBuf::from("/out"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
