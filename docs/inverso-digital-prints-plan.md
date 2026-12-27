# Development plan: digital prints in Inverso

**Date:** 2026-12-23
**Inverso version:** 1.0.0, commit `c52c7dc`
**Needs:** tag `v0.1.2-inverso.1` of the spektrafilm-rs fork (see `spektrafilm-rs-fork-plan.md`)

The numbers of the milestones and decisions continue from the current documents. The last ones there are M9 and D-206.

---

## 1. Goal

Inverso gets a second work area for digital photos. The user selects a film and a paper. Then the app simulates the film exposure, the development, and the print.

The name of the area is **Digital prints**. In this document, a **session** is a group of digital photos with one set of print settings.

### Scope

- Input: RAW, DNG, TIFF, JPEG, and PNG files from digital cameras.
- 31 profiles: 22 films and 9 print materials.
- Live preview, session settings, and changes for each photo.
- Batch export with the current export presets, in sRGB, Display P3, or Adobe RGB.
- Suggested film and paper combinations.
- A command for `inverso-cli`.

### Not in scope

- Frame detection, film base, dust removal, and flat field for digital photos
- Local corrections, masks, and lens corrections
- New film profiles
- A catalog

---

## 2. Architecture

### Main rules

1. **The roll workflow does not change.** All current tests must pass with no change to their expected results.
2. **Digital photos do not use `FilmType`.** `FilmType` tells how to convert a scan. A digital photo has no film base, no rebate, and no holder. A new value would add exceptions to the detection, the dust removal, and the project file.
3. **Only one crate knows the fork.** The other crates use only the types of Inverso. Thus you can replace the simulation engine later.
4. **The CPU engine is the reference** for the export, as in the current pipeline.

### Crates

| Crate | Change |
|---|---|
| `inverso-print` (new) | Contains the film engine: list of films, print settings, preview LUT, and full render. It is the only crate that depends on the fork. |
| `inverso-io` | "As shot" white balance, EXIF orientation, PNG input |
| `inverso-project` | New session model and session file |
| `inverso-engine` | Session operations: load, preview, thumbnails, export |
| `inverso-gpu` | One new shader that applies a 3D LUT |
| `inverso-cli` | New command `print` |
| `inverso-app` | New screens and controls |

### Dependencies on the fork

```toml
spektrafilm-core = { git = "https://github.com/MedaiP90/spektrafilm-rs", tag = "v0.1.2-inverso.1", features = ["embedded-data"] }
```

- Add the repository to `allow-git` in the `[sources]` section of `deny.toml`. The present setting `unknown-git = "deny"` refuses it.
- Dependabot must not update the fork automatically.
- `unsafe_code = "forbid"` of the workspace applies only to the crates of Inverso. The fork contains unsafe code on macOS and for the GPU.

---

## 3. Processing pipeline

```text
decode → white balance → camera RGB to linear ProPhoto → orientation and crop → exposure
       → film → paper → scan → output color space → export
```

### 3.1 White balance

The current decoder uses a fixed daylight white balance for RAW files (D-29). That is correct for film scans, but not for digital photos.

1. Add an option to the decoder: `WhiteBalance::Daylight` or `WhiteBalance::AsShot`.
2. Keep `Daylight` as the default. The roll workflow uses it.
3. Read the "as shot" multipliers from `wb_coeffs` in `rawler`.
4. If the file has no valid "as shot" values, use `Daylight` and give a warning.
5. The camera matrix contains the inverse of the daylight multipliers. For "as shot", the neutral color of the scene must become the D65 white. Do not use the same matrix calculation without a check.

**Tungsten films:** the film profile does its own white balance. Give all films a neutral input image.

### 3.2 Orientation

The current code does not read the EXIF orientation. For a digital photo, the camera knows the correct orientation.

1. Read the EXIF orientation in `inverso-io` and put it in `DecodedFrame`.
2. Use it only in the print workflow.
3. Do not use the automatic turn of the roll workflow (D-27).

### 3.3 Exposure

The simulation expects a mid-gray of 0.18 in linear light.

- **Auto exposure:** `inverso-print` measures the photo one time on a small proxy. It gives an exposure value in stops.
- **Exposure control:** the user adds or subtracts stops.
- Apply both values before the film. Set `camera.auto_exposure` of the fork to off. Otherwise the preview and the export can have different brightness.

### 3.4 Input files

| File | Quality | Rule |
|---|---|---|
| RAW, DNG | Best | Linear data from the sensor |
| TIFF, PNG | Depends on the file | Use the ICC profile. Without a profile, use sRGB. |
| JPEG | Lower | Convert from the ICC profile or sRGB. Show a warning: the camera already applied a tone curve. |

### 3.5 Output path

Select the path from the `type` field of the film:

| Film | Path |
|---|---|
| Color negative | Print. The default paper is the `target_print` of the film. |
| Kodak Double-X 5222 | Print on Kodak 2302 |
| Provia 100F, Velvia 100, Ektachrome 100, Kodachrome 64 | Direct scan, no paper |
| Kodak Tri-X 7266 (reversal) | Direct scan, no paper |

**Warning:** a print of a positive film gives an inverted image. The UI must hide the paper list for these films.

### 3.6 Output color space

The first version has three output color spaces: **sRGB, Display P3, and Adobe RGB**. Fork task F-13 adds the last two.

1. Send the name of the color space to the fork. It makes the image and compresses saturated colors to the limits of that space.
2. Get linear values from the fork. Set `output_cctf_encoding` to `false`.
3. Encode the values with `OutputColorSpace::encode` of `inverso-core`.
4. Export with the current code. It adds the correct ICC profile.

| `OutputColorSpace` of Inverso | Name in the fork |
|---|---|
| `Srgb` | `sRGB` |
| `DisplayP3` | `Display P3` |
| `AdobeRgb` | `Adobe RGB (1998)` |
| `ProPhoto` | Not available in this mode |

**Why this is useful:** a test used random saturated colors with Portra 400 on Portra Endura. Of these colors, 25% were outside sRGB, 10% were outside Adobe RGB, and 7% were outside Display P3.

**Warning:** do not make the Display P3 or Adobe RGB image from the finished sRGB image. The additional colors are already lost there.

**Preview:** the preview always uses sRGB. Show the note "Preview in sRGB" when the export color space is different. If an export preset uses ProPhoto, ask the user to select another space.

### 3.7 Preview

The full engine is too slow for live controls. Measured on 2 CPU cores with no GPU:

| Operation | Time |
|---|---|
| Full engine, 24 MP, with grain and halation | 39 s |
| Prepare the engine for a film and a paper | 0.1 s |
| Make a LUT with 33 points per side | 0.07 s |
| Make a LUT with 65 points per side | 0.6 s |

Use a 3D LUT for the preview:

1. When the user moves a control, make a LUT with 33 points.
2. When the control stops, make a LUT with 65 points.
3. Apply the LUT to the proxy on the GPU. Use the CPU if there is no GPU.

**LUT input:** linear ProPhoto with the ACEScct log curve. Use only the curve values from 0 to 0.72. This range ends 5.4 stops above mid-gray, and it gives a smaller error than the full range.

| LUT, Portra 400 | Mean error (of 255) | Maximum error |
|---|---|---|
| 33 points, full range | 1.0 | 7.9 |
| 33 points, range 0 to 0.72 | 0.6 | 4.9 |
| 65 points, range 0 to 0.72 | 0.2 | 1.6 |

**Effects that a LUT cannot contain:** grain, halation, glare, and blur use adjacent pixels or random values.

- The preview shows the label "Colors only" while it uses the LUT.
- A button **"Preview effects"** renders the visible area at 100% with the full engine.
- The render area must be larger than the visible area. The border must be as wide as the largest halation blur.
- A new change of a control cancels the render. After a zoom or a pan, the new visible area renders automatically (D-276).

### 3.8 Export

- Use the full engine at full resolution, not the LUT.
- Export one photo at a time. One 24 MP photo used 2.4 GB of memory in the test. The current limit of 4 parallel frames is too high.
- Reuse the current export code: formats, ICC profiles, file names, and temporary files.
- Never replace an input file. The current export function already has this check.
- Check for a cancel between the steps of the engine. If one step takes more than 5 s, add a cancel check to the fork.

---

## 4. Data model

### 4.1 Session file

Use a separate file, `prints.inverso.toml`, with its own `schema_version`. Do not put sessions in `roll.inverso.toml`.

```toml
schema_version = 1
engine = "spektrafilm-rs 0.1.2-inverso.1"

[print]
film = "kodak_portra_400"
paper = "kodak_2383"
exposure = 0.0
temperature = 0.0
tint = 0.0
print_exposure = 0.0
filter_magenta = 0.0
filter_yellow = 0.0
grain = 1.0
halation = 1.0
film_format = "35mm"

[[photos]]
path = "DSCF0123.RAF"
rotation = -0.5
mirror = true
orientation = "cw90"

[photos.crop]
x = 0.05
y = 0.1
width = 0.9
height = 0.8

[photos.print]
exposure = 0.5
```

- Store the engine version. If the version is different, show a message: the colors can change.
- Use the profile names of the fork as film IDs.
- The color space is not in this file. It is an export setting.
- If a film ID is unknown, show an error for the session. Do not select another film silently.

### 4.2 Two levels of settings

The session has the settings. A photo stores only its differences. This is the same rule as for rolls.

### 4.3 Suggested combinations

The user sees all 9 papers and print films for each negative film. The app marks the good combinations. It never hides or blocks a paper for a negative film.

**Paper list:** each paper has one label. The labels come from measurements, not from taste.

| Label | Rule |
|---|---|
| **Recommended** | The `target_print` of the film. Kodak 2302 for Double-X. |
| **Strong color cast** | Double-X on all papers except Kodak 2302. Show a warning. |
| **Black and white** | Kodak 2302 with a color film |
| **Cinema** | Kodak 2383 or Kodak 2393 |
| **More contrast** | Contrast at least 11% higher than the recommended paper |
| **Similar** | All other papers |

Use the first rule that applies, from top to bottom. No color paper had clearly less contrast than the recommended paper, so there is no label for that case.

**Example, measured for Portra 400:**

| Paper | Contrast | Label |
|---|---|---|
| Kodak Portra Endura | Reference | Recommended |
| Fujifilm Crystal Archive Type II | +4% | Similar |
| Kodak Supra Endura | +5% | Similar |
| Kodak Ektacolor Edge | +19% | More contrast |
| Kodak Ultra Endura | +22% | More contrast |
| Kodak Endura Premier | +32% | More contrast |
| Kodak 2383 | −4%, deeper blacks | Cinema |
| Kodak 2393 | −1%, deepest blacks | Cinema |
| Kodak 2302 | −33% | Black and white |

Contrast is the difference in sRGB value between one stop below and one stop above mid-gray. All color films gave a usable gray on all color papers: the largest difference between the channels was 19 of 255.

**Suggested sets:** a new session shows a short list of film and paper sets. The user can ignore it.

| Set | Film | Paper |
|---|---|---|
| Portrait | Portra 400 | Kodak Portra Endura |
| Everyday, warm | Gold 200 | Kodak Portra Endura |
| Landscape | Ektar 100 | Kodak Portra Endura |
| Vivid slide | Velvia 100 | None |
| Classic slide | Kodachrome 64 | None |
| Cinema, daylight | Vision3 250D | Kodak 2383 |
| Cinema, night | Vision3 500T | Kodak 2383 |
| Black and white | Double-X 5222 | Kodak 2302 |

This list is a proposal from the usual purpose of each film. Change it after your prints in M10.

### 4.4 Controls

| Group | Control | Range | Default |
|---|---|---|---|
| Film | Film | 22 films | Portra 400 |
| Film | Exposure | −3 to +3 stops | 0 |
| Film | White balance: temperature and tint | As in the roll workflow | As shot |
| Print | Paper | 9 materials | From the film |
| Print | Print exposure | −2 to +2 stops | 0 |
| Print | Magenta filter, yellow filter | −30 to +30 CC, step 1 | 0 |
| Effects | Film and paper effects (D-275) | On, off | On |
| Effects | Film format | 35mm, 6x4.5, 6x6, 6x7, 6x9 | 35mm |
| Effects | Grain | 0 to 200% | 100% |
| Effects | Halation | 0 to 200% | 100% |

The film format changes the size of the grain and the halation in the image.

The controls work as in a normal photo editor, not as in a darkroom. A positive value gives more of what the name says: a brighter, warmer, more magenta, or more yellow print.

---

## 5. User interface

Follow the current design: dark only, analog photography look, and the helpers in `theme.rs`.

### 5.1 Start screen

Add the button **"Print digital photos…"** next to **"New roll"**. "Open project…" opens the two file types.

### 5.2 Session screen

This screen is similar to the roll grid:

- Thumbnails that show the printed photos
- Multiple selection, and copy and paste of settings
- A side panel with the session settings
- No "Check" badge and no analysis step

### 5.3 Print view

This screen shows one photo:

- A large image with zoom and pan
- The controls of section 4.4 in the groups **Film**, **Print**, and **Effects**
- Crop, rotation, and quarter turns with the current crop overlay
- A before and after switch (digital photo and print)
- **"Apply to session"** for each value
- Undo and redo

For a positive film, hide the paper, the print exposure, and the filters.

**Paper list:** show the recommended paper first. Then show the other papers, sorted by label. Show the label next to the name.

### 5.4 Film list

Show the suggested sets (4.3) at the top. Below them, group the films: color negative, slide, black and white, and cinema. Show the name only. Do not use the logos of Kodak or Fujifilm.

---

## 6. Metadata

- Keep the original EXIF data of the digital photo: camera, lens, date, and exposure.
- Do not write the film as the real film of the photo. The photo was not made on film.
- Write the simulation in a description field, for example: "Film simulation: Kodak Portra 400 on Kodak Portra Endura (spektrafilm)".
- The roll metadata form is not used here.

---

## 7. Licenses

| Part | License | Action |
|---|---|---|
| Code of the fork | GPL-3.0 | Inverso has GPL-3.0-or-later. The packages with the fork are under GPL-3.0. |
| Film and paper data | CC BY-SA 4.0 | Give the credit below. |

1. Show this text in the About dialog and in the README:

   ```text
   Film and paper data from spektrafilm by Andrea Volpato
   https://github.com/andreavolpato/spektrafilm
   Licensed CC BY-SA 4.0
   Film engine: spektrafilm-rs by turbasvin, GPL-3.0
   https://github.com/turbasvin/spektrafilm-rs
   ```

2. Add `SPEKTRAFILM_LICENSE.txt` to each package. `cargo-about` finds only the licenses of code, not of data.
3. Add this sentence: "Kodak and Fujifilm are trademarks of their owners. Inverso has no connection with them."
4. Do not use "spektrafilm" in the name of the feature. The author asks for this.

---

## 8. Milestones

Each milestone gives a result that you can use. Each task is the size of one prompt.

### M10 — Print engine on the command line

| Task | Content |
|---|---|
| M10-01 | Make the crate `inverso-print`. Add the fork as a dependency. Check the build on the three systems. |
| M10-02 | Add the film list, the paper list, the output path rule (3.5), and the paper labels (4.3). |
| M10-03 | Add the "as shot" white balance to `inverso-io` (3.1). |
| M10-04 | Add the EXIF orientation and PNG input to `inverso-io` (3.2, 3.4). |
| M10-05 | Add the full render: camera RGB to output image, with exposure (3.3) and the three color spaces (3.6). |
| M10-06 | Add the command `inverso-cli print`. |

```sh
inverso-cli print ./photos --film kodak_portra_400 --out ./prints
inverso-cli print ./photos --film kodak_gold_200 --paper kodak_supra_endura --exposure 0.5 --out ./prints
inverso-cli print ./photos --film kodak_ektar_100 --color-space display-p3 --out ./prints
inverso-cli print --list-films
```

**Done when:**
- The command prints a folder of real RAW files from at least two camera brands.
- A render of the test chart agrees with the reference of the fork in the three color spaces.
- `--list-films` shows each film with its papers and labels.
- All current tests pass.

**Stop and decide:** look at the results on at least 20 of your photos. Correct the list of suggested sets. Continue only if you like the colors and accept the export time.

### M11 — Session model and preview engine

| Task | Content |
|---|---|
| M11-01 | Add the session model and `prints.inverso.toml` (4.1, 4.2). |
| M11-02 | Make the preview LUT (3.7). |
| M11-03 | Apply the LUT on the CPU, with tetrahedral interpolation. |
| M11-04 | Apply the LUT in `inverso-gpu`, with an automatic comparison with the CPU. |
| M11-05 | Define the ranges and units of the print filters with test prints. |
| M11-06 | Add session operations to `inverso-engine`: load, preview, thumbnails, and export. |

**Done when:**
- For each film, the preview LUT with 65 points has a mean error of less than 0.5. The maximum error is less than 4.
- A change of the exposure control does not make a new LUT.

### M12 — Digital prints in the app

| Task | Content |
|---|---|
| M12-01 | Add the start screen button and the import. |
| M12-02 | Add the session screen (5.2). |
| M12-03 | Add the print view with the film and print controls, the paper labels, and the suggested sets (5.3, 5.4). |
| M12-04 | Add crop, rotation, and before and after. |
| M12-05 | Add changes for each photo, copy and paste, and undo and redo. |
| M12-06 | Add save, open, and autosave of sessions. |

**Done when:** a user can import 50 photos, select a film, change two photos, close the app, and open the session again.

### M13 — Effects and export

| Task | Content |
|---|---|
| M13-01 | Add the effect controls and "Preview effects" (3.7). |
| M13-02 | Connect the export screen: progress, cancel, and presets. |
| M13-03 | Write the metadata (section 6). |
| M13-04 | Measure and improve the export time. |

**Done when:**
- "Preview effects" shows the same colors as the export. The grain pattern can be different.
- The export of 20 photos needs no more memory than the export of one photo.

**Target for M13-04:** less than 15 s for a 24 MP photo on a desktop CPU with 6 cores. This target is an estimate, not a measurement.

### M14 — Release

| Task | Content |
|---|---|
| M14-01 | Add the credits and licenses (section 7). |
| M14-02 | Update the README, the screenshots, and the changelog. |
| M14-03 | Test all packages on the three systems. |
| M14-04 | Release `v1.1.0-beta.1`, then `v1.1.0`. |

---

## 9. Tests

| Test | Method |
|---|---|
| Roll workflow | All current tests and dataset metrics, with no change |
| White balance | A synthetic camera matrix: a gray object must stay gray |
| Orientation | One small file for each of the 8 EXIF values |
| Output path | Each film: a brighter input must give a brighter output. This test finds inverted images. |
| Colors | The test chart for each film in the three color spaces, compared with the reference of the fork |
| Neutral gray | Each color film on each color paper: the difference between the channels at mid-gray is less than 10 of 255. This test finds a wrong light source. |
| Paper labels | Calculate the contrast again and compare it with the stored label |
| Preview LUT | Random colors, compared with the full engine |
| GPU | Compared with the CPU |
| Session file | Save and load, unknown film, and newer schema version |

Real photos stay on your computer. Put only small synthetic files in the repository.

---

## 10. Risks

| Risk | Action |
|---|---|
| The export is too slow. | Measure it in M10. Then improve the fork, or use its GPU path after a check of halation (fork task F-10). |
| The memory use is too high for large photos. | Export one photo at a time. Show an error before the export if the photo is too large. |
| The colors of a new fork version change old sessions. | Store the engine version in the session file. |
| "As shot" values are missing or wrong for a camera. | Use daylight and show a warning. |
| The grain has a wrong size after a crop or a resize. | Calculate the film size from the crop. Test the same photo at two export sizes. |
| Users think that this mode can improve film scans. | Keep the two workflows separate on the start screen. |
| Upstream stops. | The fork has all necessary code and data. |

---

## 11. Decisions

### Approved decisions

| ID | Decision |
|---|---|
| D-213 | The name of the area is "Digital prints". |
| D-214 | The first version exports sRGB, Display P3, and Adobe RGB. |
| D-215 | The user sees all papers. The app marks the recommended paper and gives the other papers a label. |
| D-216 | Tri-X 7266 stays brighter than the other films (mid-gray 195 of 255, not about 116). The app does not correct it. The user can lower the exposure. |
| D-217 | The project owner tests the three systems, a real GPU, and real photos after the implementation. |

### Proposed decisions

Add these to `docs/README.md` after you approve them.

| ID | Decision |
|---|---|
| D-207 | Digital photos are sessions with their own file, not rolls. `FilmType` does not change. |
| D-208 | Only `inverso-print` depends on the spektrafilm-rs fork, with a fixed tag. |
| D-209 | The preview uses a 3D LUT. The export uses the full CPU engine. |
| D-210 | The decoder has a white balance option. Rolls keep the daylight value of D-29. |
| D-211 | The film and paper data are in the binary. |
| D-212 | The app does not write the simulated film as real film metadata. |

### Open questions

- None at this time.

## 12. Recommended sequence

1. Do the fork plan. All its tasks are necessary, except F-10 and F-11.
2. Do M10.
3. Print at least 20 of your photos and decide.
4. Do M11 to M14.
