//! Runs the `inverso-cli` binary on synthetic negatives.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use inverso_core::color::srgb_encode;
use inverso_core::test_utils::{gradient_positive, synthetic_negative};
use inverso_core::{DensityRange, FilmBase, LinearImage};
use inverso_io::ExportOptions;

const FRAME_COUNT: usize = 3;

fn cli() -> Command {
    cargo_bin_cmd!("inverso-cli")
}

fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("inverso-cli-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Writes synthetic negatives as sRGB TIFF files to `dir/scans` and returns
/// that folder.
fn write_roll(dir: &Path) -> PathBuf {
    let scans = dir.join("scans");
    fs::create_dir_all(&scans).unwrap();
    let base = FilmBase::try_new([0.8, 0.5, 0.3]).unwrap();
    let ranges = [
        DensityRange::new(0.1, 1.9),
        DensityRange::new(0.15, 2.1),
        DensityRange::new(0.2, 2.5),
    ];
    for i in 0..FRAME_COUNT {
        let exposure = 1.0 - 0.2 * i as f32;
        let positive = gradient_positive(60, 40);
        let positive = map(&positive, |v| v * exposure);
        let negative = synthetic_negative(&positive, &base, &ranges);
        inverso_io::export(
            &map(&negative, srgb_encode),
            &ExportOptions::default(),
            None,
            &scans.join(format!("neg-{i}.tif")),
            &[],
        )
        .unwrap();
    }
    fs::write(scans.join("notes.txt"), "not an image").unwrap();
    fs::write(scans.join("._neg-0.RAF"), "macOS metadata").unwrap();
    scans
}

fn map(image: &LinearImage, f: impl Fn(f32) -> f32) -> LinearImage {
    let data = image.rows().flatten().map(|&v| f(v)).collect();
    LinearImage::try_new(image.width(), image.height(), data).unwrap()
}

fn tif_count(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .filter(|entry| {
            entry
                .as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|ext| ext == "tif")
        })
        .count()
}

#[test]
fn help_lists_the_convert_options() {
    let output = cli()
        .arg("--help")
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert!(String::from_utf8_lossy(&output).contains("convert"));

    let output = cli()
        .args(["convert", "--help"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let text = String::from_utf8_lossy(&output);
    for option in [
        "--type",
        "--out",
        "--project",
        "--crop",
        "--rotate",
        "--no-detect",
        "--jobs",
        "--bw-output",
        "--bw-channel",
        "--gray-world",
        "--remove-fringes",
        "--metadata",
        "--preset",
        "--file-format",
        "--bits",
        "--color-space",
        "--quality",
        "--template",
        "--resize",
        "--frames",
    ] {
        assert!(text.contains(option), "{option} missing in:\n{text}");
    }
}

#[test]
fn invalid_type_exits_with_2() {
    let dir = test_dir("bad-type");
    let scans = write_roll(&dir);
    let out = dir.join("out");
    cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "k14", "--out"])
        .arg(&out)
        .assert()
        .code(2);
}

#[test]
fn folder_of_negatives_converts_all_frames() {
    let dir = test_dir("roll");
    let scans = write_roll(&dir);
    let out = dir.join("positives");
    let project = dir.join("roll.inverso.toml");
    let metadata = dir.join("metadata.toml");
    fs::write(&metadata, "camera_make = \"Nikon\"\niso = 400\n").unwrap();

    let output = cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "c41", "--jobs", "2", "--out"])
        .arg(&out)
        .arg("--metadata")
        .arg(&metadata)
        .arg("--save-project")
        .arg(&project)
        .assert()
        .code(0);

    assert_eq!(tif_count(&out), FRAME_COUNT);
    let text = fs::read_to_string(&project).unwrap();
    assert!(text.contains("[negative]"), "{text}");
    assert!(text.contains("[frames.geometry]"), "{text}");
    assert!(text.contains("[detect_params]"), "{text}");
    assert!(text.contains("camera_make = \"Nikon\""), "{text}");
    // Weak sides alone give no "Check" badge, and a roll of 3 frames is too
    // short for the roll consensus, so no frame is listed.
    let stderr = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert_eq!(stderr.matches("check: ").count(), 0, "{stderr}");

    // The saved project converts again without the input list.
    let again = dir.join("again");
    cli()
        .args(["convert", "--project"])
        .arg(&project)
        .arg("--out")
        .arg(&again)
        .assert()
        .code(0);
    assert_eq!(tif_count(&again), FRAME_COUNT);
}

#[test]
fn export_options_select_frames_names_and_format() {
    let dir = test_dir("export-options");
    let scans = write_roll(&dir);
    let out = dir.join("web");

    cli()
        .arg("convert")
        .arg(&scans)
        .args([
            "--type",
            "c41",
            "--preset",
            "web jpeg",
            "--template",
            "{roll}-{number:02}",
            "--resize",
            "16",
            "--frames",
            "1,3",
            "--out",
        ])
        .arg(&out)
        .assert()
        .code(0);

    let mut names: Vec<String> = fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["scans-01.jpg", "scans-03.jpg"]);
    let image = inverso_io::decode(&out.join("scans-01.jpg"))
        .unwrap()
        .camera_image
        .image;
    assert_eq!(image.width().max(image.height()), 16);
}

#[test]
fn unknown_preset_template_or_frame_is_refused() {
    let dir = test_dir("export-errors");
    let scans = write_roll(&dir);
    let out = dir.join("out");
    let run = |args: &[&str]| {
        cli()
            .arg("convert")
            .arg(&scans)
            .args(["--type", "c41", "--out"])
            .arg(&out)
            .args(args)
            .assert()
    };
    run(&["--template", "{lens}"]).code(2);
    run(&["--frames", "3-1"]).code(2);
    run(&["--preset", "no such preset"]).failure();
    run(&["--frames", "9"]).failure();
    assert!(!out.exists());
}

#[test]
fn bw_roll_converts_with_its_settings() {
    let dir = test_dir("bw");
    let scans = write_roll(&dir);
    let out = dir.join("positives");
    let project = dir.join("roll.inverso.toml");

    cli()
        .arg("convert")
        .arg(&scans)
        .args([
            "--type",
            "bw",
            "--bw-output",
            "rgb",
            "--bw-channel",
            "green",
        ])
        .arg("--out")
        .arg(&out)
        .arg("--save-project")
        .arg(&project)
        .assert()
        .code(0);

    assert_eq!(tif_count(&out), FRAME_COUNT);
    let text = fs::read_to_string(&project).unwrap();
    for expected in [
        "film = \"bw\"",
        "bw_output = \"rgb\"",
        "bw_source = \"green\"",
        "[negative.end_points]",
    ] {
        assert!(text.contains(expected), "{expected} is not in {text}");
    }
}

/// Converts a roll of `film` with `--remove-fringes`, and returns the saved
/// project and the messages.
fn convert_without_fringes(film: &str) -> (String, String) {
    let dir = test_dir(&format!("fringes-{film}"));
    let scans = write_roll(&dir);
    let out = dir.join("positives");
    let project = dir.join("roll.inverso.toml");
    let output = cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", film, "--remove-fringes", "--out"])
        .arg(&out)
        .arg("--save-project")
        .arg(&project)
        .assert()
        .code(0);
    assert_eq!(tif_count(&out), FRAME_COUNT);
    let messages = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    (fs::read_to_string(&project).unwrap(), messages)
}

#[test]
fn remove_fringes_turns_the_setting_on_in_the_saved_project() {
    let (project, _) = convert_without_fringes("c41");
    assert!(
        project.contains(
            "[fringe_removal]\nenabled = true\nshift_amount = 1.0\nfringe_amount = 1.0\n"
        ),
        "{project}"
    );
    assert!(project.contains("[fringe_removal.shift]"), "{project}");
}

#[test]
fn remove_fringes_on_a_bw_roll_only_warns() {
    let (project, messages) = convert_without_fringes("bw");
    assert!(!project.contains("fringe_removal"), "{project}");
    assert!(messages.contains("no effect on a B&W roll"), "{messages}");
}

#[test]
fn e6_roll_converts_with_gray_world() {
    let dir = test_dir("e6");
    let scans = write_roll(&dir);
    let out = dir.join("positives");
    let project = dir.join("roll.inverso.toml");

    cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "e6", "--gray-world", "--no-detect"])
        .arg("--out")
        .arg(&out)
        .arg("--save-project")
        .arg(&project)
        .assert()
        .code(0);

    assert_eq!(tif_count(&out), FRAME_COUNT);
    let text = fs::read_to_string(&project).unwrap();
    for expected in ["film = \"e6\"", "gray_world = true"] {
        assert!(text.contains(expected), "{expected} is not in {text}");
    }
}

#[test]
fn output_folder_equal_to_input_folder_is_refused() {
    let dir = test_dir("same-folder");
    let scans = write_roll(&dir);
    let output = cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "c41", "--out"])
        .arg(&scans)
        .assert()
        .code(2);
    let stderr = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert!(stderr.contains("holds input scans"), "{stderr}");
    assert_eq!(tif_count(&scans), FRAME_COUNT);
}

#[test]
fn damaged_frame_exits_with_1_and_names_it() {
    let dir = test_dir("damaged");
    let scans = write_roll(&dir);
    fs::write(scans.join("neg-9.tif"), b"II*\0broken").unwrap();
    let out = dir.join("out");
    let output = cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "c41", "--out"])
        .arg(&out)
        .assert()
        .code(1);
    let stderr = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert!(stderr.contains("neg-9.tif"), "{stderr}");
    assert_eq!(tif_count(&out), FRAME_COUNT);
}

#[test]
fn rotation_without_crop_is_refused() {
    let dir = test_dir("rotate");
    let scans = write_roll(&dir);
    cli()
        .arg("convert")
        .arg(&scans)
        .args(["--type", "c41", "--rotate", "-1.5", "--out"])
        .arg(dir.join("out"))
        .assert()
        .code(2);
}

#[test]
fn detect_prints_frames_and_writes_json_and_debug_images() {
    let dir = test_dir("detect");
    let scans = write_roll(&dir);
    let debug = dir.join("debug");
    let json = dir.join("detection.json");

    let output = cli()
        .arg("detect")
        .arg(&scans)
        .arg("--debug")
        .arg(&debug)
        .arg("--json")
        .arg(&json)
        .output()
        .unwrap();

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), FRAME_COUNT, "{stdout}");
    assert!(stdout.contains("01 neg-0.tif: rotation"), "{stdout}");
    let detection: serde_json::Value = serde_json::from_slice(&fs::read(&json).unwrap()).unwrap();
    assert_eq!(detection["frames"].as_array().unwrap().len(), FRAME_COUNT);
    for step in ["density", "masks", "edges", "crop"] {
        assert!(debug.join(format!("01-p1-{step}.png")).is_file(), "{step}");
    }
}
