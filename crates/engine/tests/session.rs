//! Previews, thumbnails, and exports of a session of small synthetic photos.

use std::fs::{self, File};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use inverso_core::test_utils::uniform_source;
use inverso_core::{LinearImage, NormRect, OutputColorSpace, downscale};
use inverso_engine::{
    Backend, EngineError, ExportJob, ExportReport, ExportSettings, LutSize, PRINT_ENGINE,
    PrintPart, PrintView, Progress, RenderSize, SessionEngine,
};
use inverso_gpu::test_utils::usable_gpu;
use inverso_io::WhiteBalance;
use inverso_print::{Effects, PrintOutput, Printer, auto_exposure};
use inverso_project::{FilmFormat, Orientation, PrintSession, SessionPhoto};
use tiff::encoder::{TiffEncoder, colortype};
use tiff::tags::Tag;

/// A slide film: its scan has no random glare.
const SLIDE: &str = "fujifilm_velvia_100";
const UPRIGHT: u16 = 1;

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inverso-engine-session-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes a photo with the EXIF orientation `tag` and the sRGB color that
/// `color` gives for each stored pixel.
fn write_photo(
    path: &Path,
    (width, height): (usize, usize),
    tag: u16,
    mut color: impl FnMut(usize, usize) -> [u8; 3],
) {
    let pixels: Vec<u8> = (0..width * height)
        .flat_map(|i| color(i % width, i / width))
        .collect();
    let mut encoder = TiffEncoder::new(File::create(path).unwrap()).unwrap();
    let mut image = encoder
        .new_image::<colortype::RGB8>(width as u32, height as u32)
        .unwrap();
    image.encoder().write_tag(Tag::Orientation, tag).unwrap();
    image.write_data(&pixels).unwrap();
}

fn write_gray(path: &Path, size: (usize, usize)) {
    write_photo(path, size, UPRIGHT, |_, _| [118; 3]);
}

/// A photo with a gray value for each quarter: top left, top right, bottom
/// left, bottom right.
fn write_quarters(path: &Path, (width, height): (usize, usize), tag: u16, levels: [u8; 4]) {
    write_photo(path, (width, height), tag, |x, y| {
        let quarter = usize::from(y >= height / 2) * 2 + usize::from(x >= width / 2);
        [levels[quarter]; 3]
    });
}

/// A session on slide film with no grain and no halation, so a render depends
/// only on the colors.
fn slide_session(photos: impl IntoIterator<Item = PathBuf>) -> PrintSession {
    let photos = photos.into_iter().map(SessionPhoto::new).collect();
    let mut session = PrintSession::new(PRINT_ENGINE, photos);
    session.settings.print.film = SLIDE.into();
    session.settings.print.grain = 0.0;
    session.settings.print.halation = 0.0;
    session
}

fn view(engine: &SessionEngine, session: &PrintSession) -> PrintView {
    engine
        .view(session, 0, RenderSize::Full, LutSize::Fine)
        .unwrap()
}

fn thumbnail(session: &PrintSession, long_side: usize) -> LinearImage {
    let thumbnail = Mutex::new(None);
    SessionEngine::default()
        .render_thumbnails(
            session,
            &[0],
            long_side,
            |_| {},
            &AtomicBool::new(false),
            |_, image| *thumbnail.lock().unwrap() = Some(image.unwrap()),
        )
        .unwrap();
    thumbnail.into_inner().unwrap().unwrap()
}

fn job(folder: PathBuf) -> ExportJob {
    ExportJob {
        folder,
        ..ExportJob::default()
    }
}

/// Exports all photos of `session`.
fn export(session: &PrintSession, job: &ExportJob) -> ExportReport {
    let all: Vec<usize> = (0..session.photos.len()).collect();
    SessionEngine::default()
        .export(session, &all, job, |_| {}, &AtomicBool::new(false))
        .unwrap()
}

/// Reads an exported sRGB file as encoded values.
fn read_encoded(path: &Path) -> LinearImage {
    let image = inverso_io::decode(path).unwrap().camera_image.image;
    image.map_pixels(|rgb| rgb.map(|value| OutputColorSpace::Srgb.encode(value.clamp(0.0, 1.0))))
}

/// Exports the first photo and reads it as encoded values.
fn exported(session: &PrintSession, folder: PathBuf) -> LinearImage {
    read_encoded(&export(session, &job(folder)).written[0])
}

/// Differences of all values in levels of 255, from small to large.
fn differences(a: &LinearImage, b: &LinearImage) -> Vec<f32> {
    assert_eq!((a.width(), a.height()), (b.width(), b.height()));
    let values = a.data().iter().zip(b.data());
    let mut differences: Vec<f32> = values.map(|(a, b)| (a - b).abs() * 255.0).collect();
    differences.sort_unstable_by(f32::total_cmp);
    differences
}

/// Mean and standard deviation of the green channel.
fn mean_and_noise(image: &LinearImage) -> (f32, f32) {
    let green: Vec<f32> = image.data().iter().skip(1).step_by(3).copied().collect();
    let count = green.len() as f32;
    let mean = green.iter().sum::<f32>() / count;
    let variance = green.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / count;
    (mean, variance.sqrt())
}

#[test]
fn preview_agrees_with_the_render_of_the_colors() {
    let path = test_dir("colors").join("photo.tif");
    let mut random = uniform_source(5);
    write_photo(&path, (120, 80), UPRIGHT, |_, _| {
        std::array::from_fn(|_| (random() * 255.0) as u8)
    });
    let photo = inverso_io::decode_photo(&path, WhiteBalance::AsShot)
        .unwrap()
        .camera_image;
    let exposure = auto_exposure(&photo).unwrap();
    let output = PrintOutput {
        effects: Effects::ColorsOnly,
        ..PrintOutput::default()
    };
    for film in ["kodak_portra_400", SLIDE] {
        let mut session = slide_session([path.clone()]);
        session.settings.print.film = film.into();
        session.settings.print.exposure = 0.5;
        let expected = Printer::new(&session.settings.print, &output)
            .unwrap()
            .print(photo.clone(), exposure)
            .unwrap();

        let actual = view(&SessionEngine::default(), &session).render();

        // The limits of the LUT, in levels of 255.
        let differences = differences(&actual, &expected);
        let mean = differences.iter().sum::<f32>() / differences.len() as f32;
        let almost_max = differences[differences.len() * 999 / 1000];
        assert!(mean < 0.5, "{film}: mean {mean}");
        assert!(almost_max < 4.0, "{film}: 99.9% {almost_max}");
    }
}

#[test]
fn each_exif_orientation_gives_the_same_crop_and_turn() {
    const LEVELS: [u8; 4] = [40, 90, 140, 200];
    // For each tag: where the upright quarters are in the stored picture.
    const STORED_AT: [[usize; 4]; 8] = [
        [0, 1, 2, 3],
        [1, 0, 3, 2],
        [3, 2, 1, 0],
        [2, 3, 0, 1],
        [0, 2, 1, 3],
        [2, 0, 3, 1],
        [3, 1, 2, 0],
        [1, 3, 0, 2],
    ];
    let dir = test_dir("orientation");
    let mut first: Option<[LinearImage; 3]> = None;
    for (tag, stored_at) in (1..).zip(STORED_AT) {
        let path = dir.join(format!("{tag}.tif"));
        let mut stored = [0; 4];
        for (upright, at) in stored_at.into_iter().enumerate() {
            stored[at] = LEVELS[upright];
        }
        let size = if tag < 5 { (48, 32) } else { (32, 48) };
        write_quarters(&path, size, tag, stored);
        let mut session = slide_session([path]);
        let full = view(&SessionEngine::default(), &session).render();
        // The right half, turned clockwise: its bottom goes to the left.
        session.photos[0].geometry.crop = Some(NormRect {
            x: 0.5,
            y: 0.0,
            width: 0.5,
            height: 1.0,
        });
        session.photos[0].geometry.orientation = Orientation::Cw90;

        let shown = view(&SessionEngine::default(), &session);
        assert_eq!((shown.full_width, shown.full_height), (32, 24), "tag {tag}");
        let images = [
            shown.render(),
            thumbnail(&session, 16),
            exported(&session, dir.join(format!("out-{tag}"))),
        ];

        assert_eq!((full.width(), full.height()), (48, 32), "tag {tag}");
        assert_eq!(images[0].pixel(4, 12), full.pixel(36, 28), "tag {tag}");
        assert_eq!(images[0].pixel(28, 12), full.pixel(36, 4), "tag {tag}");
        assert_eq!((images[1].width(), images[1].height()), (16, 12));
        for (image, name) in images.iter().zip(["view", "thumbnail", "export"]) {
            let (width, y) = (image.width(), image.height() / 2);
            for x in [width / 8, width * 7 / 8] {
                let shown = images[0].pixel(x * 32 / width, 12).unwrap()[1];
                let difference = (image.pixel(x, y).unwrap()[1] - shown).abs() * 255.0;
                assert!(difference < 4.0, "tag {tag}, {name}, {x}: {difference}");
            }
        }
        match &first {
            None => first = Some(images),
            Some(first) => assert!(images == *first, "tag {tag} differs from tag 1"),
        }
    }
}

#[test]
fn the_digital_photo_has_the_geometry_and_the_exposure_of_the_print() {
    let path = test_dir("digital").join("photo.tif");
    write_quarters(&path, (64, 32), UPRIGHT, [40, 90, 140, 200]);
    let mut session = slide_session([path]);
    let engine = SessionEngine::default();
    let digital = |session: &PrintSession| {
        let size = RenderSize::Full;
        engine.digital_view(session, 0, size).unwrap().render()
    };
    let full = digital(&session);
    // The right half, turned clockwise: its bottom goes to the left.
    session.photos[0].geometry.crop = Some(NormRect {
        x: 0.5,
        y: 0.0,
        width: 0.5,
        height: 1.0,
    });
    session.photos[0].geometry.orientation = Orientation::Cw90;
    let turned = digital(&session);
    session.photos[0].overrides.exposure = Some(-1.0);
    let darker = digital(&session);

    let print = view(&engine, &session).render();
    assert_eq!((turned.width(), turned.height()), (32, 32));
    assert_eq!((print.width(), print.height()), (32, 32));
    assert_eq!(turned.pixel(4, 16), full.pixel(48, 28));
    assert_eq!(turned.pixel(28, 16), full.pixel(48, 4));
    let linear =
        |image: &LinearImage| inverso_core::color::srgb_decode(image.pixel(28, 16).unwrap()[1]);
    let ratio = linear(&darker) / linear(&turned);
    assert!((ratio - 0.5).abs() < 0.01, "one stop is not {ratio}");
}

#[test]
fn crop_does_not_change_the_brightness() {
    let dir = test_dir("brightness");
    let path = dir.join("photo.tif");
    // The crop has only the bright quarter, so it would need less exposure.
    write_quarters(&path, (64, 64), UPRIGHT, [20, 20, 20, 180]);
    let full = slide_session([path]);
    let mut cropped = full.clone();
    cropped.photos[0].geometry.crop = Some(NormRect {
        x: 0.5,
        y: 0.5,
        width: 0.5,
        height: 0.5,
    });
    let images = |session: &PrintSession, name| {
        [
            view(&SessionEngine::default(), session).render(),
            thumbnail(session, 320),
            exported(session, dir.join(name)),
        ]
    };

    for (full, cropped) in images(&full, "full")
        .iter()
        .zip(images(&cropped, "cropped"))
    {
        let (a, b) = (full.pixel(48, 48).unwrap(), cropped.pixel(16, 16).unwrap());
        assert!((a[1] - b[1]).abs() * 255.0 < 0.5, "{a:?} {b:?}");
    }
}

#[test]
fn grain_has_the_same_size_in_a_crop() {
    let dir = test_dir("grain-crop");
    let path = dir.join("photo.tif");
    write_gray(&path, (512, 512));
    let mut full = slide_session([path]);
    full.settings.print.grain = 1.0;
    let mut cropped = full.clone();
    cropped.photos[0].geometry.crop = Some(NormRect {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
    });

    let (_, full) = mean_and_noise(&exported(&full, dir.join("full")));
    let (_, cropped) = mean_and_noise(&exported(&cropped, dir.join("cropped")));

    // A pixel is the same part of the film, so it has the same noise.
    let ratio = cropped / full;
    assert!((0.95..1.05).contains(&ratio), "{cropped} / {full}");
}

#[test]
fn two_export_sizes_of_a_crop_show_the_same_grain() {
    let dir = test_dir("grain-size");
    let path = dir.join("photo.tif");
    write_gray(&path, (256, 192));
    let mut session = slide_session([path]);
    session.settings.print.grain = 1.0;
    session.photos[0].geometry.crop = Some(NormRect {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 0.5,
    });
    let mut small = job(dir.join("small"));
    small.settings.long_side = NonZeroU32::new(32);

    let large = export(&session, &job(dir.join("large"))).written.remove(0);
    let small = read_encoded(&export(&session, &small).written[0]);

    let space = OutputColorSpace::Srgb;
    let linear = inverso_io::decode(&large).unwrap().camera_image.image;
    let expected = downscale(&linear, 32).map_pixels(|rgb| rgb.map(|value| space.encode(value)));
    let (_, noise) = mean_and_noise(&small);
    let noise = noise * 255.0;
    let max = *differences(&small, &expected).last().unwrap();
    // The 16-bit files round by 0.004 of 255, so the noise is really grain.
    assert!(noise > 0.1, "the small file has no grain: {noise}");
    assert!(max < noise / 5.0, "difference {max}, grain {noise}");
}

#[test]
fn new_settings_use_the_decoded_photo() {
    let path = test_dir("cache").join("photo.tif");
    write_gray(&path, (60, 40));
    let mut session = slide_session([path.clone()]);
    let engine = SessionEngine::default();
    let before = view(&engine, &session);
    // A new decode would fail now.
    fs::remove_file(&path).unwrap();

    session.photos[0].overrides.exposure = Some(1.0);
    session.photos[0].geometry.mirror = true;
    let brighter = view(&engine, &session);
    assert!(Arc::ptr_eq(
        &before.conversion().colors,
        &brighter.conversion().colors
    ));
    assert_eq!(before.input.id(), brighter.input.id());
    assert!(mean_and_noise(&brighter.render()).0 > mean_and_noise(&before.render()).0);

    session.settings.print.film = "kodak_portra_400".into();
    let other_film = view(&engine, &session);
    assert_eq!(before.input.id(), other_film.input.id());
    assert_ne!(before.conversion().colors, other_film.conversion().colors);

    session.photos[0].geometry.crop = Some(NormRect {
        x: 0.0,
        y: 0.0,
        width: 0.5,
        height: 0.5,
    });
    let cropped = view(&engine, &session);
    assert_ne!(before.input.id(), cropped.input.id());
    assert_eq!((cropped.full_width, cropped.full_height), (30, 20));

    let small = engine
        .view(&session, 0, RenderSize::LongSide(15), LutSize::Draft)
        .unwrap();
    assert_eq!(small.conversion().points, LutSize::Draft.points());
    assert_eq!((small.full_width, small.full_height), (30, 20));
    assert_eq!(small.input.image().width(), 15);
}

#[test]
fn another_photo_replaces_the_photo_on_screen() {
    let dir = test_dir("next");
    let paths = [dir.join("a.tif"), dir.join("b.tif")];
    write_gray(&paths[0], (60, 40));
    write_gray(&paths[1], (40, 60));
    let session = slide_session(paths);
    let engine = SessionEngine::default();
    let size = |index| {
        let view = engine
            .view(&session, index, RenderSize::Full, LutSize::Draft)
            .unwrap();
        (view.full_width, view.full_height)
    };

    assert_eq!([size(0), size(1), size(0)], [(60, 40), (40, 60), (60, 40)]);
}

#[test]
fn thumbnails_continue_after_a_failure_and_stop_at_a_cancel() {
    let dir = test_dir("thumbnails");
    let paths = ["a.tif", "missing.tif", "c.tif"].map(|name| dir.join(name));
    write_gray(&paths[0], (60, 40));
    write_gray(&paths[2], (60, 40));
    let session = slide_session(paths);
    let results = Mutex::new([None; 3]);
    let render = |cancel: &AtomicBool| {
        SessionEngine::default().render_thumbnails(
            &session,
            &[0, 1, 2],
            30,
            |_| {},
            cancel,
            |index, image| {
                results.lock().unwrap()[index] = Some(image.map(|image| image.width()).ok());
            },
        )
    };

    let cancelled = render(&AtomicBool::new(true));
    assert!(matches!(cancelled, Err(EngineError::Cancelled)));
    assert_eq!(*results.lock().unwrap(), [None; 3]);

    render(&AtomicBool::new(false)).unwrap();
    assert_eq!(
        *results.lock().unwrap(),
        [Some(Some(30)), Some(None), Some(Some(30))]
    );
}

#[test]
fn failed_photo_does_not_stop_the_export() {
    let dir = test_dir("failure");
    let paths = [dir.join("missing.tif"), dir.join("b.tif")];
    write_gray(&paths[1], (24, 16));

    let report = export(&slide_session(paths), &job(dir.join("out")));

    assert_eq!(report.failures.len(), 1);
    assert_eq!(report.failures[0].index, 0);
    assert_eq!(report.written, [dir.join("out/b.tif")]);
    assert!(!report.cancelled);
}

#[test]
fn cancel_stops_the_export_before_the_next_photo() {
    let dir = test_dir("cancel");
    let paths = [dir.join("a.tif"), dir.join("b.tif")];
    for path in &paths {
        write_gray(path, (24, 16));
    }
    let cancel = AtomicBool::new(false);
    let stop = |_: Progress| cancel.store(true, Ordering::Relaxed);

    let session = slide_session(paths);
    let report = SessionEngine::default()
        .export(&session, &[0, 1], &job(dir.join("out")), stop, &cancel)
        .unwrap();

    assert!(report.cancelled);
    assert_eq!(report.written.len(), 1);
}

#[test]
fn print_does_not_replace_another_photo() {
    let dir = test_dir("sources");
    let paths = [dir.join("a.tiff"), dir.join("a.tif")];
    for path in &paths {
        write_gray(path, (24, 16));
    }
    let before = fs::read(&paths[1]).unwrap();

    // The print of `a.tiff` gets the name `a.tif`, which is not in the export.
    let session = slide_session(paths.clone());
    let cancel = AtomicBool::new(false);
    let report = SessionEngine::default()
        .export(&session, &[0], &job(dir), |_| {}, &cancel)
        .unwrap();

    assert_eq!(report.failures[0].index, 0);
    assert_eq!(fs::read(&paths[1]).unwrap(), before);
}

#[test]
fn file_name_has_the_simulated_film_of_the_photo_and_no_roll() {
    let dir = test_dir("names");
    let paths = [dir.join("a.tif"), dir.join("b.tif")];
    for path in &paths {
        write_gray(path, (24, 16));
    }
    let mut session = slide_session(paths);
    session.photos[1].overrides.film = Some("kodak_portra_400".into());
    let job = ExportJob {
        settings: ExportSettings {
            template: "{roll}{number}-{film}-{original}".parse().unwrap(),
            ..ExportSettings::default()
        },
        folder: dir.join("out"),
        roll_name: "not used".into(),
    };

    let written = export(&session, &job).written;

    let names: Vec<_> = written
        .iter()
        .map(|path| path.file_stem().unwrap().to_string_lossy())
        .collect();
    assert!(names[0].starts_with("1-") && names[0].contains("Velvia"));
    assert!(names[1].starts_with("2-") && names[1].contains("Portra 400"));
}

#[test]
fn settings_that_cannot_be_used_stop_the_export_before_the_first_photo() {
    let dir = test_dir("refused");
    let path = dir.join("a.tif");
    write_gray(&path, (24, 16));
    let session = slide_session([path]);
    let mut prophoto = job(dir.join("out"));
    prophoto.settings.color_space = OutputColorSpace::ProPhoto;
    let mut unknown_paper = session.clone();
    unknown_paper.settings.print.film = "kodak_portra_400".into();
    unknown_paper.settings.print.paper = Some("no_paper".into());
    let cancel = AtomicBool::new(false);

    for (session, job) in [
        (&session, &prophoto),
        (&unknown_paper, &job(dir.join("out"))),
    ] {
        let result = SessionEngine::default().export(session, &[0], job, |_| {}, &cancel);
        assert!(matches!(result, Err(EngineError::Print(_))), "{result:?}");
    }
    let no_photo =
        SessionEngine::default().export(&session, &[1], &job(dir.join("out")), |_| {}, &cancel);
    assert!(matches!(
        no_photo,
        Err(EngineError::FrameIndex { index: 1, count: 1 })
    ));
    assert!(!dir.join("out").exists());
}

/// The same part of a picture of the full print.
fn cut(image: &LinearImage, part: PrintPart) -> LinearImage {
    let pixels = (part.y..part.y + part.height)
        .flat_map(|y| (part.x..part.x + part.width).map(move |x| (x, y)));
    let data = pixels.flat_map(|(x, y)| image.pixel(x, y).unwrap());
    LinearImage::try_new(part.width, part.height, data.collect()).unwrap()
}

/// Renders `part` at full resolution with all effects and without its border.
fn part_with_effects(
    engine: &SessionEngine,
    session: &PrintSession,
    part: PrintPart,
) -> LinearImage {
    let view = engine
        .effects_view(session, 0, part, 1.0, &AtomicBool::new(false))
        .unwrap();
    let inner = PrintPart {
        x: part.x - view.part.x,
        y: part.y - view.part.y,
        ..part
    };
    cut(&view.picture, inner)
}

/// Bright squares on a dark photo of 720 pixels, so 1 mm of 35mm film has 20
/// pixels, and each part of the photo has halation.
fn write_bright_squares(path: &Path) {
    write_photo(path, (720, 480), UPRIGHT, |x, y| {
        let is_bright = x % 90 < 24 && y % 90 < 24;
        if is_bright { [255; 3] } else { [20, 30, 40] }
    });
}

#[test]
fn a_part_with_effects_is_the_same_part_of_the_full_print() {
    let dir = test_dir("effects-part");
    let path = dir.join("photo.tif");
    write_bright_squares(&path);
    let mut session = slide_session([path]);
    session.settings.print.halation = 2.0;
    session.photos[0].geometry.orientation = Orientation::Cw90;
    let engine = SessionEngine::default();
    let whole = PrintPart {
        x: 0,
        y: 0,
        width: 480,
        height: 720,
    };
    let full = part_with_effects(&engine, &session, whole);

    let center = PrintPart {
        x: 190,
        y: 290,
        width: 100,
        height: 140,
    };
    let edge = PrintPart {
        x: 380,
        y: 0,
        ..center
    };
    for part in [center, edge] {
        let actual = part_with_effects(&engine, &session, part);

        let max = *differences(&actual, &cut(&full, part)).last().unwrap();
        println!("{part:?}: {max}");
        assert!(max <= 0.1, "{part:?}: {max}");
    }

    // The full print is the exported print, and the halation is not zero.
    let exported = exported(&session, dir.join("out"));
    assert!(*differences(&full, &exported).last().unwrap() < 0.1);
    let colors = view(&engine, &session).render();
    assert!(*differences(&full, &colors).last().unwrap() > 5.0);
}

#[test]
fn a_part_of_a_crop_has_the_colors_and_the_grain_of_the_export() {
    let dir = test_dir("effects-grain");
    let path = dir.join("photo.tif");
    write_gray(&path, (640, 640));
    // A color negative has the glare of the paper too.
    let mut session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new(path)]);
    session.settings.film_format = FilmFormat::Mm66;
    session.photos[0].geometry.crop = Some(NormRect {
        x: 0.25,
        y: 0.25,
        width: 0.5,
        height: 0.5,
    });
    let part = PrintPart {
        x: 30,
        y: 60,
        width: 200,
        height: 160,
    };

    let actual = part_with_effects(&SessionEngine::default(), &session, part);
    let export = exported(&session, dir.join("out"));

    let means = |image: &LinearImage| {
        let count = (image.width() * image.height()) as f32;
        [0, 1, 2].map(|channel| {
            let values = image.data().iter().skip(channel).step_by(3);
            values.sum::<f32>() / count * 255.0
        })
    };
    for (actual, expected) in means(&actual).into_iter().zip(means(&export)) {
        assert!((actual - expected).abs() < 1.0, "{actual} {expected}");
    }
    // Another film size would change the noise of a pixel.
    let ((_, actual), (_, expected)) = (mean_and_noise(&actual), mean_and_noise(&export));
    assert!(expected * 255.0 > 0.5, "the export has no grain");
    let ratio = actual / expected;
    assert!((0.95..1.05).contains(&ratio), "{actual} / {expected}");
}

#[test]
fn a_part_outside_the_crop_is_an_error() {
    let dir = test_dir("effects-outside");
    let path = dir.join("photo.tif");
    write_gray(&path, (32, 16));
    let mut session = slide_session([path]);
    session.photos[0].geometry.orientation = Orientation::Cw90;
    let part = PrintPart {
        x: 0,
        y: 0,
        width: 32,
        height: 16,
    };

    let result =
        SessionEngine::default().effects_view(&session, 0, part, 1.0, &AtomicBool::new(false));

    assert!(matches!(result, Err(EngineError::PrintPart)));
}

#[test]
fn a_cancelled_effects_view_gives_no_picture() {
    let path = test_dir("effects-cancel").join("photo.tif");
    write_gray(&path, (32, 16));
    let part = PrintPart {
        x: 0,
        y: 0,
        width: 32,
        height: 16,
    };

    let cancel = AtomicBool::new(true);
    let result =
        SessionEngine::default().effects_view(&slide_session([path]), 0, part, 1.0, &cancel);

    assert!(matches!(result, Err(EngineError::Cancelled)));
}

/// The full print of the first photo at `scale`, and the export with the same
/// size.
fn small_print_and_export(
    session: &PrintSession,
    (width, height): (usize, usize),
    scale: f32,
    folder: PathBuf,
) -> (LinearImage, LinearImage) {
    let whole = PrintPart {
        x: 0,
        y: 0,
        width,
        height,
    };
    let view = SessionEngine::default()
        .effects_view(session, 0, whole, scale, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(view.part, whole, "the full print has no border");
    let mut job = job(folder);
    job.settings.long_side = NonZeroU32::new((width.max(height) as f32 * scale) as u32);
    let export = read_encoded(&export(session, &job).written[0]);
    (view.picture, export)
}

/// Without noise, the pixels of the GPU and the CPU agree.
#[test]
fn an_export_and_an_effects_preview_on_the_gpu_agree_with_the_cpu() {
    let Some(gpu) = usable_gpu() else {
        return;
    };
    let dir = test_dir("gpu-slide");
    let path = dir.join("photo.tif");
    write_bright_squares(&path);
    let mut session = slide_session([path]);
    session.settings.print.halation = 1.0;
    let part = PrintPart {
        x: 200,
        y: 100,
        width: 200,
        height: 150,
    };
    let cpu = SessionEngine::default();
    let gpu = cpu.clone().with_backend(Backend::Gpu(gpu));

    let [expected, actual] = [(&cpu, "cpu"), (&gpu, "gpu")].map(|(engine, name)| {
        let job = job(dir.join(name));
        let report = engine
            .export(&session, &[0], &job, |_| {}, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(report.gpu_notice, None);
        let preview = engine
            .effects_view(&session, 0, part, 1.0, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(preview.gpu_notice, None);
        [read_encoded(&report.written[0]), preview.picture]
    });

    for (expected, actual) in expected.iter().zip(&actual) {
        let max = *differences(expected, actual).last().unwrap();
        println!("largest difference: {max} of 255");
        assert!(max <= 1.0, "{max}");
    }
}

/// The grain has another pattern on the GPU. This also shows that the export uses
/// the GPU.
#[test]
fn an_export_with_grain_on_the_gpu_has_the_strength_of_the_cpu() {
    let Some(gpu) = usable_gpu() else {
        return;
    };
    let dir = test_dir("gpu-grain");
    let path = dir.join("photo.tif");
    write_gray(&path, (600, 400));
    let session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new(path)]);
    let cpu = SessionEngine::default();
    let gpu = cpu.clone().with_backend(Backend::Gpu(gpu));

    let [expected, actual] = [(&cpu, "cpu"), (&gpu, "gpu")].map(|(engine, name)| {
        let job = job(dir.join(name));
        let report = engine
            .export(&session, &[0], &job, |_| {}, &AtomicBool::new(false))
            .unwrap();
        read_encoded(&report.written[0])
    });

    assert_ne!(expected, actual, "the export did not use the GPU");
    let ((mean, noise), (expected_mean, expected_noise)) =
        (mean_and_noise(&actual), mean_and_noise(&expected));
    let difference = (mean - expected_mean).abs() * 255.0;
    assert!(difference < 0.5, "{difference}");
    let ratio = noise / expected_noise;
    assert!((0.95..1.05).contains(&ratio), "{ratio}");
}

#[test]
fn a_small_print_has_the_grain_of_an_export_of_that_size() {
    let dir = test_dir("effects-small-grain");
    let path = dir.join("photo.tif");
    let size = (1200, 800);
    write_gray(&path, size);
    let session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new(path)]);
    for scale in [0.5, 0.25] {
        let folder = dir.join(scale.to_string());

        let (small, export) = small_print_and_export(&session, size, scale, folder);

        let ((mean, noise), (expected_mean, expected_noise)) =
            (mean_and_noise(&small), mean_and_noise(&export));
        let difference = (mean - expected_mean).abs() * 255.0;
        assert!(difference < 1.0, "scale {scale}: {difference}");
        let ratio = noise / expected_noise;
        println!("scale {scale}: noise ratio {ratio}");
        assert!((0.85..1.2).contains(&ratio), "scale {scale}: {ratio}");
    }
}

#[test]
fn a_small_print_has_the_halation_of_an_export_of_that_size() {
    const SCALE: f32 = 0.5;
    let dir = test_dir("effects-small-halation");
    let path = dir.join("photo.tif");
    let size = (3200, 800);
    let square = (1000..1400, 200..600);
    write_photo(&path, size, UPRIGHT, |x, y| {
        let is_bright = square.0.contains(&x) && square.1.contains(&y);
        if is_bright { [255; 3] } else { [8; 3] }
    });
    let mut session = slide_session([path]);
    let (without, _) = small_print_and_export(&session, size, SCALE, dir.join("without"));
    session.settings.print.halation = 2.0;

    let (small, export) = small_print_and_export(&session, size, SCALE, dir.join("with"));

    // The ring around the square, without the two pixels next to its edge: there
    // the order of the downscale and the print changes the colors.
    let ring = PrintPart {
        x: 702,
        y: 100,
        width: 8,
        height: 200,
    };
    let [without, small, export] = [without, small, export].map(|image| cut(&image, ring));
    let max = |a, b| *differences(a, b).last().unwrap();
    let (error, halation) = (max(&small, &export), max(&small, &without));
    println!("error {error}, halation {halation}");
    assert!(halation > 20.0, "the scene shows no halation: {halation}");
    assert!(error < halation * 0.2, "{error}, halation {halation}");
}

/// Prints the times of a part of a 24 megapixel photo with all effects.
#[test]
#[ignore = "a measurement; run it with --release --ignored --nocapture"]
fn time_of_a_part_with_effects() {
    let dir = test_dir("effects-time");
    let path = dir.join("photo.tif");
    write_photo(&path, (6000, 4000), UPRIGHT, |x, y| {
        [(x / 24) as u8, (y / 16) as u8, ((x + y) % 251) as u8]
    });
    let session = PrintSession::new(PRINT_ENGINE, vec![SessionPhoto::new(path)]);
    let cpu = SessionEngine::default();
    // The photo is decoded before the first measurement.
    view(&cpu, &session);
    print_times(&cpu, &session, "CPU");
    if let Some(gpu) = usable_gpu() {
        print_times(&cpu.with_backend(Backend::Gpu(gpu)), &session, "GPU");
    }
}

fn print_times(engine: &SessionEngine, session: &PrintSession, device: &str) {
    for (width, height) in [(1600, 1000), (2220, 1380), (3500, 2060)] {
        let part = PrintPart {
            x: 1000,
            y: 1000,
            width,
            height,
        };
        for _ in 0..3 {
            let start = Instant::now();
            engine
                .effects_view(session, 0, part, 1.0, &AtomicBool::new(false))
                .unwrap();
            println!("{device}, {width} × {height}: {:.2?}", start.elapsed());
        }
    }
    let whole = PrintPart {
        x: 0,
        y: 0,
        width: 6000,
        height: 4000,
    };
    for long_side in [1600.0, 2220.0] {
        let start = Instant::now();
        let scale = long_side / 6000.0;
        engine
            .effects_view(session, 0, whole, scale, &AtomicBool::new(false))
            .unwrap();
        println!(
            "{device}, full photo, {long_side} pixels: {:.2?}",
            start.elapsed()
        );
    }
}

#[test]
fn the_print_size_is_known_after_a_decode_and_follows_the_crop() {
    let dir = test_dir("print-pixels");
    let path = dir.join("a.tif");
    // The stored pixels are turned, so the upright photo is 40 × 60.
    write_photo(&path, (60, 40), 6, |_, _| [118; 3]);
    let mut session = slide_session([path]);
    let engine = SessionEngine::default();
    assert_eq!(engine.print_pixels(&session.photos[0]), None);

    engine
        .view(&session, 0, RenderSize::Full, LutSize::Draft)
        .unwrap();

    assert_eq!(engine.print_pixels(&session.photos[0]), Some(40 * 60));
    session.photos[0].geometry.crop = Some(NormRect {
        x: 0.0,
        y: 0.25,
        width: 0.5,
        height: 0.5,
    });
    assert_eq!(engine.print_pixels(&session.photos[0]), Some(20 * 30));
}

#[test]
fn a_turned_photo_exports_upright_with_the_simulation_in_its_metadata() {
    let dir = test_dir("metadata");
    let path = dir.join("a.tif");
    write_photo(&path, (24, 16), 6, |_, _| [118; 3]);
    let mut session = slide_session([path]);

    let slide = export(&session, &job(dir.join("slide")));
    session.settings.print.film = "kodak_portra_400".into();
    let print = export(&session, &job(dir.join("print")));

    let frame = inverso_io::decode(&print.written[0]).unwrap();
    let image = &frame.camera_image.image;
    assert_eq!((image.width(), image.height()), (16, 24));
    assert_eq!(frame.orientation, inverso_io::ExifOrientation::default());
    let has_text = |report: &ExportReport, text: &str| {
        let bytes = fs::read(&report.written[0]).unwrap();
        String::from_utf8_lossy(&bytes).contains(text)
    };
    let on_paper =
        "Film simulation: Kodak Portra 400 on Kodak Professional Portra Endura (spektrafilm)";
    assert!(has_text(&print, on_paper));
    let scan = "Film simulation: Fujifilm Velvia 100 (spektrafilm)";
    assert!(has_text(&slide, scan));
    assert!(!has_text(&print, "<AnalogExif:"));
}
