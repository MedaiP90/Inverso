//! Command-line arguments.

use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;

use clap::builder::PossibleValuesParser;
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};
use inverso_engine::{
    BitDepth, FileFormat, FileNameTemplate, Film, GpuMode, OutputColorSpace, PRINT_ENGINE_CREDIT,
    Paper, PrintSettings, WHITE_BALANCE_RANGE, films, papers,
};
use inverso_project::{FilmFormat, NormRect, Sensitivity};

/// Batch conversion of scanned film negatives, and prints of digital photos,
/// without the GUI.
#[derive(Debug, Parser)]
#[command(name = "inverso-cli", version, about)]
pub struct Cli {
    /// Show more log messages (-v debug, -vv trace). `RUST_LOG` overrides it.
    #[arg(short, long, action = ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Show fewer log messages (-q warnings, -qq errors only).
    #[arg(short, long, action = ArgAction::Count, global = true, conflicts_with = "verbose")]
    pub quiet: u8,

    /// GPU processing: off (CPU only), auto (the GPU if one works), or on
    /// (the GPU; an error message and the CPU if it fails).
    #[arg(long, value_enum, default_value = "auto", global = true)]
    pub gpu: GpuArg,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Convert a roll of negatives to positive TIFF, PNG, or JPEG files.
    Convert(Box<ConvertArgs>),
    /// Print digital photos on a simulated film and paper.
    ///
    /// In the file names, {film} is the simulated film and {roll} is empty.
    #[command(after_long_help = PRINT_ENGINE_CREDIT)]
    Print(Box<PrintArgs>),
    /// Detect the rotation and the crop of each frame, without a conversion.
    Detect(DetectArgs),
    /// Detect the dust, hairs and scratches of each frame of a project and
    /// write the debug images of the detector, without a conversion.
    Defects(DefectsArgs),
}

/// Arguments of `print`.
#[derive(Debug, Args)]
pub struct PrintArgs {
    /// One folder (all supported files, sorted by name) or a list of files:
    /// RAW, DNG, TIFF, JPEG, or PNG.
    #[arg(required_unless_present = "list_films")]
    pub inputs: Vec<PathBuf>,

    /// Show each film with its papers, and exit.
    #[arg(long)]
    pub list_films: bool,

    /// Film ID; use --list-films to show all.
    #[arg(
        long,
        value_name = "ID",
        required_unless_present = "list_films",
        value_parser = PossibleValuesParser::new(films().iter().map(Film::id)),
        hide_possible_values = true
    )]
    pub film: Option<String>,

    /// Paper ID [default: the recommended paper of the film]. A slide film
    /// has no paper.
    #[arg(
        long,
        value_name = "ID",
        value_parser = PossibleValuesParser::new(papers().iter().map(Paper::id)),
        hide_possible_values = true
    )]
    pub paper: Option<String>,

    /// Output folder. It is created if it does not exist.
    #[arg(long, value_name = "DIR", required_unless_present = "list_films")]
    pub out: Option<PathBuf>,

    /// Exposure of the film in stops, -3 to 3, added to the automatic
    /// exposure. Positive is brighter.
    #[arg(
        long, value_name = "STOPS", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, PrintSettings::EXPOSURE_RANGE)
    )]
    pub exposure: f32,

    /// White balance, -1 (cold) to 1 (warm).
    #[arg(
        long, value_name = "VALUE", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, WHITE_BALANCE_RANGE)
    )]
    pub temperature: f32,

    /// White balance, -1 (green) to 1 (magenta).
    #[arg(
        long, value_name = "VALUE", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, WHITE_BALANCE_RANGE)
    )]
    pub tint: f32,

    /// Exposure of the print in stops, -2 to 2. Positive is brighter. It has
    /// no effect on a slide film.
    #[arg(
        long, value_name = "STOPS", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, PrintSettings::PRINT_EXPOSURE_RANGE)
    )]
    pub print_exposure: f32,

    /// Magenta filter of the print in CC, -30 (greener) to 30 (more
    /// magenta). It has no effect on a slide film.
    #[arg(
        long, value_name = "VALUE", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, PrintSettings::FILTER_RANGE)
    )]
    pub filter_magenta: f32,

    /// Yellow filter of the print in CC, -30 (bluer) to 30 (more yellow).
    /// It has no effect on a slide film.
    #[arg(
        long, value_name = "VALUE", default_value = "0", allow_negative_numbers = true,
        value_parser = |text: &str| parse_in_range(text, PrintSettings::FILTER_RANGE)
    )]
    pub filter_yellow: f32,

    /// Film format. A larger film has smaller grain and halation.
    #[arg(long, value_enum, default_value = "35mm")]
    pub film_format: FormatArg,

    /// Amount of grain, 0 (none) to 2 (200%).
    #[arg(
        long, value_name = "AMOUNT", default_value = "1",
        value_parser = |text: &str| parse_in_range(text, PrintSettings::EFFECT_RANGE)
    )]
    pub grain: f32,

    /// Amount of halation, 0 (none) to 2 (200%).
    #[arg(
        long, value_name = "AMOUNT", default_value = "1",
        value_parser = |text: &str| parse_in_range(text, PrintSettings::EFFECT_RANGE)
    )]
    pub halation: f32,

    #[command(flatten)]
    pub export: ExportArgs,
}

/// Arguments of `defects`.
#[derive(Debug, Args)]
pub struct DefectsArgs {
    /// Project file of the roll (`roll.inverso.toml`). A roll without an
    /// analysis is analyzed first; the file does not change.
    pub project: PathBuf,

    /// Folder of the debug images, with one subfolder for each frame.
    #[arg(long, value_name = "DIR")]
    pub debug: PathBuf,

    /// Sensitivity of all defect classes.
    #[arg(long, value_enum, default_value = "medium")]
    pub sensitivity: SensitivityArg,
}

/// Arguments of `detect`.
#[derive(Debug, Args)]
pub struct DetectArgs {
    /// One folder (all supported files, sorted by name) or a list of files.
    #[arg(required = true)]
    pub inputs: Vec<PathBuf>,

    /// Film process of the roll. It sets the polarity of the detection.
    #[arg(long, value_enum, default_value = "c41")]
    pub film: FilmTypeArg,

    /// Film format of the roll. It sets the expected aspect ratio.
    #[arg(long, value_enum, default_value = "35mm")]
    pub format: FormatArg,

    /// Write PNG images of each detection step to this folder.
    #[arg(long, value_name = "DIR")]
    pub debug: Option<PathBuf>,

    /// Write the roll detection result as JSON to this file.
    #[arg(long, value_name = "FILE")]
    pub json: Option<PathBuf>,
}

/// Arguments of `convert`. The roll comes from the input files or from a
/// project file; the roll settings given here replace those of the project.
#[derive(Debug, Args)]
pub struct ConvertArgs {
    /// One folder (all supported files, sorted by name) or a list of files.
    #[arg(required_unless_present = "project", conflicts_with = "project")]
    pub inputs: Vec<PathBuf>,

    /// Project file (`roll.inverso.toml`) to convert instead of input files.
    #[arg(long, value_name = "FILE")]
    pub project: Option<PathBuf>,

    /// Film process of the roll. With a project of another type, the roll
    /// is analyzed again.
    #[arg(long = "type", value_enum, required_unless_present = "project")]
    pub film_type: Option<FilmTypeArg>,

    /// Film format of the roll [default for a new roll: 35mm]. With a
    /// project of another format, the roll is analyzed again.
    #[arg(long, value_enum)]
    pub format: Option<FormatArg>,

    /// Channels of the exported files of a B&W roll [default for a new
    /// roll: gray].
    #[arg(long, value_enum)]
    pub bw_output: Option<BwOutputArg>,

    /// Camera value that the B&W conversion uses [default for a new roll:
    /// luminance].
    #[arg(long, value_enum)]
    pub bw_channel: Option<BwChannelArg>,

    /// Gray-world white balance of the midtones on every frame of an E-6
    /// roll (off by default, because slides already have their colors).
    #[arg(long)]
    pub gray_world: bool,

    /// Output folder. It is created if it does not exist.
    #[arg(long, value_name = "DIR")]
    pub out: PathBuf,

    /// Photo of the light source without film, for the flat-field correction.
    #[arg(long, value_name = "FILE")]
    pub flat_field: Option<PathBuf>,

    /// Area with only film base (the dark border of an E-6 slide, for its
    /// black point), normalized `x,y,w,h` (0.0–1.0).
    #[arg(long, value_name = "X,Y,W,H", value_parser = parse_norm_rect)]
    pub base_rect: Option<NormRect>,

    /// Crop of all frames, normalized `x,y,w,h` (0.0–1.0) before the rotation.
    /// It replaces the detected crop.
    #[arg(long, value_name = "X,Y,W,H", value_parser = parse_norm_rect)]
    pub crop: Option<NormRect>,

    /// Rotation of the crop in degrees, positive = clockwise. Needs a crop.
    #[arg(long, value_name = "DEG", allow_negative_numbers = true, value_parser = parse_degrees)]
    pub rotate: Option<f32>,

    /// Do not detect the rotation and the crop of the frames: use the
    /// manual crop or the full scan.
    #[arg(long)]
    pub no_detect: bool,

    /// Detect and repair the dust, hairs and scratches of every frame with
    /// this sensitivity. It replaces the detection settings of the frames
    /// of a project; without it, each frame keeps its own settings.
    #[arg(long, value_enum, value_name = "SENSITIVITY")]
    pub defects: Option<SensitivityArg>,

    /// Measure the color shift of the scanning lens and remove the color
    /// fringes (chromatic aberration and purple fringing) of every frame.
    /// Without it, a project keeps its own setting. No effect on a B&W roll.
    #[arg(long)]
    pub remove_fringes: bool,

    /// Roll metadata file (TOML) with the keys `camera_make`,
    /// `camera_model`, `lens_make`, `lens_model`, `iso`, `film_stock`, `lab`,
    /// `author`, `copyright`, and `capture_date` (YYYY-MM-DD). It replaces
    /// the metadata of a project.
    #[arg(long, value_name = "FILE")]
    pub metadata: Option<PathBuf>,

    /// Write the roll and its analysis to this project file.
    #[arg(long, value_name = "FILE")]
    pub save_project: Option<PathBuf>,

    /// Number of worker threads (default: all cores).
    #[arg(long, value_name = "N")]
    pub jobs: Option<NonZeroUsize>,

    #[command(flatten)]
    pub export: ExportArgs,
}

/// Export settings of `convert` and `print`. The options given here replace those of
/// the preset.
#[derive(Debug, Args)]
pub struct ExportArgs {
    /// Export preset: "Archive TIFF", "Hi-res JPEG", "Web JPEG", or a
    /// preset saved in the app [default: 16-bit sRGB TIFF with the scan
    /// file names].
    #[arg(long, value_name = "NAME")]
    pub preset: Option<String>,

    /// File format.
    #[arg(long, value_enum)]
    pub file_format: Option<FileFormatArg>,

    /// Bits per channel of TIFF and PNG: 8 or 16. JPEG is always 8 bits.
    #[arg(long, value_name = "8|16", value_parser = parse_bits)]
    pub bits: Option<BitDepth>,

    /// Color space of the files. ProPhoto needs 16 bits.
    #[arg(long, value_enum)]
    pub color_space: Option<ColorSpaceArg>,

    /// JPEG quality, 1 to 100.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    pub quality: Option<u8>,

    /// File name template without extension, with the placeholders {roll},
    /// {number} (or {number:02} for two digits), {film}, {iso}, {camera},
    /// {date}, and {original} (the scan file name).
    #[arg(long, value_parser = parse_template)]
    pub template: Option<FileNameTemplate>,

    /// Long side of the files in pixels. Smaller frames are not enlarged.
    #[arg(long, value_name = "PX")]
    pub resize: Option<NonZeroU32>,

    /// Frame numbers to export, for example `1,3,5-8` [default: all].
    #[arg(long, value_name = "LIST", value_parser = parse_frames)]
    pub frames: Option<FrameNumbers>,
}

/// File formats of the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FileFormatArg {
    Tiff,
    Png,
    Jpeg,
}

impl FileFormatArg {
    pub fn format(self) -> FileFormat {
        match self {
            Self::Tiff => FileFormat::Tiff,
            Self::Png => FileFormat::Png,
            Self::Jpeg => FileFormat::Jpeg,
        }
    }
}

/// Color spaces of the export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum ColorSpaceArg {
    Srgb,
    DisplayP3,
    AdobeRgb,
    Prophoto,
}

impl ColorSpaceArg {
    pub fn space(self) -> OutputColorSpace {
        match self {
            Self::Srgb => OutputColorSpace::Srgb,
            Self::DisplayP3 => OutputColorSpace::DisplayP3,
            Self::AdobeRgb => OutputColorSpace::AdobeRgb,
            Self::Prophoto => OutputColorSpace::ProPhoto,
        }
    }
}

/// Frame numbers of the roll, sorted and without duplicates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameNumbers(pub Vec<u32>);

/// Film processes that the command line knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FilmTypeArg {
    /// Color negative.
    C41,
    /// Black-and-white negative.
    Bw,
    /// Color slide.
    E6,
}

/// Film formats that the command line knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    /// 35mm film.
    #[value(name = "35mm")]
    Mm35,
    /// 120 film, 6x4.5.
    #[value(name = "6x45")]
    Mm645,
    /// 120 film, 6x6.
    #[value(name = "6x6")]
    Mm66,
    /// 120 film, 6x7.
    #[value(name = "6x7")]
    Mm67,
    /// 120 film, 6x9.
    #[value(name = "6x9")]
    Mm69,
}

impl FormatArg {
    /// The roll format.
    pub fn film_format(self) -> FilmFormat {
        match self {
            Self::Mm35 => FilmFormat::Mm35,
            Self::Mm645 => FilmFormat::Mm645,
            Self::Mm66 => FilmFormat::Mm66,
            Self::Mm67 => FilmFormat::Mm67,
            Self::Mm69 => FilmFormat::Mm69,
        }
    }
}

/// Sensitivity of the defect detection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum SensitivityArg {
    /// Fewer false defects; some faint dust stays.
    Low,
    Medium,
    /// Finds fainter defects, and more false ones.
    High,
}

impl SensitivityArg {
    /// The detection sensitivity.
    pub fn sensitivity(self) -> Sensitivity {
        match self {
            Self::Low => Sensitivity::Low,
            Self::Medium => Sensitivity::Medium,
            Self::High => Sensitivity::High,
        }
    }
}

/// GPU processing setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum GpuArg {
    Off,
    Auto,
    On,
}

impl GpuArg {
    pub fn mode(self) -> GpuMode {
        match self {
            Self::Off => GpuMode::Off,
            Self::Auto => GpuMode::Auto,
            Self::On => GpuMode::On,
        }
    }
}

/// Channels of the exported files of a B&W roll.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BwOutputArg {
    /// One gray channel with a gray ICC profile.
    Gray,
    /// The gray value in all three channels with the RGB profile.
    Rgb,
}

/// Camera value of a B&W conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum BwChannelArg {
    /// Luminance from the camera color matrix (least noise).
    Luminance,
    /// The green camera channel only.
    Green,
}

/// Reads `x,y,w,h` as a rectangle that is fully inside the image.
fn parse_norm_rect(text: &str) -> Result<NormRect, String> {
    let values = text
        .split(',')
        .map(|part| part.trim().parse::<f32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("{error}: expected four numbers x,y,w,h"))?;
    let [x, y, width, height] = values[..] else {
        return Err(format!(
            "expected four numbers x,y,w,h, got {}",
            values.len()
        ));
    };
    let inside = (0.0..1.0).contains(&x)
        && (0.0..1.0).contains(&y)
        && width > 0.0
        && height > 0.0
        && x + width <= 1.0
        && y + height <= 1.0;
    if !inside {
        return Err("the rectangle must be inside 0.0–1.0 and not empty".into());
    }
    Ok(NormRect {
        x,
        y,
        width,
        height,
    })
}

fn parse_bits(text: &str) -> Result<BitDepth, String> {
    let bits: u8 = text.parse().map_err(|_| format!("{text} is not 8 or 16"))?;
    BitDepth::try_from(bits).map_err(|error| error.to_string())
}

fn parse_template(text: &str) -> Result<FileNameTemplate, String> {
    text.parse()
        .map_err(|error: inverso_engine::TemplateError| error.to_string())
}

/// Reads a list of frame numbers and ranges, for example `1,3,5-8`.
fn parse_frames(text: &str) -> Result<FrameNumbers, String> {
    let number = |part: &str| -> Result<u32, String> {
        match part.trim().parse::<u32>() {
            Ok(number) if number > 0 => Ok(number),
            _ => Err(format!(
                "\"{}\" is not a frame number (1 or more)",
                part.trim()
            )),
        }
    };
    let mut numbers = Vec::new();
    for part in text.split(',') {
        match part.split_once('-') {
            Some((first, last)) => {
                let (first, last) = (number(first)?, number(last)?);
                if first > last {
                    return Err(format!("the range {first}-{last} goes down"));
                }
                numbers.extend(first..=last);
            }
            None => numbers.push(number(part)?),
        }
    }
    numbers.sort_unstable();
    numbers.dedup();
    Ok(FrameNumbers(numbers))
}

/// Reads a number from `min` to `max`.
fn parse_in_range(text: &str, (min, max): (f32, f32)) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(value) if (min..=max).contains(&value) => Ok(value),
        _ => Err(format!("{text} is not a number from {min} to {max}")),
    }
}

fn parse_degrees(text: &str) -> Result<f32, String> {
    match text.parse::<f32>() {
        Ok(degrees) if degrees.is_finite() => Ok(degrees),
        _ => Err(format!("{text} is not a finite angle in degrees")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn norm_rect_reads_four_values() {
        let rect = parse_norm_rect("0.1, 0.2,0.5,0.6").unwrap();
        assert_eq!(
            rect,
            NormRect {
                x: 0.1,
                y: 0.2,
                width: 0.5,
                height: 0.6
            }
        );
    }

    #[test]
    fn frames_read_numbers_and_ranges() {
        assert_eq!(
            parse_frames("1,3,5-8").unwrap(),
            FrameNumbers(vec![1, 3, 5, 6, 7, 8])
        );
        assert_eq!(
            parse_frames(" 4 , 2-3,3,2 ").unwrap(),
            FrameNumbers(vec![2, 3, 4])
        );
        assert_eq!(parse_frames("7-7").unwrap(), FrameNumbers(vec![7]));
        for text in ["", "0", "1,,2", "a", "8-5", "1-", "-3", "1-2-3", "-1"] {
            assert!(parse_frames(text).is_err(), "{text}");
        }
    }

    #[test]
    fn bits_and_template_are_checked() {
        assert_eq!(parse_bits("8"), Ok(BitDepth::Eight));
        assert_eq!(parse_bits("16"), Ok(BitDepth::Sixteen));
        assert!(parse_bits("12").is_err());
        assert!(parse_template("{roll}_{number:02}").is_ok());
        assert!(parse_template("{lens}").unwrap_err().contains("position 1"));
    }

    #[test]
    fn norm_rect_refuses_bad_input() {
        for text in [
            "0.1,0.2,0.5",
            "a,b,c,d",
            "0.6,0,0.5,1",
            "0,0,0,1",
            "-0.1,0,0.5,0.5",
        ] {
            assert!(parse_norm_rect(text).is_err(), "{text}");
        }
    }

    #[test]
    fn degrees_must_be_finite() {
        assert_eq!(parse_degrees("-1.5"), Ok(-1.5));
        assert!(parse_degrees("NaN").is_err());
        assert!(parse_degrees("inf").is_err());
    }

    #[test]
    fn arguments_are_consistent() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
