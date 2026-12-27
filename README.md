<p align="center">
  <img src="icon/io.github.MedaiP90.Inverso.svg" alt="Inverso icon" width="128" height="128">
</p>

<h1 align="center">Inverso</h1>

<p align="center">
  <a href="https://github.com/MedaiP90/Inverso/actions/workflows/ci.yml"><img src="https://github.com/MedaiP90/Inverso/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
</p>

Inverso has two work areas:

- **Film rolls:** it converts film negatives to positives. You scan the film with a DSLR or mirrorless camera. Then Inverso processes the full roll automatically.
- **Digital prints:** it simulates a film and a paper for photos from a digital camera.

<p align="center">
  <img src="docs/screenshots/roll-grid.png" alt="Roll grid with the frames of one roll" width="49%">
  <img src="docs/screenshots/frame-view.png" alt="Frame view with the corrections" width="49%">
  <img src="docs/screenshots/session-grid.png" alt="Session of digital photos, shown as paper prints" width="49%">
  <img src="docs/screenshots/print-view.png" alt="Print view with the film and print controls" width="49%">
</p>

## Film rolls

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

## Digital prints

You select a film and a paper for a group of digital photos. Inverso then simulates the exposure of the film, its development, and the print on the paper.

**This area is only for digital photos. It does not improve film scans.** Use **New roll** for the scans of your film.

- One group of photos is a **session**. The session has the settings, and each photo can have its own changes.
- You control the exposure, the white balance, the print exposure, and the color filters of the print.
- The simulation adds grain and halation. You set their amount and the film format.
- You can crop, straighten, and turn each photo.
- The app marks the recommended paper of each film. A short list of film and paper sets helps you to start.

<p align="center">
  <img src="docs/screenshots/film-list.png" alt="Film list with the suggested sets at the top" width="49%">
  <img src="docs/screenshots/print-effects.png" alt="Enlarged part of a print with grain and halation" width="49%">
</p>

| Group | Films |
|---|---|
| Color negative | Fujifilm C200, Pro 400H, X-Tra 400. Kodak Ektar 100, Gold 200, Portra 160, Portra 400, Portra 800 (also Push 1 and Push 2), Ultramax 400 |
| Slide | Fujifilm Provia 100F, Velvia 100. Kodak Ektachrome 100, Kodachrome 64 |
| Black and white | Kodak Double-X 5222, Tri-X Reversal 7266 |
| Cinema | Kodak Verita 200D, Vision3 50D, 200T, 250D, 500T |

| Group | Papers and print films |
|---|---|
| Color paper | Fujifilm Crystal Archive Type II. Kodak Ektacolor Edge, Endura Premier, Portra Endura, Supra Endura, Ultra Endura |
| Cinema print film | Kodak Vision 2383, Vision Premier 2393 |
| Black-and-white print film | Kodak 2302 |

The slide films and Tri-X Reversal are positive, so they have no paper.

## Supported film and files

| Area | Film rolls | Digital prints |
|---|---|---|
| Film types | C-41 color negative, black-and-white negative, E-6 slide | 22 simulated films, 9 simulated papers |
| Film formats | 35mm, 120 (6x4.5, 6x6, 6x7, 6x9) | The same formats. They set the size of the grain and the halation. |
| Input files | RAW, DNG, TIFF, JPEG | RAW, DNG, TIFF, JPEG, PNG |
| Output files | TIFF 8/16-bit, PNG 8/16-bit, JPEG | The same formats |
| Color spaces | sRGB, Display P3, Adobe RGB, ProPhoto | sRGB, Display P3, Adobe RGB |

Use RAW or DNG files for digital prints if you can. A JPEG file gives a lower quality, because the camera already applied a tone curve to it.

## Analog metadata

For a film roll, you enter the data of the roll one time: camera, lens, film stock, ISO, lab, and author. The app writes this data into each exported file as EXIF and XMP. Catalog software (for example Lightroom, digiKam, and darktable) then shows the analog camera, not the scanning camera.

## Other features

- **GPU processing** (optional): Off / Auto / On, for film rolls and for digital prints. The CPU pipeline is always available as a fallback.
- **Batch export** with file name templates and export presets.
- **Command-line interface** (`inverso-cli`) for batch processing without the GUI.
- **Color fringe removal** (optional) for color film: removes the chromatic aberration and the purple fringing of the scanning lens. Turn on **Remove color fringes** in the side panel of the roll grid.
- **Flip of the full roll** for film that you scan from the back: **Flip all horizontally** in the same panel.
- **Undo / redo** for all changes.

The color fringe removal and the flip of the full roll are only for film rolls.

## Install

Download the package for your system from the [latest release](https://github.com/MedaiP90/Inverso/releases/latest). The file `SHA256SUMS` in the release has the checksums of all files.

| System | Package |
|---|---|
| Linux (x86_64, glibc 2.35 or later) | `Inverso-<version>-x86_64.AppImage` |
| Windows 10 22H2 or Windows 11 (x86_64) | `Inverso-<version>-x86_64.msi` |
| macOS 13 or later (Apple Silicon only) | `Inverso-<version>-arm64.dmg` |
| Command line only | `inverso-cli-<version>-<system>` archive |

The packages are not signed. Windows and macOS show a warning the first time you open the app. Do the steps below for your system.

### Install on Linux

1. Make the AppImage executable: `chmod +x Inverso-*-x86_64.AppImage`.
2. Start it. You do not have to install it.

To get new versions, use [AppImageUpdate](https://github.com/AppImageCommunity/AppImageUpdate). It finds releases only, not pre-releases.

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

## Quick start

### Film roll

1. **Import.** On the start screen, click **New roll**. Add the scans of one roll with **Add folder…** or **Add files…**. Set the film type and the format. You can also add a flat-field photo. Click **Analyze**.
2. **Review.** The roll grid shows all frames. Frames with a **Check** badge need a look. Double-click a frame to open it. Correct the crop, the colors, the tone curve, or the dust. **Apply to roll** gives a value to all frames. Ctrl+Z (Cmd+Z on macOS) undoes a change.
3. **Export.** In the roll grid, click **Export**. Choose the folder, the format, and the file names. Then start the export.

### Digital prints

1. **Import.** On the start screen, click **Print digital photos…**. Add the photos with **Add folder…** or **Add files…**. Click **Continue**.
2. **Select the film.** In the side panel, click the film. Select a suggested set, or a film. Then you can select another paper. This changes all photos of the session.
3. **Correct a photo.** Double-click a photo to open it. Change the exposure, the colors, or the crop. **Apply to session** gives a value to all photos. The key B shows the digital photo for a comparison.
4. **Look at the effects.** The view shows only the colors. Click **Preview effects** to see the grain and the halation. They stay visible when you zoom or move the photo. A change of a setting goes back to the colors. If you want only the colors, turn off **Film and paper effects**. The export then has no effects too.
5. **Export.** Go back to the session and click **Export**.

The app saves the roll or the session automatically. You can turn this off in **Settings**. To continue later, use **Open project…** on the start screen.

## Files

- **Project file:** `roll.inverso.toml` in the folder of the scans. If the scans come from more than one folder, you choose the folder. The file keeps all settings and corrections of the roll. Your scans do not change.
- **Session file:** `prints.inverso.toml` in the folder of the digital photos. If the photos come from more than one folder, you choose the folder. The file keeps the settings of the session and the changes of each photo. Your photos do not change.
- **App settings and presets:** `settings.toml`, `presets.toml`, and `export-presets.toml` in the config folder:
  - Linux: `~/.config/inverso/`
  - Windows: `%APPDATA%\MedaiP90\Inverso\config\`
  - macOS: `~/Library/Application Support/io.github.MedaiP90.Inverso/`

## Command-line usage

`inverso-cli` works without the GUI. It has four commands:

- `convert`: converts a roll (C-41, B&W, or E-6) to TIFF, PNG, or JPEG files. The default is 16-bit sRGB TIFF.
- `print`: prints digital photos on a simulated film and paper. See [Print digital photos](#print-digital-photos).
- `detect`: finds the rotation and the crop of each frame, without a conversion.
- `defects`: writes the debug images of the dust and scratch detection of a project.

```sh
# All supported files of a folder, sorted by name:
inverso-cli convert ./roll --type c41 --out ./positives

# A B&W roll on 120 film, as JPEG files for the web:
inverso-cli convert ./roll --type bw --format 6x6 --preset "Web JPEG" --out ./web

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
| `--preset <name>` | Export preset: "Archive TIFF", "Hi-res JPEG", "Web JPEG", or a preset saved in the app |
| `--defects <low\|medium\|high>` | Detect and repair dust, hairs, and scratches on all frames |
| `--remove-fringes` | Remove the color fringes of the scanning lens (chromatic aberration and purple fringing) on all frames of a color roll |
| `--metadata <file>` | Roll metadata (camera, lens, film, ISO, author) for the exported files |
| `--gpu <off\|auto\|on>` | GPU processing (default: auto) |
| `--jobs <n>` | Number of worker threads (default: all cores) |
| `-v`, `-vv` / `-q`, `-qq` | More or fewer log messages. `RUST_LOG` overrides them. |

### Print digital photos

`inverso-cli print` simulates a film and a paper for digital photos: RAW, DNG, TIFF, JPEG, and PNG files. It uses the white balance and the orientation from the camera, and sets the exposure automatically.

```sh
# Show the films, and the papers that fit each film:
inverso-cli print --list-films

# All photos of a folder on Portra 400, on its recommended paper:
inverso-cli print ./photos --film kodak_portra_400 --out ./prints

# Another paper, and half a stop more exposure:
inverso-cli print ./photos --film kodak_gold_200 --paper kodak_supra_endura --exposure 0.5 --out ./prints

# Files in Display P3:
inverso-cli print ./photos --film kodak_ektar_100 --color-space display-p3 --out ./prints
```

| Option | Meaning |
|---|---|
| `--film <id>`, `--paper <id>` | Film and paper. Without `--paper`, the recommended paper of the film. A slide film has no paper. |
| `--exposure <stops>` | Exposure of the film, −3 to 3. Positive is brighter. |
| `--temperature <value>`, `--tint <value>` | White balance, −1 to 1. Positive is warmer, or more magenta. |
| `--print-exposure <stops>` | Exposure of the print, −2 to 2. Positive is brighter. |
| `--filter-magenta <value>`, `--filter-yellow <value>` | Color filters of the print in CC, −30 to 30. Positive is more magenta, or more yellow. Negative is greener, or bluer. |
| `--film-format <format>` | `35mm`, `6x45`, `6x6`, `6x7`, or `6x9`. A larger film has smaller grain. |
| `--grain <amount>`, `--halation <amount>` | Amount of the effect: 0 is none, 1 is normal, 2 is double. |

The export options of `convert` work here too, for example `--preset`, `--file-format`, and `--resize`. ProPhoto RGB is not available, so the preset "Archive TIFF" needs `--color-space` with another space.

The exported file keeps the camera, lens, date, exposure, author, copyright, and description of the photo. The description also names the simulated film and paper. The GPS position is left out, so that a published photo does not show a private place.

The command prints one photo at a time. The largest print has 100 megapixels, which need about 14 GB of memory on the CPU. [Time and memory](#time-and-memory-of-a-digital-print) has more values.

With `--gpu auto` or `--gpu on`, the GPU makes the print. If the photo is too large for the GPU, the CPU makes it. The grain and the glare are random. They have the same strength on the GPU and on the CPU, but another pattern. Thus the same photo can have a different grain pattern on another computer. Use `--gpu off` to always get the pattern of the CPU.

### Stop and exit codes

The output folder must not be a folder with input scans or photos. Press Ctrl-C one time to stop after the frames in work, two times to quit at once. A digital print on the GPU stops at once.

Exit codes: `0` all frames converted, `1` some frames failed or were cancelled (the command lists them), `2` invalid arguments or a fatal error.

`inverso-cli <command> --help` shows all options.

## Known limitations

### Film rolls and the app

- On Linux with native Wayland, you cannot drop files on the window. Use **Add folder…** or **Add files…**. Drag and drop works on X11, Windows, and macOS.
- You can change the roll settings (film type, format, detection) only when you make a new roll.
- Frame detection is tested on real 35mm C-41 and B&W scans. 120 film and E-6 slides are tested only with synthetic frames, so check their crops.
- On 120 film, the dust and scratch detection can mark fine image detail, for example trees or grass. Check the dust mask.
- On photos with repeated small spots (fabric, mesh), some dust can stay. The app shows a message on these frames.
- On macOS, **Open With** starts the app but does not open the project. Open projects from inside the app.

### Digital prints

- The view shows only the colors until you click **Preview effects**. It is always in sRGB, also if you export to another color space.
- You cannot export to ProPhoto RGB.
- Kodak Tri-X Reversal 7266 is brighter than the other films. Lower the exposure if necessary.
- The grain is random. It has the same strength on the GPU and on the CPU, but another pattern. Thus the same session can have a different grain pattern on another computer.
- The exported files have no GPS position, so that a published photo does not show a private place.
- The largest print has 100 megapixels after the crop.
- Prints of CR3 files do not keep the description and the 35 mm focal length of the photo.
- On Windows, the driver can stop a very slow GPU. Then the CPU makes the photo, and the app shows a message.

### Time and memory of a digital print

Export of a RAW photo with 24 megapixels as JPEG, with all effects, on a laptop (Intel Core i7-10710U with 6 cores, NVIDIA GTX 1650 Max-Q):

| GPU processing | Time | Memory |
|---|---|---|
| Off | 18 to 19 s | 3.1 GB |
| Auto or On | 4 s | 0.8 GB of GPU memory, and the memory for the photo |

## Report a bug

Open an [issue on GitHub](https://github.com/MedaiP90/Inverso/issues). Include:

- The version (**Settings → About**) and your operating system.
- The steps that cause the problem, and the result that you expected.
- The log, if possible: start the app or `inverso-cli` from a terminal with `RUST_LOG=debug` and copy the output.
- The film type and the camera of the scans. A sample scan helps a lot.

## Technology

Inverso is written in Rust. The UI uses [iced](https://iced.rs). The processing engine is separate from the UI, so you can test it and use it without a window.

## License

Inverso is free software. It has parts with different licenses:

| Part | License |
|---|---|
| The code of Inverso | [GNU General Public License v3.0 or later](LICENSE) |
| The film engine for digital prints, with its GPU version | GNU General Public License v3.0 only. The code comes from spektrafilm-rs by turbasvin. |
| The film and paper data | [CC BY-SA 4.0](crates/film-engine/data/SPEKTRAFILM_LICENSE.txt). The film and paper profiles are not changed. |

The packages contain all parts, so the full app is under version 3.0 of the GPL only.

### Credits

```text
Film and paper data from spektrafilm by Andrea Volpato
https://github.com/andreavolpato/spektrafilm
Licensed CC BY-SA 4.0
Film engine: spektrafilm-rs by turbasvin, GPL-3.0
https://github.com/turbasvin/spektrafilm-rs
```

The spectral table of the film engine comes from [Johannes Hanatos](https://github.com/hanatos), the author of vkdt. The [README of the film engine](crates/film-engine/README.md) has the exact source of each part.

Kodak and Fujifilm are trademarks of their owners. Inverso has no connection with them.

The licenses of the third-party software, the film data, and the fonts are in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt). The app shows them in **Settings → About**. Each package contains this file, `LICENSE`, and `SPEKTRAFILM_LICENSE.txt`.

The JPEG export uses the [`jpeg-encoder`](https://crates.io/crates/jpeg-encoder) crate. This software is based in part on the work of the Independent JPEG Group.
