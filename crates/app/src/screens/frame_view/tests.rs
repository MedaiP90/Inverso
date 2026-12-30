use inverso_core::{FilmBase, LinearImage, NegativeParams, NormRect};
use inverso_project::{FilmFormat, FilmType, Frame};

use crate::widgets::histogram::MarkerMoved;

use super::*;

fn roll(frames: u32) -> Roll {
    let frames = (1..=frames)
        .map(|number| Frame::new(number, format!("/roll/{number:02}.tif")))
        .collect();
    let mut roll = Roll::new(FilmType::C41, FilmFormat::Mm35, frames);
    roll.crop = Some(NormRect {
        x: 0.1,
        y: 0.1,
        width: 0.8,
        height: 0.8,
    });
    roll
}

/// The frame view of `roll` on `frame`, with no thumbnails and the CPU
/// engine.
fn open(roll: Roll, frame: usize) -> State {
    State::open(roll, frame, HashMap::new(), Engine::default(), false).0
}

fn request(frame: usize, stage: Stage, full_resolution: bool) -> Request {
    Request {
        frame,
        stage,
        full_resolution,
    }
}

fn rendered(request: Request) -> Message {
    let shown = Shown {
        request,
        picture: Picture::Image(image::Handle::from_rgba(1, 1, vec![0; 4])),
        size: Size::new(3000.0, 2000.0),
        histogram: (request.stage == Stage::After).then(Box::default),
        luminance: None,
        dust: (request.stage == Stage::After).then(|| DustSpots::undetected((3000, 2000), None)),
    };
    Message::Rendered(request, Ok(shown))
}

fn analyzed_roll(frames: u32) -> Roll {
    let mut roll = roll(frames);
    roll.negative = Some(NegativeParams {
        film_base: FilmBase::try_new([0.8, 0.5, 0.3]).unwrap(),
        end_points: EndPoints::Rgb([DensityRange::new(0.2, 2.0); CHANNELS]),
        reference_exposure: None,
    });
    roll
}

#[test]
fn previous_and_next_stay_in_the_roll() {
    let mut state = open(roll(2), 0);
    let _ = state.update(Message::Previous);
    assert_eq!(state.frame(), 0);
    let _ = state.update(Message::Next);
    let _ = state.update(Message::Next);
    assert_eq!(state.frame(), 1);
    assert_eq!(state.renders.wanted(), request(1, Stage::After, false));
}

#[test]
fn a_stale_error_is_not_shown() {
    let mut state = open(roll(2), 0);
    let first = request(0, Stage::After, false);
    let _ = state.update(Message::Next);

    let action = state.update(Message::Rendered(first, Err("failed".to_owned())));

    assert!(matches!(action, Action::Run(_)));
    assert!(state.shown.is_none());
    assert_eq!(state.renders.running(), Some(state.renders.wanted()));
}

#[test]
fn render_error_of_the_wanted_image_is_shown() {
    let mut state = open(roll(1), 0);
    let action = state.update(Message::Rendered(
        request(0, Stage::After, false),
        Err("cannot decode".to_owned()),
    ));
    assert!(matches!(action, Action::Run(task) if task.units() == 1));
    assert_eq!(state.renders.running(), None);

    let action = state.update(Message::Failed("cannot decode".to_owned()));
    assert!(matches!(action, Action::Error(error) if error == "cannot decode"));
}

#[test]
fn an_error_does_not_stop_the_render_after_an_edit() {
    let mut state = open(roll(1), 0);
    let first = request(0, Stage::After, false);
    let _ = state.set_roll(roll(1), &[0]);

    let action = state.update(Message::Rendered(first, Err("failed".to_owned())));

    assert_eq!(state.renders.running(), Some(first));
    let Action::Run(task) = action else {
        panic!("the next render must start");
    };
    assert_eq!(task.units(), 2, "the next render and the error");
}

#[test]
fn zoom_to_actual_pixels_asks_for_full_resolution() {
    let mut state = open(roll(1), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    assert_eq!(state.renders.running(), None);

    let _ = state.update(Message::ActualPixels);

    let full = request(0, Stage::After, true);
    assert_eq!(state.renders.running(), Some(full));
    let _ = state.update(rendered(full));
    assert_eq!(state.viewport.chosen_scale(), Some(1.0), "the zoom stays");
}

#[test]
fn a_new_frame_or_stage_starts_at_fit() {
    let mut state = open(roll(2), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    let _ = state.update(Message::ActualPixels);
    let _ = state.update(Message::BeforeToggled(true));
    let _ = state.update(rendered(request(0, Stage::After, true)));
    let before = request(0, Stage::Before, false);
    assert_eq!(state.renders.running(), Some(before));

    let _ = state.update(rendered(before));

    assert_eq!(state.viewport, Viewport::fit());
    let shown = state.shown.as_ref().unwrap();
    assert_eq!(shown.request, before);
    assert!(state.shows_crop(shown), "the negative shows the crop");
}

#[test]
fn arrow_keys_change_the_frame() {
    let mut state = open(roll(2), 0);
    let key = |named| {
        Message::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Named(named),
            modified_key: Key::Named(named),
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    };
    let _ = state.update(key(Named::ArrowRight));
    assert_eq!(state.frame(), 1);
    let _ = state.update(key(Named::ArrowLeft));
    assert_eq!(state.frame(), 0);
    // Escape closes an open menu first, then goes back to the grid.
    let _ = state.update(Message::MenuToggled(true));
    assert!(!matches!(
        state.update(key(Named::Escape)),
        Action::Navigate(_)
    ));
    assert!(!state.menu_open);
    assert!(matches!(
        state.update(key(Named::Escape)),
        Action::Navigate(Destination::RollGrid)
    ));
}

#[test]
fn menu_command_closes_the_menu() {
    let mut state = open(roll(1), 0);
    let _ = state.update(Message::MenuToggled(true));
    assert!(matches!(
        state.update(Message::CopySettings),
        Action::CopySettings(0)
    ));
    assert!(!state.menu_open);
}

#[test]
fn a_sampled_film_base_goes_to_the_frame_it_was_picked_on() {
    let mut state = open(roll(2), 1);
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();

    let Action::Edit(mut command) = state.update(Message::BaseSampled(1, Ok(base))) else {
        panic!("a measured film base is an edit");
    };
    command.apply(&mut state.roll);

    assert_eq!(state.roll.frames[1].overrides.film_base, Some(base));
    assert_eq!(state.roll.frames[0].overrides.film_base, None);
    assert!(!state.sampling);
}

#[test]
fn apply_film_base_to_roll_asks_first_and_builds_from_the_roll() {
    let mut state = open(roll(3), 1);
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    state.roll.frames[1].overrides.film_base = Some(base);

    let Action::ApplyToRoll { frame, build, .. } = state.update(Message::ApplyFilmBaseToRoll)
    else {
        panic!("apply to roll asks the user first");
    };
    assert_eq!(state.roll.frames[0].overrides.film_base, None);
    build(&state.roll, frame).unwrap().apply(&mut state.roll);

    assert!(
        state
            .roll
            .frames
            .iter()
            .all(|frame| frame.overrides.film_base == Some(base))
    );
}

#[test]
fn gray_world_toggles_on_the_frame_and_applies_to_the_roll() {
    let mut state = open(roll(3), 1);

    let Action::Edit(mut on) = state.update(Message::GrayWorldToggled(true)) else {
        panic!("the toggle is one undo step");
    };
    on.apply(&mut state.roll);
    assert_eq!(state.roll.frames[1].overrides.gray_world, Some(true));
    assert_eq!(state.roll.frames[0].overrides.gray_world, None);
    let Action::ApplyToRoll { frame, build, .. } = state.update(Message::ApplyGrayWorldToRoll)
    else {
        panic!("apply to roll asks the user first");
    };
    build(&state.roll, frame).unwrap().apply(&mut state.roll);
    assert!(
        state
            .roll
            .frames
            .iter()
            .all(|frame| frame.overrides.gray_world == Some(true))
    );
    let Action::Edit(mut off) = state.update(Message::GrayWorldToggled(false)) else {
        panic!("the toggle is one undo step");
    };
    off.apply(&mut state.roll);

    assert!(state.roll.frames[1].overrides.is_empty());
}

#[test]
fn the_white_balance_pad_drags_and_a_double_click_resets() {
    let mut state = open(roll(2), 1);

    let moved = Message::WhiteBalance(XyPadEvent::Moved(Point::new(0.5, -0.25)));
    let Action::Drag(mut command) = state.update(moved) else {
        panic!("the pad moves as a drag");
    };
    command.apply(&mut state.roll);
    assert_eq!(state.corrections().temperature, 0.5);
    assert_eq!(state.corrections().tint, -0.25);
    let Action::Edit(mut reset) = state.update(Message::ResetWhiteBalance) else {
        panic!("the reset is one undo step");
    };
    reset.apply(&mut state.roll);

    assert!(state.roll.frames[1].overrides.is_empty());
}

#[test]
fn apply_to_selected_gives_the_selection_the_corrections_of_the_frame() {
    let mut state = open(roll(4), 0);
    state.roll.frames[0].overrides.exposure = Some(0.75);
    state.set_selection(vec![0, 2, 3]);

    let Action::Edit(mut command) = state.update(Message::ApplyCorrectionsToSelected) else {
        panic!("apply to selected is one undo step");
    };
    command.apply(&mut state.roll);

    let exposures: Vec<_> = state
        .roll
        .frames
        .iter()
        .map(|f| f.overrides.exposure)
        .collect();
    assert_eq!(exposures, [Some(0.75), None, Some(0.75), Some(0.75)]);
}

#[test]
fn a_shifted_histogram_keeps_the_axis_of_the_same_frame() {
    let histogram = |shift: f32| {
        let data = [0.5, 1.0, 1.5]
            .into_iter()
            .flat_map(|density| [density + shift; CHANNELS])
            .collect();
        let mut histogram = DensityHistogram::default();
        histogram.add(&LinearImage::try_new(3, 1, data).unwrap());
        Box::new(histogram)
    };
    let mut state = open(analyzed_roll(2), 0);
    state.density = Some((0, histogram(0.0)));
    state.refresh_histogram();
    let first = state.axis.unwrap();

    // A new film base shifts all densities: the axis must not follow.
    state.density = Some((0, histogram(0.1)));
    state.refresh_histogram();
    let shifted = state.axis.unwrap();
    assert!(
        shifted.min <= first.min && shifted.max >= first.max,
        "{first:?} {shifted:?}"
    );

    // Another frame starts with its own axis, fitted to its data.
    state.density = Some((1, histogram(2.0)));
    state.renders.ask(request(1, Stage::After, false));
    state.refresh_histogram();
    let fresh = density_axis(&histogram(2.0), &state.end_points().unwrap().channels());
    let axis = state.axis.unwrap();
    assert_eq!((axis.min, axis.max), (fresh.min, fresh.max));
}

#[test]
fn density_axis_holds_the_data_and_the_end_points() {
    let data = [0.5, 1.0, 1.5]
        .into_iter()
        .flat_map(|density| [density; CHANNELS])
        .collect();
    let mut histogram = DensityHistogram::default();
    histogram.add(&LinearImage::try_new(3, 1, data).unwrap());
    let mut points = [DensityRange::new(0.8, 1.2); CHANNELS];
    points[2].end = 2.0;

    let axis = density_axis(&histogram, &points);

    assert!(axis.min < 0.5 && axis.position(0.5) > 0.0, "{axis:?}");
    assert!(axis.max > 2.0 && axis.position(2.0) < 1.0, "{axis:?}");
    let bins = display_bins(&histogram, axis);
    assert_eq!(bins[0].iter().sum::<u32>(), 3);
}

#[test]
fn a_marker_drag_edits_the_frame_and_keeps_the_axis() {
    let mut state = open(analyzed_roll(2), 1);
    let _ = state.update(rendered(request(1, Stage::After, false)));
    let axis = state.axis.expect("the histogram shows after a render");

    let moved = MarkerMoved {
        channel: 0,
        marker: Marker::End,
        position: 0.9,
    };
    let Action::Drag(mut command) = state.update(Message::Histogram(HistogramEvent::Moved(moved)))
    else {
        panic!("a marker drag is a drag edit");
    };
    let mut roll = state.roll.clone();
    command.apply(&mut roll);
    let _ = state.set_roll(roll, &[1]);
    // A new render during the drag does not move the axis.
    let _ = state.update(rendered(request(1, Stage::After, false)));

    let points = state.roll.frames[1]
        .overrides
        .end_points
        .unwrap()
        .channels();
    assert!((points[0].end - axis.value(0.9)).abs() < 1e-5);
    assert_eq!(points[1], DensityRange::new(0.2, 2.0));
    assert_eq!(state.roll.end_points, None);
    assert_eq!(state.axis, Some(axis));
    assert!(matches!(
        state.update(Message::Histogram(HistogramEvent::Released)),
        Action::DragEnd
    ));
}

#[test]
fn reset_end_points_clears_the_frame_first_then_the_roll() {
    let mut roll = analyzed_roll(2);
    let points = Some(EndPoints::Rgb([DensityRange::new(0.3, 1.5); CHANNELS]));
    roll.end_points = points;
    roll.frames[0].overrides.end_points = points;
    let mut state = open(roll, 0);

    // First back to the roll end points, then the roll back to automatic.
    for (roll_points, frame_points) in [(points, None), (None, None)] {
        let Action::Edit(mut command) = state.update(Message::ResetEndPoints) else {
            panic!("the reset is an edit");
        };
        command.apply(&mut state.roll);
        assert_eq!(state.roll.end_points, roll_points);
        assert_eq!(state.roll.frames[0].overrides.end_points, frame_points);
    }
    assert!(matches!(
        state.update(Message::ResetEndPoints),
        Action::None
    ));
}

#[test]
fn a_curve_point_drag_edits_the_frame_curve_and_shows_it() {
    let mut state = open(analyzed_roll(2), 1);
    let _ = state.update(rendered(request(1, Stage::After, false)));
    assert!(state.curve_editor.curve().points.is_empty());

    let added = Message::Curve(CurveEvent::PointAdded(Point::new(0.4, 0.3)));
    let Action::Drag(mut command) = state.update(added) else {
        panic!("a new point starts a drag edit");
    };
    let mut roll = state.roll.clone();
    command.apply(&mut roll);
    let _ = state.set_roll(roll, &[1]);

    let frame_curve = state.roll.frames[1].overrides.curve.clone().unwrap();
    assert_eq!(frame_curve.points.len(), 1);
    assert_eq!(state.curve_editor.curve(), &frame_curve);
    assert_eq!(state.roll.frames[0].overrides.curve, None);
    assert!(matches!(
        state.update(Message::Curve(CurveEvent::Released)),
        Action::DragEnd
    ));
    assert!(matches!(
        state.update(Message::Curve(CurveEvent::PointRemoved(1))),
        Action::Edit(_)
    ));
}

#[test]
fn reset_curve_clears_the_frame_first_then_the_roll() {
    let mut roll = analyzed_roll(2);
    let mut curve = ToneCurve::default();
    curve.filmic.contrast = 3.0;
    roll.curve = curve.clone();
    roll.frames[0].overrides.curve = Some(curve.clone());
    let mut state = open(roll, 0);

    for (roll_curve, frame_curve) in [(curve, None), (ToneCurve::default(), None)] {
        let Action::Edit(mut command) = state.update(Message::ResetCurve) else {
            panic!("the reset is an edit");
        };
        command.apply(&mut state.roll);
        assert_eq!(state.roll.curve, roll_curve);
        assert_eq!(state.roll.frames[0].overrides.curve, frame_curve);
    }
    assert!(matches!(state.update(Message::ResetCurve), Action::None));
}

#[test]
fn the_eyedropper_needs_the_negative_on_screen() {
    let mut state = open(roll(1), 0);
    let _ = state.update(Message::EyedropperToggled(true));
    assert!(!state.eyedropper);
}

/// Applies the edit of `action` to the roll of `state`, as the app
/// does, and returns the command for the history.
fn apply_edit(state: &mut State, action: Action<Message>) -> Command {
    let (Action::Edit(command) | Action::Drag(command)) = action else {
        panic!("expected an edit");
    };
    let mut roll = state.roll.clone();
    command.clone().apply(&mut roll);
    let _ = state.set_roll(roll, &[0]);
    command
}

#[test]
fn the_brush_size_stays_in_its_limits() {
    let mut state = open(analyzed_roll(1), 0);
    let _ = state.update(Message::BrushRadiusChanged(1000.0));
    assert_eq!(state.brush_radius, BRUSH_RADIUS_RANGE.1);
    let _ = state.update(Message::BrushRadiusChanged(12.4));
    assert_eq!(state.brush_radius, 12.0);
}

#[test]
fn a_brush_stroke_is_one_undo_step() {
    let mut state = open(analyzed_roll(1), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    let _ = state.update(Message::BrushSelected(Brush::Add));
    let mut history = crate::history::History::default();
    let mut roll = state.roll.clone();

    let stroke = [100.0, 105.0, 110.0].map(|x| Point::new(x, 50.0)).to_vec();
    let edit = state.update(Message::Painted(stroke));
    history.apply(&mut roll, apply_edit(&mut state, edit));

    assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 3);
    assert_eq!(state.dust_overlay.marks().len(), 3);
    history.undo(&mut roll);
    assert!(roll.frames[0].overrides.manual_dust.is_empty());
}

#[test]
fn each_drawn_area_is_one_undo_step_and_clear_removes_all() {
    let mut state = open(analyzed_roll(1), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    let mut history = crate::history::History::default();
    let mut roll = state.roll.clone();
    for brush in [Brush::Include, Brush::Exclude] {
        let _ = state.update(Message::BrushSelected(brush));
        let edit = state.update(Message::AreaDrawn(
            Point::new(10.0, 10.0),
            Point::new(80.0, 60.0),
        ));
        history.apply(&mut roll, apply_edit(&mut state, edit));
    }

    let areas = &roll.frames[0].overrides.manual_dust.areas;
    assert_eq!(areas.len(), 2);
    assert_eq!(areas[1].kind, AreaKind::Exclude);
    assert_eq!(state.dust_overlay.areas().len(), 2);
    history.undo(&mut roll);
    assert_eq!(roll.frames[0].overrides.manual_dust.areas.len(), 1);

    let edit = state.update(Message::AreasCleared);
    history.apply(&mut roll, apply_edit(&mut state, edit));
    assert!(roll.frames[0].overrides.manual_dust.is_empty());
}

#[test]
fn keep_drops_the_added_spots_under_it() {
    let mut state = open(analyzed_roll(1), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    let point = Point::new(100.0, 50.0);
    for brush in [Brush::Add, Brush::Remove] {
        let _ = state.update(Message::BrushSelected(brush));
        let edit = state.update(Message::Painted(vec![point]));
        apply_edit(&mut state, edit);
    }

    let manual = &state.roll.frames[0].overrides.manual_dust;
    assert!(manual.added.is_empty());
    assert_eq!(manual.removed.len(), 1);
    // Keep removes marks and draws none.
    assert!(state.dust_overlay.marks().is_empty());
}
#[test]
fn each_defect_control_is_one_undo_step_and_keeps_the_manual_spots() {
    let mut state = open(analyzed_roll(1), 0);
    let _ = state.update(rendered(request(0, Stage::After, false)));
    let _ = state.update(Message::BrushSelected(Brush::Add));
    let mut history = crate::history::History::default();
    let mut roll = state.roll.clone();
    let edit = state.update(Message::Painted(vec![Point::new(100.0, 50.0)]));
    history.apply(&mut roll, apply_edit(&mut state, edit));

    let on = DefectSettings::default();
    let mut high_hairs = on;
    high_hairs.hair.sensitivity = Sensitivity::High;
    for defects in [Some(on), Some(high_hairs), None] {
        let edit = state.update(Message::DefectsChanged(defects));
        history.apply(&mut roll, apply_edit(&mut state, edit));
        assert_eq!(roll.frames[0].overrides.defects, defects);
        assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 1);
    }
    // The same value is no edit.
    assert!(matches!(
        state.update(Message::DefectsChanged(None)),
        Action::None
    ));

    history.undo(&mut roll);
    assert_eq!(roll.frames[0].overrides.defects, Some(high_hairs));
    history.undo(&mut roll);
    assert_eq!(roll.frames[0].overrides.defects, Some(on));
    history.undo(&mut roll);
    assert_eq!(roll.frames[0].overrides.defects, None);
    assert_eq!(roll.frames[0].overrides.manual_dust.added.len(), 1);
}

#[test]
fn the_detection_shows_while_its_render_runs() {
    let mut state = open(analyzed_roll(1), 0);
    let running = request(0, Stage::After, false);
    let _ = state.update(Message::DetectingDefects(request(0, Stage::Before, false)));
    assert_ne!(state.loading_text().as_deref(), Some("Detecting defects…"));

    let _ = state.update(Message::DetectingDefects(running));
    assert_eq!(state.loading_text().as_deref(), Some("Detecting defects…"));
    let _ = state.update(rendered(running));
    assert_eq!(state.loading_text(), None);
}
