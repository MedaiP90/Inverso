# XMP schema for the analog metadata (M8-03)

Research note for the XMP packet that `inverso-io` writes. Plan sections 5.1–5.3.

## AnalogExif schema

Source: the AnalogExif help page (<https://analogexif.sourceforge.net/help/analogexif-xmp.php>)
and its RDF definition (<https://analogexif.sourceforge.net/ns>).

- Namespace URI: `http://analogexif.sourceforge.net/ns#` (the `xml:base` of the RDF
  file; properties are `…/ns#<Name>`). Not checked against the AnalogExif source
  code or a file that AnalogExif wrote. Check with a real file before release.
- Prefix: `AnalogExif` (the help page names the tags `Xmp.AnalogExif.<Name>`, the
  Exiv2 key form).
- All values are simple text, except `ExposureNumber` and `FilmGrain` (integer).

Fields that match the Inverso roll data:

| Inverso data | AnalogExif field | Note |
|---|---|---|
| Film stock | `Film` | "Film name including manufacturer", for example "Fuji Velvia 50". Same meaning as our field. |
| Film type (C-41 / B&W / E-6) | `DevelopProcess` | "Film process", for example "E-6". |
| Film format (35 mm, 120) | `FilmType` | Despite the name, this is the format: "135", "120", "4×5", … (a fixed list). |
| Lab | `Lab` | "Processing lab". |
| Scanning device | `Scanner` | "Scanner model including manufacturer". |
| Frame number (if wanted) | `ExposureNumber` | Integer, per frame. |

Other AnalogExif fields (`FilmMaker`, `FilmAlias`, `FilmGrain`, `RollId`,
`Developer*`, `DevelopTime`, `LabAddress`, `Filter`, `ScannerMaker`,
`ScannerSoftware`, `LensSerialNumber`) have no source in `RollMetadata`. We do not
write them. `FilmMaker` cannot be split from the free film stock text without a guess.

## Which tools read it

No catalog program has a built-in view for AnalogExif fields. Facts below come from
the known behavior of each program, not from a test with an Inverso file:

- **ExifTool**: it has no AnalogExif table, but it reads any unknown namespace and
  shows the fields with their names.
- **digiKam** and **darktable** use Exiv2. Exiv2 reads unknown namespaces and keeps
  them when it rewrites a file. digiKam shows them in the full XMP list of the
  metadata panel. darktable shows only its fixed fields (camera, lens, exposure,
  `dc:creator`, `dc:rights`, …), so custom fields are not visible there.
- **Lightroom Classic** keeps unknown XMP in the file but does not show it (a
  plug-in can).
- **AnalogExif** itself and other tools that copy its schema show the fields.

Result: the visible data in every catalog comes from EXIF (`Make`, `Model`, lens,
ISO, `Artist`, `Copyright`, `ImageDescription`) and `dc:creator` / `dc:rights`. The
custom XMP fields are for search and for analog tools. So the namespace choice
changes only which analog tools can read the film data.

## Options

1. **AnalogExif only** (recommended). Use the AnalogExif namespace and the field
   names above. Analog tools that know the schema read our files. No new
   vocabulary to define or maintain. Risk: the namespace URI is not verified
   (see above), and `FilmType` means format, which is confusing in code (a
   comment fixes that).
2. **Own namespace only**: `https://github.com/MedaiP90/Inverso/ns/1.0/`, prefix
   `inverso`, fields `filmStock`, `filmType`, `filmFormat`, `lab`,
   `scanningDevice`. Clear names that we control. No other tool knows them.
3. **Both**: write the same values twice. Most compatible, but two copies of each
   value can become different when another tool edits one of them.

## Other XMP fields (fixed, no choice)

- `dc:creator` (ordered list `rdf:Seq`) from the author, `dc:rights` (language
  alternative `rdf:Alt`, `x-default`) from the copyright.
- `tiff:Make`, `tiff:Model` from the analog camera: the same values as EXIF.
- The scanning camera never goes in `Make`/`Model` (EXIF or XMP).

## Digital prints (M12-11)

The film of a digital print is a simulation, so its packet has no `AnalogExif` field.
It has `tiff:Make`, `tiff:Model`, `dc:creator`, `dc:rights`, and `dc:description`. The
description is the text of the source, then "Film simulation: … on … (spektrafilm)".
The other fields of the photo are only in the EXIF block. GPS data is left out (D-260).
