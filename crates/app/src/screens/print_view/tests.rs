use iced::{Point, Rectangle};
use inverso_project::{FilmFormat, PrintOverrides};

use super::crop::with_ratio;
use super::*;
use crate::widgets::Crop;

fn session(photos: usize) -> PrintSession {
    let photos = (1..=photos).map(|n| SessionPhoto::new(format!("/photos/{n}.raf")));
    PrintSession::new("engine 1", photos.collect())
}

fn open(photo: usize) -> State {
    let engine = SessionEngine::default();
    State::open(session(3), photo, &engine, false).0
}

/// The message for a finished render of `request`.
fn rendered(request: Request) -> Message {
    let shown = Shown {
        request,
        picture: Picture::Image(image::Handle::from_rgba(1, 1, vec![0; 4])),
        size: Size::new(3000.0, 2000.0),
    };
    Message::Rendered(request, Ok(shown))
}

/// Finishes the running render.
fn finish_render(state: &mut State) {
    let request = state.renders.running().expect("a render runs");
    let _ = state.update(rendered(request));
}

/// Gives the photo on screen `values`, as one step of a drag if `dragging`.
fn edit(state: &mut State, values: PrintOverrides, dragging: bool) {
    let mut session = state.session.clone();
    session.photos[state.renders.wanted().photo].overrides = values;
    let _ = state.set_session(&session, &[state.renders.wanted().photo], dragging);
}

fn exposure(value: f32) -> PrintOverrides {
    PrintOverrides {
        exposure: Some(value),
        ..PrintOverrides::default()
    }
}

fn print_exposure(value: f32) -> PrintOverrides {
    PrintOverrides {
        print_exposure: Some(value),
        ..PrintOverrides::default()
    }
}

#[test]
fn previous_and_next_stay_in_the_session() {
    let mut state = open(1);
    for (message, photo) in [
        (Message::Next, 2),
        (Message::Next, 2),
        (Message::Previous, 1),
        (Message::Previous, 0),
        (Message::Previous, 0),
    ] {
        let _ = state.update(message);
        assert_eq!(state.renders.wanted().photo, photo);
    }
}

#[test]
fn an_exposure_drag_asks_for_no_new_lut() {
    let mut state = open(0);
    finish_render(&mut state);

    edit(&mut state, exposure(0.5), true);

    assert_eq!(state.renders.running().unwrap().lut_size, LutSize::Fine);
}

#[test]
fn a_print_control_has_a_fast_lut_until_it_stops() {
    let mut state = open(0);
    finish_render(&mut state);
    edit(&mut state, print_exposure(0.5), true);
    assert_eq!(state.renders.running().unwrap().lut_size, LutSize::Live);
    finish_render(&mut state);

    let _ = state.end_drag();

    assert_eq!(state.renders.running().unwrap().lut_size, LutSize::Fine);
}

#[test]
fn an_edit_of_the_session_ends_the_fast_lut_of_this_photo() {
    let mut state = open(0);
    finish_render(&mut state);
    edit(&mut state, print_exposure(0.5), true);
    finish_render(&mut state);

    let session = state.session.clone();
    let _ = state.set_session(&session, &[1, 2], false);

    assert_eq!(state.renders.running().unwrap().lut_size, LutSize::Fine);
}

#[test]
fn the_image_follows_a_drag_that_is_faster_than_the_renders() {
    let mut state = open(0);
    finish_render(&mut state);
    edit(&mut state, print_exposure(0.1), true);
    let first = state.renders.running().unwrap();
    edit(&mut state, print_exposure(0.2), true);
    edit(&mut state, print_exposure(0.3), true);

    let _ = state.update(rendered(first));

    assert_eq!(state.shown.as_ref().unwrap().request, first);
    assert_eq!(
        state.renders.running(),
        Some(state.renders.wanted()),
        "only the newest is next"
    );
}

#[test]
fn an_old_image_is_dropped() {
    // Values from before the drag, from the middle of an ended drag, from before
    // an undo, and of another photo.
    type Change = fn(&mut State);
    let changes: [Change; 4] = [
        |state| edit(state, print_exposure(0.1), true),
        |state| {
            edit(state, print_exposure(0.1), true);
            let _ = state.end_drag();
        },
        |state| edit(state, PrintOverrides::default(), false),
        |state| _ = state.update(Message::Next),
    ];
    for change in changes {
        let mut state = open(0);
        let old = state.renders.running().unwrap();
        change(&mut state);

        let _ = state.update(rendered(old));

        assert!(state.shown.is_none());
        assert_eq!(state.renders.running(), Some(state.renders.wanted()));
    }
}

#[test]
fn a_failed_photo_does_not_leave_the_image_of_another_photo() {
    let mut state = open(0);
    finish_render(&mut state);
    let _ = state.update(Message::Next);
    let request = state.renders.running().unwrap();

    let _ = state.update(Message::Rendered(request, Err("cannot decode".into())));

    assert!(state.shown.is_none() && state.renders.running().is_none());
}

#[test]
fn a_failed_step_of_a_drag_does_not_stop_the_next_one() {
    let mut state = open(0);
    finish_render(&mut state);
    edit(&mut state, exposure(0.1), true);
    let failed = state.renders.running().unwrap();
    edit(&mut state, exposure(0.2), true);

    let _ = state.update(Message::Rendered(failed, Err("failed".into())));

    assert_eq!(state.renders.running(), Some(state.renders.wanted()));
}

#[test]
fn actual_pixels_need_the_full_resolution_only_without_a_gpu() {
    for gpu in [false, true] {
        let mut state = open(0);
        state.gpu = gpu;
        state.set_wgpu_renderer(gpu);
        finish_render(&mut state);

        let _ = state.update(Message::ActualPixels);

        assert_eq!(state.renders.running().is_some(), !gpu);
        assert_eq!(state.renders.wanted().full_resolution, !gpu);
    }
}

#[test]
fn a_failure_of_the_gpu_view_renders_on_the_cpu() {
    let mut state = open(0);
    state.gpu = true;
    state.set_wgpu_renderer(true);
    finish_render(&mut state);
    assert!(state.uses_gpu_view());
    state.gpu_view_failure.set("lost".into()).unwrap();

    let _ = state.update(Message::GpuViewFailed("lost".into()));

    assert!(!state.uses_gpu_view());
    assert_eq!(state.renders.running(), Some(state.renders.wanted()));
}

#[test]
fn the_label_tells_that_the_last_export_was_not_in_srgb() {
    for (space, expected) in [
        (OutputColorSpace::Srgb, false),
        (OutputColorSpace::AdobeRgb, true),
    ] {
        let settings = inverso_engine::ExportSettings {
            color_space: space,
            ..Default::default()
        };
        let mut session = session(1);
        assert!(!exports_other_colors(&session), "no export");
        session.last_export = Some(toml::Table::try_from(settings).unwrap());
        assert_eq!(exports_other_colors(&session), expected);
    }
}

const FULL_SIZE: Size = Size::new(3000.0, 2000.0);

/// The view with the full photo and the crop overlay on screen.
fn open_crop() -> State {
    let mut state = open(0);
    finish_render(&mut state);
    let _ = state.update(Message::StageSelected(Stage::Crop));
    finish_render(&mut state);
    state
}

/// The geometry of the first photo after the edit in `action`.
fn geometry_after(state: &State, action: Action<Message>) -> PhotoGeometry {
    let (Action::EditSession(command) | Action::DragSession(command)) = action else {
        panic!("no edit");
    };
    let mut session = state.session.clone();
    let _ = crate::history::History::default().apply(&mut session, command);
    session.photos[0].geometry
}

fn crop(x: f32, y: f32, width: f32, height: f32) -> Crop {
    Crop {
        rect: Rectangle::new(Point::new(x, y), Size::new(width, height)),
        angle_degrees: 0.0,
    }
}

/// Aspect ratio of `rect` in pixels of the photo.
fn pixel_ratio(rect: inverso_project::NormRect) -> f32 {
    rect.width * FULL_SIZE.width / (rect.height * FULL_SIZE.height)
}

#[test]
fn a_photo_without_a_crop_starts_with_the_full_photo() {
    let state = open_crop();
    assert_eq!(state.overlay.crop(), crop(0.0, 0.0, 1.0, 1.0));
}

#[test]
fn a_crop_of_the_full_photo_is_stored_as_no_crop() {
    let mut state = open_crop();
    let part = crop(0.1, 0.1, 0.5, 0.5);
    let action = state.update(Message::Crop(CropEvent::Changed(part)));
    let geometry = geometry_after(&state, action);
    assert_eq!(geometry.crop, Some(viewer::norm_rect(part.rect)));

    state.session.photos[0].geometry = geometry;
    let action = state.update(Message::ResetCrop);
    assert_eq!(geometry_after(&state, action), PhotoGeometry::default());
}

#[test]
fn a_crop_edit_needs_no_render_until_the_print_shows() {
    let mut state = open_crop();
    let mut session = state.session.clone();
    session.photos[0].geometry.rotation = 2.0;

    let _ = state.set_session(&session, &[0], true);
    assert!(state.renders.running().is_none());
    assert_eq!(state.overlay.crop().angle_degrees, 2.0);
    assert_eq!(state.rotation, "2.00");

    let _ = state.update(Message::StageSelected(Stage::Print));
    assert!(state.renders.running().is_some());
}

#[test]
fn a_print_from_before_a_crop_edit_does_not_show() {
    let mut state = open(0);
    let old = state.renders.running().unwrap();
    let _ = state.update(Message::StageSelected(Stage::Crop));
    let mut session = state.session.clone();
    session.photos[0].geometry.rotation = 2.0;
    let _ = state.set_session(&session, &[0], false);
    let _ = state.update(Message::StageSelected(Stage::Print));

    let _ = state.update(rendered(old));

    assert!(state.shown.is_none());
    assert_eq!(state.renders.running(), Some(state.renders.wanted()));
}

#[test]
fn an_aspect_ratio_changes_the_crop_at_once() {
    let mut state = open_crop();
    let action = state.update(Message::AspectSelected(Aspect::Format(FilmFormat::Mm66)));
    let square = geometry_after(&state, action).crop.unwrap();
    assert!((pixel_ratio(square) - 1.0).abs() < 1e-3, "{square:?}");

    // The original shape of a portrait crop is also portrait.
    state.session.photos[0].geometry.crop = Some(viewer::norm_rect(crop(0.4, 0.2, 0.1, 0.6).rect));
    let action = state.update(Message::AspectSelected(Aspect::Original));
    let portrait = geometry_after(&state, action).crop.unwrap();
    assert!(
        (pixel_ratio(portrait) - 2.0 / 3.0).abs() < 1e-3,
        "{portrait:?}"
    );

    let free = state.update(Message::AspectSelected(Aspect::Free));
    assert!(matches!(free, Action::None), "a free crop keeps its shape");
}

#[test]
fn the_original_ratio_does_not_change_the_full_photo() {
    for size in [Size::new(4056.0, 3040.0), Size::new(3040.0, 4056.0)] {
        let full = viewer::crop_of(None, 0.0);
        assert_eq!(with_ratio(full, Aspect::Original.ratio(size), size), full);
    }
}

#[test]
fn the_rotation_field_turns_the_crop_and_ignores_other_text() {
    let mut state = open_crop();
    let _ = state.update(Message::RotationInput("abc".into()));
    assert!(matches!(
        state.update(Message::RotationSubmitted),
        Action::None
    ));
    assert_eq!(state.rotation, "0.00");

    let _ = state.update(Message::RotationInput("3".into()));
    let action = state.update(Message::RotationSubmitted);
    let geometry = geometry_after(&state, action);
    assert_eq!(geometry.rotation, 3.0);
    assert!(
        geometry.crop.unwrap().width < 1.0,
        "no corner outside the photo"
    );
}

#[test]
fn the_compare_key_changes_between_the_photo_and_the_print() {
    let mut state = open(0);
    for stage in [Stage::Photo, Stage::Print] {
        let _ = state.update(Message::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character("b".into()),
            modified_key: Key::Character("b".into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyB),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: None,
            repeat: false,
        }));
        assert_eq!(state.renders.wanted().stage, stage);
    }
}

#[test]
fn a_turn_shows_at_once_on_the_print_but_not_on_the_crop() {
    let mut state = open(0);
    finish_render(&mut state);
    state.turn_preview(&[1], false, 1);
    assert_eq!(state.shown.as_ref().unwrap().size, FULL_SIZE);
    state.turn_preview(&[0], false, 1);
    assert_eq!(
        state.shown.as_ref().unwrap().size,
        Size::new(2000.0, 3000.0)
    );

    let mut state = open_crop();
    state.turn_preview(&[0], false, 1);
    assert_eq!(state.shown.as_ref().unwrap().size, FULL_SIZE);
    let turn = state.update(Message::Orient(Turn::Left));
    assert!(matches!(turn, Action::None));
}

/// Writes a small photo, so the three stages render as in the app.
#[test]
fn the_photo_has_the_size_of_the_print_and_the_crop_shows_the_full_photo() {
    let directory = std::env::temp_dir().join(format!("inverso-stages-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("photo.tif");
    let data = (0..64 * 32 * 3).map(|i| (i % 97) as f32 / 97.0).collect();
    let photo = inverso_core::LinearImage::try_new(64, 32, data).unwrap();
    let options = inverso_io::ExportOptions::default();
    inverso_io::export(&photo, &options, None, &path, &[]).unwrap();
    let mut session = PrintSession::new("engine 1", vec![SessionPhoto::new(path)]);
    session.photos[0].geometry = PhotoGeometry {
        crop: Some(viewer::norm_rect(crop(0.25, 0.0, 0.25, 1.0).rect)),
        orientation: inverso_project::Orientation::Cw90,
        ..PhotoGeometry::default()
    };
    let engine = SessionEngine::default();
    let size = |stage, gpu_view| {
        let request = Request {
            photo: 0,
            stage,
            full_resolution: false,
            lut_size: LutSize::Draft,
            revision: 0,
        };
        render_image(&engine, &session, request, gpu_view)
            .unwrap()
            .size
    };

    for gpu_view in [false, true] {
        assert_eq!(size(Stage::Print, gpu_view), Size::new(32.0, 16.0));
        assert_eq!(size(Stage::Photo, gpu_view), Size::new(32.0, 16.0));
        assert_eq!(size(Stage::Crop, gpu_view), Size::new(64.0, 32.0));
    }
    std::fs::remove_dir_all(directory).unwrap();
}

const IMAGE_AREA: Size = Size::new(800.0, 600.0);

/// The view with a print on screen, and the render of its effects.
fn open_with_effects() -> (State, effects::Request) {
    let mut state = open(0);
    // The GPU view needs no second image at 100%.
    state.gpu = true;
    state.set_wgpu_renderer(true);
    let _ = state.update(Message::ImageAreaResized(IMAGE_AREA));
    finish_render(&mut state);
    let _ = state.update(Message::ActualPixels);
    let request = preview_effects(&mut state);
    (state, request)
}

/// Asks for the effects and gives the request that the user waits for.
fn preview_effects(state: &mut State) -> effects::Request {
    let _ = state.update(Message::PreviewEffects);
    state.effects.wanted().expect("the user waits for a render")
}

fn effects_rendered(state: &mut State, request: effects::Request) {
    let rendered = effects::Rendered {
        part: request.part,
        picture: image::Handle::from_rgba(1, 1, vec![0; 4]),
        gpu_notice: None,
    };
    let _ = state.update(Message::EffectsRendered(request, Ok(rendered)));
}

fn grain(value: f32) -> PrintOverrides {
    PrintOverrides {
        grain: Some(value),
        ..PrintOverrides::default()
    }
}

/// Gives the photo on screen values that change only its effects.
fn edit_effects(state: &mut State, values: PrintOverrides, dragging: bool) {
    let mut session = state.session.clone();
    session.photos[state.renders.wanted().photo].overrides = values;
    let _ = state.set_session(&session, &[], dragging);
}

#[test]
fn the_effects_keep_the_zoom_on_screen() {
    let (mut state, _) = open_with_effects();
    for (viewport, scale) in [
        (Viewport::fit(), 800.0 / 3000.0),
        (
            Viewport::fit().zoomed(7.5, Point::new(400.0, 300.0), IMAGE_AREA, FULL_SIZE),
            2.0,
        ),
    ] {
        let _ = state.update(Message::ViewportChanged(viewport));

        let request = preview_effects(&mut state);

        assert_eq!(state.viewport, viewport);
        assert!((request.scale - scale).abs() < 1e-4, "{}", request.scale);
    }
}

#[test]
fn the_effects_show_on_the_visible_area() {
    let (mut state, request) = open_with_effects();
    assert_eq!(request.scale, 1.0);
    let part = request.part;
    assert_eq!((part.x, part.y), (1100, 700));
    assert_eq!((part.width, part.height), (800, 600));
    assert_eq!(state.loading_text().as_deref(), Some("Rendering effects…"));

    effects_rendered(&mut state, request);

    assert!(state.effects.is_shown());
    assert_eq!(state.loading_text(), None);
}

#[test]
fn each_change_goes_back_to_the_colors_and_drops_the_render() {
    type Change = fn(&mut State);
    let changes: [(&str, Change); 5] = [
        ("print drag", |state| {
            edit(state, print_exposure(0.1), true);
        }),
        ("grain drag", |state| edit_effects(state, grain(0.5), true)),
        ("effects off", |state| {
            let off = PrintOverrides {
                effects: Some(false),
                ..PrintOverrides::default()
            };
            edit_effects(state, off, false);
        }),
        ("photo", |state| _ = state.update(Message::Next)),
        ("stage", |state| {
            _ = state.update(Message::StageSelected(Stage::Photo));
        }),
    ];
    for (name, change) in changes {
        let (mut state, request) = open_with_effects();
        change(&mut state);
        assert!(!state.effects.is_pending(), "{name}");
        effects_rendered(&mut state, request);
        assert!(!state.effects.is_shown(), "{name}: a late result");

        let (mut state, request) = open_with_effects();
        effects_rendered(&mut state, request);
        change(&mut state);
        assert!(!state.effects.is_shown(), "{name}");
    }
}

#[test]
fn the_effects_follow_the_view() {
    type Move = fn(&mut State);
    let moves: [(&str, Move); 3] = [
        ("pan", |state| {
            let viewport = state.viewport;
            let panned = viewport.panned(iced::Vector::new(9.0, 0.0), IMAGE_AREA, FULL_SIZE);
            let _ = state.update(Message::ViewportChanged(panned));
        }),
        ("zoom", |state| _ = state.update(Message::Fit)),
        ("window", |state| {
            _ = state.update(Message::ImageAreaResized(Size::new(900.0, 600.0)));
        }),
    ];
    for (name, move_view) in moves {
        let (mut state, first) = open_with_effects();
        effects_rendered(&mut state, first);

        move_view(&mut state);

        assert!(state.effects.is_shown(), "{name}: the old part stays");
        let second = state.effects.running().expect("a new render runs");
        assert_ne!((second.part, second.scale), (first.part, first.scale));

        move_view(&mut state);
        effects_rendered(&mut state, second);
        assert!(state.effects.is_shown(), "{name}");
    }
}

#[test]
fn a_move_during_a_render_waits_for_the_new_area() {
    let (mut state, first) = open_with_effects();

    let _ = state.update(Message::Fit);
    let second = state.effects.wanted().expect("the user still waits");
    assert_ne!(second, first);
    effects_rendered(&mut state, first);

    assert!(!state.effects.is_shown(), "the old area is late");
    assert_eq!(state.effects.running(), Some(second));
}

#[test]
fn a_move_without_effects_on_screen_starts_no_render() {
    let (mut state, first) = open_with_effects();
    effects_rendered(&mut state, first);
    edit_effects(&mut state, grain(0.5), false);

    let _ = state.update(Message::Fit);

    assert!(!state.effects.is_active());
}

#[test]
fn an_edit_of_another_photo_keeps_the_effects() {
    let (mut state, request) = open_with_effects();
    effects_rendered(&mut state, request);
    let mut session = state.session.clone();
    session.photos[1].overrides = grain(0.5);

    let _ = state.set_session(&session, &[1], false);

    assert!(state.effects.is_shown());
}

#[test]
fn a_second_render_with_effects_waits_for_the_end_of_the_first_one() {
    let (mut state, first) = open_with_effects();
    edit_effects(&mut state, grain(0.5), false);

    let second = preview_effects(&mut state);
    assert_eq!(state.effects.running(), Some(first));

    effects_rendered(&mut state, first);
    assert!(!state.effects.is_shown(), "the old grain does not show");
    assert_eq!(state.effects.running(), Some(second));

    effects_rendered(&mut state, second);
    assert!(state.effects.is_shown());
    assert_eq!(state.effects.running(), None);
}

#[test]
fn a_failed_render_with_effects_shows_the_colors() {
    let (mut state, request) = open_with_effects();

    let _ = state.update(Message::EffectsRendered(request, Err("failed".into())));

    assert!(!state.effects.is_pending() && !state.effects.is_shown());
    assert!(state.shown.is_some());
}

#[test]
fn a_gpu_failure_shows_the_effects_of_the_cpu_and_a_message() {
    let (mut state, request) = open_with_effects();
    let rendered = effects::Rendered {
        part: request.part,
        picture: image::Handle::from_rgba(1, 1, vec![0; 4]),
        gpu_notice: Some("the GPU failed".into()),
    };

    let action = state.update(Message::EffectsRendered(request, Ok(rendered)));

    assert!(state.effects.is_shown());
    let Action::Run(task) = action else {
        panic!("the message comes from a task");
    };
    assert_eq!(task.units(), 1);
}

#[test]
fn only_a_current_print_can_show_the_effects() {
    let mut state = open_crop();
    let _ = state.update(Message::ImageAreaResized(IMAGE_AREA));
    let _ = state.update(Message::PreviewEffects);
    assert!(!state.effects.is_pending(), "the crop stage");

    let _ = state.update(Message::StageSelected(Stage::Print));
    finish_render(&mut state);
    edit(&mut state, print_exposure(0.5), false);
    let _ = state.update(Message::PreviewEffects);
    assert!(!state.effects.is_pending(), "an old print is on screen");

    finish_render(&mut state);
    let _ = state.update(Message::PreviewEffects);
    assert!(state.effects.is_pending());
}
