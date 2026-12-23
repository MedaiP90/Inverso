# Test dataset

Small proxies of real film scans, with reference annotations. The frame
detection metrics use them.

The full-resolution scans stay on the computer of the user. Only the proxies
are in the repository.

> **No Git LFS.** The proxy files are committed directly into Git. Every
> clone downloads all of them, and Git keeps old versions forever. Keep to
> the size budget below. Do not replace proxies without a good reason.

## Size budget

| Item | Max size |
|---|---|
| One proxy (`frames/<n>.tif`) | 5 MB |
| One roll | 20 MB (about 6 frames at 1000 px) |
| Full dataset (`testdata/`) | 80 MB |

A 35mm proxy at 1000 px is about 2.7 MB. Select the frames that show the hard
cases for detection. Do not add full rolls. Check the size with
`du -sh testdata testdata/rolls/*`.

## Local rolls

More rolls can stay in `testdata/local/rolls/`, with the same layout. Git
ignores this folder, so it has no size budget, but its proxies and
annotations are only on this computer: keep a backup of the annotations.
`tools/metrics` reads `testdata/rolls` and `testdata/local/rolls` (repeat
`--rolls-dir` to choose other folders). CI has only the committed rolls.

## Defect tiles (local)

The defect metric (`cargo run --release -p inverso-metrics -- defects`)
paints synthetic defects on clean squares of full-resolution scans. The
scans stay on this computer, so the tile list is local only:
`testdata/local/defects/tiles.json`. CI does not run this metric.
Add `--px-per-mm 71.4` to measure the tiles at the scale of a 6x6 frame on a
24 MP scan.

```json
{
  "schema_version": 1,
  "tiles": [
    { "name": "c41-sky", "project": "/path/to/roll.inverso.toml",
      "frame": 1, "x": 4096, "y": 1024, "size": 1024,
      "real_lines": [[916, 184, 976, 292]] }
  ]
}
```

- `project`: the project file of the roll; it must be analyzed.
- `frame`: the frame number in the project (not the file name).
- `x`, `y`, `size`: the square, in pixels of the full-resolution crop. If
  the crop of the frame changes, the square moves with it.
- `real_lines` (optional): boxes `[left, top, right, bottom]`, in tile
  pixels, of real hairs and scratches on the film. A line that the
  detector finds on the clean tile and that touches one of these boxes
  does not count as a false line.

Pick areas with hard content (sky with small bright points, foliage,
fabric, wires, stairs, railings) and with little real dust: the metric
counts the dust that it finds on the clean tile only as information.

## Layout

```
testdata/
├── README.md
└── rolls/
    └── <roll-id>/                # for example "c41-35mm-portra160-01"
        ├── roll.json             # roll metadata, written by hand
        ├── frames/
        │   ├── 01.tif            # proxy image
        │   ├── 01.json           # proxy sidecar
        │   └── …
        └── annotations.json      # reference geometry per frame
```

Roll ID: `<process>-<format>-<film>-<nn>`, in lowercase, for example
`bw-120-hp5-01`.

The Rust types of all JSON files are in `tools/testdata` (package
`inverso-testdata`). All JSON files have a `schema_version` field. The
current version is `1`. The code refuses files with another version.

### `frames/<n>.tif`

- 16-bit RGB TIFF, Deflate compression with the horizontal predictor (lossless).
- Linear camera RGB: no tone curve, no color conversion.
- White balance: proxies made from 2026-12-09 on have the fixed daylight (D65)
  multipliers of the decoder, scaled down by the largest multiplier so that
  the white balance does not clip. The 24 older proxies have no white
  balance. The sidecar matrix is correct for both.
- Values are clipped to 0.0–1.0.
- No ICC profile. Read proxies with `inverso_testdata::read_proxy`, not with
  the general decoder: the decoder reads a TIFF without a profile as sRGB.
- Long side 1000 px (area-average downscale). The aspect ratio of the scan
  stays.
- Sensor orientation: the EXIF orientation is not applied.
- Numbered `01`, `02`, … in the sorted order of the source file names. A
  roll can have gaps in the numbers, after frames were removed to keep the
  size budget.

### `frames/<n>.json`

Written by `make-proxies`. A sidecar keeps the camera matrix next to its
frame, so `roll.json` stays a hand-written file, and a roll can mix sources.

```json
{
  "schema_version": 1,
  "source_file": "DSCF1110.RAF",
  "camera_to_xyz": [[0.89, 0.47, -0.01], [0.31, 1.02, -0.34], [0.02, -0.18, 1.75]],
  "exposure": 1.25
}
```

`camera_to_xyz` is row-major (`xyz = m * rgb`) and gives XYZ with a D65
white. It includes the white balance and the scale of the proxy values. Older
sidecars of TIFF sources have the identity matrix.

`exposure` (optional) is the scan exposure from the metadata of the source,
the value that the engine reads. `tools/metrics` brings each proxy to the
median exposure of its roll folder with it, as the engine analysis does.
Without it, a roll scanned with auto exposure has film base levels that
differ by up to 0.25 density between frames. Sources without exposure
metadata have no field.

### `roll.json`

```json
{
  "schema_version": 1,
  "film": "Kodak Portra 160",
  "process": "c41",
  "format": "35mm",
  "source_camera": "Fujifilm X-T4",
  "notes": "Holder visible on all sides."
}
```

- `process`: `c41`, `bw`, or `e6`.
- `format`: one of `35mm`, `120 6x4.5`, `120 6x6`, `120 6x7`, or `120 6x9`. `tools/metrics` refuses other text.
- `notes`: optional. Write the hard cases of the roll here.

### `annotations.json`

Written by the annotation tool (`tools/annotate`).

```json
{
  "schema_version": 1,
  "frames": [
    {
      "frame": "01",
      "crop": { "x": 0.05, "y": 0.1, "width": 0.9, "height": 0.8 },
      "rotation_deg": -0.35
    }
  ]
}
```

- `frame`: the file stem of the proxy.
- `crop`: normalized coordinates (0.0–1.0) of the proxy before rotation.
- `rotation_deg`: fine rotation in degrees, positive = clockwise (y points down).

## Add a new roll

1. Select 4 to 6 frames: the roll consensus needs at least 4. Copy their scans (RAW, or 16-bit linear TIFF) to
   a new folder outside the repository. Put only scan files in it: other
   files (for example `.xmp`) stop the tool.
2. Make the proxies:
   ```sh
   cargo run --release -p inverso-make-proxies -- <scan-folder> testdata/rolls/<roll-id>
   ```
   The tool refuses to write into a `frames/` folder that is not empty.
   It decodes the files in parallel, and each full-resolution RAW needs
   about 700 MB of memory.
3. Write `testdata/rolls/<roll-id>/roll.json` by hand.
4. Make `annotations.json`: run
   `cargo run --release -p inverso-metrics -- propose` (it writes the
   detection output for each roll without the file), then review and correct
   each frame in `cargo run --release -p inverso-annotate -- testdata/rolls/<roll-id>`.
5. Check the size budget, then commit the roll.
