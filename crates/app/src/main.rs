//! Desktop application of Inverso, made with iced.
//!
//! Renderer fallback: iced uses `wgpu` and falls back to `tiny-skia` if `wgpu`
//! fails. To force the software renderer, set `ICED_BACKEND=tiny-skia`.

// No console window behind the app in Windows release builds. Debug builds keep it for the logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use inverso_app::app::{DEFAULT_WINDOW_SIZE, State};
use inverso_app::theme::{APP_ICON_PNG, ICON_FONT_BYTES, SANS, TEXT_FONT_BYTES};

fn main() -> iced::Result {
    tracing_subscriber::fmt::init();
    let initial_file = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let (settings, settings_path) = State::load_settings();
    let window_size = settings
        .window_size
        .map_or(DEFAULT_WINDOW_SIZE, iced::Size::from);
    iced::application(
        move || {
            State::boot(
                settings.clone(),
                settings_path.clone(),
                initial_file.clone(),
            )
        },
        State::update,
        State::view,
    )
    .title("Inverso")
    // `window` replaces all window settings, so it comes before the other window calls.
    .window(window_settings())
    .window_size(window_size)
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

/// Application id of the desktop entry: on Wayland the dock finds the name
/// and the icon of the window from the desktop file with this name.
#[cfg(target_os = "linux")]
const APP_ID: &str = "io.github.MedaiP90.Inverso";

/// Window settings that identify the app to the desktop: the application id
/// and the window icon (X11 shows it when no desktop entry is installed).
fn window_settings() -> iced::window::Settings {
    iced::window::Settings {
        icon: window_icon(),
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: APP_ID.to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Decodes the embedded app icon. A bad icon only loses the window icon.
fn window_icon() -> Option<iced::window::Icon> {
    let decoded = image::load_from_memory_with_format(APP_ICON_PNG, image::ImageFormat::Png)
        .map_err(|error| tracing::warn!("cannot decode the window icon: {error}"))
        .ok()?
        .into_rgba8();
    let (width, height) = decoded.dimensions();
    iced::window::icon::from_rgba(decoded.into_raw(), width, height)
        .map_err(|error| tracing::warn!("cannot make the window icon: {error}"))
        .ok()
}
