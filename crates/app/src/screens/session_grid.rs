//! Session grid: thumbnails of the printed photos of a session.

use iced::widget::text::Wrapping;
use iced::widget::{center, column, container, image, row, scrollable, space, stack, text};
use iced::{Center, ContentFit, Element, Fill};

use super::analysis::Thumbnails;
use super::roll_grid::{
    EDGE_HEIGHT, FRAMES_PER_STRIP, PADDING, SPACING, SPROCKET_HEIGHT, STRIP_PADDING, STRIP_SPACING,
    TILE_PADDING, badge, strip_height, strip_width, tile_height, tile_width,
};
use super::{Action, SessionProject};
use crate::theme::{
    self, EDGE_PRINT, Icon, MONO, MUTED, SANS_SEMIBOLD, SPROCKET_HOLE, icon, icon_button, readout,
};
use crate::widgets::sprocket_band;

/// The light table is on: this screen has no switch-on animation.
const LIGHT: f32 = 1.0;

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
    tiles: Vec<Tile>,
    tile_width: f32,
}

#[derive(Debug, Clone)]
pub enum Message {
    Back,
    Save,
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
        }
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
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let bar = row![
            icon_button(Icon::ArrowLeft, "Back", Some(Message::Back)),
            space().width(Fill),
            text(&self.name).font(SANS_SEMIBOLD),
            space().width(Fill),
            icon_button(Icon::Save, "Save", Some(Message::Save)),
        ]
        .spacing(10)
        .align_y(Center);
        column![theme::top_bar(bar), self.light_table(), self.status_bar()].into()
    }

    /// The film strips on the light table, as in the roll grid.
    fn light_table(&self) -> Element<'_, Message> {
        let strips = self
            .tiles
            .chunks(FRAMES_PER_STRIP)
            .map(|tiles| self.strip_view(tiles));
        // Horizontal scroll only in a window too narrow for six small tiles.
        let table = scrollable(column(strips).spacing(STRIP_SPACING))
            .direction(scrollable::Direction::Both {
                vertical: scrollable::Scrollbar::default(),
                horizontal: scrollable::Scrollbar::default(),
            })
            .width(Fill)
            .height(Fill);
        container(table)
            .padding(PADDING)
            .width(Fill)
            .height(Fill)
            .style(theme::light_table(LIGHT))
            .into()
    }

    /// One strip: sprocket bands around the photos, and the file names as edge
    /// print below them.
    fn strip_view<'a>(&self, tiles: &'a [Tile]) -> Element<'a, Message> {
        let photos = row(tiles.iter().map(|tile| self.tile_view(tile))).spacing(SPACING);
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
        }))
        .spacing(SPACING)
        .height(EDGE_HEIGHT);
        container(column![
            sprocket_band(SPROCKET_HEIGHT, SPROCKET_HOLE),
            container(photos).padding([0.0, STRIP_PADDING]),
            sprocket_band(SPROCKET_HEIGHT, SPROCKET_HOLE),
            container(names).padding([0.0, STRIP_PADDING]),
        ])
        .width(strip_width(self.tile_width))
        .height(strip_height(self.tile_width))
        .style(theme::film_strip)
        .into()
    }

    fn tile_view<'a>(&self, tile: &'a Tile) -> Element<'a, Message> {
        let content: Element<'a, Message> = match &tile.thumbnail {
            Ok(handle) => image(handle.clone())
                .width(Fill)
                .height(Fill)
                .content_fit(ContentFit::Cover)
                .into(),
            Err(error) => stack![
                center(text("No preview").color(SPROCKET_HOLE)),
                container(badge(icon(Icon::CircleAlert), error, container::danger))
                    .padding(6)
                    .align_right(Fill),
            ]
            .into(),
        };
        container(content)
            .padding(TILE_PADDING)
            .width(self.tile_width)
            .height(tile_height(self.tile_width))
            .into()
    }

    fn status_bar(&self) -> Element<'_, Message> {
        let mut bar = row![
            readout(self.tiles.len().to_string(), 18.0),
            text("photos").size(12).color(MUTED),
            space().width(Fill),
        ]
        .spacing(8)
        .align_y(Center);
        let failed = self.failures().count();
        if failed > 0 {
            bar = bar.push(
                text(format!("{failed} photo(s) did not load"))
                    .size(12)
                    .style(text::warning),
            );
        }
        container(bar)
            .padding([6, 16])
            .width(Fill)
            .style(theme::chrome)
            .into()
    }
}
