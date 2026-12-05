//! Command-line interface for batch conversion of film rolls without a GUI.

fn main() {
    tracing_subscriber::fmt::init();
    println!("inverso-cli {}", env!("CARGO_PKG_VERSION"));
}
