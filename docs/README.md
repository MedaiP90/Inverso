# Inverso — documentation and progress

| Document | Purpose |
|---|---|
| [inverso-development-plan.md](inverso-development-plan.md) | The development plan: goal, architecture, pipeline, UI, milestones. |
| [inverso-frame-detection.md](inverso-frame-detection.md) | The frame detection design (crate `detect`): masks, scan lines, line fit, confidence, roll consensus. |
| [prompts/00-conventions.md](prompts/00-conventions.md) | Rules for every implementation prompt (workflow, decisions, finish, commit message). |
| [prompts/](prompts/) | One folder per milestone, one prompt per task. Run them in order, each in a fresh Claude Code session. |
| `notes/` | Research notes that the prompts write (iced_audio, shader widget, GPU in CI, XMP schema). |

## How to use the prompts

1. Open a fresh Claude Code session in the repository root.
2. Give the agent the prompt file, for example: `Do the task in @docs/prompts/m0-foundation/01-workspace-and-toolchain.md`.
3. Answer the questions of the agent. It records the decisions below.
4. Review the changes. The agent suggests a commit message but does not commit.
5. Commit on `develop`. The agent ticks the prompt below.

Prompts run in order. A prompt does not start if a prompt in its "Depends on" line is not ticked.

## Decisions

Decisions from the planning interview (2026-12-05). Where a decision differs from the plan, the decision is valid. Agents add new decisions here with the next free ID.

| ID | Decision | Plan reference |
|---|---|---|
| D-01 | Each prompt runs in a fresh session. Prompts are self-contained and refer to `00-conventions.md`. | — |
| D-02 | The agent never commits. At the end of each prompt it suggests a commit message in the Conventional Commits format (scope = crate name). | — |
| D-03 | All work happens on the `develop` branch. No feature branches for the prompts. | 7.5 |
| D-04 | Progress tracking in this file (section "Progress"). | — |
| D-05 | Medium task size: one sub-feature per prompt, 4–9 prompts per milestone. | — |
| D-06 | Test data: downscaled proxies in the repository (16-bit linear TIFF, about 1000 px long side), no Git LFS. Full-resolution scans stay on the user's computer. Dust metrics use small full-resolution tiles. | 8 (M0) |
| D-07 | iced is fixed to 0.14 and wgpu to the version that iced 0.14 uses (27), as in the plan. | 2 |
| D-08 | Errors: `thiserror` in library crates, `anyhow` only in `cli`, `app`, and `tools/*`. Logs: `tracing`. Rust edition 2024. | — |
| D-09 | ~~Orientation: heuristics and roll rules first. A classifier (`tract-onnx`) is optional, later, behind a trait.~~ Replaced by D-27. | 3.9 |
| D-10 | Reference annotations are made with a small developer-only annotation tool (`tools/annotate`). | 8 (M0) |
| D-11 | The user scans with a Fujifilm camera (RAF, probably X-Trans). TIFF input is the fallback if `rawler` cannot demosaic X-Trans well. | 3.1, 10 |
| D-12 | **No macOS Developer ID signing and no notarization.** macOS packages are ad-hoc signed only (needed to run on arm64). Windows packages are not signed. The README explains how to open unsigned apps. | 7.3, 8 (M9) |
| D-13 | New crate `engine` for roll operations (analyze, render, export), shared by `cli` and `app`. `project` is a pure data model. | 2 |
| D-14 | Working color space: linear camera RGB until after the inversion; then camera → XYZ → output space. | 3.6, 3.7 |
| D-15 | M1 film base: optional `--base-rect`, else a high per-channel percentile of the roll. M2 replaces it with sampling outside the crop and inside the film. | 3.5 |
| D-16 | Package names use the prefix `inverso-` (`inverso-core`, …), because a package called `core` clashes with the Rust `core` crate. | 2 |
| D-17 | Color math (matrices, transfer curves) is pure Rust in `core` (also mirrored on the GPU). `lcms2` is used only in `io`, for input ICC profiles and for output ICC profiles. | 2, 3.7 |
| D-18 | No nightly workflow (`nightly.yml`). Only tag-based releases and pre-releases. | 7.1, 7.4, 8 (M9) |
| D-19 | Third-party GitHub Actions are pinned to a major version tag (for example `@v2`), not to a commit SHA. Exception: `dtolnay/rust-toolchain@master` with the `toolchain` input, because that action has no major tags. | 7.2 |
| D-20 | The app reaches the decoders only through `engine` (`inverso_engine::load_frame`). `app` has no direct dependency on `io`. From M1-01, `load_frame` calls `inverso_io::decode`, which selects the decoder from the file content (the extension only separates a plain TIFF from a TIFF-based camera RAW file). | 2 |
| D-21 | The app stays a native Wayland app on Linux. File drag and drop does not work on Wayland (winit 0.30 sends drop events only on X11); it works under X11/XWayland, Windows, and macOS. The file dialog and roll import (M3-02) are the main way to open files. | 2 |
| D-22 | `inverso-frame-detection.md` is the design for frame detection. It replaces the method of plan 3.3 and 3.4 (Canny + Hough, aspect correction, blend toward the median) and the M2 targets of plan 8 (now: rotation median < 0.1°, 95th percentile < 0.3°, crop IoU median > 0.98, plus the other metrics of design 11.2). Detection handles negatives and slides from M2. The design was extended before M2 with: the order of the mask steps (5.1a), several candidates per scan line (5.6, 5.7), a fallback for weak sides (5.10), the rotation from the holder when no side has a rebate (5.8), and the E-6 holder separation test (5.2). | 3.3, 3.4, 8 (M2) |
| D-23 | `FrameGeometry` uses the conventions of `prompts/00-conventions.md`: rotation positive = clockwise (y down), `quad` and `crop` in normalized coordinates. The detection design was corrected to match. | 3.3 |
| D-24 | From M2, the film base for the inversion is the roll rebate color of the detection (design section 7). `--base-rect` still overrides it. The M1 percentile method stays as the fallback when no frame has confidence ≥ 0.8. | 3.5 |
| D-25 | Test proxies: 16-bit TIFF with Deflate and the horizontal predictor (lossless). Size budget: max 5 MB per proxy, 20 MB per roll (4 to 6 selected frames, not full rolls), 80 MB for `testdata/` (reduced by D-33). The camera matrix goes in a sidecar `frames/<n>.json`, so `roll.json` stays hand-written. | 8 (M0) |
| D-26 | The test dataset uses only the film the user has: 35mm C-41 and B&W (4 rolls, 24 frames after D-33). No 120 and no E-6 rolls. Detection is the same algorithm for all formats and processes, so M2 continues with these frames. Slide detection (with the E-6 holder separation test) is built as designed, but it is measured only with synthetic unit tests until E-6 scans exist. Add 120 and E-6 rolls when they are available. | 8 (M0, M2) |
| D-27 | No automatic orientation of the picture content (no classifier, no heuristics, no roll rules, no orientation metric): only the user knows it. The engine turns a frame 90° clockwise when its crop is taller than it is wide, so the long side is horizontal (M2-07). The user turns frames by hand, frame by frame, and sets the roll mirror (M6-06). `annotations.json` holds only the crop and the fine rotation. M6-05 and M6-08 are dropped. Replaces D-09. | 3.9, 8 (M6) |
| D-28 | Reference annotations start from the detection output, not from zero. M2-08 writes the detection results as proposals to `annotations.json` (only for rolls without one); the user reviews and corrects them in `tools/annotate`; the corrected files are the fixed reference from then on. Risk: anchoring bias, because the user can accept small detection errors that are not visible on screen. | 8 (M0, M2), design 11.1 |
| D-29 | RAW and DNG white balance: fixed "daylight" multipliers calculated from the camera's D65 color matrix (dcraw method: camera response to the D65 white, green = 1.0), because `rawler` 0.8 gives only the "as shot" multipliers. The multipliers are the same for all frames of a camera model. The camera-to-XYZ matrix includes their inverse. Fallback 1.0 if the matrix gives no positive response. | 3.1, 10 |
| D-30 | TIFF and JPEG files with a LUT-based ICC profile (not matrix/TRC) are refused with an "unsupported format" error for now. Decide the real handling when a sample file with such a profile exists. | 3.1 |
| D-31 | Test proxies are read with `inverso_testdata::read_proxy` (values as they are), not with the general decoder, because a TIFF without an ICC profile is read as sRGB. Proxies made after M1-01 have the D65 white balance, scaled down by the largest multiplier so that it does not clip; the sidecar matrix includes both. The existing 24 proxies have no white balance and stay as they are. | 8 (M0), D-25 |
| D-32 | The matrix of `CameraImage` always gives XYZ with a D65 white. ICC colorants (D50) are adapted to D65 with the Bradford matrix. | 3.6, 3.7 |
| D-33 | Smaller test dataset: the metrics need different cases, not many frames. Kept 4 rolls × 6 frames (24 frames, 61 MB): `c41-35mm-portra160-01`, `c41-35mm-portra160-03`, `c41-35mm-xtra400-01`, `bw-35mm-xp2-01`, chosen for dense, thin, red-edge and dark-edge frames. Removed `portra160-02`, `portra160-04`, `xtra400-02`, `xp2-02` (the last two had fewer than 4 frames, too few for the roll consensus). The removed proxies were also removed from the git history of `develop`. Kept frames keep their numbers (gaps allowed). Still missing from design 11.1: a frame with the holder touching the image area. | 8 (M0) |
| D-34 | The flat-field photo is decoded with the normal decoder (`inverso_io::decode`), with no special settings. `FlatField` normalizes each channel by its own high percentile, so the exposure and the white balance of the photo cancel out. | 3.2 |
| D-35 | Final tone curve (M1-04): the curve runs per channel in camera RGB before the color matrix (as negadoctor). Its output is read as sRGB-encoded and decoded to linear before camera → XYZ → output RGB. User control points apply to the filmic output (`spline(filmic(x))`), not to the total curve. Contrast range 1–8 (S-curve only). Defaults: contrast 1.5, toe 0.5, shoulder 0.5, pivot 0.5 (to tune on real frames). | 3.6, 3.7 |
| D-36 | Memory limit of `analyze` and `export`: the engine setting `EngineOptions::max_parallel_frames` (default 4) limits the number of frames decoded at the same time (a 40 MP RAW needs about 0.7 GB while it decodes). It is not stored in the project file. The frames run in chunks of that size on the global rayon pool, so the steps inside each frame still use all threads. The analysis keeps only proxies of 1600 px (long side) for the statistics. | 3.11 |
| D-37 | Project file `roll.inverso.toml`, format version 1 (`schema_version = 1`, a public format: field names do not change without a new version). Top level: `film` (`"c41"`), `format` (`"35mm"`), optional `flat_field`, optional `[crop]` and `[film_base_rect]` (normalized `x`, `y`, `width`, `height`), `[end_point_percentiles]` (`low`, `high`), `[curve.filmic]` and `[[curve.points]]`, optional `[c41]` with the analysis result (`film_base = [r, g, b]`, `[[c41.end_points]]` `start`/`end`), `[[frames]]` (`number`, `source`, optional `overrides`). Paths are relative to the project file with `/` separators. A file with a newer `schema_version` is refused with a clear error. `C41Params` holds only the analysis result (the percentiles are a roll setting). | 3.11 |
| D-38 | The roll has a fine rotation of the manual crop: optional top-level `rotation` in degrees (positive = clockwise) in `roll.inverso.toml`, omitted when 0. It has an effect only together with `crop`. Old files still load, so `schema_version` stays 1. | 3.11 |
| D-39 | `inverso-cli convert` has two modes: input files (`<input>... --type c41`) or `--project <file>`. In project mode the roll options (`--flat-field`, `--base-rect`, `--crop`, `--rotate`) replace the project values; any of them starts a new analysis, else a stored analysis is reused. `--save-project` writes the roll with its analysis before the export. | 8 (M1) |
| D-40 | Backlight mask (design 5.3): a bright component is kept if it is small (at most 1% of the proxy), or if it touches the scan border or `holder_mask`. A gap between the film strip and the holder is closed by the holder on the outside, so the design rule (small or border) did not mask it, and the film base sample took the gap pixels. Detection uses custom code for blur, Otsu, connected components, and morphology, not `imageproc` (it works on `u8` buffers, has no Otsu on part of a histogram, and its Scharr gives `i16` from `u8`). | design 5.3, 10.1 |
| D-41 | Reference level (design 5.1a): the roll film base estimate sets the reference level only for negatives. Slides always use the 98th percentile of `Y`, because the slide roll film base is the dark rebate and would mark the image highlights as backlight. | design 5.1a |
| D-42 | Holder mask (design 5.2): no saturation test. On the real proxies the holder covers 17–37% of the scan, but `S < 0.15` kept only 0.1–1%: pixel noise at a luminance of about 0.001 gives S of 0.2–0.3 even after the color cast is removed. White balance does not help: real input is already balanced (D-29). Without the test the holder mask covers 19% (C-41 rolls) and 38% (B&W roll). Risk: where the holder touches the image area, dense dark image parts can join the holder mask. | design 5.2 |
| D-43 | Backlight factor (design 5.3, 9): 2.5 × the reference level for negatives (`backlight_factor`), 1.5 for slides (`slide_backlight_factor`). When the rebate covers less than 10% of the scan, the 90th percentile falls inside the image (up to 1.8× below the film base), so 1.5 × reference was below the film base and the rebate ring was marked as backlight (`bw-35mm-xp2-01/06`: film base off by 0.2 density). Real backlight is 3.5–6× the film base on all 24 frames. A slide reference is its image highlights, close to the backlight, so slides keep 1.5. | design 5.3, 9 |
| D-44 | Negative holder threshold (design 5.2): in density, 75% of the way from the reference level to the holder level (0.5th percentile of `Y`), not 25% of the reference level. On `bw-35mm-ortho400-01` a dense sky (1.1–1.5 density above the base) touches the holder, and the old threshold (0.6 above the base) put the sky into the holder mask. The holder is about 2.5 density above the base on the real scans. The holder mask is now 14% (C-41), 35% (`xp2`), 3% (`ortho400`); a thin band at the holder edge is no longer in it, but on negatives that band goes dark → bright inward and gives no edge points. | design 5.2 |
| D-45 | New test roll `bw-35mm-ortho400-01`: 4 frames (01, 03, 04, 06; about 11 MB, dataset about 72 MB). It has the case that D-33 lists as missing: the holder touches the image area (top and bottom of every frame). Also dense skies that touch the holder and large thin areas near the base. The proxies have the D65 white balance (D-31). Frames 02 and 05 of the scans were not added, to keep budget for E-6 and 120 rolls. | 8 (M0), D-33 |
| D-46 | Edge search depth (design 5.6): the first-pass window starts at the first pixel outside `holder_mask` and is `rebate_max + tan(max_rotation) × 0.4 × side_length + 10 px` deep, but not past the scan center. `rebate_max` = 25% (`edge_search_depth`) of the proxy size along the scan line. "25% of the scan line length" (border to center) gave 83 px on a real proxy, less than the 35mm top/bottom rebate (about 135 px), and missed rotated edges on the test scenes. Real proxy, top side: 167 + 49 + 10 = 226 px. The second-pass window (±2%) uses the same proxy size. | design 5.6, 9 |
| D-47 | Sub-pixel edge position (design 5.6 step 7): the density gradient still finds and validates the candidate pixel (sign, `G_min`), but the sub-pixel position is where the linear luminance crosses the middle of the levels 3 px before and after the peak, not a parabola on the density gradient. Pixel averaging is linear, so in density an edge moves toward its dark side: on rotated synthetic frames −0.15 px (negatives) and +0.25 px (slides), and one slide line was 0.307 px off. With the linear crossing all synthetic lines are within 0.1 px. | design 5.6 |
| D-48 | Synthetic dark-shadow scene: the shadow band (straight border, 25 px inside the right image edge) covers only about 30% of the side. A straight shadow border along the full side has no rebate → image transition with a valid gradient, so no rule of the design can tell it from the image edge. | design 5.6, 11.3 |
| D-49 | Rectangle rule: the image area is a rectangle, so the four side lines must be at about 90° to each other (opposite sides parallel, adjacent sides perpendicular). Other arrangements are not possible. A side line that breaks this rule is a wrong edge, even if it has a high inlier ratio. The independent fit of each side (design 5.7) breaks this rule on the real proxies: some sides of a frame fit the image edge exactly, others in the same frame have wrong angles or positions. M2-02b adds the constraint to the line fit. | design 5.7, 5.8 |
| D-50 | Two more rules against picture content (M2-02b). Angle gate: the side lines are roughly parallel to the holder edges, so RANSAC rejects sample lines whose angle differs from the reference by more than a tolerance (reference: the holder edge when it can be measured, else the scan axis with ±7°). The holder angle is only a gate and never gives the rotation. Outer rebate ring: the side lines are near the holder or the scan border, so only rebate components that touch `holder_mask`, `backlight_mask`, or the scan border give transitions; thin picture areas in the middle (for example trees) give none. No fixed distance limit, because the rebate width differs between sides. Does not fix a rebate mask that covers thin areas touching the ring (open item of M2-01). | design 5.6, 5.7 |

## Progress

Agents tick a prompt when it is done and add a short note if something stays open.

### M0 — Foundation

- [x] [M0-01 Cargo workspace and toolchain](prompts/m0-foundation/01-workspace-and-toolchain.md) — `iced` is pinned in `[workspace.dependencies]` but no crate uses it yet; the cargo lint `unused_workspace_dependencies` is set to `allow` until all pinned crates are used.
- [x] [M0-02 CI workflow](prompts/m0-foundation/02-ci-workflow.md) — CI is green on Linux, Windows, and macOS. `actionlint` was not run.
- [x] [M0-03 Shared image type and RAW decode spike](prompts/m0-foundation/03-image-type-and-raw-decode-spike.md) — `rawler` 0.8 decodes X-T4 X-Trans RAF files (bilinear demosaic, a little soft). The preview is green because white balance is 1.0 in camera RGB (expected). EXIF orientation is not applied yet. `cargo deny` was not run (not installed).
- [x] [M0-04 First iced window with a decoded image](prompts/m0-foundation/04-app-image-window.md) — Tested on Linux by the user: open from the command line, zoom, pan, and responsive UI during decode work with `wgpu` and `ICED_BACKEND=tiny-skia` (slower, as expected). Drag and drop works under X11 only, not on Wayland (see D-21). Windows and macOS are not tested (CI only builds them). The preview uses nearest-pixel downscale and a plain 2.2 gamma.
- [x] [M0-05 Canvas prototypes and iced_audio check](prompts/m0-foundation/05-canvas-prototypes.md) — Histogram, curve editor, and crop overlay are `canvas::Program` types in `crates/app/src/widgets/`, with the demo `widgets_demo`. `iced_audio` 0.17.1 supports iced 0.14 from crates.io (see `notes/iced-audio.md`); it is not added yet. Dragging is smooth on Linux (checked by the user). Open: the curve uses straight segments until the real curve exists in `core`; the crop clamps only the unrotated rectangle to the image.
- [x] [M0-06 Shader widget prototype](prompts/m0-foundation/06-shader-widget-prototype.md) — `shader_demo` shows an `Rgba32Float` test pattern with the iced `Shader` widget and zooms with the mouse wheel. Findings for M7 in `notes/shader-widget.md`: the texture lives on the iced device, and `Device`/`Queue` are `Clone`, so the `gpu` crate can share it without `unsafe`. Tested on Linux by the user: pattern, wheel zoom, and window resize work. Windows and macOS are not tested (CI only builds them).
- [x] [M0-07 First release workflow (unsigned packages)](prompts/m0-foundation/07-release-workflow-alpha.md) — `.github/workflows/release.yml`; packaging files in `packaging/`, the MSI source in `crates/app/wix/main.wxs` (cargo-wix looks in the package folder), the app icon from `icon/`. Version set to `0.0.1-alpha.2` for the test tag. The `v0.0.1-alpha.2` run builds all three platforms. Open: `actionlint` and `appstreamcli` were not run locally; the MSI has no icon and no license page.
- [x] [M0-08 Test dataset layout and proxy tool](prompts/m0-foundation/08-test-dataset-layout-and-proxy-tool.md) — Types in `tools/testdata`, tool `tools/make-proxies`, layout and budget in `testdata/README.md` (see D-25). Tested on 12 X-T4 RAFs: 2.6–2.8 MB per proxy, 7 s, about 700 MB memory per parallel decode. In-camera 8-bit TIFFs are refused (the decoder reads only 16-bit linear TIFF). Rolls from 3 films, split in chunks of 9 frames: `c41-35mm-portra160-01`…`04` (33 frames), `c41-35mm-xtra400-01`…`02` (12 frames), `bw-35mm-xp2-01`…`02` (11 frames), 56 frames, 141 MB, no annotations yet. Reduced to 4 rolls and 24 frames, 61 MB (D-33). No 120 and no E-6 (see D-26).
- [x] [M0-09 Annotation tool for reference crops](prompts/m0-foundation/09-annotation-tool.md) — Tool `tools/annotate` (bin `annotate`). The crop overlay and the preview come from the `inverso-app` library target (no new crate). A frame counts as annotated from its first change. Annotations hold only the crop and the fine rotation (D-27). Open: the end-to-end annotation of one roll is done in the M2-08 review (D-28).
- [x] **Manual step:** make proxies for at least 5 rolls (35mm and 120; C-41, B&W, E-6; reduced by D-26 to 35mm C-41 and B&W). Done: 4 rolls, 24 frames (see M0-08 and D-33). The annotations come from the detection and are reviewed in M2-08 (D-28). Include the cases of `inverso-frame-detection.md` 11.1: holder visible on all sides, holder touching the image area on one side, underexposed and overexposed frames, dark image edges. Needed before M2.

### M1 — C-41 engine on the command line

- [x] [M1-01 Complete decoding and linearization](prompts/m1-c41-cli/01-io-decoding-and-linearization.md) — One entry point `inverso_io::decode` (RAW, DNG, TIFF 8/16/32-bit gray/RGB, JPEG). Sample X-T4 RAF: daylight multipliers R 2.08, B 1.47 (D-29). Linear DNG is tested only with a synthetic file: `rawler` 0.8 cannot write a linear DNG, and no real one exists. The mosaic DNG test converts the user's RAF with `rawler`. LUT-based ICC profiles are refused (D-30). EXIF orientation is still not applied. New dependency `lcms2` (MIT); `cargo deny check licenses` passes.
- [x] [M1-02 Flat-field correction and resampling](prompts/m1-c41-cli/02-core-flat-field-and-resample.md) — `FlatField` keeps a 512 px map (downscale + box blur radius 2, 99.9th percentile per channel, divisor clamped at 0.01, aspect tolerance 1%). The flat-field photo uses the normal decoder: the per-channel normalization makes its exposure and white balance irrelevant. `downscale` moved from `tools/make-proxies` to `inverso-core`. 24 MP timing (release): map 36 ms, apply 112 ms, downscale 21 ms.
- [x] [M1-03 Film base, density, and roll percentiles](prompts/m1-c41-cli/03-core-film-base-and-density.md) — Base: per-frame sample (rect median or 99.5th percentile), roll median without frames outside median ± 3·1.4826·MAD. Density histogram: 7000 fixed bins over −1..6 (0.001 step). End points 0.1% / 99.8%. `C41Params` field layout is not final until M1-06 sets the project file format. Synthetic negative helper behind the `test-utils` feature.
- [x] [M1-04 Final tone curve and output color conversion](prompts/m1-c41-cli/04-core-tone-curve-and-output-color.md) — `ToneCurve` = `FilmicCurve` (contrast 1–8, toe, shoulder, pivot; linear middle with power roll-offs) then a monotone cubic spline (PCHIP tangents) through the user points, applied to the filmic output. 4096-entry `ToneLut`. Order: curve per channel in camera RGB, curve output read as sRGB-encoded and decoded to linear, then one camera → XYZ → output matrix, clip, encode (`OutputTransform`). `OutputColorSpace` has only `Srgb`; P3, Adobe RGB, and ProPhoto (D50) matrices are constants in `color`. Open: default curve values (contrast 1.5, toe/shoulder 0.5) are not tuned on real frames; hue shift of the two orders was not compared on real scans.
- [x] [M1-05 16-bit TIFF export with ICC profile](prompts/m1-c41-cli/05-io-tiff16-export-with-icc.md) — `inverso_io::export_tiff16(image, space, path, sources, options)`: Deflate (default) or LZW with the horizontal predictor, or no compression. The ICC profile is the `lcms2` built-in sRGB (v4), cached per color space. Write to a hidden temporary file in the same folder, sync, then rename. The source check is in `export_tiff16` (argument `sources`, paths compared after `canonicalize`), because it is the only function that writes the file, so no caller can skip it. Checked by the user in GIMP: profile "sRGB built-in" detected, 16-bit, smooth ramps. Open: the Windows rename is checked only by CI.
- [x] [M1-06 Project model and roll engine](prompts/m1-c41-cli/06-project-model-and-engine.md) — `inverso_project::{save, load}` (format D-37) and `inverso_engine::Engine` with `analyze`, `render`, `export` (memory limit D-36). New dependency `toml` 1.2 (MIT/Apache-2.0); `cargo deny` was not run (not installed). Export file name = scan file name with `.tif` (templates come in M8). Open: `render` decodes the flat field again on each call; the output color space is fixed to sRGB until M8.
- [x] [M1-07 CLI `convert` command](prompts/m1-c41-cli/07-cli-convert-command.md) — `convert` with input files or `--project` (D-39); roll `rotation` added to the project format (D-38). `inverso_io::has_supported_extension` (TIFF, JPEG, and the `rawler` RAW list) selects the files of an input folder. Library logs show only warnings; `-v`/`-q` set the level of the Inverso crates. Ctrl-C during the analysis takes effect only after the analysis (the engine `analyze` has no cancel flag); a second Ctrl-C quits at once (exit 130). New dependencies `indicatif`, `ctrlc`, `assert_cmd` (MIT or MIT/Apache-2.0); `cargo deny` was not run (not installed). Hidden files (for example macOS `._*`) in an input folder are skipped. Checked by the user on the real roll `bw-35mm-xp2` (11 X-T4 RAF files, XP2 as C-41): it works with `--crop 0.12,0.15,0.71,0.72`. Without a crop the results are dark and teal, because the holder and the bare light set the density end points; a manual crop is necessary until the automatic crop (M2). Open: the default curve gives quite high contrast (not tuned yet, see M1-04); thin frames stay dark because the end points are shared by the roll.

### M2 — Automatic frame detection

- [x] [M2-01 Detection proxy, parameters, and masks](prompts/m2-frame-detection/01-proxy-and-masks.md) — `Proxy`, `Mask`, `frame_masks`, `DetectParams` (serde, all design 9 fields), `Polarity`, `FrameFormat`; synthetic scenes in `test_scene.rs` (`#[cfg(test)]`). Real proxies: backlight at most 3.1% of the proxy (24 frames), so the 90th percentile reference stays. Design changes D-40 to D-44; new test roll `bw-35mm-ortho400-01` (D-45). Masks checked on all 24 real proxies (as negatives): holder 19% (C-41) and 38% (B&W), backlight 0–1.3%, film base consistent within each roll. Open: the rebate covers up to 78% of some frames (probably thin image areas within 0.08 density of the base; check with the M2-06 debug images); the film base density varies by up to 0.27 between frames of one roll (`portra160-01`: 0.78–1.05). The test rolls are old scans, probably without locked exposure (the user now locks it): on the frames with backlight, the backlight level changes by up to 0.09 density within a roll, and film base minus backlight is almost constant (`xtra400-01`: 0.729–0.738), so the masks look correct. Check `portra160-01/04` (about 0.09 off its roll) in the M2-06 debug images. Risk for M2-05: the roll film base (0.08 density rebate tolerance) can miss the rebate on these test rolls, because exposure moves the base by up to 0.09 density. Options: scale the roll base by the frame backlight level when one is visible, or rescan the test rolls with locked exposure. Open, for slides (no real E-6 yet, D-26): the 98th percentile reference becomes the backlight level when the backlight covers more than 2% of the proxy (then no backlight is found); a mount that covers more than 30% of the scan is not separated from the rebate (it becomes the dark area); without a dark rebate (mount), Otsu still splits the image area into a false "rebate".
- [x] [M2-02 Oriented gradients, scan lines, and line fit](prompts/m2-frame-detection/02-gradients-scanlines-fit.md) — `Gradients` (Scharr, `edge_strength` with the polarity sign rule), `scan_side` (`EdgeCandidate`, `SideEdges` with `lines_without_rebate`), `fit_side` (`Line`, `SideFit`; RANSAC with a fixed-seed SplitMix64, total least squares). New `Side` enum. Design changes D-46 (search depth), D-47 (linear sub-pixel position), D-48 (shadow test scene). All synthetic lines within 0.1 px (target 0.3). Not checked on the real proxies (M2-06 debug images). Note: scan lines near a corner can pass outside the image area and find the next side; the line fit rejects them as outliers.
- [ ] [M2-02b Rectangle constraint, angle gate, and outer rebate ring](prompts/m2-frame-detection/02b-rectangle-constraint.md) — rules D-49 (all side lines at about 90° to each other) and D-50 (angle gate relative to the holder, transitions only from the outer rebate ring).
- [ ] [M2-03 Rotation, holder-limited sides, and crop rectangle](prompts/m2-frame-detection/03-rotation-and-crop-geometry.md)
- [ ] [M2-04 Aspect ratio check and confidence](prompts/m2-frame-detection/04-aspect-and-confidence.md)
- [ ] [M2-05 Roll consensus and second pass](prompts/m2-frame-detection/05-roll-consensus-and-second-pass.md)
- [ ] [M2-06 Debug images and `inverso-cli detect`](prompts/m2-frame-detection/06-debug-output-and-cli-detect.md)
- [ ] [M2-07 Engine and CLI integration of frame detection](prompts/m2-frame-detection/07-engine-and-cli-integration.md)
- [ ] [M2-08 Dataset metrics for frame detection](prompts/m2-frame-detection/08-dataset-metrics.md)
- [ ] **Manual step:** review and correct the detection proposals of each roll in `annotate`, then commit the `annotations.json` files (M2-08 explains how).

### M3 — Basic GUI

- [ ] [M3-01 App architecture, screens, and settings storage](prompts/m3-basic-gui/01-app-architecture-and-settings.md)
- [ ] [M3-02 Roll import and roll settings screen](prompts/m3-basic-gui/02-import-and-roll-settings.md)
- [ ] [M3-03 Analysis with progress](prompts/m3-basic-gui/03-analysis-progress.md)
- [ ] [M3-04 Roll grid](prompts/m3-basic-gui/04-roll-grid.md)
- [ ] [M3-05 Single-frame view (read-only)](prompts/m3-basic-gui/05-single-frame-view.md)
- [ ] [M3-06 Project save/load and first public pre-release](prompts/m3-basic-gui/06-project-save-load-and-prerelease.md)

### M4 — Small corrections

- [ ] [M4-01 Per-frame overrides, undo/redo, copy/paste](prompts/m4-corrections/01-overrides-undo-copy-paste.md)
- [ ] [M4-02 Editable crop overlay](prompts/m4-corrections/02-editable-crop-overlay.md)
- [ ] [M4-03 Film base swatch and eyedropper](prompts/m4-corrections/03-film-base-swatch-eyedropper.md)
- [ ] [M4-04 Density histograms with draggable markers](prompts/m4-corrections/04-density-histograms-with-markers.md)
- [ ] [M4-05 Tone curve editor](prompts/m4-corrections/05-tone-curve-editor.md)
- [ ] [M4-06 Per-frame correction sliders](prompts/m4-corrections/06-per-frame-correction-sliders.md)

### M5 — B&W, E-6, and 120

- [ ] [M5-01 B&W negative pipeline](prompts/m5-bw-e6-120/01-bw-pipeline.md)
- [ ] [M5-02 E-6 slide pipeline](prompts/m5-bw-e6-120/02-e6-pipeline.md)
- [ ] [M5-03 Frame detection on B&W and E-6 rolls](prompts/m5-bw-e6-120/03-detection-bw-e6.md)
- [ ] [M5-04 120 formats and automatic aspect ratio](prompts/m5-bw-e6-120/04-format-120-and-auto-aspect.md)

### M6 — Dust removal and manual orientation

- [ ] [M6-01 Dust and scratch detection](prompts/m6-dust-orientation/01-dust-detection.md)
- [ ] [M6-02 Shape filter and dust mask](prompts/m6-dust-orientation/02-dust-shape-filter-and-mask.md)
- [ ] [M6-03 Inpainting and engine integration](prompts/m6-dust-orientation/03-inpainting-and-engine.md)
- [ ] [M6-04 Dust UI: mask overlay, brush, per-frame switch](prompts/m6-dust-orientation/04-dust-ui.md)
- [ ] [M6-06 Orientation UI and roll mirror](prompts/m6-dust-orientation/06-orientation-ui.md)
- [ ] [M6-07 Dust metrics](prompts/m6-dust-orientation/07-dust-and-orientation-metrics.md)
- [ ] **Manual step:** annotate the full-resolution dust tiles (M6-07 explains how).

### M7 — Optional GPU processing

- [ ] [M7-01 GPU context, Off/Auto/On setting, CPU fallback](prompts/m7-gpu/01-gpu-context-and-setting.md)
- [ ] [M7-02 GPU pixel pipeline shaders](prompts/m7-gpu/02-gpu-pixel-pipeline-shaders.md)
- [ ] [M7-03 GPU dust detection](prompts/m7-gpu/03-gpu-dust-detection.md)
- [ ] [M7-04 GPU vs CPU comparison tests](prompts/m7-gpu/04-gpu-cpu-comparison-tests.md)
- [ ] [M7-05 GPU output in the Shader widget, with image fallback](prompts/m7-gpu/05-shader-widget-display-and-fallback.md)

### M8 — Metadata and full export

- [ ] [M8-01 Roll metadata model and form](prompts/m8-metadata-export/01-metadata-model-and-roll-form.md)
- [ ] [M8-02 Local preset library with autocomplete](prompts/m8-metadata-export/02-preset-library-autocomplete.md)
- [ ] [M8-03 EXIF and XMP writer](prompts/m8-metadata-export/03-exif-xmp-writer.md)
- [ ] [M8-04 Export formats and color spaces](prompts/m8-metadata-export/04-export-formats-and-color-spaces.md)
- [ ] [M8-05 Export pipeline: file name templates, resize, presets](prompts/m8-metadata-export/05-export-pipeline-templates-presets.md)
- [ ] [M8-06 Export UI](prompts/m8-metadata-export/06-export-ui.md)

### M9 — Distribution

- [ ] [M9-01 Linux AppImage, complete](prompts/m9-distribution/01-linux-appimage.md)
- [ ] [M9-02 Windows MSI, complete](prompts/m9-distribution/02-windows-msi.md)
- [ ] [M9-03 macOS app bundle and DMG (ad-hoc signed)](prompts/m9-distribution/03-macos-app-and-dmg.md)
- [ ] [M9-04 Release publish job, complete](prompts/m9-distribution/04-release-publish-complete.md)
- [ ] [M9-05 Release candidates and v1.0.0](prompts/m9-distribution/05-release-candidates-and-v1.md)

## Open items

- "Advanced" panel for the detection parameters (`inverso-frame-detection.md` 9): no prompt yet. The parameters are stored in the roll settings from M2-07.
- File drag and drop on Wayland: blocked by winit (no Wayland drop events in 0.30). Check again when iced moves to a newer winit.
