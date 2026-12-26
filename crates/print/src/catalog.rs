//! The films and the papers of the simulation, and which paper fits a film.

use std::fmt;
use std::sync::LazyLock;

use inverso_film_engine::data_source::EmbeddedSource;
use inverso_film_engine::profile;
use inverso_film_engine::profile::{ProfileInfo, list_profiles};

use crate::PrintError;

/// Papers with at least 11% more contrast than the recommended paper, for each color film.
const ALWAYS_MORE_CONTRAST: [&str; 2] = ["kodak_endura_premier", "kodak_ultra_endura"];
/// Has more contrast too, but not for the films that recommend [`CRYSTAL_ARCHIVE`].
const EKTACOLOR_EDGE: &str = "kodak_ektacolor_edge";
const CRYSTAL_ARCHIVE: &str = "fujifilm_crystal_archive_typeii";

/// Name, film ID, and paper ID of each suggested set.
const SUGGESTED_SETS: [(&str, &str, Option<&str>); 8] = [
    ("Portrait", "kodak_portra_400", Some("kodak_portra_endura")),
    (
        "Everyday, warm",
        "kodak_gold_200",
        Some("kodak_portra_endura"),
    ),
    ("Landscape", "kodak_ektar_100", Some("kodak_portra_endura")),
    ("Vivid slide", "fujifilm_velvia_100", None),
    ("Classic slide", "kodak_kodachrome_64", None),
    ("Cinema, daylight", "kodak_vision3_250d", Some("kodak_2383")),
    ("Cinema, night", "kodak_vision3_500t", Some("kodak_2383")),
    ("Black and white", "kodak_doublex", Some("kodak_2302")),
];

/// A film or a paper as the engine describes it.
struct Stock {
    id: String,
    info: ProfileInfo,
}

impl Stock {
    fn name(&self) -> &str {
        self.info.name.as_deref().unwrap_or(&self.id)
    }

    fn is_black_and_white(&self) -> bool {
        self.info.channel_model == "bw"
    }

    fn is_cinema(&self) -> bool {
        self.info.usage == "cine"
    }
}

// The data is in the binary, so a load error is a defect of the build, and
// the tests of this module find it.
static STOCKS: LazyLock<Vec<Stock>> = LazyLock::new(|| {
    list_profiles(&EmbeddedSource)
        .expect("the embedded profiles have a list")
        .into_iter()
        .map(|listed| Stock {
            info: listed.info.expect("each embedded profile is valid"),
            id: listed.stock,
        })
        .collect()
});

static PAPERS: LazyLock<Vec<Paper>> = LazyLock::new(|| {
    let papers = STOCKS.iter().filter(|stock| stock.info.is_print_material());
    papers.map(Paper::from_stock).collect()
});

static FILMS: LazyLock<Vec<Film>> = LazyLock::new(|| {
    let films = STOCKS
        .iter()
        .filter(|stock| !stock.info.is_print_material());
    films.map(Film::from_stock).collect()
});

static SETS: LazyLock<Vec<SuggestedSet>> = LazyLock::new(|| {
    let sets = SUGGESTED_SETS.into_iter();
    sets.map(|(name, film, paper)| SuggestedSet {
        name,
        film: Film::by_id(film).expect("the film of a suggested set exists"),
        paper: paper.map(|id| Paper::by_id(id).expect("the paper of a suggested set exists")),
    })
    .collect()
});

/// All papers and print films, in the order of their IDs.
pub fn papers() -> &'static [Paper] {
    &PAPERS
}

/// All films, in the order of their IDs.
pub fn films() -> &'static [Film] {
    &FILMS
}

/// Good film and paper combinations to start with.
pub fn suggested_sets() -> &'static [SuggestedSet] {
    &SETS
}

/// Group of a film in the film list.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum FilmGroup {
    ColorNegative,
    Slide,
    BlackAndWhite,
    Cinema,
}

/// How a developed film becomes a positive image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutputPath {
    /// A print on paper or on print film.
    Print { default_paper: &'static Paper },
    /// A scan of a film that is already a positive. A print would invert the image.
    DirectScan,
}

/// How a paper fits a film, in the order of the paper list. The labels come
/// from measurements, not from taste.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum PaperLabel {
    Recommended,
    /// A black and white film on a color paper. Show a warning.
    StrongColorCast,
    /// A black and white print film for a color film.
    BlackAndWhite,
    /// A print film of the cinema.
    Cinema,
    /// At least 11% more contrast than the recommended paper.
    MoreContrast,
    Similar,
}

impl fmt::Display for PaperLabel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Recommended => "Recommended",
            Self::StrongColorCast => "Strong color cast",
            Self::BlackAndWhite => "Black and white",
            Self::Cinema => "Cinema",
            Self::MoreContrast => "More contrast",
            Self::Similar => "Similar",
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PaperKind {
    Color,
    Cinema,
    BlackAndWhite,
}

/// A paper or a print film.
#[derive(Debug, PartialEq)]
pub struct Paper {
    id: &'static str,
    name: &'static str,
    kind: PaperKind,
}

impl Paper {
    /// Finds the paper with this ID.
    ///
    /// # Errors
    ///
    /// Returns an error that names the ID if no paper has it.
    pub fn by_id(id: &str) -> Result<&'static Self, PrintError> {
        papers()
            .iter()
            .find(|paper| paper.id == id)
            .ok_or_else(|| PrintError::UnknownPaper(id.to_owned()))
    }

    /// Permanent ID, for files and the command line.
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// Name for the user.
    pub fn name(&self) -> &'static str {
        self.name
    }

    fn from_stock(stock: &'static Stock) -> Self {
        let kind = if stock.is_black_and_white() {
            PaperKind::BlackAndWhite
        } else if stock.is_cinema() {
            PaperKind::Cinema
        } else {
            PaperKind::Color
        };
        Self {
            id: &stock.id,
            name: stock.name(),
            kind,
        }
    }
}

/// A film of the simulation.
#[derive(Debug, PartialEq)]
pub struct Film {
    id: &'static str,
    name: &'static str,
    group: FilmGroup,
    output_path: OutputPath,
}

impl Film {
    /// Finds the film with this ID.
    ///
    /// # Errors
    ///
    /// Returns an error that names the ID if no film has it.
    pub fn by_id(id: &str) -> Result<&'static Self, PrintError> {
        films()
            .iter()
            .find(|film| film.id == id)
            .ok_or_else(|| PrintError::UnknownFilm(id.to_owned()))
    }

    /// Permanent ID, for files and the command line.
    pub fn id(&self) -> &'static str {
        self.id
    }

    /// Name for the user.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// Group in the film list.
    pub fn group(&self) -> FilmGroup {
        self.group
    }

    /// How this film becomes a positive image.
    pub fn output_path(&self) -> OutputPath {
        self.output_path
    }

    /// Tells how `paper` fits this film, or `None` if the film has no print.
    pub fn paper_label(&self, paper: &Paper) -> Option<PaperLabel> {
        let OutputPath::Print { default_paper } = self.output_path else {
            return None;
        };
        if paper == default_paper {
            return Some(PaperLabel::Recommended);
        }
        if self.group == FilmGroup::BlackAndWhite {
            return Some(PaperLabel::StrongColorCast);
        }
        Some(match paper.kind {
            PaperKind::BlackAndWhite => PaperLabel::BlackAndWhite,
            PaperKind::Cinema => PaperLabel::Cinema,
            PaperKind::Color if has_more_contrast(paper, default_paper) => PaperLabel::MoreContrast,
            PaperKind::Color => PaperLabel::Similar,
        })
    }

    fn from_stock(stock: &'static Stock) -> Self {
        let output_path = match stock.info.output_path() {
            profile::OutputPath::Print { stock: paper } => OutputPath::Print {
                default_paper: Paper::by_id(&paper)
                    .expect("the recommended paper of an embedded film exists"),
            },
            profile::OutputPath::DirectScan => OutputPath::DirectScan,
        };
        let group = if stock.is_black_and_white() {
            FilmGroup::BlackAndWhite
        } else if stock.is_cinema() {
            FilmGroup::Cinema
        } else if output_path == OutputPath::DirectScan {
            FilmGroup::Slide
        } else {
            FilmGroup::ColorNegative
        };
        Self {
            id: &stock.id,
            name: stock.name(),
            group,
            output_path,
        }
    }
}

/// The result of the contrast measurement for a color film on a color paper.
fn has_more_contrast(paper: &Paper, recommended: &Paper) -> bool {
    ALWAYS_MORE_CONTRAST.contains(&paper.id)
        || (paper.id == EKTACOLOR_EDGE && recommended.id != CRYSTAL_ARCHIVE)
}

/// A film and a paper that the app suggests for a purpose.
#[derive(Debug)]
pub struct SuggestedSet {
    name: &'static str,
    film: &'static Film,
    paper: Option<&'static Paper>,
}

impl SuggestedSet {
    /// Purpose of the set, for the user.
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The film of the set.
    pub fn film(&self) -> &'static Film {
        self.film
    }

    /// The paper of the set, or `None` for a film that has no print.
    pub fn paper(&self) -> Option<&'static Paper> {
        self.paper
    }
}

#[cfg(test)]
mod tests {
    use inverso_core::PrintSettings;
    use rayon::prelude::*;

    use super::*;
    use crate::render::tests::{MID_GRAY, default_paper, print_grays};

    /// Limit of the label "More contrast".
    const MORE_CONTRAST: f32 = 1.11;
    /// Largest difference between the channels of a gray without a color cast.
    const MAX_CAST: f32 = 10.0;

    /// Output of a gray that is one stop darker than mid-gray, of mid-gray,
    /// and of a gray one stop brighter, in 0–255.
    struct GrayScale([[f32; 3]; 3]);

    impl GrayScale {
        fn measure(film: &Film, paper: Option<&Paper>) -> Self {
            let settings = PrintSettings {
                film: film.id().into(),
                paper: paper.map(|paper| paper.id().into()),
                ..PrintSettings::default()
            };
            let picture = print_grays(&settings, &[MID_GRAY / 2.0, MID_GRAY, MID_GRAY * 2.0]);
            Self(std::array::from_fn(|x| {
                picture[x].map(|value| value * 255.0)
            }))
        }

        fn means(&self) -> [f32; 3] {
            self.0.map(|rgb| rgb.iter().sum::<f32>() / 3.0)
        }

        fn contrast(&self) -> f32 {
            let [dark, _, bright] = self.means();
            bright - dark
        }

        fn mid_gray_cast(&self) -> f32 {
            let [_, mid, _] = self.0;
            mid.iter().copied().fold(f32::MIN, f32::max)
                - mid.iter().copied().fold(f32::MAX, f32::min)
        }
    }

    /// Each film that has a print, with each paper.
    fn printed_pairs() -> Vec<(&'static Film, &'static Paper)> {
        films()
            .iter()
            .filter(|film| default_paper(film).is_some())
            .flat_map(|film| papers().iter().map(move |paper| (film, paper)))
            .collect()
    }

    fn ids_of(group: FilmGroup) -> Vec<&'static str> {
        let films = films().iter().filter(|film| film.group() == group);
        films.map(Film::id).collect()
    }

    #[test]
    fn list_has_22_films_and_9_papers() {
        assert_eq!((films().len(), papers().len()), (22, 9));
    }

    #[test]
    fn output_path_is_a_scan_only_for_positive_films() {
        let scans: Vec<&str> = films()
            .iter()
            .filter(|film| film.output_path() == OutputPath::DirectScan)
            .map(Film::id)
            .collect();

        assert_eq!(
            scans,
            [
                "fujifilm_provia_100f",
                "fujifilm_velvia_100",
                "kodak_ektachrome_100",
                "kodak_kodachrome_64",
                "kodak_trix",
            ]
        );
    }

    #[test]
    fn default_paper_is_the_paper_of_the_film_data() {
        let expected = |id: &str| match id {
            "fujifilm_c200" | "fujifilm_pro_400h" | "fujifilm_xtra_400" => CRYSTAL_ARCHIVE,
            "kodak_doublex" => "kodak_2302",
            _ if id.starts_with("kodak_vision3") || id == "kodak_verita_200d" => "kodak_2383",
            _ => "kodak_portra_endura",
        };

        for film in films() {
            if let Some(paper) = default_paper(film) {
                assert_eq!(paper.id(), expected(film.id()), "{}", film.name());
            }
        }
    }

    #[test]
    fn black_and_white_films_are_not_in_the_cinema_group() {
        assert_eq!(
            ids_of(FilmGroup::BlackAndWhite),
            ["kodak_doublex", "kodak_trix"]
        );
        assert_eq!(
            ids_of(FilmGroup::Cinema),
            [
                "kodak_verita_200d",
                "kodak_vision3_200t",
                "kodak_vision3_250d",
                "kodak_vision3_500t",
                "kodak_vision3_50d",
            ]
        );
    }

    #[test]
    fn slides_and_color_negatives_are_the_other_groups() {
        assert_eq!(ids_of(FilmGroup::Slide).len(), 4);
        assert_eq!(ids_of(FilmGroup::ColorNegative).len(), 11);
    }

    #[test]
    fn unknown_ids_give_an_error_that_names_them() {
        let film = Film::by_id("kodak_portra_401").unwrap_err();
        let paper = Paper::by_id("kodak_portra_400").unwrap_err();

        assert_eq!(film.to_string(), "unknown film \"kodak_portra_401\"");
        assert_eq!(paper.to_string(), "unknown paper \"kodak_portra_400\"");
    }

    #[test]
    fn each_film_with_a_print_has_one_recommended_paper() {
        for film in films() {
            let labels = papers().iter().filter_map(|paper| film.paper_label(paper));
            let recommended = labels
                .filter(|label| *label == PaperLabel::Recommended)
                .count();
            let expected = usize::from(default_paper(film).is_some());
            assert_eq!(recommended, expected, "{}", film.name());
        }
    }

    #[test]
    fn positive_films_have_no_labels() {
        let velvia = Film::by_id("fujifilm_velvia_100").unwrap();

        assert!(
            papers()
                .iter()
                .all(|paper| velvia.paper_label(paper).is_none())
        );
    }

    #[test]
    fn portra_400_has_the_measured_labels() {
        let portra = Film::by_id("kodak_portra_400").unwrap();
        let label = |id| portra.paper_label(Paper::by_id(id).unwrap()).unwrap();

        assert_eq!(label("kodak_portra_endura"), PaperLabel::Recommended);
        assert_eq!(label(CRYSTAL_ARCHIVE), PaperLabel::Similar);
        assert_eq!(label("kodak_supra_endura"), PaperLabel::Similar);
        assert_eq!(label(EKTACOLOR_EDGE), PaperLabel::MoreContrast);
        assert_eq!(label("kodak_ultra_endura"), PaperLabel::MoreContrast);
        assert_eq!(label("kodak_endura_premier"), PaperLabel::MoreContrast);
        assert_eq!(label("kodak_2383"), PaperLabel::Cinema);
        assert_eq!(label("kodak_2393"), PaperLabel::Cinema);
        assert_eq!(label("kodak_2302"), PaperLabel::BlackAndWhite);
    }

    #[test]
    fn suggested_sets_have_a_paper_that_fits_the_output_path() {
        assert_eq!(suggested_sets().len(), 8);
        for set in suggested_sets() {
            assert_eq!(set.paper(), default_paper(set.film()), "{}", set.name());
        }
    }

    #[test]
    fn brighter_input_gives_brighter_output_for_each_film() {
        films().par_iter().for_each(|film| {
            let [dark, mid, bright] = GrayScale::measure(film, default_paper(film)).means();
            assert!(
                dark < mid && mid < bright,
                "{}: {dark}, {mid}, {bright}",
                film.name()
            );
        });
    }

    #[test]
    fn only_pairs_with_the_cast_label_have_a_color_cast() {
        printed_pairs().into_par_iter().for_each(|(film, paper)| {
            let cast = GrayScale::measure(film, Some(paper)).mid_gray_cast();
            let has_label = film.paper_label(paper) == Some(PaperLabel::StrongColorCast);
            assert_eq!(
                cast >= MAX_CAST,
                has_label,
                "{} on {}: {cast}",
                film.name(),
                paper.name()
            );
        });
    }

    #[test]
    fn contrast_labels_agree_with_the_measured_contrast() {
        printed_pairs().into_par_iter().for_each(|(film, paper)| {
            let label = film.paper_label(paper);
            if !matches!(label, Some(PaperLabel::MoreContrast | PaperLabel::Similar)) {
                return;
            }
            let contrast = GrayScale::measure(film, Some(paper)).contrast();
            let reference = GrayScale::measure(film, default_paper(film)).contrast();
            let ratio = contrast / reference;
            assert_eq!(
                ratio >= MORE_CONTRAST,
                label == Some(PaperLabel::MoreContrast),
                "{} on {}: {ratio}",
                film.name(),
                paper.name()
            );
        });
    }
}
