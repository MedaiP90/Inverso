# Test dataset

Small proxies of real film scans, with reference annotations. The frame
detection and orientation metrics use them.

The full-resolution scans stay on the computer of the user. Only the proxies
are in the repository.

> **No Git LFS.** The proxy files are committed directly into Git. Every
> clone downloads all of them, and Git keeps old versions forever. Keep to
> the size budget below. Do not replace proxies without a good reason.

## Size budget

| Item | Max size |
|---|---|
| One proxy (`frames/<n>.tif`) | 5 MB |
| One roll | 25 MB (about 9 frames at 1000 px) |
| Full dataset (`testdata/`) | 150 MB |

A 35mm proxy at 1000 px is about 2.7 MB. Select the frames that show the hard
cases for detection. Do not add full rolls. Check the size with
`du -sh testdata testdata/rolls/*`.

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
- Linear camera RGB: no white balance, no tone curve, no color conversion.
  Values are clipped to 0.0–1.0.
- Long side 1000 px (area-average downscale). The aspect ratio of the scan
  stays.
- Sensor orientation: the EXIF orientation is not applied.
- Numbered `01`, `02`, … in the sorted order of the source file names.

### `frames/<n>.json`

Written by `make-proxies`. A sidecar keeps the camera matrix next to its
frame, so `roll.json` stays a hand-written file, and a roll can mix sources.

```json
{
  "schema_version": 1,
  "source_file": "DSCF1110.RAF",
  "camera_to_xyz": [[0.89, 0.47, -0.01], [0.31, 1.02, -0.34], [0.02, -0.18, 1.75]]
}
```

`camera_to_xyz` is row-major (`xyz = m * rgb`). It is the identity matrix
for TIFF sources.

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
- `format`: free text, for example `35mm`, `120 6x6`, `120 6x7`.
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
      "rotation_deg": -0.35,
      "orientation": 270,
      "mirrored": false
    }
  ]
}
```

- `frame`: the file stem of the proxy.
- `crop`: normalized coordinates (0.0–1.0) of the proxy before rotation.
- `rotation_deg`: fine rotation in degrees, positive = clockwise (y points down).
- `orientation`: clockwise quarter turn (`0`, `90`, `180`, `270`) that makes
  the cropped image upright.
- `mirrored`: `true` if the image must be flipped horizontally to read
  correctly (for example, a scan of the emulsion side).

## Add a new roll

1. Select at most 9 frames. Copy their scans (RAW, or 16-bit linear TIFF) to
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
4. Make `annotations.json` with the annotation tool.
5. Check the size budget, then commit the roll.
