# Development Plan — Inverso (Rust + iced)

> App name: **Inverso**. App ID: `io.github.MedaiP90.Inverso`.
> License: **GPLv3**. Platforms: **Linux, Windows, macOS**.
> App language: **English**.

## 1. Goal

The app converts film negatives that the user scans with a DSLR or mirrorless camera. The user adds the scans of one film roll. The app then does these steps automatically:

1. It straightens the frame.
2. It crops the film borders.
3. It converts the negative to a positive.

The app also removes dust, hairs, and scratches and turns each frame so that its long side is horizontal. The user sets the orientation of the picture content by hand. The user can enable GPU processing in the settings.

The user sees a preview of each step. The user can make small corrections only where necessary. Then the app exports the positives as TIFF, PNG, or JPEG files. The exported files contain metadata about the analog camera, lens, and film.

### Digital prints

This plan describes only the work with film rolls. Since version 1.2.0, the app has a second work area for digital photos, which simulates a film and a paper. Its plan is [inverso-digital-prints-plan.md](inverso-digital-prints-plan.md), and the plan of the film engine is [inverso-film-engine-plan.md](inverso-film-engine-plan.md).

### Scope

| Area | Support |
|---|---|
| Film formats | 35mm, 120 (6x4.5, 6x6, 6x7, 6x9) |
| Film types | C-41 color negative, black-and-white (B&W) negative, E-6 slide |
| Input files | RAW (all cameras that the decoder supports), TIFF, DNG, JPEG |
| Output files | TIFF 8/16-bit, PNG 8/16-bit, JPEG |
| Minimum OS | Windows 10 22H2 / 11, macOS 13+, Linux with glibc 2.35+ |
| CPU architectures | x86_64 (Linux, Windows), arm64 (macOS) |
| License | GPLv3. You can study and use ideas and code from RawTherapee and darktable (`negadoctor`). |

---

## 2. Architecture

### Main rule

The processing engine **must not depend on the UI**. Put all processing logic in crates that you can test without a window. The UI layer only shows images and sends parameter changes to the engine. If you must replace the UI toolkit in the future, you then replace only the UI layer.

### Cargo workspace

```
inverso/
├── crates/
│   ├── core/       # color pipeline: linearization, film base, inversion, curves
│   ├── detect/     # frame detection: rotation, crop, roll consensus
│   ├── retouch/    # dust and scratch detection and removal
│   ├── gpu/        # optional wgpu compute version of the pipeline
│   ├── io/         # RAW/TIFF/JPEG decoding, export, EXIF/XMP metadata, ICC
│   ├── project/    # roll model, parameters, per-frame overrides, save/load
│   ├── cli/        # command-line interface (batch processing without GUI)
│   └── app/        # iced application (state, messages, views, Canvas widgets)
├── testdata/       # test rolls with manual "reference" crops
└── docs/
```

### Candidate crates

| Function | Crate |
|---|---|
| RAW decoding | `rawler` (pure Rust). Alternative: bindings to LibRaw. |
| TIFF / PNG / JPEG | `tiff`, `png`, `image` / `jpeg-encoder` |
| Image processing | `imageproc` (Canny, Hough, contours), `ndarray` if necessary |
| Parallel processing | `rayon` |
| GPU processing (optional) | `wgpu` compute shaders (Vulkan / Metal / DirectX 12) |
| Color management / ICC | `lcms2` |
| Metadata | `little_exif` for EXIF. For XMP: write the XMP packet in code, or use `rexiv2` (gexiv2; GPL-compatible, but difficult to build on Windows). |
| UI | `iced` (features: `wgpu`, `tiny-skia`, `canvas`, `image`), optional `iced_audio` |
| Project file format | `serde` + `toml` or `json` |

### UI toolkit: iced

The app uses **iced** for the UI. At the time of writing, the latest version is 0.14.

- **Elm architecture.** The app has three parts: a state, a `Message` enum, and the `update` and `view` functions. Each user change is a message (for example `Message::CropMoved` or `Message::CurvePointDragged`). Thus undo/redo is simple: the app records the messages that change parameters, and it can apply them again or reverse them.
- **License.** iced uses the MIT license. You can use it in a GPLv3 app.
- **Image display.** Put the processed pixels in an `image::Handle` (from RGBA data) and show it with the `image` widget. Use the `image::Viewer` widget for zoom and pan.
- **Custom graphics.** Draw the histograms, the tone curve editor, and the crop overlay with the `Canvas` widget. `Canvas` gives mouse events and caches the drawing. iced has no ready-made curve editor or histogram widget, so you write them as Canvas programs.
- **Knobs and pads (optional).** The third-party crate `iced_audio` has knobs, sliders, and an XY pad. The XY pad can control temperature and tint together. Use `iced_audio` only if it supports the iced version that you use. Otherwise, write the knob as a small Canvas program.
- **Standard widgets.** Use the built-in widgets (`slider`, `toggler`, `pick_list`, `button`, `text_input`, `scrollable`, `pane_grid`) for panels and settings.
- **GPU integration.** The `Shader` widget renders custom wgpu content inside the iced wgpu renderer. The `gpu` crate can give its output texture directly to the UI, without a copy to memory (see 3.10).
- **wgpu version.** iced sets the wgpu version (iced 0.14 uses wgpu 27). The `gpu` crate must use the same wgpu version. Fix the iced version and the wgpu version together.
- **Software fallback.** iced has a `tiny-skia` software renderer. The app can use it on systems without a compatible GPU.
- **Pre-1.0.** Each minor release of iced has breaking changes. Fix the version. Update iced only between milestones.

#### iced documentation

| Topic | Link |
|---|---|
| Website | https://iced.rs |
| The iced book (guide and architecture) | https://book.iced.rs |
| API reference | https://docs.rs/iced |
| Source code and examples | https://github.com/iced-rs/iced |
| Examples folder (canvas, shader, image viewer, and others) | https://github.com/iced-rs/iced/tree/master/examples |
| `Canvas` widget | https://docs.rs/iced/latest/iced/widget/canvas/index.html |
| `Shader` widget (custom wgpu rendering) | https://docs.rs/iced_widget/latest/iced_widget/shader/struct.Shader.html |
| `image` widget and `Handle` | https://docs.rs/iced/latest/iced/widget/image/index.html |
| Release 0.14.0 and changelog | https://github.com/iced-rs/iced/releases/tag/0.14.0 |
| `iced_audio` (knobs, sliders, XY pad) | https://docs.rs/iced_audio |
| `iced_aw` (additional community widgets) | https://github.com/iced-rs/iced_aw |

---

## 3. Processing pipeline

The pipeline uses **32-bit float linear data** for all steps before the final curve.

### 3.1 Decoding and linearization

- **RAW**: Demosaic the data in linear space. Do not apply the camera tone curve. Use fixed camera white balance multipliers ("daylight" or 1.0). Never use automatic white balance.
- **TIFF/DNG**: Read the ICC profile. Convert the data to linear space.
- **JPEG**: Linearize the data with the inverse sRGB curve. Show a warning in the UI: the quality is lower, because the camera already applied its tone curve.

### 3.2 Flat-field correction (optional, recommended)

- The user can add one photo of the light source without film.
- The app divides each pixel by the normalized flat-field image.
- This step removes lens vignetting and uneven light. It also makes frame detection and film base detection more accurate.

### 3.3 Frame detection

The app uses a small proxy image for this step (for example, 1000 px on the long side).

1. **Polarity.** On a negative, the unexposed border is light (orange on C-41, gray on B&W). On an E-6 slide, the unexposed border is dark. The film type sets the polarity.
2. **Rotation.** Find the edges with the Canny filter. Then use a Hough transform to find lines that are almost horizontal or vertical (±7°). The rotation is the weighted median of these line angles.
3. **Image rectangle.** Rotate the proxy. Calculate the projection profiles of the gradients on rows and columns. Find the 4 edges of the image. Make sure that the aspect ratio agrees with the film format:
   - 35mm: 3:2
   - 120: 4:3 (6x4.5), 1:1 (6x6), 7:6 (6x7), 3:2 (6x9)
4. **120 format.** 120 film has no sprocket holes. The format comes from the roll settings. The user selects it; there is no automatic format (D-138).
5. **Inner margin.** Move the crop inward by a small percentage (default: 1.5%, D-83). This removes remaining border pixels. The user can change this value.
6. **Confidence.** Each detection gets a confidence score. The score uses edge sharpness, aspect ratio match, and symmetry.

### 3.4 Roll consensus (the key method)

All photos of one roll use the same setup (film holder, distance, framing). Thus:

1. Calculate rotation and crop for all frames.
2. Calculate the median rotation, size, and position.
3. Find the frames that are far from the median or that have low confidence.
4. **Move these frames toward the median.** **Mark them** in the UI with a "Check" badge.

### 3.5 Film base (initial white balance)

- The film base is the area **outside the crop but inside the film**. This area is not exposed. Sample this area on all frames. Use a robust average (median, with outliers removed).
- The result is one color for the full roll. The UI shows this color as a **swatch**.
- Divide each channel by the film base value.
- For E-6, do not do this step. The E-6 border is black. Use it only as a reference for the black point.

### 3.6 Conversion for each film type

**C-41 color negative**

1. Calculate the density of each channel: `D_c = -log10(value_c / base_c)`.
2. For each channel, find the start and the end of the curve with percentiles (for example, 0.1% and 99.8%). Use the **combined histogram of the full roll**, inside the crops only. This is the same as the manual method (per-channel RGB levels and black point), but in density space and on the full roll.
3. Normalize each channel between its two end points. This removes color casts in highlights and shadows.
4. Apply the final tone curve (see 3.7).

**B&W negative**

1. Use luminance (or the green channel). Divide it by the film base.
2. Calculate density, percentiles, and normalization on one channel.
3. Apply the final curve. Export as 16-bit grayscale or as RGB. The user selects the option.

**E-6 slide**

1. Do not invert.
2. Get the black point from the dark border. Get the white point from a high percentile.
3. Optional white balance with gray-world on the midtones. This option is off by default, because slides already have their correct colors.
4. Apply a light final curve.

### 3.7 Final tone curve

- Use a soft S-curve ("filmic" style) with simple parameters: contrast, toe (shadows), and shoulder (highlights).
- The UI shows a graph of the curve. The user can edit it with control points.
- Then convert the data to the output color space with `lcms2`.

### 3.8 Dust, hair, and scratch removal

The app does this step on the linear data, before the inversion. Without an infrared channel, the app must find the defects only from the visible image. Thus the default settings are conservative.

1. **Detection.** A rule-based detector finds dust spots, hairs, and scratches in the density image. The design is in [inverso-defect-detection.md](inverso-defect-detection.md). It runs at full resolution (about 2 s per 24 MP frame), so it is **on demand, per frame**: it is off by default, and the user turns it on in the single-frame view. There is no roll-level setting.
2. **Mask.** The result is a set of scored regions for each frame. The UI shows them as an overlay. The app keeps the result in memory only and does not store it in the project file.
3. **Inpainting.** Fill the masked pixels from the pixels around them (exemplar-based fill, with the Telea method as a fallback).
4. **User control.** In the single-frame view, the user turns detection on for one frame, selects the classes (dust, hairs, scratches) and their sensitivity (low / medium / high), and adds or removes spots manually with a brush. The manual brush is always available, also with detection off.
5. **Dark-field image (future).** An optional side-lit shot of each frame makes the detection much more reliable (design section 8). It is not in M6.

Dust, hair, and base scratches add density in the scan for all film types; emulsion scratches remove density.

#### Color fringes of the scanning lens

This step is a roll setting for color film. It is off by default. The design is in [inverso-color-fringe-plan.md](inverso-color-fringe-plan.md).

1. **Color shift.** The app measures the size difference of the red and blue images against green on at most 8 scans of the roll. The crop step corrects it, before the defect detection.
2. **Purple fringing.** At strong edges, the color must stay between the colors of the two sides of the edge. This rule runs at full resolution, after the defect detection and before the downscale and the dust fill.

The thumbnails of an analyzed roll do not have this step: a fringe is not visible at their size.

### 3.9 Orientation

The app does not guess the orientation of the picture content. Only the user knows it.

1. **No automatic turn.** A frame keeps the shape of its crop. The app does not turn portrait frames to landscape.
2. **User control.** The user turns a frame by 90° with one click or one keyboard shortcut, frame by frame, or all selected frames in the roll grid. A frame that is correct stays as it is.
3. **Mirror.** The user flips a frame horizontally or vertically, frame by frame (for example, a frame scanned with the emulsion side to the camera). For a roll scanned from the back of the film, the user flips all frames horizontally at the same time in the side panel of the light table.

### 3.10 GPU processing (optional)

- The **CPU pipeline is the reference**. The app always has it.
- The user can enable GPU processing in the settings: **Off / Auto / On**. The default is **Auto**.
- The `gpu` crate has the same pipeline steps as `wgpu` compute shaders: linearization, flat-field, film base, density, curves, color conversion, and the filter steps of the defect detection.
- In **Auto** mode, the app uses the GPU only if a compatible GPU is available. If the GPU fails, the app uses the CPU and shows a message.
- The GPU makes previews faster at full resolution and makes the export of a full roll faster.
- The GPU is used only where it is faster than the CPU. The data transfer to and from the GPU costs time, so:
  - The GPU buffers are reused from frame to frame (no new buffer and no zero clear for each frame).
  - While the user edits a frame, the input of the conversion (the frame after the flat field, the crop, the color fringe removal, and the dust fill) stays in memory: on the GPU for the GPU backend. A slider change (exposure, white balance, curve, end points, film base) runs only the conversion again, not the decode and the steps before it.
  - The filter steps of the defect detection run on the GPU: they are the slowest per-pixel step on the CPU (seconds per frame).
  - Frame detection, the fringe rule, the dust fill, and the statistics on proxies stay on the CPU: they are cheap or do not fit the GPU.
- The `gpu` crate uses the same wgpu version as iced. The app shows the output texture with the iced `Shader` widget, without a copy to memory. If iced uses the `tiny-skia` software renderer, the app copies the result to memory and shows it with the `image` widget.
- **Automatic tests** compare the GPU output with the CPU output. The difference must be less than a small tolerance.

### 3.11 Two levels of parameters

- **Roll parameters**: film type, format, film base, channel end points, curve, median rotation and crop, color fringe removal.
- **Per-frame overrides**: save only the differences (rotation, crop, orientation and mirror, exposure, fine white balance, defect detection settings, manual dust corrections).
- Save the project in a sidecar file (`roll.inverso.toml`). Processing is non-destructive. The app never changes the original files.

---

## 4. User interface

### 4.1 Workflow

1. **New roll**: The user imports all the scans of a roll in one step. The user selects a folder, selects more than one file, or drags the files into the window. The app does not import one photo at a time. Each scan file is one frame of the roll.
2. **Roll settings**: The user sets the film type, the format, an optional flat-field, and the metadata (see section 5).
3. **Automatic analysis**: The app shows a progress bar. Then it shows the roll grid.
4. **Review**: The frames with a "Check" badge are shown first. The user can ignore the other frames.
5. **Export**.

### 4.2 Screens and previews

**Roll grid**
- Thumbnails that show the converted positives.
- A "Check" badge on frames with low confidence.
- Multiple selection, to apply one correction to more than one frame.
- A **field note** a few pixels under the selected frame, over the strips below (they do not move): the manual edits of the frame as chips (or "Automatic settings"), the reason to check the crop, errors, "Open frame", and "Copy / paste settings" and "Reset to automatic" for the selected frames. The close button or Escape clears the selection and closes the note.
- The roll name in the top bar.
- A side panel with the film type and format of the roll, and the editable **roll settings**: "Flip all horizontally", the "Remove color fringes" switch (color film only) with its sliders "Purple fringing" and "Color shift" while it is on, and the "Show only frames to check" filter. The roll metadata will also go here.
- An icon-only "App settings" button in the top bar. There is no menu.

**Single-frame view**
- A large image with a **crop overlay**: a rectangle with corner handles and a rotation handle. The user can show a grid and the original negative.
- A **before/after** toggle (negative / positive).
- A side panel with these items:
  - **Film base swatch**: the detected color, its RGB values, and an eyedropper to select a new sample manually.
  - **Histograms for the R, G, and B channels** in density space, with markers for the curve start and end. The user can drag the markers.
  - **Final tone curve graph** with control points.
  - **Dust section**: the "Show mask" switch first, a "Detect defects" switch (off by default) with on/off and Low / Medium / High for dust, hairs, and scratches, and a brush to add or remove spots, with a size slider. Detection is per frame only.
  - **Orientation section** (between the view and the crop sections): rotate left and rotate right in one row, flip horizontally and flip vertically in a second row, per frame (`orientation` and `mirror` of the frame; `Ctrl/Cmd+L` / `Ctrl/Cmd+R`, also on the roll grid selection). No automatic portrait / landscape turn. Reset and paste keep the orientation and the mirror.
  - Sliders for small corrections: exposure, fine temperature/tint, contrast.
  - Buttons: "Apply to roll", "Reset to automatic", "Copy / paste settings".

**Preview performance**
- The app calculates previews on a proxy image (approximately 1600 px on the long side). It uses `rayon` for parallel processing and a debounce on the sliders.
- The app uses full resolution only for 100% zoom and for export.
- If GPU processing is on, the app can also calculate previews at full resolution (see 3.10).

**Undo / redo** for all parameter changes.

### 4.3 Settings

- **GPU processing**: Off / Auto / On. The panel shows the name of the GPU that the app uses.

---

## 5. Metadata

### 5.1 Data that the user enters

The user enters this data one time for the full roll. All frames of the roll get the same metadata. There are no per-frame metadata fields.

| Field | Where the app writes it |
|---|---|
| Analog camera (make and model) | EXIF `Make`, `Model` |
| Lens | EXIF `LensMake`, `LensModel` |
| Film ISO | EXIF `ISOSpeedRatings` / `PhotographicSensitivity` |
| Film stock (for example "Kodak Portra 400") | XMP (custom namespace), plus `ImageDescription` / `UserComment` as a readable fallback |
| Film type and format | XMP |
| Lab | XMP (custom namespace) |
| Author / copyright | EXIF `Artist`, `Copyright`, plus XMP `dc:creator`, `dc:rights` |

### 5.2 Rules

- **Do not write the scanning camera in `Make`/`Model`.** If you do, catalog software (Lightroom, digiKam, darktable) shows the wrong equipment. You can keep the scanning camera in XMP as "scanning device".
- Keep the **scan date** only if the user does not enter a capture date.
- **Local preset library**: the app saves the cameras, lenses, films, and labs that the user entered before, and suggests them with autocomplete. When the user selects a film, the app can fill the ISO and the type (C-41 / B&W / E-6) automatically.
- To examine: compatibility with the **AnalogExif** XMP schema. Other analog photography tools can then read the metadata.

### 5.3 Support for each file format

- JPEG and TIFF: EXIF + XMP.
- PNG: `eXIf` chunk + XMP in an `iTXt` chunk. Catalog software supports PNG metadata less consistently. Test with digiKam and darktable.

---

## 6. Export

- **Formats**: TIFF 16-bit (default for archives, Deflate/LZW compression), TIFF 8-bit, PNG 16/8-bit, JPEG with adjustable quality.
- **Color space**: sRGB (default), Display P3, Adobe RGB, and ProPhoto (ProPhoto only for 16-bit TIFF/PNG). The app always embeds the ICC profile.
- **File names**: templates, for example `{roll}_{number:02}_{film}`.
- **Batch export**: one click exports all the frames of the roll (or only the selected frames).
- **Options**: output folder, optional resize, parallel export with a progress bar and a cancel button.
- **Export presets** that the user can save (for example "Archive TIFF", "Web JPEG").

---

## 7. Build and release workflows (GitHub Actions)

All builds and releases run on GitHub Actions. Nobody builds release packages on a local computer.

### 7.1 Workflow files

| File | Trigger | Purpose |
|---|---|---|
| `.github/workflows/ci.yml` | Push to any branch, pull request | Check, lint, and test the code on Linux, Windows, and macOS |
| `.github/workflows/release.yml` | Push of a version tag (`v*`) | Build the packages and publish a GitHub release or pre-release |
| `.github/workflows/nightly.yml` (optional) | Schedule (one time each night) and manual start | Build packages from `main` and publish them as a "nightly" pre-release |

### 7.2 CI workflow (`ci.yml`)

The workflow runs these jobs. A pull request can merge only if all jobs pass.

1. **Format**: `cargo fmt --all --check`.
2. **Lint**: `cargo clippy --workspace --all-targets -- -D warnings`.
3. **Test**: `cargo test --workspace` on a matrix of `ubuntu-22.04`, `windows-latest`, and `macos-latest`.
4. **Dataset metrics** (only on `main`): run the frame detection tests on the test dataset and the defect detection tests on the synthetic test set. Fail if a metric is below its target (see M2 and M6).
5. **Licenses**: `cargo deny check licenses` makes sure that all dependencies are compatible with GPLv3.

Use `Swatinem/rust-cache` to keep the Cargo cache between runs. Use `dtolnay/rust-toolchain` with a fixed Rust version, the same version as in `rust-toolchain.toml`.

### 7.3 Release workflow (`release.yml`)

**Versioning**

- The project uses Semantic Versioning.
- A tag without a suffix creates a **release**. Example: `v1.2.0`.
- A tag with a suffix creates a **pre-release**. Examples: `v1.2.0-alpha.1`, `v1.2.0-beta.2`, `v1.2.0-rc.1`.
- The workflow reads the suffix and sets `prerelease: true` on the GitHub release automatically.
- The first job compares the tag with the version in `Cargo.toml`. If the two versions are different, the workflow stops.

**Build jobs**

| Job | Runner | Output |
|---|---|---|
| Linux | `ubuntu-22.04` (glibc 2.35) | `Inverso-<version>-x86_64.AppImage` |
| Windows | `windows-latest` | `Inverso-<version>-x86_64.msi` |
| macOS | `macos-latest` (Apple Silicon) | `Inverso-<version>-arm64.dmg` |

- **Linux**: build with `cargo build --release`. Make the AppImage with `linuxdeploy` and `appimagetool`. Use the app ID `io.github.MedaiP90.Inverso` for the `.desktop` file, the icon, and the AppStream metadata. Add `zsync` update information, so that AppImageUpdate can update the app.
- **Windows**: build with `cargo build --release`. Make the MSI with `cargo-wix`.
- **macOS**: build for `aarch64-apple-darwin` only. Make the `.app` bundle (bundle identifier `io.github.MedaiP90.Inverso`, minimum macOS 13) and the DMG.
- Each job also builds `inverso-cli` and adds it as a separate archive (`.tar.gz` for Linux and macOS, `.zip` for Windows).

**Signing**

- **macOS**: sign the app with a Developer ID certificate. Notarize it with `xcrun notarytool` and staple the ticket. The certificate and the Apple ID credentials are GitHub secrets.
- **Windows**: code signing is optional. Without it, Windows SmartScreen shows a warning. A later version can add signing (for example with Azure Trusted Signing).
- **Pre-releases**: if the signing secrets are not available (for example in a fork), the workflow builds unsigned packages and writes a warning in the release notes.

**Publish job**

1. Wait for all build jobs.
2. Calculate a `SHA256SUMS` file for all packages.
3. Make the release notes from `CHANGELOG.md` (the section for this version). For pre-releases, add a line that says that the version is a test version.
4. Publish the GitHub release with `softprops/action-gh-release`. Attach all packages and `SHA256SUMS`. Set `prerelease` from the tag suffix.
5. Releases (not pre-releases) are also marked as "latest". Pre-releases never replace "latest".

### 7.4 Nightly workflow (optional)

- Builds the same packages as `release.yml` from the `main` branch.
- Publishes them to one pre-release with the fixed tag `nightly`. Each run replaces the files of the previous run.
- Runs only if there are new commits since the last nightly build.

### 7.5 Repository settings

- Protect the `main` branch: CI must pass before a merge.
- Keep the signing certificates and passwords in GitHub secrets, in an environment called `release`. Only tag workflows can use this environment.
- Use Dependabot for GitHub Actions and Cargo dependency updates. Do not let Dependabot update `iced` and `wgpu` automatically, because they must change together (see section 2).

---

## 8. Milestones

Each milestone gives a result that you can use.

### M0 — Foundation
- Set up iced with a fixed version. Make sure that it works on all three platforms: one window that shows a decoded RAW file in an `image` widget.
- Make a prototype of the custom graphics (histogram, curve editor, crop overlay) with the `Canvas` widget, to make sure that interaction is smooth.
- Make sure that `iced_audio` supports the selected iced version. If it does not, plan a custom knob in Canvas.
- Make a prototype of the `Shader` widget: show one `wgpu::Texture` in the UI on Linux, Windows, and macOS.
- Set up the Cargo workspace, `rust-toolchain.toml`, and `ci.yml` (see 7.2).
- Make a first version of `release.yml` that builds unsigned packages for the three platforms. Test it with a `v0.0.1-alpha.1` pre-release tag.
- **Test dataset**: at least 5 different rolls (35mm and 120; C-41, B&W, E-6) with manual reference crops and rotations. Use them to measure the accuracy of frame detection.

### M1 — C-41 engine on the command line
- Decoding, linearization, flat-field.
- Film base, density inversion, roll percentiles, final curve.
- 16-bit TIFF export.
- `inverso-cli convert ./roll --type c41 --out ./positives`. The crop is manual or not available at this step.

### M2 — Automatic frame detection
- Rotation, rectangle, margin, confidence.
- Roll consensus and marking of outliers.
- Metrics on the test dataset: rotation error (target: less than 0.2°) and crop IoU (target: more than 0.98).

### M3 — Basic GUI
- Import, roll settings, analysis, grid, single-frame view, before/after.
- Project save and load.
- First public pre-release (`v0.1.0-alpha.1`) with unsigned packages. After each later milestone, publish a new pre-release.

### M4 — Small corrections
- Editable crop overlay.
- Film base swatch with eyedropper.
- Per-channel histograms with draggable markers.
- Tone curve editor.
- Per-frame overrides, copy/paste, undo/redo.

### M5 — B&W, E-6, and 120
- B&W and E-6 pipelines.
- Border polarity.
- 120 formats (6x4.5, 6x6, 6x7, 6x9), selected by the user.

### M6 — Dust removal and manual orientation
- Inpainting, dust mask overlay, and manual brush.
- Rule-based dust, hair, and scratch detection (inverso-defect-detection.md), per frame and on demand.
- Orientation buttons and shortcuts (rotate and mirror, frame by frame).
- Metrics on a synthetic test set: defect detection with few false positives on fine detail.

### M7 — Optional GPU processing
- `gpu` crate with `wgpu` compute shaders for all pipeline steps.
- Same wgpu version as iced: the UI shows the GPU output texture directly with the `Shader` widget.
- Off / Auto / On setting and automatic CPU fallback.
- Reused GPU buffers, and a frame cache so that a slider change runs only the conversion.
- Tests that compare GPU output with CPU output on all three platforms.

### M8 — Metadata and full export
- Analog metadata fields, preset library, XMP.
- PNG and JPEG, color spaces, file name templates, export presets.

### M9 — Distribution
- **Linux**: AppImage, x86_64. Build on Ubuntu 22.04 (glibc 2.35), so that the AppImage runs on newer distributions too.
- **Windows**: MSI installer (`cargo-wix`) or Inno Setup, x86_64.
- **macOS**: `.app` bundle + DMG for arm64 (minimum macOS 13), with code signing and notarization (this needs an Apple Developer account).
- Complete `release.yml`: macOS signing and notarization, `SHA256SUMS`, release notes from `CHANGELOG.md`, AppImage update information (see 7.3).
- Optional `nightly.yml` (see 7.4).
- Publish release candidates (`v1.0.0-rc.N`), then the first release `v1.0.0`.

---

## 9. Future work

- **Multi-shot scans for 120**: stitch more than one photo of the same frame.
- **HDR scans**: merge more than one exposure for very dense film.
- **Film profiles**: start values for common film stocks (Portra, Ektar, HP5, and others).
- **Detection of empty frames**.
- **More than one frame in one scan file**: for example, one photo of a full film strip with 6 frames. The app finds and separates each frame. (Note: the import of many scan files at the same time is already in the main plan, see 4.1.)

---

## 10. Risks

| Risk | Mitigation |
|---|---|
| iced is pre-1.0. Each minor release has breaking changes. | Keep the engine separate from the UI. Fix the iced version. Update only between milestones. Keep the CLI functional at all times. |
| iced has no ready-made widgets for curves, histograms, and crop overlays. `iced_audio` can stay behind the latest iced version. | Write custom Canvas widgets. Make a prototype in M0. Write the knob in Canvas if necessary. |
| iced sets the wgpu version. | Fix the iced and wgpu versions together. Keep the `image` widget path as a fallback. |
| Frame detection fails on low-contrast borders (underexposed negatives, irregular film holders). | Use roll consensus. Fall back to the median. Make manual correction fast. |
| `rawler` does not support some cameras. | Fall back to LibRaw, or to DNG (Adobe DNG Converter). |
| Colors are not consistent between frames. | Lock the camera settings. Use roll statistics. Never use automatic white balance. |
| Dust removal without an infrared channel removes real image detail. | Detection off by default and only per frame. Neutrality, texture, and context rules. Mask overlay and brush for manual correction. Optional dark-field image later. |
| GPU output is different from CPU output, or drivers fail on some systems. | CPU pipeline is the reference. Automatic tests compare the two outputs. Automatic CPU fallback. |
| Code signing and notarization on macOS. | Plan them in M9. The Apple Developer account has an annual cost. |

---

## 11. Decisions and open questions

### Decisions

- **Metadata level**: roll level only. There are no per-frame metadata fields (aperture, shutter speed, date, location).
- **Lab**: one field for the lab name. There are no fields for the development chemistry.
- **Flat-field**: optional. The app works without it.
- **Catalog software**: export to a folder only. Correct EXIF/XMP metadata is sufficient for catalog software. There is no special integration.
- **Minimum operating systems**: Windows 10 22H2 or Windows 11, macOS 13 or later, Linux with glibc 2.35 or later (for example Ubuntu 22.04).
- **CPU architectures**: x86_64 on Linux and Windows, and arm64 on macOS (Apple Silicon).
- **App name**: Inverso. App ID: `io.github.MedaiP90.Inverso`. Use this ID for the AppImage desktop file, the macOS bundle identifier, and the configuration folders.

### Open questions

- None at this time.
