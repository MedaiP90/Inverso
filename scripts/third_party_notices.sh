#!/bin/sh
# Makes THIRD-PARTY-NOTICES.txt: the licenses of the crates in the binaries
# (with cargo-about), then the licenses of the fonts in the app.
# Run it after each change of Cargo.lock. Extra arguments go to cargo-about.
# Needs: cargo install cargo-about --version 0.9.3 --locked --features cli
set -eu
cd "$(dirname "$0")/.."

out=THIRD-PARTY-NOTICES.txt
rule=--------------------------------------------------------------------------------

cargo about generate --workspace --locked --fail "$@" \
    -o "$out" packaging/third-party-notices.hbs

font() {
    printf '\n%s\n%s\n\n' "$rule" "$1" >> "$out"
    cat "$2" >> "$out"
}
font "Fonts IBM Plex Sans and IBM Plex Mono" crates/app/assets/fonts/OFL-IBMPlex.txt
font "Font Share Tech Mono" crates/app/assets/fonts/OFL-ShareTechMono.txt
