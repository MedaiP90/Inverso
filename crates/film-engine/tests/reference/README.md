# Reference renders of the film simulation

These files are the reference renders of 20 color films. The tests of `inverso-film-engine` and
`inverso-print` read them.

The Python project [spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea Volpato
made them, commit `3bb2c2d2801ff68b92019cf1dbcbb133d60832bc`. Never make them with the engine of Inverso.
The files are a copy of `tests/reference/` of the
[spektrafilm-rs fork](https://github.com/MedaiP90/spektrafilm-rs), tag `v0.2.0-inverso.1`. That
repository has the script `scripts/parity/make_reference.py`. `reference.txt` has its command and the
versions of the packages.

- Format: little-endian `f32`, 48 rows x 64 columns x RGB, no header, linear values.
- `input.f32`: the test chart in linear sRGB. It has a gray ramp and random colors.
- `<film>.<color space>.f32`: the chart on the default paper of the film, or the scan of a slide film,
  with no effect that uses adjacent pixels or noise.

The data of the films and the papers has the license CC BY-SA 4.0 (Andrea Volpato).
