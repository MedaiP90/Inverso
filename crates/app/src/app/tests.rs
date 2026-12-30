use inverso_core::{DensityRange, EndPoints, FilmBase, NegativeParams};
use inverso_engine::{PRINT_ENGINE, SourceKind};
use inverso_project::{
    FilmFormat, FilmType, Frame, Orientation, PrintOverrides, PrintSession, Roll,
    SESSION_FILE_NAME, SessionPhoto,
};

use super::*;
use crate::import::Import;
use crate::screens::print_controls;
use crate::session_edit::PrintValue;
use crate::widgets::{Crop, CropEvent};

fn state() -> State {
    State::new(Settings::default(), None)
}

#[test]
fn starts_on_welcome_screen() {
    assert_eq!(state().destination(), Destination::Welcome);
}

/// The start screen, also behind a dialog.
fn start_screen(state: &State) -> &welcome::State {
    match &state.screen {
        Screen::Welcome(welcome)
        | Screen::RollSettings(_, welcome)
        | Screen::PrintImport(_, welcome) => welcome,
        _ => panic!("expected the start screen"),
    }
}

#[test]
fn details_of_a_recent_project_reach_the_start_screen_behind_each_dialog() {
    for open_dialog in [welcome::Message::NewRoll, welcome::Message::PrintPhotos] {
        let file = PathBuf::from("/no/such/roll/inverso.toml");
        let settings = Settings {
            recent_projects: vec![file.clone()],
            ..Settings::default()
        };
        let mut state = State::new(settings, None);
        let _ = state.update(Message::Welcome(open_dialog));
        assert_ne!(state.destination(), Destination::Welcome);
        assert_eq!(start_screen(&state).loading_count(), 1);

        let loaded = welcome::Message::DetailsLoaded(file, None);
        let _ = state.update(Message::Welcome(loaded));
        assert_eq!(start_screen(&state).loading_count(), 0);

        let _ = state.navigate(Destination::Welcome);
        assert_eq!(
            start_screen(&state).loading_count(),
            0,
            "a closed dialog must not load the projects again"
        );
    }
}

#[test]
fn a_closed_roll_loads_the_recent_projects_again() {
    let mut state = state_with_roll(1);
    state.settings.recent_projects = vec![PathBuf::from("/no/such/roll/inverso.toml")];
    let load = state.navigate(Destination::Welcome);
    assert_eq!(start_screen(&state).loading_count(), 1);
    assert_eq!(load.units(), 1);
}

#[test]
fn placeholder_screens_navigate_through_the_workflow() {
    let mut state = state();
    let steps = [
        (
            Message::Welcome(welcome::Message::NewRoll),
            Destination::RollSettings,
        ),
        (
            Message::RollSettings(roll_settings::Message::Imported(Import {
                files: vec![(PathBuf::from("/roll/01.tif"), SourceKind::Tiff)],
                skipped: Vec::new(),
            })),
            Destination::RollSettings,
        ),
        (
            Message::RollSettings(roll_settings::Message::Analyze),
            Destination::Analysis,
        ),
        (
            Message::Analysis(analysis::Message::Event(analysis::Event::Done(Ok(
                Box::new(analysis::Analyzed {
                    roll: Roll::new(FilmType::C41, FilmFormat::Mm35, Vec::new()),
                    thumbnails: vec![(0, image::Handle::from_rgba(1, 1, vec![0; 4]))],
                    failures: vec![(1, "cannot decode".to_owned())],
                }),
            )))),
            Destination::RollGrid,
        ),
        (
            Message::RollGrid(roll_grid::Message::Opened(0)),
            Destination::FrameView,
        ),
        (
            Message::FrameView(frame_view::Message::BackToGrid),
            Destination::RollGrid,
        ),
        // The project folder does not exist, so the save fails and the
        // app asks before it closes the roll.
        (
            Message::RollGrid(roll_grid::Message::CloseRoll),
            Destination::RollGrid,
        ),
        (
            Message::UnsavedAnswered(Leave::CloseDocument, SaveChoice::Discard),
            Destination::Welcome,
        ),
    ];
    for (message, expected) in steps {
        let _ = state.update(message);
        assert_eq!(state.destination(), expected);
    }
    assert!(state.project().is_some());
    assert!(state.thumbnail(0).is_some());
    assert_eq!(state.frame_errors.len(), 1);
}

/// A state with an open roll of `frames` frames on the roll grid.
fn state_with_roll(frames: u32) -> State {
    let mut state = state();
    let frames = (1..=frames)
        .map(|number| Frame::new(number, format!("/roll/{number:02}.tif")))
        .collect();
    state.document = Some(Document::Roll(Project {
        roll: Roll::new(FilmType::C41, FilmFormat::Mm35, frames),
        file: PathBuf::from("/roll/roll.inverso.toml"),
    }));
    let _ = state.navigate(Destination::RollGrid);
    state
}

fn roll_mut(state: &mut State) -> &mut Roll {
    match &mut state.document {
        Some(Document::Roll(project)) => &mut project.roll,
        _ => panic!("expected an open roll"),
    }
}

#[test]
fn frame_view_opens_the_frame_and_escape_goes_back() {
    let mut state = state_with_roll(3);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(2)));
    let Screen::FrameView(view) = &state.screen else {
        panic!("expected the frame view");
    };
    assert_eq!(view.frame(), 2);

    let escape = keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(keyboard::key::Named::Escape),
        modified_key: keyboard::Key::Named(keyboard::key::Named::Escape),
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    };
    let _ = state.update(Message::FrameView(frame_view::Message::Keyboard(escape)));
    assert_eq!(state.destination(), Destination::RollGrid);
}

/// The open session, `None` also while a roll is open.
fn open_session(state: &State) -> Option<&SessionProject> {
    match &state.document {
        Some(Document::Session(project)) => Some(project),
        Some(Document::Roll(_)) | None => None,
    }
}

fn grid(state: &State) -> &roll_grid::State {
    match &state.screen {
        Screen::RollGrid(grid) => grid,
        _ => panic!("expected the roll grid"),
    }
}

fn frame_overrides(state: &State) -> Vec<FrameOverrides> {
    let roll = &state.project().unwrap().roll;
    roll.frames
        .iter()
        .map(|frame| frame.overrides.clone())
        .collect()
}

#[test]
fn paste_to_the_grid_selection_is_one_undo_step() {
    let mut state = state_with_roll(4);
    roll_mut(&mut state).frames[0].overrides.tint = Some(0.2);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
    assert!(!grid(&state).can_paste());
    let _ = state.update(Message::Copy);
    assert!(grid(&state).can_paste());
    // Ctrl+click adds frames 1 to 3 and removes frame 0.
    let ctrl = keyboard::Event::ModifiersChanged(keyboard::Modifiers::COMMAND);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Keyboard(ctrl)));
    for frame in 1..=3 {
        let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(frame)));
    }
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
    let _ = state.update(Message::RollGrid(roll_grid::Message::PasteSettings));

    assert!(frame_overrides(&state).iter().all(|o| o.tint == Some(0.2)));
    assert!(state.unsaved);
    assert_eq!(state.stale.len(), 3);
    let _ = state.update(Message::Undo);
    let after_undo = frame_overrides(&state);
    assert_eq!(after_undo[0].tint, Some(0.2));
    assert!(after_undo[1..].iter().all(FrameOverrides::is_empty));
    let _ = state.update(Message::Redo);
    assert!(frame_overrides(&state).iter().all(|o| o.tint == Some(0.2)));
}

/// The orientation and the mirror of the frame at `index`.
fn orientation(state: &State, index: usize) -> (Orientation, bool) {
    let overrides = &frame_overrides(state)[index];
    (overrides.orientation.unwrap_or_default(), overrides.mirror)
}

/// The frame view of frame 1 after `turns`.
fn turned_frame(turns: &[Turn]) -> State {
    let mut state = state_with_roll(3);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(1)));
    for &turn in turns {
        let _ = state.update(Message::FrameView(frame_view::Message::Orient(turn)));
    }
    state
}

#[test]
fn four_rotations_in_each_direction_return_to_the_start() {
    for turn in [Turn::Left, Turn::Right] {
        let state = turned_frame(&[turn; 3]);
        assert_ne!(orientation(&state, 1), (Orientation::Upright, false));

        let state = turned_frame(&[turn; 4]);
        assert_eq!(orientation(&state, 1), (Orientation::Upright, false));
        assert!(frame_overrides(&state)[1].is_empty());
    }
    let state = turned_frame(&[Turn::Left]);
    assert_eq!(orientation(&state, 1), (Orientation::Cw270, false));
}

#[test]
fn two_flips_on_the_same_axis_return_to_the_start() {
    let start = [Turn::Right];
    for flip in [Turn::FlipHorizontally, Turn::FlipVertically] {
        let once = turned_frame(&[Turn::Right, flip]);
        assert!(orientation(&once, 1).1);

        let twice = turned_frame(&[Turn::Right, flip, flip]);
        assert_eq!(
            orientation(&twice, 1),
            orientation(&turned_frame(&start), 1)
        );
    }
}

#[test]
fn a_horizontal_and_a_vertical_flip_make_a_half_turn() {
    let flips = [Turn::Right, Turn::FlipHorizontally, Turn::FlipVertically];
    let half_turn = [Turn::Right, Turn::Right, Turn::Right];

    assert_eq!(
        orientation(&turned_frame(&flips), 1),
        orientation(&turned_frame(&half_turn), 1)
    );
    assert_eq!(
        orientation(&turned_frame(&flips), 1),
        (Orientation::Cw270, false)
    );
}

#[test]
fn one_click_is_one_undo_step() {
    let mut state = turned_frame(&[Turn::Right, Turn::FlipHorizontally]);

    let _ = state.update(Message::Undo);
    assert_eq!(orientation(&state, 1), (Orientation::Cw90, false));
    let _ = state.update(Message::Undo);
    assert_eq!(orientation(&state, 1), (Orientation::Upright, false));
}

#[test]
fn grid_rotation_of_three_frames_is_one_undo_step() {
    let mut state = state_with_roll(4);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));
    let shift = keyboard::Event::ModifiersChanged(keyboard::Modifiers::SHIFT);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Keyboard(shift)));
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(2)));

    let _ = state.update(Message::Orient(Turn::Right));

    for frame in 0..3 {
        assert_eq!(orientation(&state, frame), (Orientation::Cw90, false));
    }
    assert_eq!(orientation(&state, 3), (Orientation::Upright, false));
    let _ = state.update(Message::Undo);
    assert!(frame_overrides(&state).iter().all(FrameOverrides::is_empty));
}

#[test]
fn flip_of_the_roll_changes_all_frames_in_one_undo_step() {
    let mut state = state_with_roll(3);
    roll_mut(&mut state).frames[1].overrides.orientation = Some(Orientation::Cw90);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(0)));

    let _ = state.update(Message::RollGrid(roll_grid::Message::FlipRoll));

    assert_eq!(orientation(&state, 0), (Orientation::Upright, true));
    assert_eq!(orientation(&state, 1), (Orientation::Cw270, true));
    assert_eq!(orientation(&state, 2), (Orientation::Upright, true));
    let _ = state.update(Message::Undo);
    assert_eq!(orientation(&state, 0), (Orientation::Upright, false));
    assert_eq!(orientation(&state, 1), (Orientation::Cw90, false));
    assert_eq!(orientation(&state, 2), (Orientation::Upright, false));
}

#[test]
fn a_rendered_thumbnail_clears_only_its_own_stale_generation() {
    let mut state = state_with_roll(2);
    state.stale.insert(0, 2);
    let thumbnail = image::Handle::from_rgba(1, 1, vec![0; 4]);

    state.thumbnail_rendered((0, 1, Ok(thumbnail.clone())));
    assert_eq!(state.stale.get(&0), Some(&2));
    state.thumbnail_rendered((0, 2, Ok(thumbnail)));
    assert!(state.stale.is_empty() && state.thumbnail(0).is_some());
}

#[test]
fn undo_and_redo_keys_need_the_command_key() {
    let key = |text: &str, modifiers| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character(text.into()),
            modified_key: Key::Character(text.into()),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    };
    let command = keyboard::Modifiers::COMMAND;
    let shift = command | keyboard::Modifiers::SHIFT;
    let message = |event| edit_key(event, event::Status::Ignored, window::Id::unique());

    assert!(matches!(message(key("z", command)), Some(Message::Undo)));
    assert!(matches!(message(key("Z", shift)), Some(Message::Redo)));
    assert!(matches!(message(key("y", command)), Some(Message::Redo)));
    assert!(matches!(message(key("c", command)), Some(Message::Copy)));
    assert!(matches!(message(key("v", command)), Some(Message::Paste)));
    assert!(matches!(
        message(key("l", command)),
        Some(Message::Orient(Turn::Left))
    ));
    assert!(matches!(
        message(key("r", command)),
        Some(Message::Orient(Turn::Right))
    ));
    assert!(message(key("z", keyboard::Modifiers::empty())).is_none());
}

#[test]
fn grid_selection_stays_after_the_frame_view() {
    let mut state = state_with_roll(4);
    assert_eq!(state.destination(), Destination::RollGrid);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Clicked(3)));
    let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(3)));
    assert_eq!(state.destination(), Destination::FrameView);
    let _ = state.update(Message::FrameView(frame_view::Message::BackToGrid));
    let Screen::RollGrid(grid) = &state.screen else {
        panic!("expected the roll grid");
    };
    assert!(grid.selection().contains(&3));
}

#[test]
fn cancel_returns_to_the_filled_roll_settings() {
    let mut state = state();
    let _ = state.update(Message::Welcome(welcome::Message::NewRoll));
    let _ = state.update(Message::RollSettings(roll_settings::Message::Imported(
        Import {
            files: vec![(PathBuf::from("/roll/01.tif"), SourceKind::Tiff)],
            skipped: Vec::new(),
        },
    )));
    let _ = state.update(Message::RollSettings(roll_settings::Message::Analyze));
    assert_eq!(state.destination(), Destination::Analysis);

    let _ = state.update(Message::Analysis(analysis::Message::Cancel));

    assert_eq!(state.destination(), Destination::RollSettings);
    let Screen::RollSettings(form, _) = &state.screen else {
        unreachable!("the destination is the roll settings");
    };
    assert!(form.project().is_some());
}

#[test]
fn dropped_file_starts_a_roll_import() {
    let mut state = state();
    let _ = state.update(Message::FileDropped(PathBuf::from("scan.raf")));
    assert_eq!(state.destination(), Destination::RollSettings);
}

#[test]
fn settings_dialog_opens_over_the_screen_and_closes() {
    let mut state = state();
    let _ = state.update(Message::Welcome(welcome::Message::OpenSettings));
    assert!(state.settings_open);
    assert_eq!(state.destination(), Destination::Welcome);
    let _ = state.update(Message::Settings(settings::Message::Close));
    assert!(!state.settings_open);
}

#[test]
fn gpu_selection_shows_its_message_and_drops_an_old_result() {
    let mut state = state();
    assert_eq!(state.gpu_status(), "Looking for a GPU…");

    let failed = GpuNotice::Error("GPU failed".to_owned());
    let _ = state.update(Message::GpuSelected(
        GpuMode::On,
        Backend::Cpu,
        Some(failed),
    ));
    assert!(
        state.gpu.is_none(),
        "a result for an old mode must be dropped"
    );

    state.settings.gpu = GpuMode::On;
    let failed = GpuNotice::Error("GPU failed".to_owned());
    let _ = state.update(Message::GpuSelected(
        GpuMode::On,
        Backend::Cpu,
        Some(failed),
    ));
    assert_eq!(state.gpu_status(), "GPU failed");
    assert_eq!(state.error.as_deref(), Some("GPU failed"));
}

/// Skips itself without a usable GPU.
#[test]
fn a_new_gpu_setting_changes_the_session_engine_and_the_open_print_view() {
    let (gpu, _) = Backend::select(GpuMode::Auto);
    if gpu.gpu().is_none() {
        return;
    }
    let project = session_project("gpu-setting");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Opened(1));
    let uses_gpu = |state: &State| {
        let Screen::PrintView(view) = &state.screen else {
            panic!("the print view is open");
        };
        [state.session_engine.backend(), view.backend()].map(|backend| backend.gpu().is_some())
    };
    assert_eq!(uses_gpu(&state), [false; 2]);

    let _ = state.update(Message::GpuSelected(GpuMode::Auto, gpu, None));
    assert_eq!(uses_gpu(&state), [true; 2]);

    state.settings.gpu = GpuMode::Off;
    let _ = state.update(Message::GpuSelected(GpuMode::Off, Backend::Cpu, None));
    assert_eq!(uses_gpu(&state), [false; 2]);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn message_for_hidden_screen_is_ignored() {
    let mut state = state();
    let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(0)));
    assert_eq!(state.destination(), Destination::Welcome);
}

#[test]
fn error_shows_banner_until_dismissed() {
    let mut state = state();
    let _ = state.perform(Action::Error("cannot decode".to_owned()));
    assert_eq!(state.error.as_deref(), Some("cannot decode"));

    let _ = state.update(Message::ErrorDismissed);
    assert_eq!(state.error, None);
}

#[test]
fn changed_settings_are_saved() {
    let dir = std::env::temp_dir().join(format!("inverso-app-{}", std::process::id()));
    let path = dir.join("settings.toml");
    let mut state = State::new(Settings::default(), Some(path.clone()));
    let changed = Settings {
        version: 2,
        ..Settings::default()
    };
    let _ = state.perform(Action::SaveSettings(changed.clone()));
    assert_eq!(state.settings, changed);
    assert_eq!(Settings::load(&path), changed);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn exit_saves_the_window_size() {
    let dir = std::env::temp_dir().join(format!("inverso-app-window-{}", std::process::id()));
    let path = dir.join("settings.toml");
    let mut state = State::new(Settings::default(), Some(path.clone()));
    let _ = state.update(Message::WindowResized(Size::new(1600.4, 900.0)));
    let _ = state.update(Message::CloseRequested);
    let expected = Some(WindowSize {
        width: 1600,
        height: 900,
    });
    assert_eq!(Settings::load(&path).window_size, expected);
    let _ = std::fs::remove_dir_all(dir);
}

/// A temporary folder with the project file path of an analyzed roll.
fn analyzed_project(name: &str) -> Project {
    let dir = std::env::temp_dir().join(format!("inverso-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let frames = (1..=2)
        .map(|number| Frame::new(number, dir.join(format!("{number:02}.tif"))))
        .collect();
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
    roll.negative = Some(NegativeParams {
        film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
        end_points: EndPoints::Rgb([
            DensityRange::new(0.1, 1.9),
            DensityRange::new(0.15, 2.1),
            DensityRange::new(0.2, 2.5),
        ]),
        reference_exposure: None,
    });
    Project {
        roll,
        file: dir.join(inverso_project::PROJECT_FILE_NAME),
    }
}

#[test]
fn saved_project_opens_with_the_same_roll() {
    let project = analyzed_project("round-trip");
    let mut saved = state();
    saved.document = Some(Document::Roll(project.clone()));

    let _ = saved.update(Message::Save);
    let mut opened = state();
    let _ = opened.update(Message::Welcome(welcome::Message::ProjectChosen(Some(
        project.file.clone(),
    ))));

    assert_eq!(opened.error, None);
    assert_eq!(opened.project(), Some(&project));
    // An analyzed roll only renders its thumbnails.
    assert_eq!(opened.destination(), Destination::Analysis);
    assert_eq!(
        opened.settings.recent_projects,
        std::slice::from_ref(&project.file)
    );
    assert_eq!(
        saved.settings.recent_projects,
        std::slice::from_ref(&project.file)
    );
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn only_the_last_change_is_auto_saved() {
    let project = analyzed_project("auto-save");
    let mut state = state();
    state.document = Some(Document::Roll(project.clone()));

    let _ = state.document_changed();
    let first = state.save_generation;
    let _ = state.document_changed();
    let _ = state.update(Message::AutoSave(first));
    assert!(!project.file.exists(), "an older change must not save");

    let _ = state.update(Message::AutoSave(state.save_generation));
    assert!(project.file.exists());
    assert!(!state.unsaved);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

/// A state on the roll grid with an unsaved change and auto-save off.
fn unsaved_state(name: &str) -> (State, Project) {
    let project = analyzed_project(name);
    let mut state = state();
    state.settings.auto_save = false;
    state.document = Some(Document::Roll(project.clone()));
    let _ = state.navigate(Destination::RollGrid);
    let _ = state.document_changed();
    (state, project)
}

#[test]
fn close_with_unsaved_changes_waits_for_the_answer() {
    let (mut state, project) = unsaved_state("ask");

    let _ = state.update(Message::AutoSave(state.save_generation));
    let _ = state.update(Message::RollGrid(roll_grid::Message::CloseRoll));

    assert_eq!(state.destination(), Destination::RollGrid);
    assert!(!project.file.exists());
    let _ = state.update(Message::UnsavedAnswered(
        Leave::CloseDocument,
        SaveChoice::Cancel,
    ));
    assert_eq!(state.destination(), Destination::RollGrid);
    assert!(state.unsaved);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn save_answer_saves_then_closes_the_roll() {
    let (mut state, project) = unsaved_state("answer-save");

    let _ = state.update(Message::UnsavedAnswered(
        Leave::CloseDocument,
        SaveChoice::Save,
    ));

    assert!(project.file.exists());
    assert!(!state.unsaved);
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn discard_answer_closes_without_save() {
    let (mut state, project) = unsaved_state("answer-discard");

    let _ = state.update(Message::UnsavedAnswered(
        Leave::CloseDocument,
        SaveChoice::Discard,
    ));

    assert!(!project.file.exists());
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn close_with_auto_save_saves_without_asking() {
    let (mut state, project) = unsaved_state("auto-close");
    state.settings.auto_save = true;

    let _ = state.update(Message::RollGrid(roll_grid::Message::CloseRoll));

    assert!(project.file.exists());
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn dropped_project_file_opens_the_project() {
    let project = analyzed_project("drop");
    inverso_project::save(&project.roll, &project.file).unwrap();
    let mut state = state();

    let _ = state.update(Message::FileDropped(project.file.clone()));

    assert_eq!(state.project(), Some(&project));
    assert_eq!(state.destination(), Destination::Analysis);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn invalid_project_file_shows_an_error() {
    let project = analyzed_project("invalid");
    std::fs::write(&project.file, "not a project").unwrap();
    let mut state = state();

    let _ = state.update(Message::FileDropped(project.file.clone()));

    assert!(state.error.is_some());
    assert_eq!(state.destination(), Destination::Welcome);
    assert!(state.project().is_none());
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

const LENS_SHIFT: ColorShift = ColorShift {
    red: -0.001,
    blue: 0.002,
};

fn fringe_removal(state: &State) -> Option<FringeRemoval> {
    state.project().unwrap().roll.fringe_removal
}

/// Moves the fringe switch of the roll grid.
fn toggle_fringe_removal(state: &mut State, on: bool) {
    let message = roll_grid::Message::FringeRemovalToggled(on);
    let _ = state.update(Message::RollGrid(message));
}

/// Turns the fringe switch on for the first time and returns the cancel flag
/// of its measurement.
fn start_measurement(state: &mut State) -> Arc<AtomicBool> {
    toggle_fringe_removal(state, true);
    Arc::clone(&state.lens_cancel)
}

/// A state on the roll grid with the measured fringe removal turned on.
fn state_with_fringe_removal() -> State {
    let mut state = state_with_roll(2);
    let cancel = start_measurement(&mut state);
    let _ = state.update(Message::LensMeasured(cancel, Ok(LENS_SHIFT)));
    state
}

#[test]
fn a_measured_lens_turns_the_fringe_removal_on_and_undo_turns_it_off() {
    let mut state = state_with_roll(2);

    let cancel = start_measurement(&mut state);
    assert!(grid(&state).is_measuring_lens());
    assert_eq!(fringe_removal(&state), None);
    let _ = state.update(Message::LensMeasured(cancel, Ok(LENS_SHIFT)));

    let on = Some(FringeRemoval::new(LENS_SHIFT));
    assert_eq!(fringe_removal(&state), on);
    assert_eq!(grid(&state).fringe_removal(), on);
    assert!(!grid(&state).is_measuring_lens());
    let _ = state.update(Message::Undo);
    assert_eq!(fringe_removal(&state), None);
    assert_eq!(grid(&state).fringe_removal(), None);
    let _ = state.update(Message::Redo);
    assert_eq!(grid(&state).fringe_removal(), on);
}

#[test]
fn a_lens_measured_behind_the_frame_view_updates_the_grid() {
    let mut state = state_with_roll(2);
    let cancel = start_measurement(&mut state);
    let _ = state.update(Message::RollGrid(roll_grid::Message::Opened(0)));

    let _ = state.update(Message::LensMeasured(cancel, Ok(LENS_SHIFT)));
    let _ = state.update(Message::FrameView(frame_view::Message::BackToGrid));

    assert!(!grid(&state).is_measuring_lens());
    assert_eq!(
        grid(&state).fringe_removal(),
        Some(FringeRemoval::new(LENS_SHIFT))
    );
}

#[test]
fn off_and_on_keeps_the_fringe_values_without_a_measurement() {
    let mut state = state_with_fringe_removal();
    let setting = FringeRemoval {
        shift_amount: 1.5,
        fringe_amount: 0.25,
        ..FringeRemoval::new(LENS_SHIFT)
    };
    let _ = state.perform(Action::SetFringeRemoval(setting));
    let measurement = Arc::clone(&state.lens_cancel);

    toggle_fringe_removal(&mut state, false);
    let off = FringeRemoval {
        enabled: false,
        ..setting
    };
    assert_eq!(fringe_removal(&state), Some(off));
    toggle_fringe_removal(&mut state, true);

    assert_eq!(fringe_removal(&state), Some(setting));
    assert!(!grid(&state).is_measuring_lens());
    assert!(Arc::ptr_eq(&measurement, &state.lens_cancel));
}

#[test]
fn a_drag_of_a_fringe_slider_is_one_undo_step_of_its_amount() {
    type SliderMessage = fn(f32) -> roll_grid::Message;
    let start = FringeRemoval::new(LENS_SHIFT);
    let cases: [(SliderMessage, FringeRemoval); 2] = [
        (
            roll_grid::Message::FringeAmountChanged,
            FringeRemoval {
                fringe_amount: 0.2,
                ..start
            },
        ),
        (
            roll_grid::Message::ShiftAmountChanged,
            FringeRemoval {
                shift_amount: 0.2,
                ..start
            },
        ),
    ];
    for (moved_to, expected) in cases {
        let mut state = state_with_fringe_removal();

        for amount in [0.8, 0.5, 0.2] {
            let _ = state.update(Message::RollGrid(moved_to(amount)));
        }
        let _ = state.update(Message::RollGrid(roll_grid::Message::FringeSliderReleased));

        assert_eq!(fringe_removal(&state), Some(expected));
        let _ = state.update(Message::Undo);
        assert_eq!(fringe_removal(&state), Some(start));
        assert_eq!(grid(&state).fringe_removal(), Some(start));
    }
}

#[test]
fn a_change_of_the_fringe_removal_renders_no_thumbnails() {
    let mut state = state_with_fringe_removal();
    toggle_fringe_removal(&mut state, false);
    let _ = state.update(Message::Undo);

    assert!(state.stale.is_empty());
    assert!(state.unsaved);
}

#[test]
fn a_lens_measured_after_the_roll_closed_changes_nothing() {
    let mut state = state_with_roll(2);
    let cancel = start_measurement(&mut state);
    let _ = state.do_leave(Leave::CloseDocument);

    let _ = state.update(Message::LensMeasured(
        Arc::clone(&cancel),
        Err("cancelled".to_owned()),
    ));
    let _ = state.update(Message::LensMeasured(cancel, Ok(LENS_SHIFT)));

    assert_eq!(fringe_removal(&state), None);
    assert_eq!(state.error, None);
}

#[test]
fn a_lens_measured_for_another_roll_changes_nothing() {
    let project = analyzed_project("lens-other-roll");
    inverso_project::save(&project.roll, &project.file).unwrap();
    let leaves = [
        Leave::OpenProject(project.file.clone()),
        Leave::Analyze(Box::new(project.clone())),
    ];
    for leave in leaves {
        let mut state = state_with_roll(2);
        let cancel = start_measurement(&mut state);
        let _ = state.do_leave(leave);

        let _ = state.update(Message::LensMeasured(cancel, Ok(LENS_SHIFT)));

        assert_eq!(state.project(), Some(&project));
    }
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_failed_measurement_leaves_the_fringe_removal_off_and_shows_the_error() {
    let mut state = state_with_roll(2);
    let cancel = start_measurement(&mut state);

    let _ = state.update(Message::LensMeasured(
        cancel,
        Err("no frame can be read".to_owned()),
    ));

    assert_eq!(fringe_removal(&state), None);
    assert!(!grid(&state).is_measuring_lens());
    assert!(
        state
            .error
            .as_deref()
            .unwrap()
            .contains("no frame can be read")
    );
}

/// A session of two photos in the folder of the test `name`, without a file.
fn session_project(name: &str) -> SessionProject {
    let dir = std::env::temp_dir().join(format!("inverso-session-app-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let photos = ["a.png", "b.raf"].map(|file| SessionPhoto::new(dir.join(file)));
    SessionProject {
        session: PrintSession::new(PRINT_ENGINE, photos.to_vec()),
        file: dir.join(SESSION_FILE_NAME),
    }
}

/// The message for a loaded session: the first photo is ready, the second failed.
fn photos_loaded() -> Message {
    let thumbnails = analysis::Thumbnails {
        ready: vec![(0, image::Handle::from_rgba(1, 1, vec![0; 4]))],
        failures: vec![(1, "cannot decode".to_owned())],
    };
    let event = analysis::Event::SessionLoaded(Box::new(thumbnails));
    Message::Analysis(analysis::Message::Event(event))
}

/// A state that loads the photos of `project`, imported with the dialog.
fn loading_state(project: &SessionProject) -> State {
    let mut state = state();
    state.settings.auto_save = false;
    let _ = state.update(Message::Welcome(welcome::Message::PrintPhotos));
    assert_eq!(state.destination(), Destination::PrintImport);
    let files = project.session.photos.iter();
    let imported = print_import::Message::Imported(Import {
        files: files
            .map(|photo| (photo.path.clone(), SourceKind::Raw))
            .collect(),
        skipped: Vec::new(),
    });
    let _ = state.update(Message::PrintImport(imported));
    let _ = state.update(Message::PrintImport(print_import::Message::Continue));
    assert_eq!(state.destination(), Destination::Analysis);
    state
}

#[test]
fn imported_photos_show_in_the_session_grid_and_back_goes_to_the_welcome_screen() {
    let project = session_project("import");
    let mut state = loading_state(&project);

    let _ = state.update(photos_loaded());

    assert_eq!(open_session(&state), Some(&project));
    assert!(state.project().is_none());
    let Screen::SessionGrid(grid) = &state.screen else {
        panic!("expected the session grid");
    };
    let failures: Vec<_> = grid.failures().collect();
    assert_eq!(failures, [("b.raf", "cannot decode")]);

    let _ = state.update(Message::SessionGrid(session_grid::Message::Back));
    let _ = state.update(Message::UnsavedAnswered(
        Leave::CloseDocument,
        SaveChoice::Discard,
    ));
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn cancel_of_the_photo_load_keeps_the_photos_and_saves_nothing() {
    let project = session_project("cancel");
    let mut state = loading_state(&project);

    let _ = state.update(Message::Analysis(analysis::Message::Cancel));
    let _ = state.update(Message::Save);

    let Screen::PrintImport(form, _) = &state.screen else {
        panic!("expected the import dialog");
    };
    assert_eq!(form.new_session(), Some(project.clone()));
    assert!(open_session(&state).is_none());
    assert!(!project.file.exists());
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_file_dropped_on_the_photo_dialog_stays_in_it() {
    let mut state = state();
    let _ = state.update(Message::Welcome(welcome::Message::PrintPhotos));
    let _ = state.update(Message::FileDropped(PathBuf::from("photo.png")));
    assert_eq!(state.destination(), Destination::PrintImport);
}

/// Writes `project` to its file and opens the file from the recent list.
fn open_from_recent(project: &SessionProject) -> State {
    inverso_project::save_session(&project.session, &project.file).unwrap();
    let mut state = state();
    let chosen = welcome::Message::ProjectChosen(Some(project.file.clone()));
    let _ = state.update(Message::Welcome(chosen));
    state
}

#[test]
fn a_saved_session_opens_with_the_changes_of_two_photos() {
    let mut project = session_project("round-trip");
    project.session.settings.print.film = "kodak_ektar_100".into();
    project.session.photos[0].overrides.exposure = Some(0.5);
    project.session.photos[1].geometry.mirror = true;

    let mut state = open_from_recent(&project);

    assert_eq!(state.error, None);
    assert_eq!(open_session(&state), Some(&project));
    assert_eq!(state.destination(), Destination::Analysis);
    assert_eq!(state.settings.recent_projects, [project.file.clone()]);
    let _ = state.update(photos_loaded());
    assert_eq!(state.destination(), Destination::SessionGrid);
    assert!(!state.unsaved, "an opened session has no change");
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_new_session_and_its_edits_are_auto_saved() {
    let project = session_project("auto-save");
    let mut state = loading_state(&project);
    state.settings.auto_save = true;
    let _ = state.update(photos_loaded());
    assert!(!project.file.exists());
    let _ = state.update(Message::AutoSave(state.save_generation));
    assert!(project.file.exists());

    let Some(Document::Session(open)) = &mut state.document else {
        panic!("expected an open session");
    };
    open.session.photos[1].overrides.tint = Some(0.2);
    let _ = state.document_changed();
    let _ = state.update(Message::AutoSave(state.save_generation));

    let saved = load_session(&project.file).unwrap().session;
    assert_eq!(saved.photos[1].overrides.tint, Some(0.2));
    assert!(!state.unsaved);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn back_with_an_unsaved_session_waits_for_the_answer() {
    let project = session_project("ask");
    let mut state = loading_state(&project);
    let _ = state.update(photos_loaded());

    let _ = state.update(Message::SessionGrid(session_grid::Message::Back));
    assert_eq!(state.destination(), Destination::SessionGrid);
    assert!(!project.file.exists());

    let save = Message::UnsavedAnswered(Leave::CloseDocument, SaveChoice::Save);
    let _ = state.update(save);
    assert!(project.file.exists());
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn each_open_path_takes_a_renamed_roll_and_a_renamed_session() {
    let roll = analyzed_project("open-paths");
    let session = session_project("open-paths");
    let roll_file = roll.file.with_file_name("my roll.toml");
    let session_file = session.file.with_file_name("my prints.toml");
    inverso_project::save(&roll.roll, &roll_file).unwrap();
    inverso_project::save_session(&session.session, &session_file).unwrap();

    for file in [&roll_file, &session_file] {
        // The dialog and the recent list send the same message.
        let mut chosen = state();
        let message = welcome::Message::ProjectChosen(Some(file.clone()));
        let _ = chosen.update(Message::Welcome(message));
        let mut dropped = state();
        // The file argument of the app takes the same path as a drop.
        let _ = dropped.update(Message::FileDropped(file.clone()));

        for state in [chosen, dropped] {
            assert_eq!(state.error, None);
            assert_eq!(state.document.as_ref().map(Document::file), Some(&**file));
            assert_eq!(open_session(&state).is_some(), *file == session_file);
        }
    }
    std::fs::remove_dir_all(roll.file.parent().unwrap()).unwrap();
    std::fs::remove_dir_all(session.file.parent().unwrap()).unwrap();
}

#[test]
fn a_session_of_another_engine_shows_one_message_and_a_save_removes_it() {
    let mut project = session_project("engine");
    project.session.engine = "old engine".into();

    let mut opened = open_from_recent(&project);

    let notice = opened.notice.clone().unwrap();
    assert!(notice.contains("The colors can change") && notice.contains("old engine"));
    let _ = opened.update(photos_loaded());
    assert!(
        opened.notice.is_some(),
        "the load must not hide the message"
    );
    let _ = opened.update(Message::NoticeDismissed);
    let _ = opened.update(Message::Save);
    let mut again = state();
    let _ = again.update(Message::FileDropped(project.file.clone()));
    assert_eq!(again.notice, None);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_session_with_an_unknown_film_shows_an_error() {
    let mut project = session_project("unknown-film");
    project.session.settings.print.film = "no_such_film".into();

    let state = open_from_recent(&project);

    assert!(
        state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("no_such_film"))
    );
    assert!(open_session(&state).is_none());
    assert_eq!(state.destination(), Destination::Welcome);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

/// A state with the grid of the open session `project`.
fn state_with_session(project: &SessionProject) -> State {
    let mut state = loading_state(project);
    let _ = state.update(photos_loaded());
    state
}

#[test]
fn the_export_of_a_session_keeps_its_settings_in_the_session() {
    let project = session_project("export");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Clicked(1));
    session_grid_update(&mut state, session_grid::Message::Export);
    let dialog = state.export.as_mut().expect("the export dialog is open");
    assert_eq!(dialog.example_name().unwrap(), "b.tif");

    let _ = state.update(Message::Export(export::Message::Export));

    let session = &open_session(&state).unwrap().session;
    assert!(session.last_export.is_some());
    assert!(state.unsaved);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

fn exposure(value: f32) -> PrintOverrides {
    PrintOverrides {
        exposure: Some(value),
        ..PrintOverrides::default()
    }
}

/// Indices of the images that wait for a new thumbnail.
fn stale(state: &State) -> Vec<usize> {
    let mut stale: Vec<usize> = state.stale.keys().copied().collect();
    stale.sort_unstable();
    stale
}

#[test]
fn a_session_edit_undoes_and_makes_only_the_changed_photos_stale() {
    let mut project = session_project("edit");
    let mut state = state_with_session(&project);
    let _ = state.perform(Action::CopySettings(0));
    let _ = state.perform(Action::SetSessionValues(exposure(0.5)));
    assert_eq!(stale(&state), [0, 1]);
    assert!(state.unsaved);

    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project));
    let _ = state.update(Message::Redo);
    project.session.settings.print.exposure = 0.5;
    assert_eq!(open_session(&state), Some(&project));

    state.stale.clear();
    let _ = state.perform(Action::Orient(vec![1], Turn::Left));
    assert_eq!(stale(&state), [1]);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn copy_and_paste_in_a_session_do_not_use_the_roll_clipboard() {
    let mut project = session_project("paste");
    project.session.photos[0].overrides = exposure(1.0);
    let mut state = open_from_recent(&project);
    let _ = state.update(photos_loaded());
    state.clipboard = Some(FrameOverrides::default());

    let _ = state.perform(Action::PasteSettings(vec![1]));
    assert_eq!(open_session(&state), Some(&project), "nothing was copied");
    let _ = state.perform(Action::CopySettings(0));
    let _ = state.perform(Action::PasteSettings(vec![1]));

    let photos = &open_session(&state).unwrap().session.photos;
    assert_eq!(photos[1].overrides, exposure(1.0));
    let _ = state.perform(Action::ResetFrames(vec![0, 1]));
    let photos = &open_session(&state).unwrap().session.photos;
    assert!(photos.iter().all(|photo| photo.overrides.is_empty()));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn session_thumbnails_render_only_after_the_drag() {
    let project = session_project("drag");
    let mut state = state_with_session(&project);
    let _ = state.perform(Action::DragSessionValues(exposure(0.2)));
    let _ = state.perform(Action::DragSessionValues(exposure(0.4)));
    let running = Arc::clone(&state.rerender_cancel);

    // The render delay ends while the user holds the slider.
    let _ = state.update(Message::RenderStale(state.edit_generation));
    assert!(Arc::ptr_eq(&running, &state.rerender_cancel));

    let _ = state.perform(Action::DragEnd);
    let _ = state.update(Message::RenderStale(state.edit_generation));
    assert!(!Arc::ptr_eq(&running, &state.rerender_cancel));

    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project), "one drag is one step");
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_late_thumbnail_does_not_replace_a_newer_one() {
    let project = session_project("late");
    let mut state = state_with_session(&project);
    let _ = state.perform(Action::SetSessionValues(exposure(0.5)));
    let old = state.edit_generation;
    let _ = state.perform(Action::SetSessionValues(exposure(1.0)));
    let handle = || image::Handle::from_rgba(1, 1, vec![9; 4]);
    let newest = handle();

    let rendered = (0, state.edit_generation, Ok(newest.clone()));
    let _ = state.update(Message::ThumbnailRendered(rendered));
    let _ = state.update(Message::ThumbnailRendered((0, old, Ok(handle()))));

    assert_eq!(state.thumbnail(0), Some(&newest));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

fn session_grid_update(state: &mut State, message: session_grid::Message) {
    let _ = state.update(Message::SessionGrid(message));
}

/// Selects these values in the side panel of the session.
fn select_in_panel(state: &mut State, values: PrintOverrides) {
    let message = print_controls::Message::Selected(values);
    session_grid_update(state, session_grid::Message::Controls(message));
}

fn film(id: &str) -> PrintOverrides {
    PrintOverrides {
        film: Some(id.into()),
        ..PrintOverrides::default()
    }
}

fn session_film_and_paper(state: &State) -> (&str, Option<&str>) {
    let print = &open_session(state).unwrap().session.settings.print;
    (&print.film, print.paper.as_deref())
}

#[test]
fn the_shortcuts_paste_and_turn_the_selected_photos() {
    let mut project = session_project("shortcuts");
    project.session.photos[0].overrides = exposure(1.0);
    let mut state = open_from_recent(&project);
    let _ = state.update(photos_loaded());

    session_grid_update(&mut state, session_grid::Message::Clicked(0));
    let _ = state.update(Message::Copy);
    let shift = keyboard::Event::ModifiersChanged(keyboard::Modifiers::SHIFT);
    session_grid_update(&mut state, session_grid::Message::Keyboard(shift));
    session_grid_update(&mut state, session_grid::Message::Clicked(1));
    let _ = state.update(Message::Paste);
    let _ = state.update(Message::Orient(Turn::Right));

    let photos = &open_session(&state).unwrap().session.photos;
    for photo in photos {
        assert_eq!(photo.overrides, exposure(1.0));
        assert_eq!(photo.geometry.orientation, Orientation::Cw90);
    }
    let _ = state.update(Message::Undo);
    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_suggested_set_changes_the_film_and_the_paper_in_one_step() {
    let project = session_project("set");
    let mut state = state_with_session(&project);
    let set = PrintOverrides {
        paper: Some("kodak_2302".into()),
        ..film("kodak_ektar_100")
    };
    select_in_panel(&mut state, set);
    assert_eq!(
        session_film_and_paper(&state),
        ("kodak_ektar_100", Some("kodak_2302"))
    );
    assert_eq!(stale(&state), [0, 1]);

    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_slide_film_and_back_gives_the_recommended_paper_and_undoes_in_two_steps() {
    let project = session_project("slide");
    let mut state = state_with_session(&project);
    select_in_panel(&mut state, film("fujifilm_velvia_100"));
    select_in_panel(&mut state, film("kodak_portra_400"));
    // No stored paper is the recommended paper of the film.
    assert_eq!(session_film_and_paper(&state), ("kodak_portra_400", None));

    let _ = state.update(Message::Undo);
    assert_eq!(
        session_film_and_paper(&state),
        ("fujifilm_velvia_100", None)
    );
    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_released_key_ends_the_drag_of_a_slider_in_a_session() {
    let project = session_project("key-drag");
    let mut state = state_with_session(&project);
    let moved = print_controls::Message::Moved(exposure(0.05));
    session_grid_update(&mut state, session_grid::Message::Controls(moved));
    assert!(state.session_history.is_dragging());

    let key = keyboard::Key::Named(keyboard::key::Named::ArrowUp);
    let released = keyboard::Event::KeyReleased {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
    };
    session_grid_update(&mut state, session_grid::Message::Keyboard(released));

    assert!(!state.session_history.is_dragging());
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

fn print_view_update(state: &mut State, message: print_view::Message) {
    let _ = state.update(Message::PrintView(message));
}

/// Sends a message of the controls in the print view.
fn control(state: &mut State, message: print_controls::Message) {
    print_view_update(state, print_view::Message::Controls(message));
}

#[test]
fn the_print_view_edits_the_photo_and_goes_back_to_the_selection() {
    let mut project = session_project("print-view");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Clicked(1));
    session_grid_update(&mut state, session_grid::Message::Opened(1));
    assert_eq!(state.destination(), Destination::PrintView);
    state.stale.clear();

    control(&mut state, print_controls::Message::Selected(exposure(0.5)));
    project.session.photos[1].overrides = exposure(0.5);
    assert_eq!(
        open_session(&state),
        Some(&project),
        "the session did not change"
    );
    assert_eq!(stale(&state), [1]);

    let _ = state.update(Message::Undo);
    project.session.photos[1].overrides = PrintOverrides::default();
    assert_eq!(open_session(&state), Some(&project));
    let _ = state.update(Message::Redo);

    print_view_update(&mut state, print_view::Message::BackToGrid);
    assert_eq!(state.destination(), Destination::SessionGrid);
    // The grid still has the selected photo.
    let _ = state.update(Message::Copy);
    assert_eq!(state.print_clipboard, Some(exposure(0.5)));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_value_of_a_photo_goes_to_the_session_or_away() {
    let mut project = session_project("apply");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Opened(0));
    control(&mut state, print_controls::Message::Selected(exposure(0.5)));
    control(
        &mut state,
        print_controls::Message::AppliedToSession(PrintValue::Exposure),
    );
    project.session.settings.print.exposure = 0.5;
    assert_eq!(open_session(&state), Some(&project));

    control(&mut state, print_controls::Message::Selected(exposure(1.0)));
    control(
        &mut state,
        print_controls::Message::Cleared(PrintValue::Exposure),
    );
    assert_eq!(open_session(&state), Some(&project));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn copy_and_paste_work_in_the_print_view() {
    let mut project = session_project("print-paste");
    project.session.photos[0].overrides = exposure(1.0);
    let mut state = open_from_recent(&project);
    let _ = state.update(photos_loaded());
    session_grid_update(&mut state, session_grid::Message::Opened(0));

    let _ = state.update(Message::Copy);
    print_view_update(&mut state, print_view::Message::Next);
    let _ = state.update(Message::Paste);

    let photos = &open_session(&state).unwrap().session.photos;
    assert_eq!(photos[1].overrides, exposure(1.0));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn leaving_the_print_view_ends_the_drag() {
    let project = session_project("print-leave");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Opened(0));
    control(&mut state, print_controls::Message::Moved(exposure(0.5)));
    assert!(state.session_history.is_dragging());

    print_view_update(&mut state, print_view::Message::BackToGrid);

    assert!(!state.session_history.is_dragging());
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn a_crop_drag_is_one_undo_step_and_a_turn_keeps_the_crop() {
    let project = session_project("print-crop");
    let mut state = state_with_session(&project);
    session_grid_update(&mut state, session_grid::Message::Opened(0));
    let geometry = |state: &State| open_session(state).unwrap().session.photos[0].geometry;
    for width in [0.9, 0.7, 0.5] {
        let crop = Crop {
            rect: iced::Rectangle::new(iced::Point::ORIGIN, iced::Size::new(width, width)),
            angle_degrees: 0.0,
        };
        print_view_update(
            &mut state,
            print_view::Message::Crop(CropEvent::Changed(crop)),
        );
    }
    print_view_update(&mut state, print_view::Message::Crop(CropEvent::Released));
    let cropped = geometry(&state);
    assert_eq!(cropped.crop.unwrap().width, 0.5);

    let _ = state.update(Message::Orient(Turn::Right));
    assert_eq!(geometry(&state).orientation, Orientation::Cw90);
    assert_eq!(geometry(&state).crop, cropped.crop);

    let _ = state.update(Message::Undo);
    assert_eq!(geometry(&state), cropped);
    let _ = state.update(Message::Undo);
    assert_eq!(open_session(&state), Some(&project));
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

#[test]
fn the_note_shows_the_focused_photo_until_the_selection_clears() {
    let project = session_project("print-note");
    let mut state = state_with_session(&project);
    let noted = |state: &State| match &state.screen {
        Screen::SessionGrid(grid) => grid.noted(),
        _ => panic!("expected the session grid"),
    };
    assert_eq!(noted(&state), None);
    session_grid_update(&mut state, session_grid::Message::Clicked(1));
    assert_eq!(noted(&state), Some(1));
    session_grid_update(&mut state, session_grid::Message::ClearSelection);
    assert_eq!(noted(&state), None);
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}

/// The number of thumbnails that the engine of `state` renders for the open roll.
fn rendered_thumbnails(state: &State) -> usize {
    let roll = &state.project().unwrap().roll;
    let rendered = std::sync::atomic::AtomicUsize::new(0);
    let frames: Vec<usize> = (0..roll.frames.len()).collect();
    state
        .engine()
        .render_thumbnails(
            roll,
            &frames,
            32,
            |_| {},
            &AtomicBool::new(false),
            |_, result| _ = rendered.fetch_add(usize::from(result.is_ok()), Ordering::Relaxed),
        )
        .unwrap();
    rendered.into_inner()
}

#[test]
fn roll_renders_share_the_thumbnail_inputs_until_the_roll_closes() {
    let project = analyzed_project("shared-thumbnails");
    let sources: Vec<PathBuf> = project
        .roll
        .frames
        .iter()
        .map(|frame| frame.source.clone())
        .collect();
    for source in &sources {
        ::image::RgbImage::from_pixel(48, 32, ::image::Rgb([90, 60, 40]))
            .save(source)
            .unwrap();
    }
    let mut state = state();
    state.settings.auto_save = false;
    state.document = Some(Document::Roll(project.clone()));
    let _ = state.navigate(Destination::RollGrid);
    assert_eq!(rendered_thumbnails(&state), sources.len());

    // Without the files, only the shared inputs can give the thumbnails.
    for source in &sources {
        std::fs::remove_file(source).unwrap();
    }
    roll_mut(&mut state).frames[0].overrides.exposure = Some(0.5);
    let mode = state.settings.gpu;
    let _ = state.update(Message::GpuSelected(mode, Backend::Cpu, None));
    assert_eq!(rendered_thumbnails(&state), sources.len());

    state.stale.insert(0, 1);
    let _ = state.update(Message::RollGrid(roll_grid::Message::CloseRoll));
    assert_eq!(state.destination(), Destination::Welcome);
    assert_eq!(rendered_thumbnails(&state), 0);
    assert!(state.stale.is_empty(), "no late render fills the cache");
    std::fs::remove_dir_all(project.file.parent().unwrap()).unwrap();
}
