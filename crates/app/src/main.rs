//! Desktop application of Inverso, made with iced.
//!
//! Renderer fallback: iced uses `wgpu` and falls back to `tiny-skia` if `wgpu`
//! fails. To force the software renderer, set `ICED_BACKEND=tiny-skia`.

use inverso_app::app::State;

fn main() -> iced::Result {
    tracing_subscriber::fmt::init();
    let initial_file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    iced::application(
        move || State::boot(initial_file.clone()),
        State::update,
        State::view,
    )
    .title("Inverso")
    .subscription(State::subscription)
    .theme(State::theme)
    .run()
}
