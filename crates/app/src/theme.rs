//! Colors of the app: amber, like the orange base of color negative film.
//!
//! The backgrounds have only a small warm tint, because a strongly colored
//! surround changes how the user sees the colors of a photo.

use iced::theme::{Mode, Palette};
use iced::{Theme, color};

/// The amber theme for the light or dark system mode.
pub fn amber(mode: Mode) -> Theme {
    match mode {
        Mode::Dark => Theme::custom(
            "Inverso Dark",
            Palette {
                background: color!(0x1e1a17),
                text: color!(0xede6df),
                primary: color!(0xe8913a),
                // Yellow, so that warnings look different from the amber primary.
                warning: color!(0xe3b341),
                ..Palette::DARK
            },
        ),
        Mode::Light | Mode::None => Theme::custom(
            "Inverso Light",
            Palette {
                background: color!(0xf7f2ec),
                text: color!(0x2a221c),
                primary: color!(0xb8621b),
                warning: color!(0x9a7400),
                ..Palette::LIGHT
            },
        ),
    }
}
