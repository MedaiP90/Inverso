# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0-alpha.2] - 2026-12-11

Frame editing starts: per-frame settings with undo and redo, and crop and
rotation edits on the negative. The app has a new dark look inspired by
analog photography.

### Added

- Per-frame settings that replace the roll values, with undo and redo
  (Ctrl/Cmd+Z, Ctrl/Cmd+Shift+Z, Ctrl/Cmd+Y; one step for each drag), and
  copy, paste, reset to automatic, and apply to roll.
- Crop and rotation edit on the negative in the frame view: the crop stays
  inside the scan, aspect lock (Shift inverts it), Alt resizes from the
  center, rotation of up to ±10°, and rotation and margin fields. A frame
  to check can be accepted.
- Roll grid as film strips of six frames on a light table, with sprocket
  holes, edge print, badges on the thumbnails, a side panel with the
  focused frame, and a status bar. The light table switches on with a fade
  when the grid opens.
- Frame view as an enlarger easel: easel blades around the crop, a
  film-strip navigator with the roll thumbnails, a frame counter with
  previous and next, a Negative / Print switch, and a menu with the
  settings actions.
- Welcome screen with the recent rolls as film canisters.
- Top bar menus with the settings actions; the roll grid menu also holds
  the "Show only frames to check" filter and the app settings.
- App setting "Show the frames to check first in the roll grid".
- Bundled fonts: IBM Plex Sans, IBM Plex Mono, and Share Tech Mono (SIL
  OFL 1.1), and Lucide icons on the buttons.

### Changed

- The app is dark only. It no longer follows the light or dark mode of the
  system.
- The app settings open in a dialog over the current screen.
- The roll grid keeps the roll order by default; the "Check" badge marks
  the frames to check.
- The project file format is version 3. Inverso opens files of older
  versions; earlier versions of Inverso cannot open version 3 files.
- `inverso-cli convert --crop` clears the crop offset of the roll.

### Known limitations

- File drag and drop does not work on native Wayland.
- Only C-41 color negatives in 35 mm format.
- Color, exposure, and tone edits, and export from the app, come in later
  versions.

## [0.1.0-alpha.1] - 2026-12-11

First public pre-release. Inverso converts scanned C-41 color negatives
(35 mm) into positive images. The app can make, analyze, review, save, and
open a roll. Editing of frames and export from the app come in later
versions; use `inverso-cli convert` to export TIFF files.

Packages are not signed. On macOS they are ad-hoc signed only.

### Added

#### Foundation (M0)

- Cargo workspace with the crates `core`, `io`, `detect`, `project`,
  `engine`, `cli`, and `app`, with CI (format, lint, test, license check).
- Release workflow that builds unsigned packages for Linux, Windows, and
  macOS from a `v*` tag.
- Shared linear RGB image type.
- Test dataset of downscaled scan proxies (4 rolls) and the developer tools
  `annotate` (reference crops), `make-proxies`, and `metrics`.

#### C-41 conversion (M1)

- Decode of camera RAW (including Fujifilm RAF), DNG, TIFF, and JPEG files
  into linear camera RGB, with input ICC profiles and a fixed daylight
  white balance.
- Flat-field correction from a photo of the light source.
- Film base estimate, density conversion, and roll end points.
- Filmic tone curve with control points, and output color conversion.
- 16-bit TIFF export with an embedded ICC profile.
- Roll analysis, render, and export in the `engine` crate.
- Project file `roll.inverso.toml` with paths relative to the project file.
- `inverso-cli convert` for full rolls, from scan files or from a project.

#### Frame detection (M2)

- Automatic detection of the frame rotation and crop on each scan: film
  rebate, holder, and backlight masks, scan lines, and a constrained line
  fit (rectangle rule, angle gate).
- Holder-limited sides, aspect ratio check, and a confidence score with
  flags for frames that need a check.
- Roll consensus and a second detection pass.
- `inverso-cli detect` with debug images.
- Detection in the analysis, render, and export.
- Scan exposure normalization from EXIF data before the roll analysis.

#### Basic app (M3)

- Screens: welcome, roll settings, analysis, roll grid, frame view, and
  settings. Settings are stored in the config folder of the system.
- Theme that follows the light or dark mode of the system.
- Roll import from folders, files, or drag and drop, with a check of the
  file content.
- Roll analysis with progress and cancel.
- Roll grid with thumbnails, "Check" badges, frame errors, and
  multi-selection with the mouse and the keyboard.
- Single-frame view with zoom, pan, previous/next, and a before/after
  (negative) toggle.
- Project save and open: auto-save after the analysis and after each change
  (can be turned off in the settings), Save button and Ctrl/Cmd+S, "Open
  project…", drop of a `roll.inverso.toml` on the window, and a list of the
  10 recent projects. A missing scan file shows as an error on its frame.
- "Changes not saved" dialog (Save, Don't save, Cancel) before the app
  closes the roll or the window with unsaved changes.

### Known limitations

- File drag and drop does not work on native Wayland.
- Only C-41 color negatives in 35 mm format.

[Unreleased]: https://github.com/MedaiP90/Inverso/compare/v0.1.0-alpha.2...HEAD
[0.1.0-alpha.2]: https://github.com/MedaiP90/Inverso/compare/v0.1.0-alpha.1...v0.1.0-alpha.2
[0.1.0-alpha.1]: https://github.com/MedaiP90/Inverso/releases/tag/v0.1.0-alpha.1
