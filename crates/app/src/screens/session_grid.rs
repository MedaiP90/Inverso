//! Session grid: thumbnails of the printed photos of a session. The user
//! selects photos to copy, paste, reset, and turn them. The side panel holds
//! the settings of the session.

use iced::keyboard::{self, Key, key::Named};
use iced::widget::text::Wrapping;
use iced::widget::{center, column, container, image, mouse_area, row, space, stack, text};
use iced::{Center, ContentFit, Element, Fill};
use inverso_engine::PrintSettings;
use inverso_project::{PhotoGeometry, PrintSession, SessionPhoto};

use super::analysis::Thumbnails;
use super::light_table::{
    self, FRAMES_PER_STRIP, PANEL_WIDTH, STRIP_SPACING, Viewport, badge, edited_mark, strip_height,
    tile_width,
};
use super::print_controls::{self, Change};
use super::selection::{Selection, arrow_step};
use super::{Action, SessionProject};
use crate::edit::Turn;
use crate::theme::{
    self, EDGE_PRINT, Icon, MONO, MUTED, SANS_SEMIBOLD, SPROCKET_HOLE, icon, icon_button,
    icon_only_button, readout,
};

/// The light table is on: this screen has no switch-on animation.
const LIGHT: f32 = 1.0;
const GRID_ID: &str = "session-grid";

/// One photo in the grid.
#[derive(Debug)]
struct Tile {
    file_name: String,
    /// The printed photo, or the error if it did not load.
    thumbnail: Result<image::Handle, String>,
    /// The photo has its own settings, crop, or orientation.
    edited: bool,
}

#[derive(Debug)]
pub struct State {
    /// Name of the session: the folder that holds its file.
    name: String,
    /// The photos in the order of the session.
    tiles: Vec<Tile>,
    tile_width: f32,
    selection: Selection,
    /// Copied settings exist, so "Paste settings" can work.
    can_paste: bool,
    /// Copy of the session settings, for the side panel.
    settings: PrintSettings,
    controls: print_controls::State,
    /// `None` while the whole grid fits in the window.
    viewport: Option<Viewport>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    Save,
    /// Click on the photo at this index.
    Clicked(usize),
    Keyboard(keyboard::Event),
    /// The grid scrolled or changed size: top offset and visible height.
    Scrolled(f32, f32),
    CopySettings,
    PasteSettings,
    ResetPhotos,
    /// Changes the orientation of the selected photos.
    Orient(Turn),
    Controls(print_controls::Message),
}

impl State {
    /// Makes the grid of `project` with its loaded `thumbnails`.
    pub fn new(project: &SessionProject, thumbnails: Thumbnails, window_width: f32) -> Self {
        let photos = &project.session.photos;
        let mut tiles: Vec<Tile> = photos
            .iter()
            .map(|photo| Tile {
                file_name: photo
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                thumbnail: Err("not loaded".to_owned()),
                edited: is_edited(photo),
            })
            .collect();
        let ready = thumbnails
            .ready
            .into_iter()
            .map(|(i, image)| (i, Ok(image)));
        let failed = thumbnails.failures.into_iter().map(|(i, e)| (i, Err(e)));
        for (index, thumbnail) in ready.chain(failed) {
            if let Some(tile) = tiles.get_mut(index) {
                tile.thumbnail = thumbnail;
            }
        }
        Self {
            name: project.name(),
            tiles,
            tile_width: tile_width(window_width),
            selection: Selection::default(),
            can_paste: false,
            settings: project.session.settings.print.clone(),
            controls: print_controls::State::default(),
            viewport: None,
        }
    }

    /// Shows the settings and the marks of `session` after a change.
    pub fn set_session(&mut self, session: &PrintSession) {
        self.settings.clone_from(&session.settings.print);
        for (tile, photo) in self.tiles.iter_mut().zip(&session.photos) {
            tile.edited = is_edited(photo);
        }
    }

    /// Turns the "Paste settings" button on or off.
    pub fn set_can_paste(&mut self, can_paste: bool) {
        self.can_paste = can_paste;
    }

    /// Fits the tiles to a window of `window_width`.
    pub fn resize(&mut self, window_width: f32) {
        self.tile_width = tile_width(window_width);
    }

    /// Shows a new thumbnail of the photo at `index`.
    pub fn set_thumbnail(&mut self, index: usize, thumbnail: image::Handle) {
        if let Some(tile) = self.tiles.get_mut(index) {
            tile.thumbnail = Ok(thumbnail);
        }
    }

    /// The errors of the photos that did not load, by file name.
    pub fn failures(&self) -> impl Iterator<Item = (&str, &str)> {
        self.tiles.iter().filter_map(|tile| {
            let error = tile.thumbnail.as_ref().err()?;
            Some((tile.file_name.as_str(), error.as_str()))
        })
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::CloseDocument,
            Message::Save => Action::SaveProject,
            Message::Clicked(photo) => {
                self.selection.click(&self.order(), photo);
                self.scroll_to_focus()
            }
            Message::Keyboard(event) => self.key(event),
            Message::Scrolled(top, height) => {
                self.viewport = Some((top, height));
                Action::None
            }
            Message::CopySettings => match self.selection.images().first() {
                Some(&photo) => Action::CopySettings(photo),
                None => Action::None,
            },
            Message::PasteSettings => Action::PasteSettings(self.selection.to_vec()),
            Message::ResetPhotos => Action::ResetFrames(self.selection.to_vec()),
            Message::Orient(turn) => Action::Orient(self.selection.to_vec(), turn),
            Message::Controls(message) => match self.controls.update(message) {
                Some(Change::Set(values)) => Action::SetSessionValues(values),
                Some(Change::Drag(values)) => Action::DragSessionValues(values),
                Some(Change::DragEnd) => Action::DragEnd,
                None => Action::None,
            },
        }
    }

    fn key(&mut self, event: keyboard::Event) -> Action<Message> {
        match event {
            keyboard::Event::ModifiersChanged(modifiers) => {
                self.selection.set_modifiers(modifiers);
            }
            // The arrow keys and Ctrl with the mouse wheel move a slider without
            // a release message, and the thumbnails wait for the end of a drag.
            keyboard::Event::KeyReleased { .. } => return Action::DragEnd,
            keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            } => {
                if self.controls.is_list_open() {
                    return self.update(Message::Controls(print_controls::Message::ListClosed));
                }
                self.selection.clear();
            }
            keyboard::Event::KeyPressed {
                key: Key::Named(named),
                modifiers,
                ..
            } => {
                if let Some(step) = arrow_step(named) {
                    self.selection.move_focus(&self.order(), step, modifiers);
                    return self.scroll_to_focus();
                }
            }
            keyboard::Event::KeyPressed { .. } => {}
        }
        Action::None
    }

    /// The indices of the photos in display order.
    fn order(&self) -> Vec<usize> {
        (0..self.tiles.len()).collect()
    }

    /// Scrolls the strip of the focused photo into view.
    fn scroll_to_focus(&self) -> Action<Message> {
        let Some(focus) = self.selection.focus() else {
            return Action::None;
        };
        light_table::scroll_to_row(
            GRID_ID,
            focus / FRAMES_PER_STRIP,
            self.viewport,
            self.tile_width,
            strip_height(self.tile_width),
        )
    }

    pub fn view(&self) -> Element<'_, Message> {
        let panel = container(self.controls.view(&self.settings).map(Message::Controls))
            .width(PANEL_WIDTH)
            .height(Fill);
        let divider = container(space())
            .width(1)
            .height(Fill)
            .style(theme::divider);
        let body = row![self.light_table(), divider, panel].height(Fill);
        column![self.top_bar(), body, self.status_bar()].into()
    }

    /// The name of the session, and the actions on the selected photos.
    fn top_bar(&self) -> Element<'_, Message> {
        let selected = self.selection.images().len();
        let on_selection = |message| (selected > 0).then_some(message);
        let turn = |turn| on_selection(Message::Orient(turn));
        let actions = row![
            icon_only_button(
                Icon::Copy,
                "Copy settings",
                (selected == 1).then_some(Message::CopySettings),
            ),
            icon_only_button(
                Icon::ClipboardPaste,
                "Paste settings to the selected photos",
                on_selection(Message::PasteSettings).filter(|_| self.can_paste),
            ),
            icon_only_button(
                Icon::RotateCcw,
                "Reset the selected photos to the session settings",
                on_selection(Message::ResetPhotos),
            ),
            icon_only_button(Icon::RotateCcwSquare, "Rotate left", turn(Turn::Left)),
            icon_only_button(Icon::RotateCwSquare, "Rotate right", turn(Turn::Right)),
            // The icons show the axis of the flip, as in the frame view.
            icon_only_button(
                Icon::FlipVertical2,
                "Flip horizontally",
                turn(Turn::FlipHorizontally),
            ),
            icon_only_button(
                Icon::FlipHorizontal2,
                "Flip vertically",
                turn(Turn::FlipVertically),
            ),
        ]
        .spacing(6);
        let bar = row![
            icon_button(Icon::ArrowLeft, "Back", Some(Message::Back)),
            space().width(Fill),
            text(&self.name).font(SANS_SEMIBOLD),
            space().width(Fill),
            actions,
            icon_button(Icon::Save, "Save", Some(Message::Save)),
        ]
        .spacing(10)
        .align_y(Center);
        theme::top_bar(bar)
    }

    /// The film strips on the light table, as in the roll grid.
    fn light_table(&self) -> Element<'_, Message> {
        let strips = self
            .tiles
            .chunks(FRAMES_PER_STRIP)
            .enumerate()
            .map(|(row, tiles)| self.strip_view(row * FRAMES_PER_STRIP, tiles));
        let strips = column(strips).spacing(STRIP_SPACING);
        light_table::table(
            light_table::scroll_area(strips, GRID_ID, Message::Scrolled),
            LIGHT,
        )
    }

    /// One strip with the photos from the index `first`, and the file names as
    /// edge print below them.
    fn strip_view<'a>(&self, first: usize, tiles: &'a [Tile]) -> Element<'a, Message> {
        let photos = row((first..)
            .zip(tiles)
            .map(|(index, tile)| self.tile_view(index, tile)));
        let names = row(tiles.iter().map(|tile| {
            container(
                text(&tile.file_name)
                    .font(MONO)
                    .size(11)
                    .color(EDGE_PRINT)
                    .wrapping(Wrapping::None),
            )
            .width(self.tile_width)
            .center_x(self.tile_width)
            .clip(true)
            .into()
        }));
        light_table::strip(photos, names, self.tile_width, LIGHT)
    }

    fn tile_view<'a>(&self, index: usize, tile: &'a Tile) -> Element<'a, Message> {
        let picture: Element<'a, Message> = match &tile.thumbnail {
            Ok(handle) => image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Cover)
                .into(),
            Err(_) => center(text("No preview").color(SPROCKET_HOLE)).into(),
        };
        let error = tile.thumbnail.as_ref().err();
        let marks = row![
            tile.edited.then(edited_mark),
            space().width(Fill),
            error.map(|error| badge(icon(Icon::CircleAlert), error, container::danger)),
        ];
        mouse_area(light_table::tile(
            stack![picture, container(marks).padding(6)],
            self.selection.images().contains(&index),
            self.tile_width,
        ))
        .on_press(Message::Clicked(index))
        .into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let failed = self.failures().count();
        let failures = (failed > 0).then(|| {
            text(format!("{failed} photo(s) did not load"))
                .size(12)
                .style(text::warning)
        });
        let selected = self.selection.images().len();
        let bar = row![
            readout(self.tiles.len().to_string(), 18.0),
            text("photos").size(12).color(MUTED),
            space().width(Fill),
            failures,
            text(format!("{selected} selected")).size(12).color(MUTED),
        ]
        .spacing(8)
        .align_y(Center);
        container(bar)
            .padding([6, 16])
            .width(Fill)
            .style(theme::chrome)
            .into()
    }
}

/// The photo has a value that is different from a new photo.
fn is_edited(photo: &SessionPhoto) -> bool {
    !photo.overrides.is_empty() || photo.geometry != PhotoGeometry::default()
}
