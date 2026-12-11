//! Colors, fonts, and icons of the app. The look comes from analog
//! photography: an amber primary like the orange base of color negative
//! film, film strips on a light table, and an enlarger easel.
//!
//! The app is dark only. The backgrounds have only a small warm tint, and a
//! large image always has a neutral grey surround, because a colored
//! surround changes how the user sees the colors of a photo.

use iced::font::Weight;
use iced::theme::Palette;
use iced::widget::{Text, button, container, text};
use iced::{Background, Border, Color, Element, Font, Shadow, Theme, Vector, color};
pub use lucide_icons::{Icon, LUCIDE_FONT_BYTES as ICON_FONT_BYTES};

/// The bundled Lucide icon font. The app must load [`ICON_FONT_BYTES`].
const ICON_FONT: Font = Font::with_name("lucide");

/// The default font of the app.
pub const SANS: Font = Font::with_name("IBM Plex Sans");
/// Titles and labels that must stand out.
pub const SANS_SEMIBOLD: Font = Font {
    weight: Weight::Semibold,
    ..SANS
};
/// Numbers, values, and the edge print of the film strips.
pub const MONO: Font = Font::with_name("IBM Plex Mono");
/// Large readouts, such as the frame counter.
pub const READOUT: Font = Font::with_name("Share Tech Mono");

/// The bundled text fonts. The app must load all of them.
pub const TEXT_FONT_BYTES: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/IBMPlexSans-Regular.ttf"),
    include_bytes!("../assets/fonts/IBMPlexSans-SemiBold.ttf"),
    include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf"),
    include_bytes!("../assets/fonts/ShareTechMono-Regular.ttf"),
];

/// The amber primary color.
pub const AMBER: Color = color!(0xe8913a);
/// The background of the panels and the bars.
pub const CHROME: Color = color!(0x191512);
/// The lines between the panels.
pub const DIVIDER: Color = color!(0x2f2822);
/// Text with less weight: labels and hints.
pub const MUTED: Color = color!(0xa89a8c);
/// The light table behind the film strips.
pub const LIGHT_TABLE: Color = color!(0xece5d8);
/// The text on the light table.
pub const LIGHT_TABLE_TEXT: Color = color!(0x4a3f35);
/// The film base (the rebate) of a strip.
pub const FILM_BASE: Color = color!(0x3a2414);
/// The sprocket holes: the light table shows through them.
pub const SPROCKET_HOLE: Color = color!(0xefe7da);
/// The edge print on the rebate.
pub const EDGE_PRINT: Color = color!(0xf0a15a);
/// The neutral grey around a large image.
pub const NEUTRAL_SURROUND: Color = color!(0x2b2b2b);
/// The metal of the easel blades.
pub const EASEL_BLADE: Color = color!(0xc9c5be);

/// The dark amber theme of the app.
pub fn amber() -> Theme {
    Theme::custom(
        "Inverso",
        Palette {
            background: color!(0x1e1a17),
            text: color!(0xede6df),
            primary: AMBER,
            // Yellow, so that warnings look different from the amber primary.
            warning: color!(0xe3b341),
            ..Palette::DARK
        },
    )
}

/// A text widget that shows `icon` from the icon font.
pub fn icon<'a>(icon: Icon) -> Text<'a> {
    text(icon.unicode().to_string()).font(ICON_FONT)
}

/// A button with an icon and a label. It sends `message` on a press, or is
/// off if `message` is `None`.
pub fn icon_button<'a, M: Clone + 'a>(
    glyph: Icon,
    label: &'a str,
    message: Option<M>,
) -> Element<'a, M> {
    button(
        iced::widget::row![icon(glyph), text(label)]
            .spacing(6)
            .align_y(iced::Center),
    )
    .on_press_maybe(message)
    .into()
}

/// A small upper-case section label of a side panel.
pub fn section_label(label: &str) -> Text<'_> {
    text(label.to_uppercase())
        .size(11)
        .font(SANS_SEMIBOLD)
        .color(MUTED)
}

/// A large number in the readout font, in the amber color.
pub fn readout<'a>(value: impl text::IntoFragment<'a>, size: f32) -> Text<'a> {
    text(value).font(READOUT).size(size).color(AMBER)
}

/// The panels and bars around the content.
pub fn chrome(_theme: &Theme) -> container::Style {
    solid(CHROME)
}

/// The light table behind the film strips.
pub fn light_table(_theme: &Theme) -> container::Style {
    solid(LIGHT_TABLE).color(LIGHT_TABLE_TEXT)
}

/// The film base of a strip.
pub fn film_strip(_theme: &Theme) -> container::Style {
    solid(FILM_BASE).border(Border::default().rounded(3))
}

/// The neutral grey around a large image.
pub fn neutral_surround(_theme: &Theme) -> container::Style {
    solid(NEUTRAL_SURROUND)
}

/// A thin divider line, as the background of a 1 px container.
pub fn divider(_theme: &Theme) -> container::Style {
    solid(DIVIDER)
}

/// A drop-down menu over the content.
pub fn menu(_theme: &Theme) -> container::Style {
    solid(CHROME)
        .border(Border::default().color(DIVIDER).width(1).rounded(8))
        .shadow(Shadow {
            color: Color::BLACK.scale_alpha(0.5),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        })
}

/// The outline of a selected frame.
pub fn selected_frame(_theme: &Theme) -> container::Style {
    container::Style::default().border(Border::default().color(AMBER).width(3))
}

/// The selected segment of a segmented control.
pub fn segment_on(theme: &Theme, status: button::Status) -> button::Style {
    button::primary(theme, status)
}

/// A segment of a segmented control that is not selected.
pub fn segment_off(theme: &Theme, status: button::Status) -> button::Style {
    button::text(theme, status)
}

fn solid(background: Color) -> container::Style {
    container::Style::default().background(Background::Color(background))
}
