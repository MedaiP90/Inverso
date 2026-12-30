# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [1.2.0] - 2026-12-30

Digital prints: a second work area that simulates a film and a paper for the
photos of your digital camera. The app also shows changes faster and opens
faster.

### Added

- "Print digital photos…" on the start screen: import RAW, DNG, TIFF, JPEG, or
  PNG files, and select one of 22 films and 9 papers. The app recommends a
  paper for each film.
- Exposure, white balance, print exposure, color filters, crop, rotation,
  grain, and halation, for all photos of a session or for one photo.
- Export of the prints as TIFF, PNG, or JPEG in sRGB, Display P3, or Adobe RGB,
  with the camera data of the photo and without its GPS position.
- GPU processing for digital prints. If the GPU cannot print a photo, the CPU
  prints it.
- The command `inverso-cli print` for digital prints without the app.

### Changed

- The summary of an export shows a message if the GPU failed and the CPU did
  the work, also for film rolls.
- The packages contain the film engine, which has the license GPL-3.0-only.
  Thus the full app is under version 3.0 of the GPL only.

### Removed

- macOS packages for Intel Macs. The macOS app and the CLI are now for Apple
  Silicon only.

### Changes after 1.2.0-beta.2

- "Film and paper effects" turns all effects of a digital print on or off, for
  the session or for one photo. Without effects, the export has only the colors
  of the film and the paper.
- "Preview effects" stays on after a zoom, a pan, or a change of the window
  size. The app renders the new visible area automatically.
- After an edit, the thumbnails of a roll or a session change almost at once.
  Before, the app decoded the original files again.
- A digital print on the CPU needs less memory: about 2.4 GB for
  24 megapixels, before 3.2 GB. The full-size view of a digital photo also
  needs less memory.
- The start screen opens at once, also when a recent project is on a slow or
  missing network drive. Each project shows its details when they are ready.
- The export of a roll starts the next frame as soon as one is complete.
- After an error in the frame view, the app now continues with the next change
  that you made.
- On Linux, a new version of the D-Bus library corrects three security
  problems.

## [1.2.0-beta.2] - 2026-12-27

Better GPU processing for digital prints.

### Changed

- The GPU prints a digital photo in short parts, so the window stays usable
  during an export. The Windows driver is also less likely to stop a slow GPU.
- "Cancel" stops the print of the current photo on the GPU. Before, the app
  first completed this photo.
- Digital prints need less GPU memory: about 0.8 GB for 24 megapixels, before
  1.9 GB. Thus the GPU can also print larger photos.
- The grain pattern of a print on the GPU is a little different from
  1.2.0-beta.1.

## [1.2.0-beta.1] - 2026-12-27

Digital prints: a second work area that simulates a film and a paper for the
photos of your digital camera. The work with film rolls does not change.

### Added

- "Print digital photos…" on the start screen. Import RAW, DNG, TIFF, JPEG,
  or PNG files, and select one of 22 films and 9 papers. The app marks the
  recommended paper of each film and suggests film and paper sets.
- Settings for all photos of a session, and changes for each photo: exposure,
  white balance, print exposure, color filters, crop, rotation, and turn. You
  can copy and paste settings, compare a print with the digital photo, and
  undo each change.
- Grain, halation, and the film format of a print. "Preview effects" shows
  them in the visible part of the photo, at each zoom level.
- Export of the prints as TIFF, PNG, or JPEG in sRGB, Display P3, or Adobe
  RGB. The files keep the camera, lens, date, and exposure of the photo, and
  their description names the simulated film and paper. They have no GPS
  position.
- The session file `prints.inverso.toml` in the folder of the photos. The app
  saves it automatically and opens it again like a roll.
- GPU processing for the export and for "Preview effects" of digital prints.
  If a photo is too large for the GPU, the CPU prints it. The grain pattern
  of the GPU is different from the pattern of the CPU.
- The command `inverso-cli print` for digital prints without the app.
  `inverso-cli print --list-films` shows the films and papers.
- The credit for the film and paper data by Andrea Volpato and for the film
  engine by turbasvin: in the "About Inverso" dialog, in the help of
  `inverso-cli print`, and in `README.md`. Each package contains the license
  of the data, `SPEKTRAFILM_LICENSE.txt`.

### Changed

- The summary of an export in the app shows a message if the GPU failed and the
  CPU did the work, also for film rolls.
- The packages contain the film engine, which has the license GPL-3.0-only.
  Thus the full app is under version 3.0 of the GPL only.

### Removed

- macOS packages for Intel Macs. The macOS app and the CLI are now for Apple
  Silicon only.

## [1.1.0] - 2026-12-23

Removal of the color fringes of the scanning lens, a horizontal flip of the
full roll, and better dust and scratch detection.

### Added

- Horizontal flip of the full roll, for film that you scan from the back:
  "Flip all horizontally" in the side panel of the light table.
- Removal of the color fringes of the scanning lens (chromatic aberration and
  purple fringing) on color film, with the CLI option
  `convert --remove-fringes`.
- "Remove color fringes" switch in the side panel of the light table, for
  color film. The app measures the scanning lens when you turn it on for the
  first time. The sliders "Purple fringing" and "Color shift" set the amounts.
- A message in the frame view when a frame has repeated small spots, for
  example fabric or a mesh. Some dust can stay on such a frame.

### Changed

- The dust, hair, and scratch detection uses the real size of the film in the
  scan, not the number of megapixels. It finds more defects on 120 film, but
  it can also mark more fine image detail there. Check the dust mask.
- The dust detection ignores most small spots that repeat at regular
  distances, because they are usually part of the photo.
- The detected defects of an existing project can be different from version
  1.0.0.
- The project file has format version 11. Older versions of Inverso cannot
  open a project that this version saved.

## [1.0.0] - 2026-12-19

First stable release of Inverso.

Inverso converts film negatives to positives. You scan the film with a
digital camera. Then Inverso processes the full roll. For each frame, the
app does these steps:

- It straightens the frame and crops the film borders.
- It converts the negative to a positive.
- It removes dust spots, hairs, and scratches.
- It sets the orientation of the photo.

The app compares each frame with the full roll. If a frame is very
different, the app marks it with a "Check" badge. You review only these
frames. You can correct the crop, the film base color, the levels, the tone
curve, the dust mask, the exposure, and the white balance. You can apply a
correction to one frame or to the full roll. The app never changes your
scans: it keeps all settings in a project file next to the scans.

Inverso supports:

- C-41 color negatives, black-and-white negatives, and E-6 slides.
- 35mm and 120 film (6x4.5, 6x6, 6x7, 6x9).
- RAW, DNG, TIFF, and JPEG scans.
- Export to TIFF and PNG (8 or 16 bits) and JPEG, in sRGB, Display P3,
  Adobe RGB, or ProPhoto.
- Analog metadata (camera, lens, film, ISO, lab, author) in the exported
  files.
- Optional GPU processing, and a command-line tool (`inverso-cli`).

Changes since 0.5.0-beta.1:

### Added

- "About Inverso" dialog (Settings → About): the version, the license, the
  repository link, and the licenses of the third-party software and fonts.
- All packages contain `LICENSE` and `THIRD-PARTY-NOTICES.txt`.
- Linux: the AppImage has the full icon set, the project file type, and
  update information for AppImageUpdate.
- macOS: one universal app for Intel and Apple Silicon. Inverso shows in
  "Open With" for `.toml` files.
- Right click and drag pans the frame view in the dust repair mode.
- The release notes contain the install notes and the checksums of all files.

### Changed

- `README.md`: install steps for each system, a quick start, the file
  locations, the known limitations, and how to report a bug.
- Windows: the MSI installs Inverso for your user only, with no admin
  rights. It shows the license, adds a Start Menu shortcut, and adds
  Inverso to "Open with" for `.toml` project files. A newer test version
  now replaces an older one.

## [0.5.0-beta.1] - 2026-12-19

Optional GPU processing, analog roll metadata in the exported files, and
batch export with presets in TIFF, PNG, and JPEG.

### Added

- Roll metadata: camera, lens, film stock, ISO, lab, author, copyright,
  and capture date, in the new roll dialog and with "Edit metadata" in
  the roll grid. The scanning device is read from the scans. CLI:
  `convert --metadata <file.toml>`.
- Local preset library of cameras, lenses, films, and labs, with
  autocomplete in the metadata form and "Manage presets" in the app
  settings. It starts with 26 common films.
- Exported files carry the roll metadata as EXIF and XMP (AnalogExif
  schema for the film fields), so catalog software shows the analog
  camera.
- Export formats: TIFF 8/16-bit (Deflate, LZW, or no compression), PNG
  8/16-bit, and JPEG (quality 1–100), in sRGB, Display P3, Adobe RGB, or
  ProPhoto RGB (16-bit only), with the ICC profile.
- File name templates (`{roll}`, `{number:03}`, `{film}`, `{iso}`,
  `{camera}`, `{date}`, `{original}`), resize to a long side, and export
  presets: "Archive TIFF", "Hi-res JPEG" (quality 100, full size), "Web
  JPEG", and your own. CLI: `--file-format`, `--bits`, `--color-space`,
  `--quality`, `--template`, `--resize`, `--preset`, `--frames`.
- Export dialog in the roll grid: preset, file settings (only valid
  combinations), file names with a live example, size, output folder,
  and all or selected frames. Progress with cancel, a summary with the
  errors per frame, and "Open output folder". Each roll keeps its last
  export settings.

- GPU processing setting in the app settings: Off / Auto / On (default
  Auto). Auto uses a hardware GPU that passes a self-test, else the CPU;
  On shows an error in the banner if the GPU cannot be used. If a GPU
  step fails, the CPU makes the image and the app shows a message.
- CLI: global `--gpu off|auto|on` option (default `auto`), used by
  `convert` and `defects`.
- The flat field, the crop, and the conversion run on the GPU, and so do
  the filter steps of the defect detection. GPU results match the CPU
  within a small tolerance.
- Frame view on the GPU: the print is converted and drawn on the GPU of
  the window, always at full resolution. A slider change converts only
  on the GPU and does not copy the image back to memory. The CPU backend
  shows the same picture as before.

### Changed

- The frame view keeps the input of the conversion of the frame on
  screen: exposure, white balance, curve, end points, and film base
  changes no longer decode and crop the scan again.
- Roll grid thumbnails render in parallel, on the CPU.
- The project file format is now version 10 (roll metadata and last
  export settings). Older project files open; older versions of Inverso
  do not open the new files.
- The export writes the roll metadata, and no longer only 16-bit sRGB
  TIFF.

## [0.4.0-alpha.1] - 2026-12-17

Automatic detection and repair of dust, hairs, and scratches, manual
repair marks, and manual orientation of each frame.

### Added

- Automatic defect detection for each frame, off by default. It finds
  dust, hairs, and scratches in the film density before the inversion,
  with a switch and a Low / Medium / High sensitivity for each class.
  The detection runs on demand at full resolution, and the app keeps the
  results of the last 8 frames.
- Repair of the detected defects: an exemplar fill that keeps the film
  grain, with a soft border of 3 px around dust and 4 px around hairs
  and scratches.
- Frame view, "Automatic defect detection" section: "Detect" and "Mask"
  switches, the class settings, detector notes (star field, high
  texture), and "Include", "Exclude", and "Clear areas" tools. Areas limit
  the detection to parts of the frame; a region is kept or dropped whole.
- Frame view, "Manual defect detection" section with "Repair" and
  "Keep" brushes: "Repair" marks an area to fill, "Keep" leaves the
  detected defects under it as they are. A click marks one spot, a drag
  paints a stroke. Each section has its own mask overlay.
- Orientation section in the frame view: rotate left and right, flip
  horizontally and vertically. `Ctrl/Cmd+L` and `Ctrl/Cmd+R` turn the
  frame, or all selected frames in the roll grid.
- Roll grid: "Defect detection on" chip, and a top-bar menu with "Open
  folder" and "App settings".
- Welcome screen: an "Open the folder" button on recent rolls.
- Settings: a default folder for the "Open project" and new roll
  dialogs.
- CLI: `convert --defects low|medium|high` detects and repairs the
  defects of every frame; `defects <project> --debug <dir>` writes the
  debug images of the detector.

### Changed

- Frames keep the shape of their crop: a tall frame is no longer turned
  automatically. Mirror and turn are the last steps, after the
  conversion.
- The roll-level dust strength is removed; dust repair is set for each
  frame.
- The project file has format version 8. Older files open (old dust
  strengths are ignored); older versions of Inverso do not open the new
  files.
- Linux: the window has the application id `io.github.MedaiP90.Inverso`
  and the app icon, so the dock shows the app name and icon.

### Removed

- CLI: `convert --dust`. Use `--defects`.

### Known limitations

- File drag and drop does not work on native Wayland.
- The detection takes about 3 to 3.5 s for a 24 MP frame.
- On color negatives, thin image lines with the same tone on both sides
  (railings, rims, stair edges) can be found as hairs or scratches. Use
  an exclude area or the "Keep" brush.
- On B&W negatives at High sensitivity, small bright gaps in tree tops
  can be found as dust.
- No dark-field (infrared) dust image.

## [0.3.0-alpha.1] - 2026-12-16

Black-and-white negatives, E-6 slides, and 120 film formats.

### Added

- Black-and-white negatives: gray film base and end points, export as a
  16-bit grayscale TIFF with a gray ICC profile or as RGB, and a choice of
  the camera value (luminance or the green channel). In the CLI:
  `--type bw`, `--bw-output gray|rgb`, `--bw-channel luminance|green`.
- E-6 color slides: black and white points from the dark slide border or
  a film base area, linear levels, and an optional gray-world white
  balance for each frame. In the CLI: `--type e6`, `--gray-world`.
- 120 film formats 6x4.5, 6x6, 6x7, and 6x9, selected in the roll
  settings. Frames that do not match the format get the "Check" badge. In
  the CLI: `--format 35mm|6x45|6x6|6x7|6x9`.
- The frame detection works on B&W negatives and on slides (dark rebate,
  bright image area).

### Changed

- The expected aspect ratios of the 120 formats come from the real image
  areas of the cameras: for example 6x7 is 1.24 (56 × 70 mm), not 6:7.
- The project file has format version 4. Older files open; older versions
  of Inverso do not open the new files.

### Known limitations

- File drag and drop does not work on native Wayland.
- The frame detection is not yet checked on real 120 scans or real E-6
  slides. 120 scans in more than one part are not supported.
- Export from the app, dust removal, and orientation edits come in later
  versions.

## [0.2.0-alpha.1] - 2026-12-16

Color and tone corrections per frame: film base, density end points, tone
curve, exposure, and white balance, each with "Apply to roll" and "Reset to
automatic".

### Added

- Film base swatch in the frame view, with an eyedropper: drag a rectangle
  on clear film base to set the film base of the frame. A warning shows
  when the film base is far from the automatic one.
- Density histograms (R, G, B) of the frame, with draggable markers for the
  start and the end point of each channel, and a log scale.
- Automatic end points for each frame, so a few dense frames no longer set
  the end points of the whole roll.
- Tone curve editor for each frame: contrast, toe, shoulder, and pivot
  sliders, and points to add, move, and remove on the curve.
- Exposure (±2 EV) and white balance corrections for each frame. The white
  balance uses an XY pad: blue to yellow, green to magenta. A double click
  resets a slider or the pad.
- "Apply to selected frames" in the frame view gives the corrections of the
  frame to the frames selected in the roll grid.
- The analysis progress shows as film that unrolls from a canister.
- The app keeps the size of its window: the next start opens it with the
  same size.

### Changed

- All corrections are per frame. "Apply to roll" gives all frames the value
  of the frame on screen, after a confirmation, as one undo step.
- A new roll has no S-curve: the default tone curve is the identity. Rolls
  saved before keep their curve until "Reset curve".
- The new roll form opens as a dialog over the welcome screen. "Open
  project" has its own panel, and a recent roll that does not load can be
  removed from the list.
- The crop and film base controls are locked on the print view.
- The new roll and settings dialogs have no close button in the title: the
  buttons at the bottom close them.
- The project file no longer has roll values for exposure, temperature, and
  tint. Older files open; these roll values are dropped (they had no effect).

### Known limitations

- File drag and drop does not work on native Wayland.
- Only C-41 color negatives in 35 mm format.
- Export from the app, dust removal, and orientation edits come in later
  versions.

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

[Unreleased]: https://github.com/MedaiP90/Inverso/compare/v1.2.0...HEAD
[1.2.0]: https://github.com/MedaiP90/Inverso/compare/v1.1.0...v1.2.0
[1.2.0-beta.2]: https://github.com/MedaiP90/Inverso/compare/v1.2.0-beta.1...v1.2.0-beta.2
[1.2.0-beta.1]: https://github.com/MedaiP90/Inverso/compare/v1.1.0...v1.2.0-beta.1
[1.1.0]: https://github.com/MedaiP90/Inverso/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/MedaiP90/Inverso/compare/v0.5.0-beta.1...v1.0.0
[0.5.0-beta.1]: https://github.com/MedaiP90/Inverso/compare/v0.4.0-alpha.1...v0.5.0-beta.1
[0.4.0-alpha.1]: https://github.com/MedaiP90/Inverso/compare/v0.3.0-alpha.1...v0.4.0-alpha.1
[0.3.0-alpha.1]: https://github.com/MedaiP90/Inverso/compare/v0.2.0-alpha.1...v0.3.0-alpha.1
[0.2.0-alpha.1]: https://github.com/MedaiP90/Inverso/compare/v0.1.0-alpha.2...v0.2.0-alpha.1
[0.1.0-alpha.2]: https://github.com/MedaiP90/Inverso/compare/v0.1.0-alpha.1...v0.1.0-alpha.2
[0.1.0-alpha.1]: https://github.com/MedaiP90/Inverso/releases/tag/v0.1.0-alpha.1
