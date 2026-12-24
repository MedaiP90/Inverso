//! Session grid: the photos of a session as paper prints on a table. The user
//! selects photos to copy, paste, reset, and turn them. The side panel holds
//! the settings of the session.

use std::collections::BTreeSet;

use iced::keyboard::{self, Key, key::Named};
use iced::widget::{column, container, image, mouse_area, row, space, text};
use iced::{Center, Element, Fill, Point, Size};
use inverso_project::{PhotoGeometry, PrintSession, SessionPhoto};

use super::analysis::Thumbnails;
use super::light_table::{
    self, PANEL_WIDTH, STRIP_SPACING, Viewport, badge, edited_mark, tile_width,
};
use super::print_controls::{self, Change, Values};
use super::print_note;
use super::print_table::{self, PRINTS_PER_ROW};
use super::selection::{Selection, arrow_step};
use super::{Action, Destination, SessionProject};
use crate::edit::Turn;
use crate::theme::{
    self, Icon, MUTED, SANS_SEMIBOLD, icon, icon_button, icon_only_button, readout,
};

const GRID_ID: &str = "session-grid";

/// One photo in the grid.
#[derive(Debug)]
struct Tile {
    file_name: String,
    /// The printed photo, or the error if it did not load.
    thumbnail: Result<image::Handle, String>,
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
    /// Copy of the session, for the side panel, the marks, and the note.
    session: PrintSession,
    controls: print_controls::State,
    /// `None` while the whole grid fits in the window.
    viewport: Option<Viewport>,
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    Save,
    Export,
    /// Click on the photo at this index.
    Clicked(usize),
    /// Double click on the photo at this index.
    Opened(usize),
    /// Clears the selection, which closes the note.
    ClearSelection,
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
            session: project.session.clone(),
            controls: print_controls::State::default(),
            viewport: None,
        }
    }

    /// Shows the settings, the marks, and the note of `session` after a change.
    pub fn set_session(&mut self, session: &PrintSession) {
        self.session.clone_from(session);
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

    /// Indices of the selected photos.
    pub fn selection(&self) -> &BTreeSet<usize> {
        self.selection.images()
    }

    pub fn update(&mut self, message: Message) -> Action<Message> {
        match message {
            Message::Back => Action::CloseDocument,
            Message::Save => Action::SaveProject,
            Message::Export => Action::Navigate(Destination::Export),
            Message::Clicked(photo) => {
                self.selection.click(&self.order(), photo);
                self.scroll_to_focus()
            }
            Message::Opened(photo) => Action::OpenFrame(photo),
            Message::ClearSelection => {
                self.selection.clear();
                Action::None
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
                // Only the controls of a photo give these two.
                Some(Change::Clear(_) | Change::ApplyToSession(_)) | None => Action::None,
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
                key: Key::Named(Named::Enter),
                ..
            } => {
                if let Some(photo) = self.selection.focus() {
                    return self.update(Message::Opened(photo));
                }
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

    /// Scrolls the row of the focused photo into view.
    fn scroll_to_focus(&self) -> Action<Message> {
        let Some(focus) = self.selection.focus() else {
            return Action::None;
        };
        light_table::scroll_to_row(
            GRID_ID,
            focus / PRINTS_PER_ROW,
            self.viewport,
            print_table::row_height(self.tile_width),
            print_table::scroll_extent(self.tile_width, self.noted().is_some()),
        )
    }

    pub fn view(&self) -> Element<'_, Message> {
        let controls = self.controls.view(Values::Session(&self.session.settings));
        let panel = container(controls.map(Message::Controls))
            .width(PANEL_WIDTH)
            .height(Fill);
        let divider = container(space())
            .width(1)
            .height(Fill)
            .style(theme::divider);
        let body = row![self.table(), divider, panel].height(Fill);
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
            icon_button(Icon::Download, "Export", Some(Message::Export)),
        ]
        .spacing(10)
        .align_y(Center);
        theme::top_bar(bar)
    }

    /// The rows of paper prints on the table.
    fn table(&self) -> Element<'_, Message> {
        let rows = self.tiles.chunks(PRINTS_PER_ROW).enumerate();
        let rows = rows.map(|(row, tiles)| self.row_view(row * PRINTS_PER_ROW, tiles));
        let row_count = rows.len();
        let rows = column(rows).spacing(STRIP_SPACING);
        let content = match self.noted() {
            Some(index) => {
                print_table::with_note(rows, row_count, index, self.tile_width, |size, position| {
                    self.note_view(index, size, position)
                })
            }
            None => rows.into(),
        };
        print_table::table(content, GRID_ID, Message::Scrolled)
    }

    /// The photo that gets the note: the focused photo, while it is selected.
    pub fn noted(&self) -> Option<usize> {
        let focus = self.selection.focus()?;
        (self.selection.images().contains(&focus) && focus < self.session.photos.len())
            .then_some(focus)
    }

    /// The note with the film, the paper, and the adjustments of the photo at
    /// `index`.
    fn note_view(&self, index: usize, size: Size, position: Point) -> Element<'_, Message> {
        let error = self.tiles[index].thumbnail.as_ref().err();
        print_note::view(
            &self.session,
            &self.session.photos[index],
            error.map(String::as_str),
            (size, position),
            Message::Opened(index),
            Message::ClearSelection,
        )
    }

    /// One row with the photos from the index `first`.
    fn row_view<'a>(&self, first: usize, tiles: &'a [Tile]) -> Element<'a, Message> {
        let photos = (first..).zip(tiles);
        print_table::print_row(row(photos.map(|(index, tile)| self.tile_view(index, tile))))
    }

    /// The print of one photo, with its marks beside the file name, so they do
    /// not cover the picture.
    fn tile_view<'a>(&self, index: usize, tile: &'a Tile) -> Element<'a, Message> {
        let selected = self.selection.images().contains(&index);
        let edited = self.session.photos.get(index).is_some_and(is_edited);
        let error = tile.thumbnail.as_ref().err();
        let print = print_table::print(tile.thumbnail.as_ref().ok(), selected, self.tile_width);
        let caption = print_table::caption(
            edited.then(edited_mark),
            &tile.file_name,
            error.map(|error| badge(icon(Icon::CircleAlert), error, container::danger)),
            self.tile_width,
        );
        mouse_area(column![print, caption])
            .on_press(Message::Clicked(index))
            .on_double_click(Message::Opened(index))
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
