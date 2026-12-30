//! Colors, fonts, and icons of the app. The look comes from analog
//! photography: an amber primary like the orange base of color negative
//! film, film strips on a light table, and an enlarger easel.
//!
//! The app is dark only. The backgrounds have only a small warm tint, and a
//! large image always has a neutral grey surround, because a colored
//! surround changes how the user sees the colors of a photo.

use std::sync::LazyLock;

use iced::font::Weight;
use iced::theme::Palette;
use iced::widget::{
    Text, button, center, column, container, mouse_area, opaque, row, slider, space, stack, text,
    tooltip,
};
use iced::{Background, Border, Color, Element, Fill, Font, Shadow, Theme, Vector, color};
pub use lucide_icons::{Icon, LUCIDE_FONT_BYTES as ICON_FONT_BYTES};

use crate::widgets::sprocket_band;

/// The app icon (PNG): the window icon and the logo of the start screen.
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../../icon/io.github.MedaiP90.Inverso.png");

/// The app icon, decoded one time. `None` if it cannot be decoded: the
/// screen then shows no logo.
pub fn app_icon() -> Option<iced::widget::image::Handle> {
    static ICON: LazyLock<Option<iced::widget::image::Handle>> = LazyLock::new(|| {
        let decoded = image::load_from_memory_with_format(APP_ICON_PNG, image::ImageFormat::Png)
            .map_err(|error| tracing::warn!("cannot decode the app icon: {error}"))
            .ok()?
            .into_rgba8();
        let (width, height) = decoded.dimensions();
        Some(iced::widget::image::Handle::from_rgba(
            width,
            height,
            decoded.into_raw(),
        ))
    });
    ICON.clone()
}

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
/// Paper of the field note on the light table, warmer than the table.
pub const NOTE_PAPER: Color = color!(0xfaf3df);
/// A mark on the field note: the amber is too light on its paper.
pub const NOTE_MARK: Color = color!(0xa8560c);
/// The film base (the rebate) of a strip.
pub const FILM_BASE: Color = color!(0x3a2414);
/// The sprocket holes: the light table shows through them.
pub const SPROCKET_HOLE: Color = color!(0xefe7da);
/// The band of a B&W film canister: neutral silver, not a color.
pub const BW_CANISTER: Color = color!(0xd6d2ca);
/// The band of a slide film canister: a muted blue, so it does not look
/// like the amber of color negative film.
pub const E6_CANISTER: Color = color!(0x5f8cb4);
/// The shell of a memory card: a cool slate, so it does not look like a
/// film canister.
pub const SD_CARD: Color = color!(0x46525c);
/// A plain block in place of a picture that loads.
pub const SKELETON: Color = color!(0x3b322a);
/// A plain block in place of text that loads, on the paper of a card.
pub const SKELETON_ON_PAPER: Color = color!(0xd9cebd);
/// The edge print on the rebate.
pub const EDGE_PRINT: Color = color!(0xf0a15a);
/// The dark table under the paper prints: neutral, because it is near photos.
pub const PRINT_TABLE: Color = color!(0x232323);
/// The white border of a paper print.
pub const PHOTO_PAPER: Color = color!(0xf1f0ed);
/// Text on the paper of a print.
pub const PAPER_TEXT: Color = color!(0x6b6b6b);
/// The neutral grey around a large image.
pub const NEUTRAL_SURROUND: Color = color!(0x2b2b2b);
/// The metal of the easel blades.
pub const EASEL_BLADE: Color = color!(0xc9c5be);
/// The dust spots that the app repairs, on the dust mask overlay. The
/// mask is a tool that the user turns on, so it can be a strong color.
pub const DUST_REPAIRED: Color = Color::from_rgba(1.0, 0.23, 0.19, 0.5);
/// The spots and strokes that the user marked for repair.
pub const DUST_ADDED: Color = Color::from_rgba(1.0, 0.8, 0.0, 0.55);
/// The outline of a detection area on the dust mask overlay.
pub const DETECTION_AREA: Color = LIGHT_TABLE;
/// The fill of an exclude area: darker, because the detection does not
/// work there.
pub const EXCLUDED_AREA: Color = Color::from_rgba(0.04, 0.03, 0.03, 0.35);
/// The dark layer between a dialog and the screen behind it.
pub const SCRIM: Color = Color::from_rgba(0.04, 0.03, 0.03, 0.72);

/// Height of the top bar of a screen.
pub const TOP_BAR_HEIGHT: f32 = 52.0;
/// Width of a drop-down menu.
const MENU_WIDTH: f32 = 220.0;
/// Height of the sprocket band on top of a dialog.
const DIALOG_SPROCKETS: f32 = 14.0;
/// Width of the label in a [`setting_row`].
const SETTING_LABEL_WIDTH: f32 = 150.0;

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

/// A button with an icon and a label that fills the width of its row, for
/// a side panel. It sends `message` on a press, or is off if `message` is
/// `None`.
pub fn wide_icon_button<'a, M: Clone + 'a>(
    glyph: Icon,
    label: &'a str,
    message: Option<M>,
) -> Element<'a, M> {
    button(
        container(
            iced::widget::row![icon(glyph), text(label)]
                .spacing(6)
                .align_y(iced::Center),
        )
        .center_x(Fill),
    )
    .width(Fill)
    .on_press_maybe(message)
    .into()
}

/// A primary button with only an icon and `tip` as tooltip. It fills the
/// width of its row. It sends `message` on a press, or is off if `message`
/// is `None`.
pub fn tool_button<'a, M: Clone + 'a>(
    glyph: Icon,
    tip: &'a str,
    message: Option<M>,
) -> Element<'a, M> {
    let button = button(icon(glyph).center().width(Fill))
        .width(Fill)
        .style(button::primary)
        .on_press_maybe(message);
    with_tip(button, tip)
}

/// The top bar of a screen: a fixed height, with `content` centered on the
/// vertical axis.
pub fn top_bar<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    container(content)
        .padding([0, 16])
        .height(TOP_BAR_HEIGHT)
        .center_y(TOP_BAR_HEIGHT)
        .width(Fill)
        .style(chrome)
        .into()
}

/// A primary button with only an icon and `tip` as tooltip, at its own
/// width. It sends `message` on a press, or is off if `message` is `None`.
pub fn icon_only_button<'a, M: Clone + 'a>(
    glyph: Icon,
    tip: impl text::IntoFragment<'a>,
    message: impl Into<Option<M>>,
) -> Element<'a, M> {
    let button = button(icon(glyph))
        .style(button::primary)
        .on_press_maybe(message.into());
    with_tip(button, tip)
}

/// A small primary button with only an icon and `tip` as tooltip, for the
/// title row of a section or of a value. It sends `message` on a press, or is
/// off if `message` is `None`.
pub fn small_icon_button<'a, M: Clone + 'a>(
    glyph: Icon,
    tip: &'a str,
    message: Option<M>,
) -> Element<'a, M> {
    let button = button(icon(glyph).size(12))
        .padding([4, 6])
        .style(button::primary)
        .on_press_maybe(message);
    with_tip(button, tip)
}

/// The title of a section, with `tools` at the right.
pub fn section_header<'a, M: 'a>(
    title: &'static str,
    tools: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    row![section_label(title), space::horizontal(), tools.into()]
        .align_y(iced::Center)
        .into()
}

/// `content` with `tip` as tooltip.
pub fn with_tip<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    tip: impl text::IntoFragment<'a>,
) -> Element<'a, M> {
    let tip = container(text(tip).size(12))
        .padding(8)
        .style(container::rounded_box);
    tooltip(content, tip, tooltip::Position::Bottom).into()
}

/// The primary button that opens and closes a drop-down menu.
pub fn menu_button<'a, M: Clone + 'a>(toggle: M) -> Element<'a, M> {
    button(icon(Icon::Menu))
        .style(button::primary)
        .on_press(toggle)
        .into()
}

/// A drop-down menu of `items`.
pub fn menu<'a, M: 'a>(items: impl IntoIterator<Item = Element<'a, M>>) -> Element<'a, M> {
    container(column(items).spacing(2))
        .padding(6)
        .width(MENU_WIDTH)
        .style(menu_style)
        .into()
}

/// One entry of a drop-down menu, off if `message` is `None`.
pub fn menu_item<'a, M: Clone + 'a>(
    glyph: Icon,
    label: &'a str,
    message: Option<M>,
) -> Element<'a, M> {
    button(
        row![icon(glyph), text(label)]
            .spacing(10)
            .align_y(iced::Center),
    )
    .width(Fill)
    .padding([8, 10])
    .style(button::text)
    .on_press_maybe(message)
    .into()
}

/// Shows `menu` under the top bar of `screen`, at the right edge. A click
/// outside the menu sends `close`.
pub fn with_menu<'a, M: Clone + 'a>(
    screen: impl Into<Element<'a, M>>,
    menu: Element<'a, M>,
    close: M,
) -> Element<'a, M> {
    let outside = mouse_area(container(space()).width(Fill).height(Fill)).on_press(close);
    let menu = container(menu)
        .padding([TOP_BAR_HEIGHT, 12.0])
        .align_right(Fill);
    stack![screen.into(), outside, menu].into()
}

/// Shows `dialog` in the center, over a dark layer on `screen`. The screen
/// gets no input. A click outside the dialog sends `close`, or does nothing
/// if `close` is `None`.
pub fn modal<'a, M: Clone + 'a>(
    screen: Element<'a, M>,
    dialog: Element<'a, M>,
    close: Option<M>,
) -> Element<'a, M> {
    let mut scrim = mouse_area(
        container(space())
            .width(Fill)
            .height(Fill)
            .style(|_theme| solid(SCRIM)),
    );
    if let Some(close) = close {
        scrim = scrim.on_press(close);
    }
    stack![screen, opaque(scrim), center(opaque(dialog)).padding(24)].into()
}

/// Covers `content` with a dark layer that blocks its controls, with
/// `reason` and a button that sends `unlock`. The content shows through
/// the layer, so the user still sees the values.
pub fn locked<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    reason: &'a str,
    unlock_label: &'a str,
    unlock: M,
) -> Element<'a, M> {
    let notice = column![
        text(reason).size(12).center(),
        button(text(unlock_label).size(12)).on_press(unlock),
    ]
    .spacing(8)
    .align_x(iced::Center);
    let cover = container(notice)
        .center(Fill)
        .padding(8)
        .style(|_theme| solid(SCRIM).border(Border::default().rounded(4)));
    stack![content.into(), opaque(cover)].into()
}

/// The frame of a dialog: a film strip on top, `glyph` and `title`, the
/// `body`, a line, and the `footer`. The footer buttons close the dialog.
pub fn dialog<'a, M: Clone + 'a>(
    glyph: Icon,
    title: &'a str,
    width: f32,
    body: impl Into<Element<'a, M>>,
    footer: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let title = row![
        icon(glyph).color(AMBER),
        text(title).size(20).font(SANS_SEMIBOLD),
    ]
    .spacing(10)
    .align_y(iced::Center);
    let content = column![
        container(sprocket_band(DIALOG_SPROCKETS, SPROCKET_HOLE))
            .padding([0, 12])
            .style(film_strip),
        container(title).padding([16, 24]),
        container(body).padding([0, 24]),
        rule(),
        container(footer).padding([14, 24]),
    ]
    .spacing(6);
    container(content)
        .width(width)
        .style(menu_style)
        .clip(true)
        .into()
}

/// A 1 px horizontal line between the sections of a side panel.
pub fn rule<'a, M: 'a>() -> Element<'a, M> {
    container(space())
        .width(Fill)
        .height(1)
        .style(divider)
        .into()
}

/// A small upper-case section label of a side panel.
pub fn section_label(label: &str) -> Text<'_> {
    text(label.to_uppercase())
        .size(11)
        .font(SANS_SEMIBOLD)
        .color(MUTED)
}

/// A setting of a form, with its label on the left.
pub fn setting_row<'a, M: 'a>(label: &'a str, input: impl Into<Element<'a, M>>) -> Element<'a, M> {
    row![
        text(label).size(14).width(SETTING_LABEL_WIDTH),
        input.into()
    ]
    .spacing(8)
    .align_y(iced::Center)
    .into()
}

/// A label with its value at the right, above a slider.
pub fn value_row<'a, M: 'a>(label: &'a str, value: String) -> Element<'a, M> {
    row![
        text(label).size(12),
        space::horizontal(),
        text(value).font(MONO).size(12),
    ]
    .into()
}

/// The style of a slider that the user cannot move.
pub fn disabled_slider(theme: &Theme, _status: slider::Status) -> slider::Style {
    let mut style = slider::default(theme, slider::Status::Active);
    let (_, empty_rail) = style.rail.backgrounds;
    style.rail.backgrounds.0 = empty_rail;
    style.handle.background = empty_rail;
    style
}

/// A large number in the readout font, in the amber color.
pub fn readout<'a>(value: impl text::IntoFragment<'a>, size: f32) -> Text<'a> {
    text(value).font(READOUT).size(size).color(AMBER)
}

/// The panels and bars around the content.
pub fn chrome(_theme: &Theme) -> container::Style {
    solid(CHROME)
}

/// The light table behind the film strips, lit from `light` 0.0 (off,
/// black) to 1.0 (full light).
pub fn light_table(light: f32) -> impl Fn(&Theme) -> container::Style {
    move |_theme| solid(lit(LIGHT_TABLE, light)).color(LIGHT_TABLE_TEXT)
}

/// `color` under a light of `light` 0.0 (black) to 1.0 (the color itself).
pub fn lit(color: Color, light: f32) -> Color {
    let light = light.clamp(0.0, 1.0);
    Color::from_rgba(color.r * light, color.g * light, color.b * light, color.a)
}

/// The film base of a strip.
pub fn film_strip(_theme: &Theme) -> container::Style {
    solid(FILM_BASE).border(Border::default().rounded(3))
}

/// The dark table under the paper prints.
pub fn print_table(_theme: &Theme) -> container::Style {
    solid(PRINT_TABLE)
}

/// The paper of a print, with its shadow on the table.
pub fn photo_paper(_theme: &Theme) -> container::Style {
    solid(PHOTO_PAPER).shadow(Shadow {
        color: Color::BLACK.scale_alpha(0.6),
        offset: Vector::new(0.0, 4.0),
        blur_radius: 12.0,
    })
}

/// The neutral grey around a large image.
pub fn neutral_surround(_theme: &Theme) -> container::Style {
    solid(NEUTRAL_SURROUND)
}

/// A thin divider line, as the background of a 1 px container.
pub fn divider(_theme: &Theme) -> container::Style {
    solid(DIVIDER)
}

/// A drop-down menu or a dialog over the content.
pub fn menu_style(_theme: &Theme) -> container::Style {
    solid(CHROME)
        .border(Border::default().color(DIVIDER).width(1).rounded(8))
        .shadow(Shadow {
            color: Color::BLACK.scale_alpha(0.5),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 18.0,
        })
}

/// A color sample, such as the film base, with a thin outline.
pub fn swatch(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_theme| solid(color).border(Border::default().color(DIVIDER).width(1).rounded(3))
}

/// A field note on the light table: a sheet of paper with dark ink.
pub fn field_note(_theme: &Theme) -> container::Style {
    solid(NOTE_PAPER)
        .color(LIGHT_TABLE_TEXT)
        .border(Border::default().rounded(2))
        .shadow(Shadow {
            color: Color::BLACK.scale_alpha(0.25),
            offset: Vector::new(0.0, 3.0),
            blur_radius: 8.0,
        })
}

/// A chip on a field note, such as one manual edit of a frame.
pub fn note_chip(_theme: &Theme) -> container::Style {
    container::Style::default().border(
        Border::default()
            .color(LIGHT_TABLE_TEXT.scale_alpha(0.4))
            .width(1)
            .rounded(10),
    )
}

/// A small dark label over an image, such as the zoom level.
pub fn badge(_theme: &Theme) -> container::Style {
    solid(SCRIM).border(Border::default().rounded(4))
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

/// One button of a segmented control: amber when `selected`. It is off if
/// `message` is `None`.
pub fn segment<'a, M: Clone + 'a>(
    label: impl text::IntoFragment<'a>,
    selected: bool,
    message: impl Into<Option<M>>,
) -> Element<'a, M> {
    let style = if selected { segment_on } else { segment_off };
    button(text(label).center())
        .width(Fill)
        .style(style)
        .on_press_maybe(message.into())
        .into()
}

fn solid(background: Color) -> container::Style {
    container::Style::default().background(Background::Color(background))
}
