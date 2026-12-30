//! Save and load of the session file `prints.inverso.toml`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::document::{self, FileKind};
use crate::error::ProjectError;
use crate::session::PrintSession;

/// Usual file name of a session file, next to the photos.
pub const SESSION_FILE_NAME: &str = "prints.inverso.toml";

/// Version of the session file format that this code writes and reads. It is
/// independent of the version of the roll file.
pub const SESSION_SCHEMA_VERSION: u32 = 1;

/// The simulation engine of the caller. This crate does not know the films
/// and the papers.
#[derive(Clone, Copy, Debug)]
pub struct PrintEngine<'a> {
    /// Name and version, as in [`PrintSession::engine`].
    pub version: &'a str,
    /// IDs of all films.
    pub films: &'a [&'a str],
    /// IDs of all papers.
    pub papers: &'a [&'a str],
}

/// A session from a file.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedSession {
    /// The session, with the engine version of the caller. Thus the next save
    /// writes the version that makes the prints.
    pub session: PrintSession,
    /// The engine version in the file, if it is not the version of the
    /// caller. The colors can be different.
    pub other_engine: Option<String>,
}

/// Content of the session file: the version, then the session.
#[derive(Serialize, Deserialize)]
struct SessionFile {
    schema_version: u32,
    #[serde(flatten)]
    session: PrintSession,
}

/// Writes `session` to the session file `path`.
///
/// The file stores the photo paths relative to its folder, with `/` as
/// separator, so the folder can move. A path on another drive stays absolute.
/// An error never leaves a damaged session file.
///
/// # Errors
///
/// Returns an error if a path is not valid UTF-8 or if the file cannot be
/// written.
pub fn save_session(session: &PrintSession, path: &Path) -> Result<(), ProjectError> {
    let mut session = session.clone();
    document::make_relative(photo_paths(&mut session), path)?;
    let file = SessionFile {
        schema_version: SESSION_SCHEMA_VERSION,
        session,
    };
    document::write(&file, path)
}

/// Reads the session file `path`. The photo paths become absolute, and each
/// number is limited to its range. A photo that does not exist is not an
/// error.
///
/// # Errors
///
/// Returns an error if the file cannot be read, if it is not a valid session
/// file, if it is a roll, if its format version is newer than
/// [`SESSION_SCHEMA_VERSION`], or if `engine` does not have one of its films
/// or papers.
pub fn load_session(path: &Path, engine: &PrintEngine<'_>) -> Result<LoadedSession, ProjectError> {
    let (table, _) = document::read(path, FileKind::Session, SESSION_SCHEMA_VERSION)?;
    let SessionFile { mut session, .. } = table.try_into().map_err(ProjectError::parse(path))?;
    check_ids(&session, engine, path)?;
    session.settings = session.settings.limited();
    for photo in &mut session.photos {
        photo.geometry = photo.geometry.limited();
        photo.overrides = std::mem::take(&mut photo.overrides).limited();
    }
    document::make_absolute(photo_paths(&mut session), path)?;
    let file_engine = std::mem::replace(&mut session.engine, engine.version.to_owned());
    Ok(LoadedSession {
        session,
        other_engine: (file_engine != engine.version).then_some(file_engine),
    })
}

/// Checks the films and papers of the session and of each photo. The app
/// never selects another film or paper without a message.
fn check_ids(
    session: &PrintSession,
    engine: &PrintEngine<'_>,
    path: &Path,
) -> Result<(), ProjectError> {
    let settings = &session.settings.print;
    let changes = || session.photos.iter().map(|photo| &photo.overrides);
    let mut films = std::iter::once(&settings.film).chain(changes().flat_map(|c| &c.film));
    let mut papers = settings
        .paper
        .iter()
        .chain(changes().flat_map(|c| &c.paper));
    if let Some(film) = films.find(|id| !engine.films.contains(&id.as_str())) {
        return Err(ProjectError::UnknownFilm {
            path: path.to_owned(),
            film: film.clone(),
        });
    }
    if let Some(paper) = papers.find(|id| !engine.papers.contains(&id.as_str())) {
        return Err(ProjectError::UnknownPaper {
            path: path.to_owned(),
            paper: paper.clone(),
        });
    }
    Ok(())
}

fn photo_paths(session: &mut PrintSession) -> impl Iterator<Item = &mut PathBuf> {
    session.photos.iter_mut().map(|photo| &mut photo.path)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use inverso_core::{NormRect, PrintSettings};

    use super::*;
    use crate::document::file_kind;
    use crate::session::tests::all_overrides;
    use crate::{
        FilmFormat, FilmType, Orientation, PROJECT_FILE_NAME, PhotoGeometry, PrintOverrides, Roll,
        SessionPhoto, SessionSettings,
    };

    const ENGINE: PrintEngine<'_> = PrintEngine {
        version: "engine 1",
        films: &["kodak_portra_400", "kodak_ektar_100", "fujifilm_velvia_100"],
        papers: &["kodak_2383", "kodak_2393"],
    };

    /// Start of a valid file, up to the numbers in `[print]`.
    const HEAD: &str =
        "schema_version = 1\nengine = \"engine 1\"\n[print]\nfilm = \"kodak_portra_400\"\n";

    /// An empty folder that is removed at the end of the test.
    struct TestDir(PathBuf);

    impl TestDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("inverso-session-{name}"));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join(SESSION_FILE_NAME)
        }

        fn load(&self, text: &str) -> Result<LoadedSession, ProjectError> {
            fs::write(self.file(), text).unwrap();
            load_session(&self.file(), &ENGINE)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn save_then_load_gives_an_equal_session() {
        let dir = TestDir::new("round-trip");
        let changed = SessionPhoto {
            geometry: PhotoGeometry {
                rotation: -0.5,
                mirror: true,
                orientation: Orientation::Cw270,
                crop: Some(NormRect {
                    x: 0.05,
                    y: 0.1,
                    width: 0.9,
                    height: 0.8,
                }),
            },
            overrides: all_overrides(),
            ..SessionPhoto::new(dir.0.join("b.raf"))
        };
        let photos = vec![SessionPhoto::new(dir.0.join("a.raf")), changed];
        let mut session = PrintSession::new(ENGINE.version, photos);
        session.settings = SessionSettings {
            print: PrintSettings {
                film: "fujifilm_velvia_100".into(),
                // A slide film ignores the paper, but the file keeps it.
                paper: Some("kodak_2383".into()),
                exposure: 0.3,
                temperature: 0.2,
                tint: -0.2,
                print_exposure: 0.7,
                filter_magenta: 12.0,
                filter_yellow: -30.0,
                effects: false,
                grain: 0.4,
                halation: 2.0,
            },
            film_format: FilmFormat::Mm645,
        };
        session.last_export =
            Some(toml::from_str("format = \"jpeg\"\nfolder = \"/out\"\n").unwrap());

        save_session(&session, &dir.file()).unwrap();
        let loaded = load_session(&dir.file(), &ENGINE).unwrap();

        assert_eq!(loaded.session, session);
        assert_eq!(loaded.other_engine, None);
    }

    #[test]
    fn small_file_has_the_public_format() {
        let dir = TestDir::new("text");
        let mut photos = vec![
            SessionPhoto::new(dir.0.join("a.raf")),
            SessionPhoto::new(dir.0.join("sub/b.raf")),
            SessionPhoto::new(dir.0.parent().unwrap().join("c.raf")),
        ];
        photos[1].geometry = PhotoGeometry {
            rotation: -0.5,
            mirror: true,
            orientation: Orientation::Cw90,
            crop: Some(NormRect {
                x: 0.05,
                y: 0.1,
                width: 0.9,
                height: 0.8,
            }),
        };
        photos[1].overrides.exposure = Some(0.5);
        let mut session = PrintSession::new(ENGINE.version, photos);
        session.settings.print.paper = Some("kodak_2383".into());

        save_session(&session, &dir.file()).unwrap();

        let expected = r#"schema_version = 1
engine = "engine 1"

[print]
film = "kodak_portra_400"
paper = "kodak_2383"
exposure = 0.0
temperature = 0.0
tint = 0.0
print_exposure = 0.0
filter_magenta = 0.0
filter_yellow = 0.0
effects = true
grain = 1.0
halation = 1.0
film_format = "35mm"

[[photos]]
path = "a.raf"

[[photos]]
path = "sub/b.raf"
rotation = -0.5
mirror = true
orientation = "cw90"

[photos.crop]
x = 0.05
y = 0.1
width = 0.9
height = 0.8

[photos.print]
exposure = 0.5

[[photos]]
path = "../c.raf"
"#;
        assert_eq!(fs::read_to_string(dir.file()).unwrap(), expected);
    }

    #[test]
    fn missing_values_get_the_defaults() {
        let dir = TestDir::new("defaults");

        let session = dir.load(HEAD).unwrap().session;

        assert_eq!(session, PrintSession::new(ENGINE.version, Vec::new()));
    }

    #[test]
    fn missing_film_is_an_error() {
        let dir = TestDir::new("no-film");

        let result = dir.load("schema_version = 1\nengine = \"engine 1\"\n[print]\n");

        assert!(
            matches!(result, Err(ProjectError::Parse { .. })),
            "{result:?}"
        );
    }

    #[test]
    fn load_limits_the_session_numbers() {
        let dir = TestDir::new("limits");
        // `exposure` is an integer, as a user can write it.
        let session = dir
            .load(&format!(
                "{HEAD}exposure = 9\ntemperature = -5.0\ntint = nan\nprint_exposure = -9.0\n\
                 filter_magenta = 31.0\nfilter_yellow = -inf\ngrain = inf\nhalation = -1.0\n"
            ))
            .unwrap()
            .session;

        let expected = PrintSettings {
            exposure: 3.0,
            temperature: -1.0,
            tint: 0.0,
            print_exposure: -2.0,
            filter_magenta: 30.0,
            filter_yellow: 0.0,
            grain: 1.0,
            halation: 0.0,
            ..PrintSettings::default()
        };
        assert_eq!(session.settings.print, expected);
    }

    #[test]
    fn load_limits_the_photo_numbers() {
        let dir = TestDir::new("photo-limits");
        let session = dir
            .load(&format!(
                "{HEAD}[[photos]]\npath = \"a.raf\"\nrotation = 45.0\n\
                 crop = {{ x = -3.0, y = 0.5, width = 9.0, height = 9.0 }}\n\
                 [photos.print]\nexposure = -9.0\ntint = nan\ngrain = 5.0\n\
                 [[photos]]\npath = \"b.raf\"\nrotation = nan\n\
                 crop = {{ x = 0.1, y = nan, width = 0.5, height = 0.5 }}\n\
                 [[photos]]\npath = \"c.raf\"\n\
                 crop = {{ x = 0.1, y = 0.1, width = 0.0, height = 0.5 }}\n"
            ))
            .unwrap()
            .session;

        let [limited, not_finite, empty] = &session.photos[..] else {
            panic!("three photos: {session:?}");
        };
        assert_eq!(limited.geometry.rotation, 10.0);
        let crop = limited.geometry.crop.unwrap();
        assert!(crop.x >= -0.02 && crop.x + crop.width < 1.021, "{crop:?}");
        assert!(crop.y == 0.5 && crop.y + crop.height < 1.021, "{crop:?}");
        let expected = PrintOverrides {
            exposure: Some(-3.0),
            grain: Some(2.0),
            ..PrintOverrides::default()
        };
        assert_eq!(limited.overrides, expected);
        assert_eq!(not_finite.geometry, PhotoGeometry::default());
        assert_eq!(empty.geometry.crop, None);
    }

    #[test]
    fn unknown_film_and_paper_are_errors_that_name_them() {
        let dir = TestDir::new("unknown");
        let photo = "[[photos]]\npath = \"a.raf\"\n[photos.print]\n";
        let cases = [
            (
                HEAD.replace("portra_400", "portra_40"),
                "film \"kodak_portra_40\"",
            ),
            (format!("{HEAD}paper = \"kodak_1\"\n"), "paper \"kodak_1\""),
            (
                format!("{HEAD}{photo}film = \"kodak_2\"\n"),
                "film \"kodak_2\"",
            ),
            (
                format!("{HEAD}{photo}paper = \"kodak_3\"\n"),
                "paper \"kodak_3\"",
            ),
        ];
        for (text, expected) in cases {
            let message = dir.load(&text).unwrap_err().to_string();
            assert!(message.contains(expected), "{message}");
        }
    }

    #[test]
    fn newer_schema_version_is_refused() {
        let dir = TestDir::new("newer");

        let result = dir.load("schema_version = 2\n[print]\nnew_field = true\n");

        assert!(
            matches!(
                result,
                Err(ProjectError::UnsupportedVersion {
                    found: 2,
                    supported: 1,
                    ..
                })
            ),
            "{result:?}"
        );
    }

    #[test]
    fn another_engine_version_is_not_an_error() {
        let dir = TestDir::new("engine");

        let loaded = dir.load(&HEAD.replace("engine 1", "engine 0")).unwrap();

        assert_eq!(loaded.other_engine.as_deref(), Some("engine 0"));
        assert_eq!(loaded.session.engine, "engine 1");
    }

    #[test]
    fn roll_and_session_files_are_not_mixed() {
        let dir = TestDir::new("mixed");
        let roll_file = dir.0.join(PROJECT_FILE_NAME);
        crate::save(
            &Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new()),
            &roll_file,
        )
        .unwrap();
        save_session(&PrintSession::new("engine 1", Vec::new()), &dir.file()).unwrap();

        // The version of the roll file is higher than the version of the
        // session file. The error must not tell the user to update Inverso.
        assert!(matches!(
            load_session(&roll_file, &ENGINE),
            Err(ProjectError::RollNotSession { .. })
        ));
        assert!(matches!(
            crate::load(&dir.file()),
            Err(ProjectError::SessionNotRoll { .. })
        ));
    }

    #[test]
    fn the_content_tells_the_file_type_also_after_a_rename() {
        let dir = TestDir::new("kind");
        let file = dir.0.join("renamed.toml");
        save_session(&PrintSession::new(ENGINE.version, Vec::new()), &file).unwrap();
        assert_eq!(file_kind(&file).unwrap(), FileKind::Session);

        let roll = Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new());
        crate::save(&roll, &file).unwrap();
        assert_eq!(file_kind(&file).unwrap(), FileKind::Roll);

        fs::write(&file, "schema_version = 1\n").unwrap();
        let error = file_kind(&file).unwrap_err();
        assert!(matches!(error, ProjectError::UnknownKind { .. }));
    }
}
