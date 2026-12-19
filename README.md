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

## Command-line usage

`inverso-cli convert` converts a full roll to 16-bit TIFF files (sRGB) without the GUI. Today it supports C-41 only.

```sh
# All supported files of a folder, sorted by name:
inverso-cli convert ./roll --type c41 --out ./positives

# With a flat-field photo, a film base area, and a manual crop for all frames.
# Rectangles are x,y,w,h in normalized coordinates (0.0–1.0) of the scan.
inverso-cli convert ./roll --type c41 --out ./positives \
    --flat-field ./flat.raf --base-rect 0.01,0.02,0.03,0.2 \
    --crop 0.05,0.08,0.9,0.84 --rotate -0.4 --save-project ./roll/roll.inverso.toml

# Convert a saved project again. Roll options given here replace the
# project values (and start a new analysis).
inverso-cli convert --project ./roll/roll.inverso.toml --out ./positives
```

| Option | Meaning |
|---|---|
| `--jobs <n>` | Number of worker threads (default: all cores) |
| `-v`, `-vv` / `-q`, `-qq` | More or fewer log messages. `RUST_LOG` overrides them. |

The output folder must not be a folder with input scans. Press Ctrl-C one time to stop after the frames in work, two times to quit at once.

Exit codes: `0` all frames converted, `1` some frames failed or were cancelled (the command lists them), `2` invalid arguments or a fatal error.

## Platforms

- Linux (x86_64, glibc 2.35 or later): AppImage
- Windows 10 22H2 or Windows 11 (x86_64): MSI installer. See [Install on Windows](#install-on-windows).
- macOS 13 or later (x86_64 and Apple Silicon): DMG with one universal app. See [Install on macOS](#install-on-macos).

### Install on Windows

The MSI installs Inverso for your user only, with no admin rights. The MSI is not signed, so Windows SmartScreen can block it the first time you open it.

1. Open the MSI.
2. If SmartScreen shows "Windows protected your PC", click **More info**, then **Run anyway**.
3. Read the license and click **Install**.

### Install on macOS

The app has an ad-hoc signature only. It is not signed with an Apple Developer ID and it is not notarized, so macOS blocks it the first time you open it.

1. Open the DMG and drag `Inverso` to `Applications`.
2. In `Applications`, right-click (or Control-click) `Inverso` and choose **Open**. Then click **Open** in the dialog. You do this only once.
3. If macOS shows only **Move to Trash** or **Done** (macOS 15 and later), open **System Settings → Privacy & Security**. Scroll down to "Inverso was blocked" and click **Open Anyway**. Then open the app again and confirm.

You can also remove the quarantine flag in Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Inverso.app
```

Inverso shows in **Open With** for `.toml` files. On macOS this starts the app but does not open the project yet: open projects from inside the app.

## Technology

Inverso is written in Rust. The UI uses [iced](https://iced.rs). The processing engine is separate from the UI, so you can test it and use it without a window.

## License

Inverso is free software under the [GNU General Public License v3.0](LICENSE).

The JPEG export uses the [`jpeg-encoder`](https://crates.io/crates/jpeg-encoder) crate. This software is based in part on the work of the Independent JPEG Group.
