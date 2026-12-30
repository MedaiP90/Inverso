//! Undoable edits of a session of digital prints.

use std::collections::BTreeMap;
use std::mem;

use inverso_engine::{Film, OutputPath, Paper, PrintSettings};
use inverso_project::{PhotoGeometry, PrintOverrides, PrintSession, SessionPhoto, SessionSettings};

use crate::edit::Turn;
use crate::history::Edit;

/// One value of the print settings that a photo can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrintValue {
    Film,
    Paper,
    FilmFormat,
    Exposure,
    Temperature,
    Tint,
    PrintExposure,
    FilterMagenta,
    FilterYellow,
    Effects,
    Grain,
    Halation,
}

impl PrintValue {
    /// The photo with these `overrides` has its own value.
    pub fn is_in(self, overrides: &PrintOverrides) -> bool {
        !self.take_from(&mut overrides.clone()).is_empty()
    }

    /// Moves this value out of `overrides`, so the photo uses the session value.
    fn take_from(self, overrides: &mut PrintOverrides) -> PrintOverrides {
        let mut taken = PrintOverrides::default();
        match self {
            Self::Film => taken.film = overrides.film.take(),
            Self::Paper => taken.paper = overrides.paper.take(),
            Self::FilmFormat => taken.film_format = overrides.film_format.take(),
            Self::Exposure => taken.exposure = overrides.exposure.take(),
            Self::Temperature => taken.temperature = overrides.temperature.take(),
            Self::Tint => taken.tint = overrides.tint.take(),
            Self::PrintExposure => taken.print_exposure = overrides.print_exposure.take(),
            Self::FilterMagenta => taken.filter_magenta = overrides.filter_magenta.take(),
            Self::FilterYellow => taken.filter_yellow = overrides.filter_yellow.take(),
            Self::Effects => taken.effects = overrides.effects.take(),
            Self::Grain => taken.grain = overrides.grain.take(),
            Self::Halation => taken.halation = overrides.halation.take(),
        }
        taken
    }
}

/// The values of one photo that the commands change.
#[derive(Clone, Debug, PartialEq)]
struct PhotoValues {
    geometry: PhotoGeometry,
    overrides: PrintOverrides,
}

impl PhotoValues {
    fn of(photo: &SessionPhoto) -> Self {
        Self {
            geometry: photo.geometry,
            overrides: photo.overrides.clone(),
        }
    }
}

/// One undoable change of a session: the new session settings, and the new
/// values of some photos. It holds only the values that change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionCommand {
    settings: Option<SessionSettings>,
    photos: BTreeMap<usize, PhotoValues>,
}

impl SessionCommand {
    /// Sets the given `values` of the session. The photos keep their own values.
    ///
    /// A new film without a paper in `values` changes the paper as
    /// [`paper_after_film_change`] tells. The recommended paper is stored as no
    /// paper, so photos with another film use the recommended paper of that film.
    pub fn set(session: &PrintSession, values: &PrintOverrides) -> Self {
        let old = &session.settings;
        let mut new = values.applied_to(old);
        if values.paper.is_none() {
            new.print.paper =
                paper_after_film_change(&old.print.film, &new.print.film, new.print.paper);
        }
        if new.print.paper.as_deref() == recommended_paper(&new.print.film) {
            new.print.paper = None;
        }
        Self {
            settings: (new != *old).then_some(new),
            photos: BTreeMap::new(),
        }
    }

    /// Sets the given `values` of the photo at `index`, also if they are equal
    /// to the session values. A new film changes only the paper of the photo
    /// itself: a photo without its own paper keeps the paper of the session.
    pub fn set_photo(session: &PrintSession, index: usize, values: &PrintOverrides) -> Self {
        Self::map_photos(session, [index], |photo| {
            let mut overrides = merged(&photo.overrides, values);
            if values.paper.is_none() {
                overrides.paper = own_paper_after(session, photo, &overrides);
            }
            photo.overrides = overrides;
        })
    }

    /// Clears `value` of the photo at `index`, so it uses the session value.
    pub fn clear_photo_value(session: &PrintSession, index: usize, value: PrintValue) -> Self {
        Self::map_photos(session, [index], |photo| {
            let mut overrides = photo.overrides.clone();
            value.take_from(&mut overrides);
            if value == PrintValue::Film {
                overrides.paper = own_paper_after(session, photo, &overrides);
            }
            photo.overrides = overrides;
        })
    }

    /// Moves `value` of the photo at `index` to the session. The other photos
    /// keep their own values. `None` if the photo does not have the value.
    pub fn apply_to_session(
        session: &PrintSession,
        index: usize,
        value: PrintValue,
    ) -> Option<Self> {
        let mut moved = PrintOverrides::default();
        let clear = Self::map_photos(session, [index], |photo| {
            moved = value.take_from(&mut photo.overrides);
        });
        (!moved.is_empty()).then(|| Self {
            photos: clear.photos,
            ..Self::set(session, &moved)
        })
    }

    /// Gives each photo in `photos` the `copied` changes of another photo. Each
    /// photo keeps its own geometry.
    pub fn paste(
        session: &PrintSession,
        photos: impl IntoIterator<Item = usize>,
        copied: &PrintOverrides,
    ) -> Self {
        Self::map_photos(session, photos, |photo| photo.overrides = copied.clone())
    }

    /// Clears the changes of `photos`, so they use the session values. Each
    /// photo keeps its geometry.
    pub fn reset(session: &PrintSession, photos: impl IntoIterator<Item = usize>) -> Self {
        Self::paste(session, photos, &PrintOverrides::default())
    }

    /// Sets the crop, the rotation, and the orientation of the photo at `index`.
    pub fn set_geometry(session: &PrintSession, index: usize, geometry: PhotoGeometry) -> Self {
        Self::map_photos(session, [index], |photo| photo.geometry = geometry)
    }

    /// Changes the orientation of each photo in `photos` by `turn`.
    pub fn orient(
        session: &PrintSession,
        photos: impl IntoIterator<Item = usize>,
        turn: Turn,
    ) -> Self {
        Self::map_photos(session, photos, |photo| {
            let geometry = &mut photo.geometry;
            (geometry.mirror, geometry.orientation) =
                turn.apply(geometry.mirror, geometry.orientation);
        })
    }

    /// Runs `change` on a copy of each photo in `photos`, and keeps the photos
    /// that are different after it.
    fn map_photos(
        session: &PrintSession,
        photos: impl IntoIterator<Item = usize>,
        mut change: impl FnMut(&mut SessionPhoto),
    ) -> Self {
        let photos = photos
            .into_iter()
            .filter_map(|index| {
                let old = session.photos.get(index)?;
                let mut new = old.clone();
                change(&mut new);
                (new != *old).then(|| (index, PhotoValues::of(&new)))
            })
            .collect();
        Self {
            settings: None,
            photos,
        }
    }
}

impl Edit for SessionCommand {
    type Document = PrintSession;

    fn is_empty(&self) -> bool {
        self.settings.is_none() && self.photos.is_empty()
    }

    fn swap(&mut self, session: &mut PrintSession) -> Vec<usize> {
        let before = looks(session);
        if let Some(settings) = &mut self.settings {
            mem::swap(settings, &mut session.settings);
        }
        for (&index, values) in &mut self.photos {
            if let Some(photo) = session.photos.get_mut(index) {
                mem::swap(&mut values.geometry, &mut photo.geometry);
                mem::swap(&mut values.overrides, &mut photo.overrides);
            }
        }
        let after = looks(session);
        let photos = before.iter().zip(&after).enumerate();
        photos
            .filter(|(_, (before, after))| before != after)
            .map(|(index, _)| index)
            .collect()
    }

    fn has_targets_of(&self, other: &Self) -> bool {
        self.settings.is_some() == other.settings.is_some()
            && self.photos.keys().eq(other.photos.keys())
    }
}

/// Everything that changes the thumbnail of each photo.
fn looks(session: &PrintSession) -> Vec<(PrintSettings, PhotoGeometry)> {
    let photos = session.photos.iter();
    photos
        .map(|photo| (visible_settings(session, photo), photo.geometry))
        .collect()
}

/// The settings of `photo` with a fixed value for each setting that its
/// thumbnail does not show: the effects, and the print of a positive film.
fn visible_settings(session: &PrintSession, photo: &SessionPhoto) -> PrintSettings {
    let fixed = PrintSettings::default();
    let settings = PrintSettings {
        effects: fixed.effects,
        grain: fixed.grain,
        halation: fixed.halation,
        ..session.effective_settings(photo).print
    };
    match recommended_paper(&settings.film) {
        Some(recommended) => PrintSettings {
            paper: settings.paper.or_else(|| Some(recommended.to_owned())),
            ..settings
        },
        None => PrintSettings {
            paper: None,
            print_exposure: fixed.print_exposure,
            filter_magenta: fixed.filter_magenta,
            filter_yellow: fixed.filter_yellow,
            ..settings
        },
    }
}

/// The recommended paper of the film with the ID `film`, or `None` for a
/// positive film, which has no print.
fn recommended_paper(film: &str) -> Option<&'static str> {
    match Film::by_id(film).ok()?.output_path() {
        OutputPath::Print { default_paper } => Some(Paper::id(default_paper)),
        OutputPath::DirectScan => None,
    }
}

/// The stored `paper` after a change from `old_film` to `new_film`.
///
/// The recommended paper of the old film becomes the recommended paper of the
/// new film. Another paper stays, because the user selected it. A positive film
/// does not use the paper but keeps it, for a change back to a negative film.
fn paper_after_film_change(
    old_film: &str,
    new_film: &str,
    paper: Option<String>,
) -> Option<String> {
    match (recommended_paper(old_film), recommended_paper(new_film)) {
        (Some(old), Some(new)) if paper.as_deref() == Some(old) => Some(new.to_owned()),
        _ => paper,
    }
}

/// The own paper of `photo` when its changes become `overrides`.
fn own_paper_after(
    session: &PrintSession,
    photo: &SessionPhoto,
    overrides: &PrintOverrides,
) -> Option<String> {
    let session_film = &session.settings.print.film;
    let old_film = photo.overrides.film.as_ref().unwrap_or(session_film);
    let new_film = overrides.film.as_ref().unwrap_or(session_film);
    paper_after_film_change(old_film, new_film, overrides.paper.clone())
}

/// `overrides` with each value that `values` has.
fn merged(overrides: &PrintOverrides, values: &PrintOverrides) -> PrintOverrides {
    let (old, new) = (overrides, values);
    PrintOverrides {
        film: new.film.clone().or_else(|| old.film.clone()),
        paper: new.paper.clone().or_else(|| old.paper.clone()),
        film_format: new.film_format.or(old.film_format),
        exposure: new.exposure.or(old.exposure),
        temperature: new.temperature.or(old.temperature),
        tint: new.tint.or(old.tint),
        print_exposure: new.print_exposure.or(old.print_exposure),
        filter_magenta: new.filter_magenta.or(old.filter_magenta),
        filter_yellow: new.filter_yellow.or(old.filter_yellow),
        effects: new.effects.or(old.effects),
        grain: new.grain.or(old.grain),
        halation: new.halation.or(old.halation),
    }
}

#[cfg(test)]
mod tests {
    use inverso_project::{NormRect, Orientation};

    use super::*;
    use crate::history::History;

    const PORTRA_400: &str = "kodak_portra_400";
    const PRO_400H: &str = "fujifilm_pro_400h";
    const VELVIA: &str = "fujifilm_velvia_100";
    const PROVIA: &str = "fujifilm_provia_100f";
    const PORTRA_ENDURA: &str = "kodak_portra_endura";
    const CRYSTAL_ARCHIVE: &str = "fujifilm_crystal_archive_typeii";
    const CINEMA_PAPER: &str = "kodak_2383";

    /// A session of four photos on Portra 400. Photo 1 has its own exposure.
    fn session() -> PrintSession {
        let photos = (0..4).map(|i| SessionPhoto::new(format!("{i}.raf")));
        let mut session = PrintSession::new("engine", photos.collect());
        session.photos[1].overrides = exposure(1.0);
        session
    }

    fn exposure(value: f32) -> PrintOverrides {
        PrintOverrides {
            exposure: Some(value),
            ..PrintOverrides::default()
        }
    }

    fn film(id: &str) -> PrintOverrides {
        PrintOverrides {
            film: Some(id.into()),
            ..PrintOverrides::default()
        }
    }

    fn paper(id: &str) -> PrintOverrides {
        PrintOverrides {
            paper: Some(id.into()),
            ..PrintOverrides::default()
        }
    }

    fn geometry() -> PhotoGeometry {
        PhotoGeometry {
            rotation: 1.5,
            mirror: true,
            orientation: Orientation::from_quarter_turns(1),
            crop: Some(NormRect {
                x: 0.1,
                y: 0.1,
                width: 0.5,
                height: 0.5,
            }),
        }
    }

    /// Applies `command` to a copy of `session`.
    fn after(session: &PrintSession, mut command: SessionCommand) -> PrintSession {
        let mut session = session.clone();
        command.swap(&mut session);
        session
    }

    #[test]
    fn each_command_is_one_undo_step_with_its_stale_photos() {
        let start = session();
        let commands = [
            (SessionCommand::set(&start, &exposure(0.5)), vec![0, 2, 3]),
            (SessionCommand::set(&start, &film(VELVIA)), vec![0, 1, 2, 3]),
            (
                SessionCommand::set_photo(&start, 2, &exposure(0.5)),
                vec![2],
            ),
            (
                SessionCommand::clear_photo_value(&start, 1, PrintValue::Exposure),
                vec![1],
            ),
            (
                SessionCommand::apply_to_session(&start, 1, PrintValue::Exposure).unwrap(),
                vec![0, 2, 3],
            ),
            (
                SessionCommand::paste(&start, [0, 2, 3], &exposure(2.0)),
                vec![0, 2, 3],
            ),
            (SessionCommand::reset(&start, [0, 1]), vec![1]),
            (SessionCommand::set_geometry(&start, 3, geometry()), vec![3]),
            (
                SessionCommand::orient(&start, [0, 3], Turn::Left),
                vec![0, 3],
            ),
        ];
        for (command, stale) in commands {
            let mut session = start.clone();
            let mut history = History::default();

            let affected = history.apply(&mut session, command.clone());
            let changed = session.clone();
            assert_eq!(affected.as_ref(), Some(&stale), "{command:?}");
            assert_ne!(changed, start);

            assert_eq!(history.undo(&mut session).as_ref(), Some(&stale));
            assert_eq!(session, start);
            assert_eq!(history.undo(&mut session), None);

            assert_eq!(history.redo(&mut session), Some(stale));
            assert_eq!(session, changed);
        }
    }

    #[test]
    fn values_that_no_thumbnail_shows_make_no_photo_stale() {
        let mut session = session();
        let effects = PrintOverrides {
            effects: Some(false),
            grain: Some(0.0),
            halation: Some(2.0),
            ..PrintOverrides::default()
        };
        let command = SessionCommand::set(&session, &effects);
        assert_eq!(
            History::default().apply(&mut session, command),
            Some(vec![])
        );

        session.settings.print.film = VELVIA.into();
        let command = SessionCommand::set(&session, &paper(CINEMA_PAPER));
        assert_eq!(
            History::default().apply(&mut session, command),
            Some(vec![])
        );
    }

    #[test]
    fn one_drag_is_one_undo_step() {
        let mut session = session();
        let start = session.clone();
        let mut history = History::default();
        let command = SessionCommand::set(&session, &exposure(-1.0));
        history.apply(&mut session, command);
        let before_drag = session.clone();
        // The second step changes nothing and must not end the drag.
        for value in [-1.0, 0.2, 0.2, 0.4] {
            let command = SessionCommand::set(&session, &exposure(value));
            history.drag(&mut session, command);
        }
        history.end_drag();
        assert_eq!(session.settings.print.exposure, 0.4);

        history.undo(&mut session);
        assert_eq!(session, before_drag);
        history.undo(&mut session);
        assert_eq!(session, start);
    }

    #[test]
    fn a_photo_stores_a_value_equal_to_the_session_value() {
        let session = session();
        let changed = after(
            &session,
            SessionCommand::set_photo(&session, 0, &exposure(0.0)),
        );
        assert_eq!(changed.photos[0].overrides, exposure(0.0));
    }

    #[test]
    fn apply_to_session_moves_one_value_and_keeps_the_other_photos() {
        let mut session = session();
        session.photos[0].overrides = PrintOverrides {
            tint: Some(0.2),
            ..exposure(0.5)
        };

        let command = SessionCommand::apply_to_session(&session, 0, PrintValue::Exposure);
        let changed = after(&session, command.unwrap());

        assert_eq!(changed.settings.print.exposure, 0.5);
        assert_eq!(changed.photos[0].overrides.exposure, None);
        assert_eq!(changed.photos[0].overrides.tint, Some(0.2));
        assert_eq!(changed.photos[1], session.photos[1]);
        assert_eq!(
            SessionCommand::apply_to_session(&session, 2, PrintValue::Exposure),
            None
        );
    }

    #[test]
    fn a_new_film_keeps_only_a_paper_that_the_user_selected() {
        // Old film, stored paper, new film, stored paper after the change.
        let cases = [
            // Negative to negative.
            (PORTRA_400, None, PRO_400H, None),
            (PORTRA_400, Some(PORTRA_ENDURA), PRO_400H, None),
            (PORTRA_400, Some(CINEMA_PAPER), PRO_400H, Some(CINEMA_PAPER)),
            // Negative to positive.
            (PORTRA_400, None, VELVIA, None),
            (PORTRA_400, Some(CINEMA_PAPER), VELVIA, Some(CINEMA_PAPER)),
            // Positive to negative.
            (VELVIA, None, PORTRA_400, None),
            (VELVIA, Some(CINEMA_PAPER), PORTRA_400, Some(CINEMA_PAPER)),
            // Positive to positive.
            (VELVIA, None, PROVIA, None),
            (VELVIA, Some(CINEMA_PAPER), PROVIA, Some(CINEMA_PAPER)),
        ];
        for (old_film, old_paper, new_film, new_paper) in cases {
            let mut start = session();
            start.settings.print.film = old_film.into();
            start.settings.print.paper = old_paper.map(Into::into);
            let mut session = start.clone();
            let mut history = History::default();

            let command = SessionCommand::set(&session, &film(new_film));
            history.apply(&mut session, command);

            let print = &session.settings.print;
            assert_eq!(print.film, new_film);
            assert_eq!(
                print.paper.as_deref(),
                new_paper,
                "{old_film} on {old_paper:?} to {new_film}"
            );
            history.undo(&mut session);
            assert_eq!(session, start);
        }
    }

    #[test]
    fn a_new_film_of_a_photo_changes_only_its_own_recommended_paper() {
        let mut session = session();
        session.settings.print.paper = Some(CINEMA_PAPER.into());
        session.photos[0].overrides = paper(PORTRA_ENDURA);

        let own_paper = after(
            &session,
            SessionCommand::set_photo(&session, 0, &film(PRO_400H)),
        );
        let session_paper = after(
            &session,
            SessionCommand::set_photo(&session, 2, &film(PRO_400H)),
        );

        let paper_of = |photo: &SessionPhoto| photo.overrides.paper.clone();
        assert_eq!(
            paper_of(&own_paper.photos[0]).as_deref(),
            Some(CRYSTAL_ARCHIVE)
        );
        assert_eq!(paper_of(&session_paper.photos[2]), None);

        let back = SessionCommand::clear_photo_value(&own_paper, 0, PrintValue::Film);
        let back = after(&own_paper, back);
        assert_eq!(back.photos[0].overrides, paper(PORTRA_ENDURA));
    }

    #[test]
    fn a_film_and_a_paper_change_together_in_one_step() {
        let session = session();
        let cinema = PrintOverrides {
            paper: Some(PORTRA_ENDURA.into()),
            ..film(PRO_400H)
        };
        let changed = after(&session, SessionCommand::set(&session, &cinema));
        assert_eq!(changed.settings.print.film, PRO_400H);
        assert_eq!(changed.settings.print.paper.as_deref(), Some(PORTRA_ENDURA));
    }

    #[test]
    fn paste_to_three_photos_is_one_step_and_keeps_each_geometry() {
        let mut session = session();
        session.photos[2].geometry = geometry();
        let start = session.clone();
        let mut history = History::default();

        let command = SessionCommand::paste(&session, [0, 2, 3], &exposure(-0.5));
        history.apply(&mut session, command);

        for index in [0, 2, 3] {
            assert_eq!(session.photos[index].overrides, exposure(-0.5));
        }
        assert_eq!(session.photos[2].geometry, geometry());
        history.undo(&mut session);
        assert_eq!(session, start);
    }
}
