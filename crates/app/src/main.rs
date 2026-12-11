//! Desktop application of Inverso, made with iced.
//!
//! Renderer fallback: iced uses `wgpu` and falls back to `tiny-skia` if `wgpu`
//! fails. To force the software renderer, set `ICED_BACKEND=tiny-skia`.

use inverso_app::app::State;
use inverso_app::theme::{ICON_FONT_BYTES, SANS, TEXT_FONT_BYTES};

fn main() -> iced::Result {
    tracing_subscriber::fmt::init();
    let initial_file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    iced::application(
        move || State::boot(initial_file.clone()),
        State::update,
        State::view,
    )
    .title("Inverso")
    // The app asks about unsaved changes before it closes.
    .exit_on_close_request(false)
    .font(ICON_FONT_BYTES)
    .font(TEXT_FONT_BYTES[0])
    .font(TEXT_FONT_BYTES[1])
    .font(TEXT_FONT_BYTES[2])
    .font(TEXT_FONT_BYTES[3])
    .default_font(SANS)
    .subscription(State::subscription)
    .theme(State::theme)
    .run()
}
