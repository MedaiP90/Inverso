//! Runs the `print` command of `inverso-cli` on small synthetic photos.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use inverso_core::LinearImage;
use inverso_core::test_utils::gradient_positive;
use inverso_io::{BitDepth, ExportFormat, ExportOptions, WhiteBalance};

const PNG: ExportFormat = ExportFormat::Png {
    depth: BitDepth::Eight,
};
const JPEG: ExportFormat = ExportFormat::Jpeg { quality: 95 };

fn print_command() -> Command {
    let mut command = cargo_bin_cmd!("inverso-cli");
    command.arg("print");
    command
}

/// Makes an empty test folder with a `photos` folder inside.
fn test_dir(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("inverso-cli-print-{name}"));
    let _ = fs::remove_dir_all(&dir);
    let photos = dir.join("photos");
    fs::create_dir_all(&photos).unwrap();
    (dir, photos)
}

fn write_photo(path: &Path, format: ExportFormat) {
    let options = ExportOptions {
        format,
        ..ExportOptions::default()
    };
    inverso_io::export(&gradient_positive(48, 32), &options, None, path, &[]).unwrap();
}

fn read(path: &Path) -> LinearImage {
    let frame = inverso_io::decode_photo(path, WhiteBalance::AsShot).unwrap();
    frame.camera_image.image
}

/// Runs a command that must fail with exit code 2 and returns its message.
fn fatal_error(command: &mut Command) -> String {
    let output = command.assert().code(2).get_output().stderr.clone();
    String::from_utf8(output).unwrap()
}

#[test]
fn list_films_shows_each_film_with_its_papers() {
    let output = print_command().arg("--list-films").assert().success();
    let list = String::from_utf8(output.get_output().stdout.clone()).unwrap();

    let films = list.lines().filter(|line| !line.starts_with(' ')).count();
    assert_eq!(films, 22);
    // 17 films have a print, each on 9 papers.
    assert_eq!(list.lines().count() - films, 17 * 9);
    let portra = list.split("kodak_portra_400 ").nth(1).unwrap();
    assert!(portra.contains("Recommended"), "{portra}");
    assert!(list.contains("scan of the film, no paper"));
}

#[test]
fn long_help_shows_the_credit_of_the_film_data() {
    let output = print_command().arg("--help").assert().success();
    let help = String::from_utf8(output.get_output().stdout.clone()).unwrap();
    assert!(help.contains("spektrafilm by Andrea Volpato"), "{help}");
    assert!(help.contains("CC BY-SA 4.0"), "{help}");
}

/// Prints one photo with the `--gpu` value `mode` and returns the log.
fn log_of_print(mode: &str) -> String {
    let (dir, photos) = test_dir(&format!("gpu-{mode}"));
    write_photo(&photos.join("a.png"), PNG);
    let output = print_command()
        .arg(&photos)
        .args(["--film", "kodak_portra_400", "--gpu", mode, "--out"])
        .arg(dir.join("out"))
        .assert()
        .success();
    String::from_utf8_lossy(&output.get_output().stderr).into_owned()
}

#[test]
fn gpu_off_opens_no_gpu() {
    let log = log_of_print("off");
    assert!(!log.contains("GPU"), "{log}");
}

#[test]
fn gpu_auto_looks_for_a_gpu() {
    let log = log_of_print("auto");
    assert!(log.contains("GPU"), "{log}");
}

#[test]
fn folder_of_png_and_jpeg_photos_is_printed() {
    let (dir, photos) = test_dir("folder");
    write_photo(&photos.join("a.png"), PNG);
    write_photo(&photos.join("b.jpg"), JPEG);
    let out = dir.join("out");

    let output = print_command()
        .arg(&photos)
        .args(["--film", "kodak_portra_400", "--color-space", "display-p3"])
        .arg("--out")
        .arg(&out)
        .assert()
        .success();

    let messages = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert!(messages.contains("2 of 2 frames written"), "{messages}");
    assert!(messages.contains("tone curve"), "{messages}");
    assert!(!messages.contains("spektrafilm"), "{messages}");
    for name in ["a.tif", "b.tif"] {
        let print = read(&out.join(name));
        assert_eq!((print.width(), print.height()), (48, 32), "{name}");
    }
}

#[test]
fn print_exposure_makes_the_file_brighter() {
    let (dir, photos) = test_dir("brighter");
    write_photo(&photos.join("a.png"), PNG);
    let mean = |stops: &str| {
        let out = dir.join(stops);
        print_command()
            .arg(&photos)
            .args(["--film", "kodak_gold_200", "--print-exposure", stops])
            .arg("--out")
            .arg(&out)
            .assert()
            .success();
        read(&out.join("a.tif")).data().iter().sum::<f32>()
    };

    assert!(mean("1") > mean("-1"));
}

#[test]
fn damaged_photo_does_not_stop_the_others() {
    let (dir, photos) = test_dir("damaged");
    fs::write(photos.join("a.png"), b"\x89PNG\r\n\x1a\nbroken").unwrap();
    write_photo(&photos.join("b.png"), PNG);
    let out = dir.join("out");

    let output = print_command()
        .arg(&photos)
        .args(["--film", "kodak_ektar_100", "--out"])
        .arg(&out)
        .assert()
        .code(1);

    let messages = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert!(messages.contains("failed: "), "{messages}");
    assert!(messages.contains("a.png"), "{messages}");
    assert!(out.join("b.tif").is_file());
}

#[test]
fn settings_that_cannot_be_used_are_refused_before_the_first_print() {
    let (dir, photos) = test_dir("refused");
    write_photo(&photos.join("a.png"), PNG);
    let out = dir.join("out");
    let cases: [(&[&str], &str); 5] = [
        (&["--film", "kodak_portra_40"], "kodak_portra_400"),
        (
            &["--film", "kodak_portra_400", "--paper", "kodak_238"],
            "kodak_2383",
        ),
        (
            &["--film", "fujifilm_velvia_100", "--paper", "kodak_2383"],
            "no print",
        ),
        (
            &["--film", "kodak_portra_400", "--color-space", "prophoto"],
            "Adobe RGB",
        ),
        (
            &["--film", "kodak_portra_400", "--exposure", "3.5"],
            "from -3 to 3",
        ),
    ];

    for (args, expected) in cases {
        let message = fatal_error(
            print_command()
                .arg(&photos)
                .args(args)
                .arg("--out")
                .arg(&out),
        );
        assert!(message.contains(expected), "{args:?}: {message}");
        assert!(!out.exists(), "{args:?} made the output folder");
    }
}

#[test]
fn source_is_not_replaced() {
    let (_dir, photos) = test_dir("source");
    let photo = photos.join("a.png");
    write_photo(&photo, PNG);
    let before = fs::read(&photo).unwrap();

    let message = fatal_error(
        print_command()
            .arg(&photos)
            .args(["--film", "kodak_portra_400", "--file-format", "png"])
            .arg("--out")
            .arg(&photos),
    );

    assert!(message.contains("choose another folder"), "{message}");
    assert_eq!(fs::read(&photo).unwrap(), before);
}
