<p align="center">
  <img src="icon/io.github.MedaiP90.Inverso.svg" alt="Inverso icon" width="128" height="128">
</p>

# Inverso

[![CI](https://github.com/MedaiP90/Inverso/actions/workflows/ci.yml/badge.svg)](https://github.com/MedaiP90/Inverso/actions/workflows/ci.yml)

Inverso converts film negatives to positives. You scan the film with a DSLR or mirrorless camera. Then Inverso processes the full roll automatically.

> **Status:** early development. The app is not ready for use yet. See the [development plan](docs/inverso-development-plan.md).

## What Inverso does

You add all the scans of one film roll. For each frame, the app does these steps:

1. It straightens the frame.
2. It crops the film borders.
3. It converts the negative to a positive.
4. It removes dust spots and scratches.
5. It sets the correct orientation of the photo.

The app uses data from the full roll to get consistent results. All frames of a roll have the same setup, so the app compares each frame with the median of the roll. If a frame is very different, the app marks it with a "Check" badge. You review only these frames.

You see a preview of each step. You can make small corrections where necessary:

- Crop and rotation
- Film base color
- Per-channel levels
- Tone curve
- Dust mask
- Exposure, temperature, and tint

The app never changes your original files. It keeps all settings in a sidecar project file.

## Supported film and files

| Area | Support |
|---|---|
| Film types | C-41 color negative, black-and-white negative, E-6 slide |
| Film formats | 35mm, 120 (6x4.5, 6x6, 6x7, 6x9) |
| Input files | RAW, DNG, TIFF, JPEG |
| Output files | TIFF 8/16-bit, PNG 8/16-bit, JPEG |
| Color spaces | sRGB, Display P3, Adobe RGB, ProPhoto |

## Analog metadata

You enter the data of the roll one time: camera, lens, film stock, ISO, lab, and author. The app writes this data into each exported file as EXIF and XMP. Catalog software (for example Lightroom, digiKam, and darktable) then shows the analog camera, not the scanning camera.

## Other features

- **GPU processing** (optional): Off / Auto / On. The CPU pipeline is always available as a fallback.
- **Batch export** with file name templates and export presets.
- **Command-line interface** (`inverso-cli`) for batch processing without the GUI.
- **Undo / redo** for all changes.

## Platforms

- Linux (x86_64, glibc 2.35 or later): AppImage
- Windows 10 22H2 or Windows 11 (x86_64): MSI installer
- macOS 13 or later (x86_64 and Apple Silicon): DMG

## Technology

Inverso is written in Rust. The UI uses [iced](https://iced.rs). The processing engine is separate from the UI, so you can test it and use it without a window.

## License

Inverso is free software under the [GNU General Public License v3.0](LICENSE).
